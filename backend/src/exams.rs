use super::*;
use crate::{auth::Viewer, db::*, domain::*};
use axum::extract::{Multipart, Path, Query};
use serde::Deserialize;
use sqlx::types::Json as Data;

#[derive(Deserialize)]
pub struct Filter {
    view: Option<String>,
}
pub async fn list(State(s): State<App>, Viewer(user): Viewer, Query(f): Query<Filter>) -> Reply {
    let view = f.view.as_deref().unwrap_or("hall");
    if view == "manage" {
        user.as_ref().ok_or_else(Error::login)?.require_teacher()?
    }
    if view == "history" && user.is_none() {
        return Err(Error::login());
    }
    let sub = user.as_ref().map(|u| u.sub.as_str()).unwrap_or_default();
    let scope = match view {
        "manage" => "e.owner=$2",
        "history" => "a.id IS NOT NULL",
        "hall" => "e.state='published'",
        _ => return Err(Error::bad("未知的考试列表")),
    };
    let query=format!("SELECT e.*,a.id AS aid,a.state AS progress,a.score AS grade,a.submitted AS handed,
 (SELECT COUNT(*) FROM attempts b WHERE b.exam=e.id) AS entries,
 (SELECT COUNT(*) FROM attempts b WHERE b.exam=e.id AND b.state IN ('review','failed')) AS pending,
 (SELECT COUNT(*) FROM questions q WHERE q.exam=e.id) AS total
 FROM exams e LEFT JOIN attempts a ON a.exam=e.id AND a.student=$1 WHERE {scope} ORDER BY e.created DESC");
    let mut q = sqlx::query(&query).bind(sub);
    if view == "manage" {
        q = q.bind(sub)
    }
    let mut items = vec![];
    use sqlx::{FromRow, Row};
    for row in q.fetch_all(&s.db).await? {
        let e = Exam::from_row(&row)?;
        if view == "hall" && !e.admits(user.as_ref()) {
            continue;
        }
        let mut item = e.summary();
        item["total"] = json!(row.get::<i64, _>("total"));
        item["attempt"] = json!(row.get::<Option<String>, _>("aid"));
        item["progress"] = json!(row.get::<Option<String>, _>("progress"));
        item["score"] = json!(row.get::<Option<i64>, _>("grade").map(units));
        item["submitted"] = json!(row.get::<Option<i64>, _>("handed"));
        if view == "manage" {
            item["entries"] = json!(row.get::<i64, _>("entries"));
            item["pending"] = json!(row.get::<i64, _>("pending"));
        }
        items.push(item);
    }
    Ok(Json(json!({"items":items,"now":now()})))
}
pub async fn detail(State(s): State<App>, Viewer(u): Viewer, Path(id): Path<String>) -> Reply {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &id).await?;
    let a = mine(
        &mut c,
        &id,
        u.as_ref().map(|v| v.sub.as_str()).unwrap_or_default(),
    )
    .await?;
    if !e.admits(u.as_ref()) && a.is_none() {
        return Err(Error::missing());
    }
    let qs = questions(&mut c, &id).await?;
    let mut out = e.summary();
    out["attempt"] = json!(a.map(|a| a.summary()));
    out["objective"] = json!(qs.iter().filter(|q| !q.written()).count());
    out["written"] = json!(qs.iter().filter(|q| q.written()).count());
    out["points"] = json!(e.settings.max(&qs));
    out["now"] = json!(now());
    Ok(Json(out))
}
pub async fn manage(State(s): State<App>, u: User, Path(id): Path<String>) -> Reply {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &id).await?;
    e.manage(&u)?;
    let rows =
        sqlx::query_as::<_, Attempt>("SELECT * FROM attempts WHERE exam=$1 ORDER BY started DESC")
            .bind(&id)
            .fetch_all(&mut *c)
            .await?;
    let mut out = e.summary();
    out["settings"] = json!(e.settings);
    out["promptRevision"] = json!(e.prompt_revision);
    if matches!(e.state.as_str(), "analyzing" | "failed") {
        out["analysis"] = agent::status(&mut c, &id).await?;
    }
    out["pageCount"] = json!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM paper_pages WHERE exam=$1")
            .bind(&id)
            .fetch_one(&mut *c)
            .await?
    );
    out["paper"] = json!(e.paper_source);
    out["key"] = json!(e.key_source);
    out["error"] = json!(e.error);
    let mut qs = questions(&mut c, &id).await?;
    // Also present unverified legacy drafts with separate reviewer guidance.
    // Opening the editor never writes to the saved draft or a live exam.
    if e.state == "draft" && rows.is_empty() {
        feedback::separate(&mut qs);
    }
    out["questions"] = json!(qs);
    let progress = progress::sheets(&mut c, &id).await?;
    out["matrix"] = progress::matrix(&mut c, &id).await?;
    out["attempts"] = rows
        .iter()
        .map(|a| {
            let mut v = a.for_teacher();
            if let Some(p) = progress.get(&a.id) {
                v["grading"] = p.clone()
            }
            v
        })
        .collect();
    out["now"] = json!(now());
    Ok(Json(out))
}
#[derive(Deserialize)]
struct NewExam {
    settings: Settings,
    paper: Option<String>,
    key: Option<String>,
}
pub async fn create(State(s): State<App>, u: User, form: Multipart) -> Reply {
    u.require_teacher()?;
    let (mut input, mut files) = papers::parse::<NewExam>(form).await?;
    input.settings.clean()?;
    check(input.settings.closes > now(), "截止时间必须晚于当前时间")?;
    let (paper, paper_src) =
        papers::source(&s, &u, files.remove("paper"), input.paper, "questions")
            .await
            .map_err(|e| e.context("试卷 PDF"))?;
    let (key, key_src) = papers::source(&s, &u, files.remove("key"), input.key, "answers")
        .await
        .map_err(|e| e.context("答案 PDF"))?;
    check(files.is_empty(), "存在多余文件")?;
    let id = id();
    let mut tx = write(&s).await?;
    sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES($1,$2,$3,$4,'analyzing',$5,$6,$7)")
 .bind(&id).bind(u.sub).bind(u.name).bind(Data(input.settings)).bind(now()).bind(paper_src).bind(key_src).execute(&mut *tx).await?;
    put_pdf(&mut tx, &id, "paper", &paper).await?;
    put_pdf(&mut tx, &id, "key", &key).await?;
    enqueue(&mut tx, &id, &id).await?;
    tx.commit().await?;
    s.pools.notify(queue::Pool::Parse);
    Ok(Json(json!({"id":id})))
}
#[derive(Deserialize)]
pub struct Update {
    pub version: i64,
    pub settings: Settings,
    pub questions: Option<Questions>,
    pub publish: bool,
}
pub async fn save(
    State(s): State<App>,
    u: User,
    Path(id): Path<String>,
    Json(mut v): Json<Update>,
) -> Reply {
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &id).await?;
    e.manage(&u)?;
    if v.version != e.version {
        return Err(Error::conflict("试卷已更新，请刷新页面"));
    }
    v.settings.clean()?;
    check(e.state != "analyzing", "正在解析试卷")?;
    check(
        v.settings.scoring == e.settings.scoring && v.settings.parse_note == e.settings.parse_note,
        "逐题评分说明或本卷解析提示有改动，请点击「按当前设置重新解析」让修改生效",
    )?;
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM attempts WHERE exam=$1")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    if count > 0 {
        check(
            v.publish
                && v.questions.is_none()
                && v.settings.opens == e.settings.opens
                && v.settings.minutes == e.settings.minutes
                && v.settings.scoring == e.settings.scoring
                && v.settings.rules == e.settings.rules
                && v.settings.maximum == e.settings.maximum
                && v.settings.closes == e.settings.closes
                && v.settings.pause == e.settings.pause
                && v.settings.private == e.settings.private
                && e.settings
                    .invites
                    .iter()
                    .all(|n| v.settings.invites.contains(n)),
            "已有答卷，只能修改名称、说明、榜单设置或追加名单",
        )?;
    } else {
        if v.publish {
            check(v.settings.closes > now(), "截止时间已过，请更改时间")?
        }
        if let Some(qs) = &v.questions {
            validate_questions(qs)?;
            figures::link(&mut tx, &e, qs).await?;
            set_questions(&mut tx, &id, qs).await?
        }
        if v.publish {
            validate_publication(&questions(&mut tx, &id).await?)?
        }
    }
    if v.publish {
        // Publishing a manually corrected exam retires any interrupted extraction.
        sqlx::query("DELETE FROM analysis_runs WHERE exam=$1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE exams SET settings=$1,state=$2,version=version+1,error=NULL WHERE id=$3")
        .bind(Data(v.settings))
        .bind(if v.publish { "published" } else { "draft" })
        .bind(&id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}
pub async fn remove(State(s): State<App>, u: User, Path(id): Path<String>) -> Reply {
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &id).await?;
    e.manage(&u)?;
    check(
        matches!(e.state.as_str(), "draft" | "failed"),
        "只能删除未发布的草稿",
    )?;
    sqlx::query("DELETE FROM exams WHERE id=$1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
#[derive(Deserialize)]
struct Fix {
    settings: Settings,
    version: i64,
}
pub async fn retry(
    State(s): State<App>,
    u: User,
    Path(id): Path<String>,
    form: Multipart,
) -> Reply {
    u.require_teacher()?;
    let (mut v, files) = papers::parse::<Fix>(form).await?;
    v.settings.clean()?;
    check(v.settings.closes > now(), "请更新考试截止时间")?;
    check(!files.contains_key("sheet"), "只能更换试卷和参考答案")?;
    for (name, bytes) in &files {
        papers::validate(&s, bytes).await.map_err(|e| {
            e.context(if name == "paper" {
                "试卷 PDF"
            } else {
                "答案 PDF"
            })
        })?;
    }
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &id).await?;
    e.manage(&u)?;
    check(
        matches!(e.state.as_str(), "failed" | "draft") && e.version == v.version,
        "请刷新并使用未发布的最新草稿",
    )?;
    let keep: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM questions WHERE exam=$1)")
        .bind(&id)
        .fetch_one(&mut *tx)
        .await?;
    // Use temporary document slots so that a bad new PDF or model outage
    // cannot erase a teacher's previous manual work or mismatch its figures.
    enqueue(&mut tx, &id, &id).await?;
    if keep {
        sqlx::query("UPDATE jobs SET previous_draft=$1 WHERE target=$2")
            .bind(Data(json!({"settings":e.settings,"paper":e.paper_source,"key":e.key_source,"prompt":e.prompt_revision})))
            .bind(&id).execute(&mut *tx).await?;
    } else if files.contains_key("paper") {
        sqlx::query("DELETE FROM paper_pages WHERE exam=$1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
        sqlx::query("DELETE FROM figures WHERE exam=$1")
            .bind(&id)
            .execute(&mut *tx)
            .await?;
    }
    for (name, bytes) in &files {
        let slot = if keep {
            format!("new-{name}")
        } else {
            name.clone()
        };
        put_pdf(&mut tx, &id, &slot, bytes).await?
    }
    sqlx::query("UPDATE exams SET state='analyzing',settings=$1,paper_source=$2,key_source=$3,error=NULL,version=version+1 WHERE id=$4")
 .bind(Data(v.settings)).bind(if files.contains_key("paper"){"上传的 PDF"}else{&e.paper_source}).bind(if files.contains_key("key"){"上传的 PDF"}else{&e.key_source}).bind(&id).execute(&mut *tx).await?;
    tx.commit().await?;
    s.pools.notify(queue::Pool::Parse);
    Ok(Json(json!({"ok":true})))
}
pub async fn bank(State(s): State<App>, u: User) -> Reply {
    u.require_teacher()?;
    let rows=sqlx::query_as::<_,(String,String,i64,Data<Question>)>("SELECT e.id,e.settings->>'title',q.number,q.item FROM questions q JOIN exams e ON q.exam=e.id WHERE e.owner=$1 AND q.item->>'kind'='written' ORDER BY e.created DESC,q.number").bind(&u.sub).fetch_all(&s.db).await?;
    let mut linked = std::collections::HashMap::new();
    let mut items = vec![];
    for (id, title, n, q) in rows {
        let mut parts = vec![];
        if q.text.contains(origins::PREFIX) {
            if !linked.contains_key(&id) {
                linked.insert(
                    id.clone(),
                    questions(&mut *s.db.acquire().await?, &id).await?,
                );
            }
            for label in origins::labels(&q) {
                if let Some(child) = linked[&id]
                    .iter()
                    .find(|v| !v.written() && v.source_no == label)
                {
                    parts.push(child)
                }
            }
        }
        items.push(json!({"exam":id,"title":title,"number":n,"question":q,"linked":parts}));
    }
    Ok(Json(json!({"items":items})))
}

/// Reuse original materials without changing any live exam or student records.
pub async fn duplicate(State(s): State<App>, u: User, Path(source): Path<String>) -> Reply {
    u.require_teacher()?;
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &source).await?;
    e.manage(&u)?;
    check(e.state == "published", "只可基于已发布试卷创建副本")?;
    let mut settings = e.settings.0.clone();
    settings.title = format!(
        "{} · 副本",
        settings.title.chars().take(92).collect::<String>()
    );
    settings.opens = now() / 60 * 60;
    settings.closes = settings.opens + 7 * 86400;
    settings.precheck = true;
    settings.invites.clear();
    settings.reports_early = false;
    let target = id();
    sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source,prompt_revision)
     VALUES($1,$2,$3,$4,'draft',$5,$6,$7,$8)").bind(&target).bind(u.sub).bind(u.name).bind(Data(settings)).bind(now()).bind(&e.paper_source).bind(&e.key_source).bind(e.prompt_revision).execute(&mut *tx).await?;
    for sql in [
        "INSERT INTO documents SELECT $1,slot,pdf FROM documents WHERE exam=$2 AND slot IN ('paper','key')",
        "INSERT INTO questions SELECT $1,number,item FROM questions WHERE exam=$2",
        "INSERT INTO paper_pages SELECT $1,page,jpeg FROM paper_pages WHERE exam=$2",
        "INSERT INTO figures SELECT $1,id,page,rect,jpeg,true FROM figures WHERE exam=$2 AND linked=true",
    ] {
        sqlx::query(sql)
            .bind(&target)
            .bind(&source)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"id":target})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Realign {
    version: i64,
}

pub async fn realign(
    State(s): State<App>,
    u: User,
    Path(eid): Path<String>,
    Json(v): Json<Realign>,
) -> Reply {
    u.require_teacher()?;
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &eid).await?;
    e.manage(&u)?;
    if e.version != v.version {
        return Err(Error::conflict("试卷已更新，请刷新后再试"));
    }
    let ready:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM questions WHERE exam=$1) AND NOT EXISTS(SELECT 1 FROM attempts WHERE exam=$2)")
        .bind(&eid).bind(&eid).fetch_one(&mut *tx).await?;
    check(
        e.state == "draft" && ready,
        "只能重新定位已保存、尚未发布的草稿配图",
    )?;
    enqueue(&mut tx, &eid, &eid).await?;
    sqlx::query("UPDATE jobs SET figures_only=true WHERE exam=$1 AND exam=target")
        .bind(&eid)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE exams SET state='analyzing',version=version+1,error=NULL, prompt_revision=$1 WHERE id=$2")
       .bind(e.prompt_revision).bind(&eid).execute(&mut *tx).await?;
    tx.commit().await?;
    s.pools.notify(queue::Pool::Parse);
    Ok(Json(json!({"id":eid})))
}
