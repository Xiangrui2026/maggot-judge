use super::*;
use crate::{db::*, domain::*};
use axum::extract::{Multipart, Path};
use serde::Deserialize;
use sqlx::types::Json as Data;

pub async fn start(State(s): State<App>, u: User, Path(eid): Path<String>) -> Reply {
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &eid).await?;
    if !e.admits(Some(&u)) {
        return Err(Error::missing());
    }
    if let Some(a) = mine(&mut tx, &eid, &u.sub).await? {
        return Ok(Json(a.summary()));
    }
    let t = now();
    check(e.available(t), "当前不在考试开放时间内")?;
    let deadline = e.settings.closes.min(t + e.settings.minutes * 60);
    let aid = id();
    sqlx::query("INSERT INTO attempts(id,exam,student,name,imported,state,started,deadline) VALUES($1,$2,$3,$4,false,'running',$5,$6)")
 .bind(&aid).bind(eid).bind(u.sub).bind(u.name).bind(t).bind(deadline).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":aid})))
}

fn visible(a: &Attempt, e: &Exam, u: &User) -> Result<()> {
    if a.student == u.sub && e.admits(Some(u)) {
        Ok(())
    } else {
        Err(Error::missing())
    }
}
pub async fn detail(State(s): State<App>, u: User, Path(aid): Path<String>) -> Reply {
    let mut tx = s.db.begin().await?;
    let a = attempt(&mut tx, &aid).await?;
    let e = exam(&mut tx, &a.exam).await?;
    visible(&a, &e, &u)?;
    let t = now();
    let mut out = a.summary();
    out["exam"] = e.summary();
    out["now"] = json!(t);
    if a.expired(&e, t) {
        out["state"] = json!("queued");
    } else if a.state == "running" {
        out["questions"] = questions(&mut tx, &a.exam)
            .await?
            .iter()
            .map(Question::public)
            .collect();
        out["answers"] = json!(a.answers);
    }
    Ok(Json(out))
}
#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Action {
    Save,
    Pause,
    Resume,
    Submit,
}
#[derive(Deserialize)]
pub struct Change {
    version: i64,
    action: Action,
    answers: Answers,
    #[serde(rename = "paperAnswers", default)]
    paper_answers: Option<bool>,
}
pub async fn action(
    State(s): State<App>,
    u: User,
    Path(aid): Path<String>,
    Json(v): Json<Change>,
) -> Reply {
    let mut tx = write(&s).await?;
    let a = attempt(&mut tx, &aid).await?;
    let e = exam(&mut tx, &a.exam).await?;
    visible(&a, &e, &u)?;
    a.check_version(v.version)?;
    let t = now();
    check(
        a.active() && !a.expired(&e, t),
        "答题已结束，系统将按最后保存的内容收卷",
    )?;
    if matches!(v.action, Action::Resume) {
        let paused = a.paused_at.ok_or_else(|| Error::bad("当前没有暂停"))?;
        let end = resumed_deadline(a.deadline, paused, t, e.settings.closes);
        sqlx::query("UPDATE attempts SET state='running',deadline=$1,paused_at=NULL,version=version+1 WHERE id=$2")
  .bind(end).bind(&aid).execute(&mut *tx).await?;
    } else {
        check(a.state == "running", "请先继续考试")?;
        let qs = questions(&mut tx, &e.id).await?;
        let paper = v.paper_answers.unwrap_or(a.paper_answers);
        check(
            !paper || (a.has_sheet && qs.iter().any(|q| !q.written())),
            "整卷模式需要含客观题的答卷 PDF，请先上传",
        )?;
        objective(&qs, &v.answers)?;
        match v.action {
            Action::Submit => {
                check(
                    a.has_sheet || !qs.iter().any(Question::written),
                    "请先上传主观题答题纸 PDF",
                )?;
                check(paper == a.paper_answers, "答题方式有变动，请先保存再交卷")?;
                finish(&mut tx, &a, &qs, &v.answers, t).await?;
            }
            Action::Pause | Action::Save => {
                let pause = matches!(v.action, Action::Pause);
                check(!pause || e.settings.pause, "本场考试禁止暂停")?;
                sqlx::query("UPDATE attempts SET answers=$1,state=$2,paused_at=$3,paper_answers=$4,version=version+1 WHERE id=$5")
    .bind(Data(v.answers)).bind(if pause{"paused"}else{"running"}).bind(pause.then_some(t)).bind(paper).bind(&aid).execute(&mut *tx).await?;
            }
            Action::Resume => unreachable!(),
        }
    }
    let updated = attempt(&mut tx, &aid).await?;
    tx.commit().await?;
    if updated.state == "queued" {
        s.pools.notify(queue::Pool::Prep);
    }
    Ok(Json(updated.summary()))
}
async fn finish(
    c: &mut PgConnection,
    a: &Attempt,
    qs: &[Question],
    answers: &Answers,
    t: i64,
) -> Result<()> {
    let written = qs.iter().any(Question::written);
    // A timed-out missing sheet still needs teacher confirmation of a zero.
    let scaled = exam(c, &a.exam).await?.settings.scaled();
    // An uploaded whole paper is the sole source of choices. Never count a
    // superseded online draft, even if an objective-only attempt times out.
    let (record, points) = if a.reads_paper() {
        check(a.has_sheet, "缺少整卷答题纸，无法识别客观题")?;
        (Answers::new(), None)
    } else {
        (answers.clone(), Some(objective(qs, answers)?))
    };
    let state = if a.reads_paper() {
        "queued"
    } else if !written && !scaled {
        "graded"
    } else if a.has_sheet || scaled {
        "queued"
    } else {
        "review"
    };
    sqlx::query("UPDATE attempts SET answers=$1,state=$2,objective=$3,submitted=$4,score=$5,version=version+1 WHERE id=$6")
 .bind(Data(record)).bind(state).bind(points).bind(t).bind(if state=="graded"{points}else{None}).bind(&a.id).execute(&mut *c).await?;
    if state == "queued" {
        enqueue(c, &a.exam, &a.id).await?
    }
    Ok(())
}

