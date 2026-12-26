use super::*;
use crate::checkpoint::Resumable;
use crate::{db::*, domain::*};
use sqlx::types::Json as Data;

// A single replica, with a dedicated serial AI queue and independent timer.
// Pending jobs survive abrupt shutdown. Results and dequeues commit together.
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
    tokio::spawn(async move {
        loop {
            match tick(&s).await {
                Ok(true) => continue,
                Ok(false) => {}
                Err(_) => eprintln!("job dispatcher will retry"),
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    });
}
#[derive(sqlx::FromRow)]
struct Job {
    seq: i64,
    exam: String,
    target: String,
    tries: i64,
    analysis_system: Option<String>,
    previous_draft: Option<Data<Value>>,
    figures_only: bool,
}
pub async fn tick(s: &App) -> Result<bool> {
    let Some(j) = sqlx::query_as::<_, Job>("SELECT * FROM jobs WHERE due<=$1 ORDER BY seq LIMIT 1")
        .bind(now())
        .fetch_optional(&s.db)
        .await?
    else {
        return Ok(false);
    };
    let result = if j.exam == j.target {
        progress::during(&s.db, j.seq, analyze(s, &j)).await
    } else {
        progress::during(&s.db, j.seq, grade(s, &j)).await
    };
    settle(s, &j, result).await?;
    Ok(true)
}

// Keep model requests serial while allowing queued student work to advance
// between two committed checkpoints of a long paper. Never recurse into another
// analysis. A sheet failure/retry belongs to that sheet alone.
pub(crate) async fn grade_waiting(s: &App, analysis: i64) -> Result<()> {
    let Some(job) = sqlx::query_as::<_, Job>(
        "SELECT * FROM jobs WHERE due<=$1 AND exam<>target ORDER BY seq LIMIT 1",
    )
    .bind(now())
    .fetch_optional(&s.db)
    .await?
    else {
        return Ok(());
    };
    sqlx::query(
        "UPDATE analysis_runs SET progress=jsonb_set(progress::jsonb,'{detail}',to_jsonb($1::text))::json,updated=$2 WHERE job=$3",
    )
    .bind("本批结果已保存。队列正在处理一份答卷，随后继续解析本卷。")
    .bind(now())
    .bind(analysis)
    .execute(&s.db)
    .await?;
    let result = progress::during(&s.db, job.seq, grade(s, &job)).await;
    settle(s, &job, result).await
}

async fn settle(s: &App, j: &Job, result: Result<()>) -> Result<()> {
    if let Err(err) = result {
        let mut tx = write(s).await?;
        let tries = sqlx::query_scalar::<_, i64>("SELECT tries FROM jobs WHERE seq=$1")
            .bind(j.seq)
            .fetch_optional(&mut *tx)
            .await?
            .unwrap_or(j.tries);
        if j.exam == j.target {
            sqlx::query("UPDATE analysis_runs SET progress=jsonb_set(progress::jsonb,'{error}',to_jsonb($1::text))::json,updated=$2 WHERE exam=$3 AND job=$4")
              .bind(&err.message).bind(now()).bind(&j.exam).bind(j.seq).execute(&mut *tx).await?;
        }
        if j.exam != j.target {
            sqlx::query("UPDATE grading_runs SET progress=jsonb_set(progress::jsonb,'{error}',to_jsonb($1::text))::json,updated=$2 WHERE attempt=$3 AND job=$4").bind(&err.message).bind(now()).bind(&j.target).bind(j.seq).execute(&mut *tx).await?;
        }
        if err.can_retry() && tries < 2 {
            sqlx::query("UPDATE jobs SET tries=tries+1,due=$1 WHERE seq=$2")
                .bind(now() + [10, 45][tries as usize])
                .bind(j.seq)
                .execute(&mut *tx)
                .await?;
        } else {
            let query = if j.figures_only {
                "UPDATE exams SET state='draft',error=$1,version=version+1 WHERE id=$2 AND state='analyzing'"
            } else if j.exam == j.target {
                "UPDATE exams SET state='failed',error=$1,version=version+1 WHERE id=$2 AND state='analyzing'"
            } else {
                "UPDATE attempts SET state='failed',error=$1,version=version+1 WHERE id=$2 AND state='queued'"
            };
            let message = if j.figures_only {
                format!(
                    "{}。原草稿和配图没有改动。",
                    err.context("配图校对").message
                )
            } else if let Some(previous) = j.previous_draft.as_ref() {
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
                    "{}。已恢复上次保存的草稿和材料，请重新填写修改内容后重试。",
                    err.context("试卷解析").message
                )
            } else if j.exam == j.target {
                err.context("试卷解析").message
            } else {
                err.message
            };
            sqlx::query(query)
                .bind(message)
                .bind(&j.target)
                .execute(&mut *tx)
                .await?;
            done(&mut tx, j.seq).await?;
        }
        tx.commit().await?;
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
async fn analyze(s: &App, j: &Job) -> Result<()> {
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
    let (paper, tsv) = papers::render(s, &raw)
        .await
        .map_err(|e| e.context("试卷 PDF"))?;

    let (paper, layout, tsv) = tokio::task::spawn_blocking(move || {
        layout::detect(&paper, &tsv).map(|layout| (paper, layout, tsv))
    })
    .await
    .map_err(|_| Error::unavailable("分析试卷版面时中断"))??;
    let model = s.vault.analysis(&s.db).await?;
    let mut qs = if let Some(saved) = previous {
        drop(key_raw);
        saved
    } else {
        let (key, key_tsv) = papers::answer_key(s, &key_raw)
            .await
            .map_err(|e| e.context("答案 PDF"))?;
        drop(key_raw);
        let page_counts = (paper.len(), key.len());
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
    let (qs, assets) = papers::crop_assets(s, &raw, &paper, qs).await?;
    drop(raw);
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
async fn grade(s: &App, j: &Job) -> Result<()> {
    let qs = questions(&mut *s.db.acquire().await?, &j.exam).await?;
    let a = attempt(&mut *s.db.acquire().await?, &j.target).await?;
    let sheet = if a.has_sheet {
        pages(s, j, &j.target).await?
    } else {
        vec![]
    };
    let e = exam(&mut *s.db.acquire().await?, &j.exam).await?;
    let run = grading::Run::start(&s.db, &j.exam, &j.target, j.seq, &qs, &sheet).await?;
    run.progress("prepare", "校验答卷和评分规则", 0, 1).await?;
    let read_paper = a.reads_paper();
    let mut answers = a.answers.0;
    let written = qs.iter().filter(|q| q.written()).count();
    // Cache recognition separately so grading retries cannot change the scan.
    if read_paper && a.objective.is_none() {
        let mut warning = None;
        let mut record = None;
        answers = if written == qs.len() {
            Answers::new()
        } else {
            let reader = s.vault.recognition(&s.db).await?;
            let scan = run
                .scan(reader.as_ref(), &qs, &sheet)
                .await
                .map_err(|e| e.context("识别客观题"))?;
            warning = scan.warning;
            record = Some(Data(scan.record));
            scan.answers
        };
        check(
            answers.len() == qs.len() - written,
            "答题卡识别不完整，请核对后重试或手工登分",
        )?;
        let score = objective(&qs, &answers)?;
        sqlx::query("UPDATE attempts SET scan_warning=$1,scan_record=$2,answers=$3,objective=$4,version=version+1 WHERE id=$5 AND state='queued'").bind(warning).bind(record).bind(Data(&answers)).bind(score).bind(&j.target).execute(&s.db).await?;
    }
    let mut grading_warning = a.grading_warning;
    let marks = if let Some(marks) = a.proposed {
        marks.0
    } else if written > 0 {
        if !a.has_sheet {
            qs.iter()
                .enumerate()
                .filter(|(_, q)| q.written())
                .map(|(i, _)| {
                    (
                        i as u32 + 1,
                        Mark {
                            points: 0.0,
                            comment: "未在截止前上传主观题答题纸。".into(),
                        },
                    )
                })
                .collect()
        } else {
            let model = s.vault.grading(&s.db).await?;
            let draft = run
                .written(model.as_ref(), &qs, &sheet)
                .await
                .map_err(|e| e.context("主观题评分"))?;
            grading_warning = draft.warning;
            draft.marks
        }
    } else {
        Marks::new()
    };
    subjective(&qs, &marks).map_err(|e| e.context("主观题评分"))?;
    sqlx::query(
        "UPDATE attempts SET proposed=$1,grading_warning=$2 WHERE id=$3 AND state='queued'",
    )
    .bind(Data(&marks))
    .bind(grading_warning)
    .bind(&j.target)
    .execute(&s.db)
    .await?;
    let calculation = if e.settings.scaled() {
        run.progress("calculate", "核对折算、分项合计和满分上限", 0, 1)
            .await?;
        let (_, _, rows) = breakdown(&qs, &answers, &marks)?;
        Some(Data(
            s.vault
                .calculator(&s.db)
                .await?
                .calculate(&e.settings, &rows)
                .await
                .map_err(|e| e.context("成绩折算"))?,
        ))
    } else {
        None
    };
    let mut tx = write(s).await?;
    sqlx::query("UPDATE attempts SET calculation=$1,state='review',version=version+1,error=NULL WHERE id=$2 AND state='queued'").bind(calculation).bind(&j.target).execute(&mut *tx).await?;
    sqlx::query("DELETE FROM grading_runs WHERE attempt=$1")
        .bind(&j.target)
        .execute(&mut *tx)
        .await?;
    done(&mut tx, j.seq).await?;
    tx.commit().await?;
    Ok(())
}
