//! Fan out after recognition and page matching, then serialize only the short
//! terminal transitions for each submission. Grading never reads other sheets.
use super::*;
use grading::{Evidence, Judgement, Run};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use vault::Route;

fn tier(q: &Question) -> &'static str {
    if !q.figures.is_empty()
        || [
            "推导",
            "证明",
            "实验设计",
            "设计实验",
            "论证",
            "作图",
            "绘制",
            "反应机理",
            "综合分析",
        ]
        .iter()
        .any(|tag| q.text.contains(tag) || q.rubric.contains(tag))
    {
        "strong"
    } else if q.text.chars().count() <= 180
        && q.rubric.chars().count() <= 150
        && ["填空", "___", "（  ）", "填写", "填入"]
            .iter()
            .any(|tag| q.text.contains(tag))
    {
        "fast"
    } else {
        "default"
    }
}

fn fingerprint(
    q: &Question,
    refs: &[Evidence],
    sheet: &ai::Pages,
    tier: &str,
    route: Option<&Route>,
) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(b"one-question-v1");
    hash.update(
        serde_json::to_vec(&(q, refs, tier, route)).map_err(|_| Error::bad("读取评分依据失败"))?,
    );
    for r in refs {
        let bytes = sheet
            .get(r.page.wrapping_sub(1))
            .filter(|p| !p.is_empty())
            .ok_or_else(|| Error::bad("未找到对应作答页"))?;
        hash.update(Sha256::digest(bytes));
    }
    Ok(format!("{:x}", hash.finalize()))
}

struct Part {
    number: i64,
    tier: &'static str,
    fingerprint: String,
    route: Option<Route>,
    evidence: Vec<Evidence>,
}
fn parts(
    qs: &[Question],
    only: Option<i64>,
    mut locations: BTreeMap<u32, Vec<Evidence>>,
    sheet: &ai::Pages,
    routes: &BTreeMap<String, Route>,
) -> Result<Vec<Part>> {
    let mut out = vec![];
    for (i, q) in qs.iter().enumerate() {
        let number = i as i64 + 1;
        if !q.written() || only.is_some_and(|target| target != number) {
            continue;
        }
        let tier = tier(q);
        let route = routes
            .get(&format!("grade_{tier}"))
            .or_else(|| routes.get("grade"))
            .cloned();
        let evidence = locations.remove(&(number as u32)).unwrap_or_default();
        let fingerprint = fingerprint(q, &evidence, sheet, tier, route.as_ref())?;
        out.push(Part {
            number,
            tier,
            route,
            evidence,
            fingerprint,
        });
    }
    Ok(out)
}

async fn locate(
    s: &App,
    j: &Job,
    run: &Run<'_>,
    qs: &[Question],
    sheet: &ai::Pages,
) -> Result<BTreeMap<u32, Vec<Evidence>>> {
    if let Some(number) = j.only_question {
        // Rubric-only changes cannot move handwriting on the immutable PDF.
        let prior: Option<Data<Vec<Evidence>>> = sqlx::query_scalar(
            "SELECT evidence FROM question_jobs WHERE attempt=$1 AND question_no=$2",
        )
        .bind(&j.target)
        .bind(number)
        .fetch_optional(&s.db)
        .await?;
        if let Some(prior) = prior
            && !prior.is_empty()
        {
            return Ok(BTreeMap::from([(number as u32, prior.0)]));
        }
    }
    let model = s.vault.grading(&s.db).await?;
    run.locate_for(model.as_ref(), qs, sheet, j.only_question.map(|n| n as u32))
        .await
}