pub async fn expire(s: &App) -> Result<()> {
    let ids:Vec<String>=sqlx::query_scalar("SELECT a.id FROM attempts a JOIN exams e ON e.id=a.exam WHERE (a.state='running' AND a.deadline<=$1) OR (a.state='paused' AND (e.settings->>'closes')::bigint<=$2) LIMIT 100").bind(now()).bind(now()).fetch_all(&s.db).await?;
    for id in ids {
        let mut tx = write(s).await?;
        let a = attempt(&mut tx, &id).await?;
        let e = exam(&mut tx, &a.exam).await?;
        if !a.expired(&e, now()) {
            continue;
        }
        let qs = questions(&mut tx, &a.exam).await?;
        let end = if a.state == "paused" {
            e.settings.closes
        } else {
            a.deadline.min(e.settings.closes)
        };
        finish(&mut tx, &a, &qs, &a.answers, end).await?;
        tx.commit().await?;
        s.pools.notify(queue::Pool::Prep);
    }
    Ok(())
}
#[derive(Deserialize)]
pub struct FileVersion {
    version: i64,
    #[serde(rename = "paperAnswers", default)]
    paper_answers: bool,
}
async fn sheet_file<T: serde::de::DeserializeOwned>(
    s: &App,
    form: Multipart,
) -> Result<(T, Vec<u8>)> {
    let (v, mut files) = papers::parse(form).await?;
    let data = files
        .remove("sheet")
        .ok_or_else(|| Error::bad("请选择答题纸"))?;
    check(files.is_empty(), "每份答卷只能上传一个 PDF")?;
    papers::validate(s, &data).await?;
    Ok((v, data))
}
pub async fn sheet(
    State(s): State<App>,
    u: User,
    Path(aid): Path<String>,
    form: Multipart,
) -> Reply {
    {
        let mut c = s.db.acquire().await?;
        let a = attempt(&mut c, &aid).await?;
        let e = exam(&mut c, &a.exam).await?;
        visible(&a, &e, &u)?;
        check(
            a.state == "running" && !a.expired(&e, now()),
            "当前不能上传答题纸",
        )?;
    }
    let (v, data) = sheet_file::<FileVersion>(&s, form).await?;
    let mut tx = write(&s).await?;
    let a = attempt(&mut tx, &aid).await?;
    let e = exam(&mut tx, &a.exam).await?;
    visible(&a, &e, &u)?;
    a.check_version(v.version)?;
    check(
        a.state == "running" && !a.expired(&e, now()),
        "答题已结束或暂停",
    )?;
    let qs = questions(&mut tx, &a.exam).await?;
    check(
        if v.paper_answers {
            qs.iter().any(|q| !q.written())
        } else {
            qs.iter().any(Question::written)
        },
        "请选择与本场考试对应的答卷类型",
    )?;
    put_pdf(&mut tx, &a.exam, &aid, &data).await?;
    sqlx::query(
        "UPDATE attempts SET has_sheet=true,paper_answers=$1,version=version+1 WHERE id=$2",
    )
    .bind(v.paper_answers)
    .bind(&aid)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(
        json!({"version":a.version+1,"paperAnswers":v.paper_answers}),
    ))
}
#[derive(Deserialize)]
struct Import {
    handle: String,
}
pub async fn import(
    State(s): State<App>,
    u: User,
    Path(eid): Path<String>,
    form: Multipart,
) -> Reply {
    u.require_teacher()?;
    exam(&mut *s.db.acquire().await?, &eid).await?.manage(&u)?;
    let (v, data) = sheet_file::<Import>(&s, form).await?;
    let person = auth::student(&s, &v.handle).await?;
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &eid).await?;
    e.manage(&u)?;
    check(
        e.admits(Some(&person)),
        "请先发布考试，并确认该考生在名单内",
    )?;
    if mine(&mut tx, &eid, &person.sub).await?.is_some() {
        return Err(Error::conflict("该考生已有答卷，不会覆盖"));
    }
    let aid = id();
    let t = now();
    sqlx::query("INSERT INTO attempts(id,exam,student,name,imported,state,started,deadline,submitted,has_sheet) VALUES($1,$2,$3,$4,true,'queued',$5,$6,$7,true)")
 .bind(&aid).bind(&eid).bind(person.sub).bind(person.name).bind(t).bind(t).bind(t).execute(&mut *tx).await?;
    put_pdf(&mut tx, &eid, &aid, &data).await?;
    enqueue(&mut tx, &eid, &aid).await?;
    tx.commit().await?;
    s.pools.notify(queue::Pool::Prep);
    Ok(Json(json!({"id":aid})))
}
pub async fn inspect(State(s): State<App>, u: User, Path(aid): Path<String>) -> Reply {
    let mut tx = s.db.begin().await?;
    let a = attempt(&mut tx, &aid).await?;
    let e = exam(&mut tx, &a.exam).await?;
    e.manage(&u)?;
    check(!a.active(), "该学生尚未交卷")?;
    let mut out = a.for_teacher();
    out["scanRecord"] = json!(a.scan_record);
    out["exam"] = e.summary();
    out["questions"] = json!(questions(&mut tx, &e.id).await?);
    out["answers"] = json!(a.answers);
    out["proposed"] = json!(a.proposed);
    out["reviewed"] = json!(a.reviewed);
    out["calculation"] = json!(a.calculation);
    out["rules"] = json!(e.settings.rules);
    let history=sqlx::query_as::<_,(i64,i64,Data<Marks>,Data<Answers>,Option<Data<Calculation>>)>("SELECT saved,score,marks,answers,calculation FROM reviews WHERE attempt=$1 ORDER BY id DESC LIMIT 30").bind(&aid).fetch_all(&mut *tx).await?;
    out["history"]=history.into_iter().map(|(time,n,marks,answers,calc)|json!({"time":time,"score":units(n),"marks":marks,"answers":answers,"calculation":calc})).collect();
    Ok(Json(out))
}
#[derive(Deserialize)]
pub struct Review {
    version: i64,
    marks: Marks,
    answers: Answers,
    token: Option<String>,
    #[serde(default, rename = "scanConfirmed")]
    scan_confirmed: bool,
}
fn fingerprint(v: &Review) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(&v.marks, &v.answers)).unwrap())
    )
}
// Never keep a database lock while the provider is computing a revised total.
pub async fn calculate(
    State(s): State<App>,
    u: User,
    Path(aid): Path<String>,
    headers: HeaderMap,
    Json(v): Json<Review>,
) -> Result<Response> {
    let mut read = s.db.begin().await?;
    let a = attempt(&mut read, &aid).await?;
    let e = exam(&mut read, &a.exam).await?;
    e.manage(&u)?;
    a.check_version(v.version)?;
    check(
        matches!(a.state.as_str(), "review" | "graded" | "failed") && e.settings.scaled(),
        "当前答卷无需折算",
    )?;
    check(
        a.reads_paper() || a.answers.0 == v.answers,
        "在线提交的客观题选项不可修改",
    )?;
    let qs = questions(&mut read, &a.exam).await?;
    let (_, _, rows) = breakdown(&qs, &v.answers, &v.marks)?;
    read.commit().await?;
    let prior = a
        .reviewed
        .or(a.proposed)
        .unwrap_or_else(|| Data(Marks::new()));
    let same = breakdown(&qs, &a.answers, &prior).is_ok_and(|(_, _, old)| old == rows);
    progress::preview(&headers, async move {
        let calc = match a.calculation {
            Some(calc) if same => calc.0,
            _ => s
                .vault
                .calculator(&s.db)
                .await?
                .calculate(&e.settings, &rows)
                .await
                .map_err(|e| e.context("成绩折算"))?,
        };
        calc.validate(&e.settings)?;
        let token = id();
        let mut tx = write(&s).await?;
        attempt(&mut tx, &aid).await?.check_version(v.version)?;
        sqlx::query("INSERT INTO calculations VALUES($1,$2,$3,$4,$5) ON CONFLICT(attempt) DO UPDATE SET revision=excluded.revision,input_hash=excluded.input_hash,token=excluded.token,result=excluded.result")
            .bind(&aid)
            .bind(v.version)
            .bind(fingerprint(&v))
            .bind(&token)
            .bind(Data(&calc))
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        Ok(Json(json!({"calculation":calc,"token":token})))
    })
    .await
}
pub async fn review(
    State(s): State<App>,
    u: User,
    Path(aid): Path<String>,
    Json(v): Json<Review>,
) -> Reply {
    let mut tx = write(&s).await?;
    let a = attempt(&mut tx, &aid).await?;
    let e = exam(&mut tx, &a.exam).await?;
    e.manage(&u)?;
    a.check_version(v.version)?;
    check(
        matches!(a.state.as_str(), "review" | "failed" | "graded"),
        "请等待阅卷结束",
    )?;
    let qs = questions(&mut tx, &a.exam).await?;
    check(
        a.reads_paper() || v.answers == a.answers.0,
        "在线提交的客观题选项不可修改",
    )?;
    if a.reads_paper() && a.state != "graded" && qs.iter().any(|q| !q.written()) {
        check(
            (a.scan_warning.is_none() && a.objective.is_some()) || v.scan_confirmed,
            "客观题存在未确认的识别结果，请对照答卷确认后登记",
        )?;
    }
    let (points, written, _) = breakdown(&qs, &v.answers, &v.marks)?;
    let calculation = if e.settings.scaled() {
        let calc:Data<Calculation>=sqlx::query_scalar("SELECT result FROM calculations WHERE attempt=$1 AND revision=$2 AND input_hash=$3 AND token=$4").bind(&aid).bind(v.version).bind(fingerprint(&v)).bind(&v.token).fetch_optional(&mut *tx).await?.ok_or_else(||Error::conflict("评分已更改，请重新核算后确认"))?;
        calc.validate(&e.settings)?;
        Some(calc)
    } else {
        None
    };
    let total = calculation
        .as_ref()
        .map_or(points + written, |c| cents(c.score));
    sqlx::query(
        "INSERT INTO reviews(attempt,teacher,saved,answers,marks,score,calculation) VALUES($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(&aid)
    .bind(u.sub)
    .bind(now())
    .bind(Data(&v.answers))
    .bind(Data(&v.marks))
    .bind(total)
    .bind(&calculation)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM grading_runs WHERE attempt=$1")
        .bind(&aid)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE attempts SET state='graded',score=$1,objective=$2,answers=$3,reviewed=$4,calculation=$5,version=version+1,error=NULL,retry_question=NULL WHERE id=$6")
 .bind(total).bind(points).bind(Data(v.answers)).bind(Data(v.marks)).bind(calculation).bind(&aid).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(Json(json!({"score":units(total)})))
}
pub async fn retry(State(s): State<App>, u: User, Path(aid): Path<String>) -> Reply {
    let mut tx = write(&s).await?;
    let a = attempt(&mut tx, &aid).await?;
    exam(&mut tx, &a.exam).await?.manage(&u)?;
    check(a.state == "failed", "只能重试失败的任务")?;
    sqlx::query("UPDATE attempts SET state='queued',error=NULL,version=version+1 WHERE id=$1")
        .bind(&aid)
        .execute(&mut *tx)
        .await?;
    enqueue(&mut tx, &a.exam, &aid).await?;
    sqlx::query("UPDATE jobs SET priority=100,only_question=a.retry_question FROM attempts a WHERE jobs.target=a.id AND a.id=$1")
        .bind(&aid).execute(&mut *tx).await?;
    tx.commit().await?;
    s.pools.notify(queue::Pool::Prep);
    Ok(Json(json!({"ok":true})))
}
pub async fn results(State(s): State<App>, u: User, Path(eid): Path<String>) -> Reply {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &eid).await?;
    let a = mine(&mut c, &eid, &u.sub)
        .await?
        .ok_or_else(Error::missing)?;
    let mut out = a.summary();
    out["exam"] = e.summary();
    let qs = questions(&mut c, &eid).await?;
    out["max"] = json!(e.settings.max(&qs));
    if let Some(score) = a.score {
        let rank: i64 = sqlx::query_scalar(
            "SELECT 1+COUNT(*) FROM attempts WHERE exam=$1 AND state='graded' AND score>$2",
        )
        .bind(&eid)
        .bind(score)
        .fetch_one(&mut *c)
        .await?;
        out["rank"] = json!(rank);
        out["objective"] = json!(a.objective.map(units));
        let marks = a.reviewed.as_deref().cloned().unwrap_or_default();
        let (obj, written, rows) = breakdown(&qs, &a.answers, &marks)?;
        out["raw"] = json!(units(obj + written));
        out["written"] = json!(units(written));
        if now() >= e.settings.closes || e.settings.reports_early {
            out["report"] = rows;
            out["calculation"] = json!(a.calculation);
        }
        if e.settings.leaderboard {
            let board=sqlx::query_as::<_,(i64,i64,bool)>("SELECT score,rank() OVER (ORDER BY score DESC),student=$1 FROM attempts WHERE exam=$2 AND state='graded' ORDER BY score DESC,id").bind(&u.sub).bind(&eid).fetch_all(&mut *c).await?;
            out["board"] = board
                .into_iter()
                .map(|(n, rank, me)| json!({"score":units(n),"rank":rank,"me":me}))
                .collect();
        }
    }
    Ok(Json(out))
}
