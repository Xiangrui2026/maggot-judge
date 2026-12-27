//! Durable, single-owner leases. The parent job holds the submitted settings
//! and SSE channel. No SQL connection is held while a model is running.
use super::*;
use tokio::sync::{Notify, OwnedSemaphorePermit, Semaphore};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pool {
    Parse,
    Prep,
    Grade,
    Reduce,
}
pub const POOLS: [Pool; 4] = [Pool::Parse, Pool::Prep, Pool::Grade, Pool::Reduce];
pub const LEASE: i64 = 90;
pub const MAX_TRIES: i64 = 3;

impl Pool {
    fn table(self) -> &'static str {
        match self {
            Self::Parse => "parse_jobs",
            Self::Prep => "jobs",
            Self::Grade => "question_jobs",
            Self::Reduce => "reduce_jobs",
        }
    }
    fn filter(self) -> &'static str {
        match self {
            Self::Parse => "stage='paper'",
            Self::Prep => "exam<>target",
            Self::Grade | Self::Reduce => "TRUE",
        }
    }
    fn parent(self) -> &'static str {
        if self == Self::Prep { "seq" } else { "job" }
    }
    pub fn size(self) -> usize {
        let (key, default) = match self {
            Self::Parse => ("PARSE_CONCURRENCY", 3),
            Self::Prep => ("PREP_CONCURRENCY", 2),
            Self::Grade => ("GRADE_CONCURRENCY", 6),
            Self::Reduce => ("REDUCE_CONCURRENCY", 2),
        };
        limits::setting(key, default)
    }
}

pub struct Pools {
    wake: [Notify; 4],
    slots: [Arc<Semaphore>; 4],
    images: [Arc<Semaphore>; 4],
}
impl Default for Pools {
    fn default() -> Self {
        Self {
            wake: Default::default(),
            slots: POOLS.map(|p| Arc::new(Semaphore::new(p.size()))),
            images: POOLS.map(|p| Arc::new(Semaphore::new(p.size()))),
        }
    }
}
impl Pools {
    /// Weight simultaneous image buffers by the size of the compressed inputs.
    /// The budget is separate per pool and never taken incrementally. A large
    /// paper cannot block preparation or marking, or deadlock its own fan-out.
    pub async fn reserve_images(&self, p: Pool, bytes: i64) -> OwnedSemaphorePermit {
        let quantum = if p == Pool::Grade {
            1024 * 1024
        } else {
            4 * 1024 * 1024
        };
        let count = (bytes.max(1) as usize).div_ceil(quantum).min(p.size());
        self.images[p as usize]
            .clone()
            .acquire_many_owned(count as u32)
            .await
            .expect("permanent image budget")
    }
    pub fn notify(&self, p: Pool) {
        self.wake[p as usize].notify_waiters()
    }
    pub async fn wait(&self, p: Pool) {
        // A timer covers missed notifications, due dates and other processes.
        let _ =
            tokio::time::timeout(Duration::from_secs(2), self.wake[p as usize].notified()).await;
    }
}