pub(super) async fn prepare(s: &App, j: &Job, t: &Ticket) -> Result<()> {
    let qs = questions(&mut *s.db.acquire().await?, &j.exam).await?;
    let a = attempt(&mut *s.db.acquire().await?, &j.target).await?;
    check(a.state == "queued" && a.exam == j.exam, "答卷已变更")?;
    let sheet = if a.has_sheet {
        pages(s, j, &j.target).await?
    } else {
        vec![]
    };
    let run = Run::start(&s.db, &j.exam, &j.target, j.seq, &qs, &sheet).await?;
    run.progress("prepare", "核对答卷和评分规则", 0, 1).await?;
    let written = qs.iter().filter(|q| q.written()).count();
    let routes = s.vault.routes(&s.db).await?;
    let needs_scan = a.reads_paper() && a.objective.is_none();
    let needs_grade =
        written != 0 && a.has_sheet && (a.proposed.is_none() || j.only_question.is_some());
    let scan = async {
        if !needs_scan || written == qs.len() {
            return Ok::<_, Error>(None);
        }
        let reader = s.vault.recognition(&s.db).await?;
        let scan = if let Some(fast) = routes.get("grade_fast") {
            let checker = s.vault.grader(&s.db, Some(fast)).await?;
            run.scan_with_check(reader.as_ref(), checker.as_ref(), &qs, &sheet)
                .await?
        } else {
            run.scan(reader.as_ref(), &qs, &sheet).await?
        };
        Ok(Some(scan))
    };
    let locate = async {
        if needs_grade {
            locate(s, j, &run, &qs, &sheet).await
        } else {
            Ok(BTreeMap::new())
        }
    };
    let (scan, locations) = tokio::join!(scan, locate);
    let scan = scan.map_err(|e| e.context("识别客观题"))?;
    let locations = locations.map_err(|e| e.context("定位作答页"))?;
    let pending = if needs_grade {
        parts(&qs, j.only_question, locations, &sheet, &routes)?
    } else {
        vec![]
    };
    let required = pending
        .iter()
        .flat_map(|p| p.evidence.iter().map(|r| r.page))
        .collect::<BTreeSet<_>>();
    let mut tx = s.db.begin().await?;
    queue::fence(&mut tx).await?;
    if needs_scan {
        let (answers, warning, record) = match scan {
            Some(r) => (r.answers, r.warning, Some(Data(r.record))),
            None => (Answers::new(), None, None),
        };
        check(
            answers.len() == qs.len() - written,
            "答题卡识别不完整，请核对后重试或手工登分",
        )?;
        let points = objective(&qs, &answers)?;
        sqlx::query("UPDATE attempts SET answers=$1,objective=$2,scan_warning=$3,scan_record=$4,version=version+1
            WHERE id=$5 AND state='queued'")
            .bind(Data(&answers)).bind(points).bind(warning).bind(record).bind(&j.target).execute(&mut *tx).await?;
    }
    if !a.has_sheet && written != 0 {
        let blank: Marks = qs
            .iter()
            .enumerate()
            .filter(|(_, q)| q.written())
            .map(|(i, _)| {
                (
                    i as u32 + 1,
                    Mark {
                        points: 0.,
                        comment: "未在截止前上传主观题答题纸。".into(),
                    },
                )
            })
            .collect();
        sqlx::query("UPDATE attempts SET proposed=$1 WHERE id=$2")
            .bind(Data(blank))
            .bind(&j.target)
            .execute(&mut *tx)
            .await?;
    }
    for page in required {
        sqlx::query("INSERT INTO grading_pages(job,page,jpeg) VALUES($1,$2,$3)")
            .bind(j.seq)
            .bind(page as i64)
            .bind(&sheet[page - 1])
            .execute(&mut *tx)
            .await?;
    }
    for p in &pending {
        let queued=sqlx::query("INSERT INTO question_jobs(job,exam,attempt,question_no,fingerprint,tier,priority,profile,thinking,evidence)
            VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)
            ON CONFLICT(attempt,question_no) DO UPDATE SET job=excluded.job,fingerprint=excluded.fingerprint,
            tier=excluded.tier,priority=excluded.priority,profile=excluded.profile,thinking=excluded.thinking,
            evidence=excluded.evidence,status='pending',tries=0,due=0,error=NULL,note=NULL,worker_id=NULL,lease_until=NULL
            WHERE question_jobs.job<>excluded.job AND question_jobs.status IN ('done','dead')")
            .bind(j.seq).bind(&j.exam).bind(&j.target).bind(p.number).bind(&p.fingerprint).bind(p.tier).bind(j.priority)
            .bind(p.route.as_ref().map(|r|&r.id)).bind(p.route.as_ref().map(|r|Data(r.thinking)))
            .bind(Data(&p.evidence)).execute(&mut *tx).await?.rows_affected();
        check(queued == 1, "本题仍有未完成的阅卷任务，请刷新后重试")?;
    }
    t.status(&mut tx, "waiting", None, 0).await?;
    let ready = fan_in(&mut tx, j).await?;
    tx.commit().await?;
    s.pools
        .notify(if ready { Pool::Reduce } else { Pool::Grade });
    Ok(())
}

#[derive(sqlx::FromRow)]
struct Task {
    question_no: i64,
    tier: String,
    profile: Option<String>,
    thinking: Option<Data<multi_llm_lib::Thinking>>,
    fingerprint: String,
    evidence: Data<Vec<Evidence>>,
}
fn part_key(n: i64, hash: &str) -> String {
    format!("mark-{n}-{hash}")
}

pub(super) async fn grade(s: &App, j: &Job, t: &Ticket) -> Result<()> {
    let task: Task =
        sqlx::query_as("SELECT * FROM question_jobs WHERE seq=$1 AND job=$2 AND worker_id=$3")
            .bind(t.seq)
            .bind(j.seq)
            .bind(&t.owner)
            .fetch_one(&s.db)
            .await?;
    let number = task.question_no;
    let q: Data<Question> =
        sqlx::query_scalar("SELECT item FROM questions WHERE exam=$1 AND number=$2")
            .bind(&j.exam)
            .bind(number)
            .fetch_one(&s.db)
            .await?;
    check(q.written(), "题型已变更")?;
    let run = Run::resume(&s.db, &j.exam, &j.target, j.seq);
    let k = part_key(number, &task.fingerprint);
    let judgement = if let Some(saved) = run.load::<Judgement>(&k).await? {
        saved
    } else {
        let wanted = task
            .evidence
            .iter()
            .map(|e| e.page as i64)
            .collect::<Vec<_>>();
        let figures = q.figures.iter().map(|f| f.id.as_str()).collect::<Vec<_>>();
        let bytes:i64=sqlx::query_scalar("SELECT
            coalesce((SELECT sum(octet_length(jpeg)) FROM grading_pages WHERE job=$1 AND page=ANY($2)),0)
            + coalesce((SELECT sum(octet_length(jpeg)) FROM figures WHERE exam=$3 AND id=ANY($4)),0)")
            .bind(j.seq).bind(&wanted).bind(&j.exam).bind(&figures).fetch_one(&s.db).await?;
        let _images = s.pools.reserve_images(Pool::Grade, bytes).await;
        let mut sheet = vec![vec![]; 50];
        let pages: Vec<(i64, Vec<u8>)> =
            sqlx::query_as("SELECT page,jpeg FROM grading_pages WHERE job=$1 AND page=ANY($2)")
                .bind(j.seq)
                .bind(&wanted)
                .fetch_all(&s.db)
                .await?;
        for (page, image) in pages {
            sheet[page as usize - 1] = image;
        }
        let route = task.profile.zip(task.thinking).map(|(id, level)| Route {
            id,
            thinking: level.0,
        });
        check(
            fingerprint(&q, &task.evidence, &sheet, &task.tier, route.as_ref())?
                == task.fingerprint,
            "本题评分依据已更新，请重新阅卷",
        )?;
        let model = s.vault.grader(&s.db, route.as_ref()).await?;
        run.judge_one(model.as_ref(), number as u32, &q, &task.evidence, &sheet)
            .await
            .map_err(|e| e.context(&format!("第 {number} 题")))?
    };
    check(judgement.mark.valid_for(&q), "单题评分超出范围")?;
    let mut tx = s.db.begin().await?;
    queue::fence(&mut tx).await?;
    let ready = terminal(&mut tx, j, t, &judgement, None).await?;
    tx.commit().await?;
    if ready {
        s.pools.notify(Pool::Reduce);
    }
    Ok(())
}

pub(super) async fn dead(c: &mut PgConnection, j: &Job, t: &Ticket, error: &str) -> Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT question_no FROM question_jobs WHERE seq=$1")
        .bind(t.seq)
        .fetch_one(&mut *c)
        .await?;
    let value = Judgement {
        mark: Mark {
            points: 0.,
            comment: "自动评分未完成，暂记 0 分，请教师对照答卷复核。".into(),
        },
        note: Some(format!(
            "第 {n} 题自动评分失败，暂记 0 分，必须人工复核。{error}"
        )),
    };
    terminal(c, j, t, &value, Some(error)).await
}

async fn terminal(
    c: &mut PgConnection,
    j: &Job,
    t: &Ticket,
    value: &Judgement,
    error: Option<&str>,
) -> Result<bool> {
    // At READ COMMITTED, taking this per-attempt lock BEFORE the terminal
    // update means concurrent last finishers cannot both miss the barrier.
    sqlx::query("SELECT seq FROM jobs WHERE seq=$1 AND status='waiting' FOR UPDATE")
        .bind(j.seq)
        .fetch_one(&mut *c)
        .await?;
    // Per-page hints may quote handwriting. Keep only the page index and
    // selection flags for regrading, including when a question exhausted retries.
    let (n, hash): (i64, String) = sqlx::query_as(
        "UPDATE question_jobs SET note=$1, evidence=(
            SELECT coalesce(json_agg(entry - 'summary' ORDER BY ord), '[]'::json)
            FROM jsonb_array_elements(evidence::jsonb) WITH ORDINALITY AS refs(entry,ord))
        WHERE seq=$2 AND job=$3 AND attempt=$4 RETURNING question_no,fingerprint",
    )
    .bind(&value.note)
    .bind(t.seq)
    .bind(j.seq)
    .bind(&j.target)
    .fetch_one(&mut *c)
    .await?;
    sqlx::query(
        "INSERT INTO grading_parts(attempt,part,value) VALUES($1,$2,$3)
        ON CONFLICT(attempt,part) DO NOTHING",
    )
    .bind(&j.target)
    .bind(part_key(n, &hash))
    .bind(Data(value))
    .execute(&mut *c)
    .await?;
    t.status(c, if error.is_some() { "dead" } else { "done" }, error, 0)
        .await?;
    fan_in(c, j).await
}
async fn fan_in(c: &mut PgConnection, j: &Job) -> Result<bool> {
    let (total,done):(i64,i64)=sqlx::query_as(
        "SELECT COUNT(*),COUNT(*) FILTER (WHERE status IN ('done','dead')) FROM question_jobs WHERE job=$1")
        .bind(j.seq).fetch_one(&mut *c).await?;
    let progress = if total == done {
        json!({"stage":"calculate","detail":"各题已完成，等待汇总与折算","done":0,"total":1})
    } else {
        json!({"stage":"mark","detail":format!("已评阅 {done} / {total} 道主观题"),"done":done,"total":total})
    };
    sqlx::query("UPDATE grading_runs SET progress=$1,updated=$2 WHERE attempt=$3 AND job=$4")
        .bind(Data(progress))
        .bind(now())
        .bind(&j.target)
        .bind(j.seq)
        .execute(&mut *c)
        .await?;
    if total != done {
        return Ok(false);
    }
    let a = attempt(c, &j.target).await?;
    let mut marks = a.proposed.map(|m| m.0).unwrap_or_default();
    let results:Vec<(i64,Data<Judgement>)>=sqlx::query_as(
        "SELECT q.question_no,p.value FROM question_jobs q JOIN grading_parts p ON q.attempt=p.attempt
        AND p.part=concat('mark-',q.question_no,'-',q.fingerprint) WHERE q.job=$1")
        .bind(j.seq).fetch_all(&mut *c).await?;
    check(results.len() == total as usize, "分题结果尚未完整保存")?;
    for (number, judgement) in results {
        marks.insert(number as u32, judgement.0.mark);
    }
    let warnings: Vec<String> = sqlx::query_scalar(
        "SELECT note FROM question_jobs WHERE attempt=$1 AND note IS NOT NULL ORDER BY question_no",
    )
    .bind(&j.target)
    .fetch_all(&mut *c)
    .await?;
    let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
    let hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&a.answers, &marks)).map_err(|_| Error::bad("汇总依据无效"))?
        )
    );
    sqlx::query(
        "UPDATE attempts SET proposed=$1,grading_warning=$2 WHERE id=$3 AND state='queued'",
    )
    .bind(Data(&marks))
    .bind(warning)
    .bind(&j.target)
    .execute(&mut *c)
    .await?;
    let queued=sqlx::query("INSERT INTO reduce_jobs(job,exam,attempt,fingerprint,priority) VALUES($1,$2,$3,$4,$5)
        ON CONFLICT(attempt) DO UPDATE SET job=excluded.job,fingerprint=excluded.fingerprint,priority=excluded.priority,
        status='pending',tries=0,due=0,error=NULL,worker_id=NULL,lease_until=NULL
        WHERE reduce_jobs.job<>excluded.job AND reduce_jobs.status IN ('done','dead')")
        .bind(j.seq).bind(&j.exam).bind(&j.target).bind(hash).bind(j.priority).execute(c).await?.rows_affected();
    check(queued == 1, "该答卷已有汇总任务")?;
    Ok(true)
}

