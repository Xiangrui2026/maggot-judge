//! Durable stage and batch boundaries shared by paper parsing, visual review,
//! scan recognition and grading. Only validated outputs can advance a batch.
//! All upstream I/O happens outside database transactions.
use super::*;
use serde::{Serialize, de::DeserializeOwned};
use sqlx::types::Json as Data;
use std::collections::VecDeque;

pub(crate) enum Target<'a> {
    Paper(&'a str),
    Sheet(&'a str),
}
pub(crate) struct Checkpoint<'a> {
    pub pool: &'a PgPool,
    pub job: i64,
    pub target: Target<'a>,
}

pub(crate) trait Resumable: Sync {
    fn checkpoint(&self) -> Checkpoint<'_>;

    /// The queue may process a waiting answer sheet between two paper batches.
    async fn after_save(&self) {}

    async fn progress(&self, stage: &str, detail: &str, done: usize, total: usize) -> Result<()> {
        let c = self.checkpoint();
        let (key, sql) = match c.target {
            Target::Paper(id) => (
                id,
                "UPDATE analysis_runs SET progress=$1,updated=$2 WHERE exam=$3 AND job=$4",
            ),
            Target::Sheet(id) => (
                id,
                "UPDATE grading_runs SET progress=$1,updated=$2 WHERE attempt=$3 AND job=$4",
            ),
        };
        let data = json!({"stage":stage,"detail":detail,"done":done,"total":total});
        sqlx::query(sql)
            .bind(Data(data))
            .bind(now())
            .bind(key)
            .bind(c.job)
            .execute(c.pool)
            .await?;
        Ok(())
    }

    async fn load<T: DeserializeOwned>(&self, part: &str) -> Result<Option<T>> {
        let c = self.checkpoint();
        let (key, sql) = match c.target {
            Target::Paper(id) => (
                id,
                "SELECT value FROM analysis_parts WHERE exam=$1 AND part=$2",
            ),
            Target::Sheet(id) => (
                id,
                "SELECT value FROM grading_parts WHERE attempt=$1 AND part=$2",
            ),
        };
        let value: Option<Data<Value>> = sqlx::query_scalar(sql)
            .bind(key)
            .bind(part)
            .fetch_optional(c.pool)
            .await?;
        Ok(value.and_then(|v| serde_json::from_value(v.0).ok()))
    }

    async fn save(&self, part: &str, value: &impl Serialize) -> Result<()> {
        let c = self.checkpoint();
        let (key, sql) = match c.target {
            Target::Paper(id) => (
                id,
                "INSERT INTO analysis_parts(exam,part,value) VALUES($1,$2,$3) ON CONFLICT(exam,part) DO UPDATE SET value=excluded.value",
            ),
            Target::Sheet(id) => (
                id,
                "INSERT INTO grading_parts(attempt,part,value) VALUES($1,$2,$3) ON CONFLICT(attempt,part) DO UPDATE SET value=excluded.value",
            ),
        };
        let mut tx = db::write_pool(c.pool).await?;
        sqlx::query(sql)
            .bind(key)
            .bind(part)
            .bind(Data(value))
            .execute(&mut *tx)
            .await?;
        sqlx::query("UPDATE jobs SET tries=0,due=0 WHERE seq=$1")
            .bind(c.job)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        if !part.starts_with("split-") {
            self.after_save().await;
        }
        Ok(())
    }

    /// Inclusive one-based page or candidate indices. Record rejected parent
    /// ranges too. On resume we visit only the uncommitted leaves in order.
    async fn batches<T: Serialize + DeserializeOwned, F: Future<Output = Result<Vec<T>>> + Send>(
        &self,
        stage: &str,
        count: usize,
        width: usize,
        process: impl Fn(usize, usize) -> F,
    ) -> Result<Vec<T>> {
        let mut ranges = (1..=count)
            .step_by(width)
            .map(|a| (a, (a + width - 1).min(count)))
            .collect::<VecDeque<_>>();
        let mut out = Vec::new();
        while let Some((a, b)) = ranges.pop_front() {
            let key = format!("{stage}-{a}-{b}");
            let split = format!("split-{key}");
            if let Some(saved) = self.load::<Vec<T>>(&key).await? {
                out.extend(saved);
                continue;
            }
            if a == b || !self.load::<bool>(&split).await?.unwrap_or(false) {
                match process(a, b).await {
                    Ok(v) => {
                        self.save(&key, &v).await?;
                        out.extend(v);
                        continue;
                    }
                    Err(e) if a < b && e.can_split() => self.save(&split, &true).await?,
                    Err(e) => return Err(e),
                }
            }
            let mid = (a + b) / 2;
            ranges.push_front((mid + 1, b));
            ranges.push_front((a, mid));
        }
        Ok(out)
    }
}