#[derive(Clone)]
pub struct Ticket {
    pub pool: Pool,
    pub seq: i64,
    pub job: i64,
    pub owner: String,
    pub tries: i64,
}
type Row = (i64, i64, String, i64);
impl Ticket {
    fn new(pool: Pool, (seq, job, owner, tries): Row) -> Self {
        Self {
            pool,
            seq,
            job,
            owner,
            tries,
        }
    }
    /// Fence a write with both a per-claim nonce and the absolute expiration.
    /// The reaper takes the same row lock and requires the inverse predicate.
    pub async fn lock(&self, c: &mut PgConnection, expired: bool) -> Result<bool> {
        let sql = format!(
            "SELECT 1 FROM {} WHERE seq=$1 AND worker_id=$2 AND status='running'
            AND (lease_until<=$3)=$4 FOR UPDATE",
            self.pool.table()
        );
        Ok(sqlx::query(&sql)
            .bind(self.seq)
            .bind(&self.owner)
            .bind(now())
            .bind(expired)
            .fetch_optional(c)
            .await?
            .is_some())
    }
    // Call only in the same transaction as lock(). A prep ticket is removed
    // on failure or becomes a passive parent while its children run.
    pub async fn status(
        &self,
        c: &mut PgConnection,
        status: &str,
        error: Option<&str>,
        due: i64,
    ) -> Result<()> {
        let table = self.pool.table();
        let sql = format!(
            "UPDATE {table} SET status=$1,worker_id=NULL,lease_until=NULL,error=$2,due=$3,
            tries=tries+CASE WHEN $2::text IS NULL THEN 0 ELSE 1 END WHERE seq=$4 AND worker_id=$5"
        );
        let n = sqlx::query(&sql)
            .bind(status)
            .bind(error)
            .bind(due)
            .bind(self.seq)
            .bind(&self.owner)
            .execute(&mut *c)
            .await?
            .rows_affected();
        check(n == 1, "任务已由其他工作进程接管")?;
        if self.pool == Pool::Parse {
            sqlx::query("UPDATE jobs SET tries=$1,due=$2,error=$3 WHERE seq=$4")
                .bind(self.tries + i64::from(error.is_some()))
                .bind(due)
                .bind(error)
                .bind(self.job)
                .execute(&mut *c)
                .await?;
            // A split, interrupted or failed child is retried under the
            // next parent lease. Completed and cached parts remain untouched.
            sqlx::query(
                "UPDATE parse_jobs SET status=$1,worker_id=NULL,lease_until=NULL,error=$2,due=$3,
               tries=tries+1 WHERE job=$4 AND stage<>'paper' AND status IN ('running','pending')",
            )
            .bind(if status == "pending" {
                "pending"
            } else {
                "dead"
            })
            .bind(error)
            .bind(due)
            .bind(self.job)
            .execute(&mut *c)
            .await?;
        }
        Ok(())
    }
}

#[async_trait::async_trait]
pub trait QueueBackend {
    async fn claim(&self, p: Pool) -> Result<Option<Ticket>>;
    async fn renew(&self, t: &Ticket) -> Result<bool>;
    async fn expired(&self, p: Pool) -> Result<Vec<Ticket>>;
}

#[async_trait::async_trait]
impl QueueBackend for PgPool {
    async fn claim(&self, p: Pool) -> Result<Option<Ticket>> {
        // Table and predicate are a closed enum, never request strings.
        let sql = format!(
            "WITH picked AS (SELECT seq FROM {table}
                WHERE {filter} AND status='pending' AND due<=$1
                ORDER BY priority DESC,seq FOR UPDATE SKIP LOCKED LIMIT 1)
            UPDATE {table} q SET status='running',worker_id=$2,lease_until=$3,error=NULL
            FROM picked WHERE q.seq=picked.seq RETURNING q.seq,q.{parent},q.worker_id,q.tries",
            table = p.table(),
            filter = p.filter(),
            parent = p.parent()
        );
        let time = now();
        Ok(sqlx::query_as::<_, Row>(&sql)
            .bind(time)
            .bind(id())
            .bind(time + LEASE)
            .fetch_optional(self)
            .await?
            .map(|row| Ticket::new(p, row)))
    }
    async fn renew(&self, t: &Ticket) -> Result<bool> {
        let sql = format!(
            "UPDATE {} SET lease_until=$1 WHERE seq=$2 AND worker_id=$3
            AND status='running' AND lease_until>$4",
            t.pool.table()
        );
        let time = now();
        let ok = sqlx::query(&sql)
            .bind(time + LEASE)
            .bind(t.seq)
            .bind(&t.owner)
            .bind(time)
            .execute(self)
            .await?
            .rows_affected()
            == 1;
        if ok && t.pool == Pool::Parse {
            sqlx::query("UPDATE parse_jobs SET lease_until=$1 WHERE job=$2 AND worker_id=$3 AND stage<>'paper' AND status='running'")
                .bind(time+LEASE).bind(t.job).bind(&t.owner).execute(self).await?;
        }
        Ok(ok)
    }
    async fn expired(&self, p: Pool) -> Result<Vec<Ticket>> {
        let sql = format!(
            "SELECT seq,{},worker_id,tries FROM {} WHERE {} AND status='running'
              AND lease_until<=$1 ORDER BY lease_until LIMIT 100",
            p.parent(),
            p.table(),
            p.filter()
        );
        Ok(sqlx::query_as::<_, Row>(&sql)
            .bind(now())
            .fetch_all(self)
            .await?
            .into_iter()
            .map(|row| Ticket::new(p, row))
            .collect())
    }
}

