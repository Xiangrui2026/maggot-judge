use sqlx::{PgPool, postgres::PgPoolOptions};
use std::env;

const SCHEMA: &str = include_str!("../postgres/001_schema.sql");
const PARALLEL: &str = include_str!("../postgres/002_parallel.sql");

/// Production never provisions an empty database or falls back to local files.
pub async fn open(dev: bool) -> anyhow::Result<PgPool> {
    if dev && cfg!(debug_assertions) {
        let url = env::var("TEST_DATABASE_URL")?;
        let schema = if cfg!(test) {
            None
        } else {
            env::var("TEST_SCHEMA").ok()
        }
        .unwrap_or_else(|| format!("test_{:032x}", rand::random::<u128>()));
        anyhow::ensure!(
            schema.starts_with("test_")
                && schema.len() <= 60
                && schema
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        );
        let sql = format!("SET search_path TO {schema}");
        let pool = PgPoolOptions::new()
            .max_connections(5)
            .after_connect(move |conn, _| {
                let sql = sql.clone();
                Box::pin(async move {
                    sqlx::query(&sql).execute(conn).await?;
                    Ok(())
                })
            })
            .connect(&url)
            .await?;
        let mut tx = pool.begin().await?;
        sqlx::query(&format!("CREATE SCHEMA IF NOT EXISTS {schema}"))
            .execute(&mut *tx)
            .await?;
        if !sqlx::query_scalar::<_, bool>("SELECT to_regclass('migration_guard') IS NOT NULL")
            .fetch_one(&mut *tx)
            .await?
        {
            sqlx::raw_sql(SCHEMA).execute(&mut *tx).await?;
            sqlx::query(
                "INSERT INTO tasks(task) VALUES ('analyze'),('read'),('grade'),('calculate')",
            )
            .execute(&mut *tx)
            .await?;
        }
        if sqlx::query_scalar::<_, i64>("SELECT version FROM migration_guard WHERE app='judge'")
            .fetch_one(&mut *tx)
            .await?
            == 1
        {
            sqlx::raw_sql(PARALLEL).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        return Ok(pool);
    }
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&env::var("JUDGE_DATABASE_URL")?)
        .await?;
    anyhow::ensure!(sqlx::query_scalar::<_,bool>(
        "SELECT current_database()='maggot_judge' AND EXISTS (SELECT 1 FROM public.migration_guard WHERE app='judge' AND version=2 AND verified)"
    ).fetch_one(&pool).await?, "Judge requires verified PostgreSQL schema v2 (see deploy/postgres.md)");
    verify_queues(&pool).await?;
    Ok(pool)
}

// A healthy HTTP process with no permission to claim or enqueue jobs would
// accept submissions and leave them waiting forever. Check before listening.
pub(crate) async fn verify_queues(pool: &PgPool) -> anyhow::Result<()> {
    let ready: bool = sqlx::query_scalar(
        "WITH queues(name,uses_seq) AS (VALUES ('jobs',true),('parse_jobs',true),
         ('question_jobs',true),('grading_pages',false),('reduce_jobs',true))
         SELECT NOT EXISTS (
           SELECT 1 FROM queues CROSS JOIN
           (VALUES ('SELECT'),('INSERT'),('UPDATE'),('DELETE')) AS rights(operation)
           WHERE NOT has_table_privilege(name, operation)
              OR (uses_seq AND has_sequence_privilege(pg_get_serial_sequence(name,'seq'), 'USAGE') IS NOT TRUE)
         )"
    ).fetch_one(pool).await?;
    anyhow::ensure!(
        ready,
        "Judge queue grants are incomplete (see deploy/postgres.md)"
    );
    Ok(())
}

/// Preserve the original ordering of read-modify-write transactions.
/// PostgreSQL releases this lock automatically at commit or rollback.
pub async fn write(pool: &PgPool) -> sqlx::Result<sqlx::Transaction<'static, sqlx::Postgres>> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(80410)")
        .execute(&mut *tx)
        .await?;
    Ok(tx)
}

/// Diagnostic runs have their own connection and temporary tables.
pub async fn diagnostic() -> sqlx::Result<PgPool> {
    let url =
        env::var("JUDGE_DATABASE_URL").map_err(|e| sqlx::Error::Configuration(Box::new(e)))?;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .after_connect(|conn, _| {
            Box::pin(async move {
                let ddl =
                    format!("{SCHEMA}\n{PARALLEL}").replace("CREATE TABLE", "CREATE TEMP TABLE");
                let setup = format!("SET search_path TO pg_temp;{ddl}");
                sqlx::Executor::execute(conn, setup.as_str()).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;
    Ok(pool)
}
