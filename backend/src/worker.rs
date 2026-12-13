use super::*;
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
}
pub async fn tick(s: &App) -> Result<bool> {
    let Some(j) = sqlx::query_as::<_, Job>("SELECT * FROM jobs WHERE due<=? ORDER BY seq LIMIT 1")
        .bind(now())
        .fetch_optional(&s.db)
        .await?
    else {
        return Ok(false);
    };
    let result = if j.exam == j.target {
        analyze(s, &j).await
    } else {
        grade(s, &j).await
    };
    if let Err(err) = result {
        let mut tx = write(s).await?;
        if err.0 == StatusCode::SERVICE_UNAVAILABLE && j.tries < 2 {
            sqlx::query("UPDATE jobs SET tries=tries+1,due=? WHERE seq=?")
                .bind(now() + [10, 45][j.tries as usize])
                .bind(j.seq)
                .execute(&mut *tx)
                .await?;
        } else {
            let query = if j.exam == j.target {
                "UPDATE exams SET state='failed',error=?,version=version+1 WHERE id=? AND state='analyzing'"
            } else {
                "UPDATE attempts SET state='failed',error=?,version=version+1 WHERE id=? AND state='queued'"
            };
            sqlx::query(query)
                .bind(err.1)
                .bind(&j.target)
                .execute(&mut *tx)
                .await?;
            done(&mut tx, j.seq).await?;
        }
        tx.commit().await?;
    }
    Ok(true)
}
async fn done(c: &mut SqliteConnection, seq: i64) -> Result<()> {
    sqlx::query("DELETE FROM jobs WHERE seq=?")
        .bind(seq)
        .execute(c)
        .await?;
    Ok(())
}
async fn pages(s: &App, j: &Job, slot: &str) -> Result<Vec<Vec<u8>>> {
    let data = pdf(&mut *s.db.acquire().await?, &j.exam, slot).await?;
    papers::images(s, &data).await
}
async fn analyze(s: &App, j: &Job) -> Result<()> {
    let paper = pages(s, j, "paper").await?;
    let key = pages(s, j, "key").await?;
    let qs = s.vault.analysis(&s.db).await?.analyze(&paper, &key).await?;
    validate_questions(&qs)?;
    check(
        qs.iter()
            .all(|q| q.page.is_none_or(|n| n as usize <= paper.len())),
        "模型返回的原卷页码超出范围",
    )?;
    let mut tx = write(s).await?;
    set_questions(&mut tx, &j.exam, &qs).await?;
    sqlx::query("UPDATE exams SET state='draft',version=version+1,error=NULL WHERE id=? AND state='analyzing'").bind(&j.exam).execute(&mut *tx).await?;
    done(&mut tx, j.seq).await?;
    tx.commit().await?;
    Ok(())
}
async fn grade(s: &App, j: &Job) -> Result<()> {
    let qs = questions(&mut *s.db.acquire().await?, &j.exam).await?;
    let a = attempt(&mut *s.db.acquire().await?, &j.target).await?;
    let sheet = pages(s, j, &j.target).await?;
    let written = qs.iter().filter(|q| q.written()).count();
    // Cache recognition separately so grading retries cannot change the scan.
    if a.imported && a.objective.is_none() {
        let answers = if written == qs.len() {
            Answers::new()
        } else {
            s.vault.recognition(&s.db).await?.read(&qs, &sheet).await?
        };
        check(
            answers.len() == qs.len() - written,
            "答题卡识别不完整，请核对后重试或手工登分",
        )?;
        let score = objective(&qs, &answers)?;
        sqlx::query("UPDATE attempts SET answers=?,objective=?,version=version+1 WHERE id=? AND state='queued'").bind(Data(answers)).bind(score).bind(&j.target).execute(&s.db).await?;
    }
    let marks = if written > 0 {
        s.vault.grading(&s.db).await?.grade(&qs, &sheet).await?
    } else {
        Marks::new()
    };
    subjective(&qs, &marks)?;
    let mut tx = write(s).await?;
    sqlx::query("UPDATE attempts SET proposed=?,state='review',version=version+1,error=NULL WHERE id=? AND state='queued'").bind(Data(marks)).bind(&j.target).execute(&mut *tx).await?;
    done(&mut tx, j.seq).await?;
    tx.commit().await?;
    Ok(())
}