pub(super) async fn reduce(s: &App, j: &Job, t: &Ticket) -> Result<()> {
    let qs = questions(&mut *s.db.acquire().await?, &j.exam).await?;
    let a = attempt(&mut *s.db.acquire().await?, &j.target).await?;
    let e = exam(&mut *s.db.acquire().await?, &j.exam).await?;
    let marks = a
        .proposed
        .as_deref()
        .ok_or_else(|| Error::bad("缺少分题结果"))?;
    let (_, _, rows) = breakdown(&qs, &a.answers, marks)?;
    let hash = format!(
        "{:x}",
        Sha256::digest(
            serde_json::to_vec(&(&a.answers, marks)).map_err(|_| Error::bad("汇总依据无效"))?
        )
    );
    let expected: String =
        sqlx::query_scalar("SELECT fingerprint FROM reduce_jobs WHERE seq=$1 AND job=$2")
            .bind(t.seq)
            .bind(j.seq)
            .fetch_one(&s.db)
            .await?;
    check(
        hash == expected && a.state == "queued",
        "分项已变更，请重新核对",
    )?;
    let calc = if e.settings.scaled() {
        let v = s
            .vault
            .calculator(&s.db)
            .await?
            .calculate(&e.settings, &rows)
            .await
            .map_err(|e| e.context("成绩折算"))?;
        v.validate(&e.settings)?;
        Some(Data(v))
    } else {
        None
    };
    let mut tx = s.db.begin().await?;
    queue::fence(&mut tx).await?;
    let n = sqlx::query(
        "UPDATE attempts SET calculation=$1,state='review',version=version+1,error=NULL
         WHERE id=$2 AND state='queued' AND version=$3",
    )
    .bind(calc)
    .bind(&j.target)
    .bind(a.version)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    check(n == 1, "答卷已变更，请重新核对")?;
    t.status(&mut tx, "done", None, 0).await?;
    finish(&mut tx, j).await?;
    tx.commit().await?;
    Ok(())
}
pub(super) async fn finish(c: &mut PgConnection, j: &Job) -> Result<()> {
    sqlx::query(
        "UPDATE attempts SET retry_question=NULL WHERE id=$1 AND retry_question IS NOT NULL",
    )
    .bind(&j.target)
    .execute(&mut *c)
    .await?;
    // Drop private transcriptions and temporary page copies after reduction.
    // The teacher draft, question fingerprints and evidence map survive.
    sqlx::query("DELETE FROM grading_runs WHERE attempt=$1 AND job=$2")
        .bind(&j.target)
        .bind(j.seq)
        .execute(&mut *c)
        .await?;
    done(c, j.seq).await
}