tokio::task_local! {
    static ACTIVE:(Ticket,Arc<Semaphore>);
}
pub async fn scope<T>(s: &App, t: &Ticket, work: impl Future<Output = T>) -> T {
    ACTIVE
        .scope((t.clone(), s.pools.slots[t.pool as usize].clone()), work)
        .await
}
fn active() -> Option<Ticket> {
    ACTIVE.try_with(|(t, _)| t.clone()).ok()
}
pub fn grading_question() -> bool {
    ACTIVE
        .try_with(|(t, _)| t.pool == Pool::Grade)
        .unwrap_or(false)
}
/// Inner page fan-out shares the same bound as other papers in this pool.
pub async fn permit() -> Option<OwnedSemaphorePermit> {
    let gate = ACTIVE.try_with(|(_, s)| s.clone()).ok()?;
    gate.acquire_owned().await.ok()
}
pub async fn fence(c: &mut PgConnection) -> Result<()> {
    if let Some(t) = active()
        && !t.lock(c, false).await?
    {
        return Err(Error::conflict("任务租约已失效"));
    }
    Ok(())
}

// Page and extraction tasks borrow their paper's decoded inputs. The parent
// owns the stage barrier, including heartbeats and recovery of its children.
pub async fn start_part(pool: &PgPool, stage: &str, key: &str, payload: Value) -> Result<()> {
    let Some(t) = active().filter(|t| t.pool == Pool::Parse) else {
        return Ok(());
    };
    let mut tx = pool.begin().await?;
    fence(&mut tx).await?;
    sqlx::query(
        "INSERT INTO parse_jobs(job,exam,stage,part_key,payload)
        SELECT seq,exam,$2,$3,$4 FROM jobs WHERE seq=$1
        ON CONFLICT(exam,stage,part_key) DO NOTHING",
    )
    .bind(t.job)
    .bind(stage)
    .bind(key)
    .bind(sqlx::types::Json(payload))
    .execute(&mut *tx)
    .await?;
    let n=sqlx::query("UPDATE parse_jobs child SET status='running',worker_id=root.worker_id,lease_until=root.lease_until
        FROM parse_jobs root WHERE root.seq=$1 AND child.job=root.job AND child.stage=$2 AND child.part_key=$3
        AND (child.status='pending' OR (child.status='dead' AND child.stage='layout')) AND child.due<=$4")
        .bind(t.seq).bind(stage).bind(key).bind(now()).execute(&mut *tx).await?.rows_affected();
    check(n == 1, "当前解析分批已被领取或完成")?;
    tx.commit().await?;
    Ok(())
}
/// Keep degraded pages observable without storing provider error text. A
/// later attempt can poll a saved batch, while completed pages stay cached.
pub async fn local_layout(pool: &PgPool, key: &str) -> Result<()> {
    let Some(t) = active().filter(|t| t.pool == Pool::Parse) else {
        return Ok(());
    };
    let mut tx = pool.begin().await?;
    fence(&mut tx).await?;
    sqlx::query("UPDATE parse_jobs SET status='dead',tries=tries+1,error='在线版面识别未完成，已使用本地提取',
        worker_id=NULL,lease_until=NULL WHERE job=$1 AND worker_id=$2 AND stage='layout' AND part_key=$3")
        .bind(t.job).bind(t.owner).bind(key).execute(&mut *tx).await?;
    tx.commit().await?;
    Ok(())
}
pub async fn complete_part(c: &mut PgConnection, key: &str) -> Result<()> {
    let Some(t) = active().filter(|t| t.pool == Pool::Parse) else {
        return Ok(());
    };
    let key = key.strip_prefix("split-").unwrap_or(key);
    sqlx::query(
        "UPDATE parse_jobs SET status='done',lease_until=NULL,worker_id=NULL,error=NULL
        WHERE job=$1 AND worker_id=$2 AND part_key=$3 AND stage<>'paper'",
    )
    .bind(t.job)
    .bind(t.owner)
    .bind(key)
    .execute(c)
    .await?;
    Ok(())
}
