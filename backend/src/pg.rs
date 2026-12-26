use sqlx::{PgPool, postgres::PgPoolOptions};
use std::env;

const SCHEMA: &str = include_str!("../postgres/001_schema.sql");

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
        tx.commit().await?;
        return Ok(pool);
    }
    let pool = PgPoolOptions::new()
        .max_connections(6)
        .connect(&env::var("JUDGE_DATABASE_URL")?)
        .await?;
    anyhow::ensure!(sqlx::query_scalar::<_,bool>(
        "SELECT current_database()='maggot_judge' AND EXISTS (SELECT 1 FROM public.migration_guard WHERE app='judge' AND version=1 AND verified)"
    ).fetch_one(&pool).await?, "Business database not verified for this service");
    Ok(pool)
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
                let ddl = SCHEMA.replace("CREATE TABLE", "CREATE TEMP TABLE");
                let setup = format!("SET search_path TO pg_temp;{ddl}");
                sqlx::Executor::execute(conn, setup.as_str()).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;
    Ok(pool)
}
