//! Independent, bounded consumers for papers, preparation, individual written
//! questions and reduction. Timers, lease recovery and model I/O are separate.
use super::*;
use crate::{
    checkpoint::Resumable,
    db::*,
    domain::*,
    queue::{Pool, QueueBackend, Ticket},
};
use futures_util::FutureExt;
use sqlx::types::Json as Data;
mod marking;
mod regrade;
pub use regrade::regrade;

pub fn spawn(s: App) {
    let timer = s.clone();
    tokio::spawn(async move {
        loop {
            if attempts::expire(&timer).await.is_err() {
                eprintln!("auto-submit will retry")
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
    for pool in queue::POOLS {
        for _ in 0..pool.size() {
            let service = s.clone();
            tokio::spawn(async move {
                loop {
                    // A panic leaves a recoverable lease, not a smaller pool.
                    match std::panic::AssertUnwindSafe(dispatch(&service, pool))
                        .catch_unwind()
                        .await
                    {
                        Ok(Ok(true)) => continue,
                        Ok(Ok(false)) => {}
                        _ => eprintln!("{pool:?} worker will retry"),
                    }
                    service.pools.wait(pool).await;
                }
            });
        }
    }
    tokio::spawn(async move {
        loop {
            if reap(&s).await.is_err() {
                eprintln!("job recovery will retry")
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        }
    });
}

#[derive(sqlx::FromRow)]
struct Job {
    seq: i64,
    exam: String,
    target: String,
    priority: i32,
    only_question: Option<i64>,
    analysis_system: Option<String>,
    previous_draft: Option<Data<Value>>,
    figures_only: bool,
}
async fn job(c: &mut PgConnection, seq: i64) -> Result<Job> {
    Ok(sqlx::query_as("SELECT * FROM jobs WHERE seq=$1")
        .bind(seq)
        .fetch_one(c)
        .await?)
}

pub(crate) async fn dispatch(s: &App, pool: Pool) -> Result<bool> {
    let Some(t) = s.db.claim(pool).await? else {
        return Ok(false);
    };
    let work = async {
        let j = job(&mut *s.db.acquire().await?, t.job).await?;
        // octet_length on a bytea does not fetch the toasted PDF. Reserve
        // working space before loading it, without holding a SQL connection.
        let _images = if matches!(pool, Pool::Parse | Pool::Prep) {
            let size: i64 = sqlx::query_scalar(
                "SELECT coalesce(sum(octet_length(pdf)),0) FROM documents WHERE exam=$1 AND
                (($1=$2 AND slot IN ('paper','key','new-paper','new-key')) OR slot=$2)",
            )
            .bind(&j.exam)
            .bind(&j.target)
            .fetch_one(&s.db)
            .await?;
            Some(s.pools.reserve_images(pool, size).await)
        } else {
            None
        };
        // Keep a small dispatch future even when a different pool has a
        // deeply nested planner. Allocate only the active job's state.
        match pool {
            Pool::Parse => Box::pin(analyze(s, &j, &t)).await,
            Pool::Prep => Box::pin(marking::prepare(s, &j, &t)).await,
            Pool::Grade => Box::pin(marking::grade(s, &j, &t)).await,
            Pool::Reduce => Box::pin(marking::reduce(s, &j, &t)).await,
        }
    };
    leased(s, &t, Duration::from_secs(queue::LEASE as u64 / 3), work).await?;
    Ok(true)
}

// Poll the entire renewal future alongside the job, including database I/O.
// A checkpoint can already hold the very row being renewed, so pausing the
// job until that UPDATE completes would prevent its transaction from closing.
pub(crate) async fn leased(
    s: &App,
    t: &Ticket,
    period: Duration,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    let work = queue::scope(s, t, progress::during(&s.db, t.job, work));
    let renew = async {
        loop {
            tokio::time::sleep(period).await;
            if !s.db.renew(t).await? {
                return Ok(());
            }
        }
    };
    tokio::select! {
        result=work => match result {
            Ok(()) => Ok(()),
            Err(error) => fail(s, t, error, false).await,
        },
        result=renew => result,
    }
}

pub(crate) async fn reap(s: &App) -> Result<()> {
    for pool in queue::POOLS {
        for stale in s.db.expired(pool).await? {
            fail(
                s,
                &stale,
                Error::unavailable("任务租约到期，工作进程未按时返回"),
                true,
            )
            .await?;
        }
    }
    Ok(())
}

// The integration harness processes one submitted parent, through the same
// dispatchers, without starting permanent background tasks.
#[cfg(test)]
pub async fn tick(s: &App) -> Result<bool> {
    if dispatch(s, Pool::Parse).await? {
        return Ok(true);
    }
    let mut worked = dispatch(s, Pool::Prep).await?;
    while dispatch(s, Pool::Grade).await? {
        worked = true;
    }
    while dispatch(s, Pool::Reduce).await? {
        worked = true;
    }
    Ok(worked)
}

async fn fail(s: &App, t: &Ticket, err: Error, expired: bool) -> Result<()> {
    let mut tx = write(s).await?;
    if !t.lock(&mut tx, expired).await? {
        return Ok(());
    }
    let j = job(&mut tx, t.job).await?;
    let retry = err.can_retry() && t.tries + 1 < queue::MAX_TRIES;
    let message = err.message.chars().take(500).collect::<String>();
    if t.pool == Pool::Parse {
        sqlx::query("UPDATE analysis_runs SET progress=jsonb_set(progress::jsonb,'{error}',to_jsonb($1::text))::json,updated=$2 WHERE exam=$3 AND job=$4")
            .bind(&message).bind(now()).bind(&j.exam).bind(j.seq).execute(&mut *tx).await?;
    } else if t.pool != Pool::Grade {
        // Per-question retries already have their own error and due time.
        // Keep the parent -> grading_runs lock order used at fan-in.
        sqlx::query("UPDATE grading_runs SET progress=jsonb_set(progress::jsonb,'{error}',to_jsonb($1::text))::json,updated=$2 WHERE attempt=$3 AND job=$4")
            .bind(&message).bind(now()).bind(&j.target).bind(j.seq).execute(&mut *tx).await?;
    }
    let mut reduce = false;
    if retry {
        t.status(
            &mut tx,
            "pending",
            Some(&message),
            now() + if t.tries == 0 { 10 } else { 45 },
        )
        .await?;
    } else {
        match t.pool {
            Pool::Grade => reduce = marking::dead(&mut tx, &j, t, &message).await?,
            Pool::Reduce => {
                t.status(&mut tx, "dead", Some(&message), 0).await?;
                // All per-question marks have committed already. Leave them
                // available for the teacher to verify and recalculate.
                sqlx::query("UPDATE attempts SET state='review',version=version+1,calculation=NULL,
                    grading_warning=concat_ws(E'\n',grading_warning,$1),error=NULL WHERE id=$2 AND state='queued'")
                    .bind(format!("汇总未完成，请核对分项并重新核算。{message}")).bind(&j.target).execute(&mut *tx).await?;
                marking::finish(&mut tx, &j).await?;
            }
            Pool::Prep => {
                sqlx::query("UPDATE attempts SET state='failed',error=$1,version=version+1 WHERE id=$2 AND state='queued'")
                    .bind(message).bind(&j.target).execute(&mut *tx).await?;
                done(&mut tx, j.seq).await?;
            }
            Pool::Parse => {
                t.status(&mut tx, "dead", Some(&message), 0).await?;
                let message = if j.figures_only {
                    format!("配图校对 · {message}。原草稿和配图没有改动。")
                } else if let Some(previous) = &j.previous_draft {
                    sqlx::query("UPDATE exams SET settings=$1,paper_source=$2,key_source=$3,prompt_revision=$4 WHERE id=$5 AND state='analyzing'")
                        .bind(Data(&previous["settings"])).bind(previous["paper"].as_str())
                        .bind(previous["key"].as_str()).bind(previous["prompt"].as_i64())
                        .bind(&j.exam).execute(&mut *tx).await?;
                    sqlx::query(
                        "DELETE FROM documents WHERE exam=$1 AND slot IN ('new-paper','new-key')",
                    )
                    .bind(&j.exam)
                    .execute(&mut *tx)
                    .await?;
                    format!(
                        "试卷解析 · {message}。已恢复上次保存的草稿和材料，请重新填写修改内容后重试。"
                    )
                } else {
                    format!("试卷解析 · {message}")
                };
                sqlx::query("UPDATE exams SET state=$1,error=$2,version=version+1 WHERE id=$3 AND state='analyzing'")
                    .bind(if j.figures_only {"draft"} else {"failed"}).bind(message).bind(&j.exam).execute(&mut *tx).await?;
                done(&mut tx, j.seq).await?;
            }
        }
    }
    tx.commit().await?;
    if reduce {
        s.pools.notify(Pool::Reduce);
    }
    Ok(())
}

async fn done(c: &mut PgConnection, seq: i64) -> Result<()> {
    sqlx::query("DELETE FROM jobs WHERE seq=$1")
        .bind(seq)
        .execute(c)
        .await?;
    Ok(())
}
async fn pages(s: &App, j: &Job, slot: &str) -> Result<Vec<Vec<u8>>> {
    let data = pdf(&mut *s.db.acquire().await?, &j.exam, slot).await?;
    papers::images(s, &data).await
}
async fn source(s: &App, j: &Job, slot: &str) -> Result<Vec<u8>> {
    Ok(sqlx::query_scalar(
        "SELECT pdf FROM documents WHERE exam=$1 AND slot IN ($2,$3) ORDER BY (slot=$4) LIMIT 1",
    )
    .bind(&j.exam)
    .bind(slot)
    .bind(format!("new-{slot}"))
    .bind(slot)
    .fetch_one(&s.db)
    .await?)
}
async fn analyze(s: &App, j: &Job, t: &Ticket) -> Result<()> {
    let raw = source(s, j, "paper").await?;
    let previous = if j.figures_only {
        Some(questions(&mut *s.db.acquire().await?, &j.exam).await?)
    } else {
        None
    };
    let key_raw = if let Some(qs) = previous.as_ref() {
        let mut data = b"saved-question-layout:".to_vec();
        data.extend(serde_json::to_vec(qs).map_err(|_| Error::bad("不能读取草稿"))?);
        data
    } else {
        source(s, j, "key").await?
    };
    let e = exam(&mut *s.db.acquire().await?, &j.exam).await?;
    let system = j.analysis_system.as_deref().unwrap_or(prompts::DEFAULT);
    let run = agent::Run::start(s, &e, j.seq, &raw, &key_raw, system).await?;
    run.progress("render", "读取试卷、识别文字和图形区域", 0, 1)
        .await?;
    let render_key = async {
        if j.figures_only {
            return Ok((vec![], String::new()));
        }
        papers::answer_key(s, &key_raw)
            .await
            .map_err(|e| e.context("答案 PDF"))
    };
    let (paper, key) = tokio::join!(papers::render(s, &raw), render_key);
    drop(key_raw);
    let (paper, tsv) = paper.map_err(|e| e.context("试卷 PDF"))?;
    let (key, key_tsv) = key?;

    let (paper, mut layout, tsv) = tokio::task::spawn_blocking(move || {
        layout::detect(&paper, &tsv).map(|layout| (paper, layout, tsv))
    })
    .await
    .map_err(|_| Error::unavailable("分析试卷版面时中断"))??;
    let online = async {
        if !s.vault.demo
            && let Some(provider) = s.vault.layout(&s.db, None, Some(&run)).await?
        {
            return run.online(&provider, &paper).await;
        }
        Ok(vec![])
    };
    let (cloud, vectors) = tokio::join!(online, papers::vectors(s, &raw, paper.len()));
    let cloud = cloud?;
    // Drop raw OCR and vector observations before the longer model stages.
    // Matching dense pages can also take longer than a Tokio poll budget.
    let mut layout = {
        let _slot = queue::permit().await;
        tokio::task::spawn_blocking(move || {
            layout.prose.extend(
                cloud
                    .iter()
                    .filter(|b| {
                        b.kind == layout_api::ElementKind::Text
                            && b.text.as_ref().is_none_or(|s| s.chars().count() > 4)
                    })
                    .map(|b| layout::Region {
                        page: b.page,
                        rect: b.rect,
                    }),
            );
            layout.fuse(&cloud, &vectors);
            layout
        })
        .await
        .map_err(|_| Error::unavailable("合并试卷版面时中断"))?
    };
    let model = s.vault.analysis(&s.db).await?;
    let mut verify_key = vec![];
    let mut qs = if let Some(saved) = previous {
        saved
    } else {
        let page_counts = (paper.len(), key.len());
        layout.key_text = layout::drafts(&key_tsv, key.len());
        let catalog = tokio::task::spawn_blocking(move || {
            printed::Catalog::detect(&tsv, &key_tsv, page_counts)
        })
        .await
        .map_err(|_| Error::unavailable("核对印刷题号时中断"))?;
        let input = ai::AnalysisInput {
            catalog: &catalog,
            paper: &paper,
            key: &key,
            scoring: &e.settings.scoring,
            note: &e.settings.parse_note,
            system,
            layout: &layout,
        };
        let mut parsed = run.process(model.as_ref(), input).await?;
        if model.planner().is_some() {
            verify_key = key;
        }
        feedback::separate(&mut parsed);
        parsed
    };
    if let Some(m) = model.planner() {
        run.align(
            placement::Task {
                model: m,
                pages: &paper,
                layout: &layout,
                note: &e.settings.parse_note,
                force: j.figures_only,
            },
            &mut qs,
        )
        .await?;
    }
    run.progress("validate", "核对题号、公式、配图、选项和分值", 0, 1)
        .await?;
    layout::reconcile(&mut qs, &layout, paper.len())?;
    let (mut qs, assets) = papers::crop_assets(s, &raw, &paper, qs).await?;
    drop(raw);
    if let Some(m) = model.planner()
        && !j.figures_only
        && qs.iter().any(|q| q.uncertain)
    {
        run.verify(m, &mut qs, &paper, &verify_key).await?;
    }
    validate_questions(&qs)?;
    let uncertain = qs
        .iter()
        .enumerate()
        .filter_map(|(i, q)| {
            if q.uncertain || q.rubric.trim().is_empty() {
                Some((i + 1).to_string())
            } else {
                None
            }
        })
        .collect::<Vec<_>>();
    let warning = if j.figures_only {
        let count = qs.iter().map(|q| q.figures.len()).sum::<usize>();
        Some(format!(
            "已重新校对配图，确认 {} 处插图。请对照原件检查配图位置和待核对题目，确认后再发布。",
            count
        ))
    } else if !uncertain.is_empty() {
        Some(format!(
            "第 {} 题的图表、分值或解析需要核对，请在「试题与评分」检查后发布。",
            uncertain.join("、")
        ))
    } else if e.settings.closes <= now() {
        Some("考试截止时间已过，请修改并发布。".to_string())
    } else if e.settings.scaled() {
        run.progress("score", "按教师的折算规则进行满分试算", 0, 1)
            .await?;
        validate_scale(s, &e.settings, &qs).await.err().map(|e| {
            format!(
                "满分试算未通过 · {}。请检查总分折算规则后重新解析。",
                e.message
            )
        })
    } else {
        None
    };
    let state = if e.settings.precheck || warning.is_some() {
        "draft"
    } else {
        "published"
    };
    if state == "published" {
        validate_publication(&qs)?
    }
    let mut tx = write(s).await?;
    queue::fence(&mut tx).await?;
    if j.previous_draft.is_some() {
        sqlx::query("WITH moved AS (DELETE FROM documents WHERE exam=$1 AND slot IN ('new-paper','new-key') RETURNING exam,slot,pdf) INSERT INTO documents SELECT exam,substr(slot,5),pdf FROM moved ON CONFLICT(exam,slot) DO UPDATE SET pdf=excluded.pdf")
          .bind(&j.exam).execute(&mut *tx).await?;
    }
    sqlx::query("DELETE FROM analysis_runs WHERE exam=$1")
        .bind(&j.exam)
        .execute(&mut *tx)
        .await?;
    figures::store_pages(&mut tx, &j.exam, &paper).await?;
    figures::replace_assets(&mut tx, &j.exam, &assets).await?;
    set_questions(&mut tx, &j.exam, &qs).await?;
    sqlx::query(
        "UPDATE exams SET state=$1,version=version+1,error=$2 WHERE id=$3 AND state='analyzing'",
    )
    .bind(state)
    .bind(warning)
    .bind(&j.exam)
    .execute(&mut *tx)
    .await?;
    t.status(&mut tx, "done", None, 0).await?;
    done(&mut tx, j.seq).await?;
    tx.commit().await?;
    Ok(())
}
// Catch impossible conversions before the first student locks the exam.
async fn validate_scale(s: &App, settings: &Settings, questions: &[Question]) -> Result<()> {
    let mut answers = Answers::new();
    let mut marks = Marks::new();
    for (i, q) in questions.iter().enumerate() {
        let n = i as u32 + 1;
        if q.written() {
            marks.insert(
                n,
                Mark {
                    points: q.points,
                    comment: "满分试算".into(),
                },
            );
        } else {
            answers.insert(n, q.correct.clone());
        }
    }
    let (_, _, rows) = breakdown(questions, &answers, &marks)?;
    let calc = s
        .vault
        .calculator(&s.db)
        .await?
        .calculate(settings, &rows)
        .await?;
    calc.validate(settings)?;
    check(
        cents(calc.score) == cents(settings.max(questions)),
        &format!(
            "所有题全对时折算为 {} 分，设置的满分为 {} 分",
            calc.score,
            settings.max(questions)
        ),
    )
}
