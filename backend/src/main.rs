mod agent;
mod ai;
mod attempts;
mod auth;
mod checkpoint;
mod db;
mod domain;
mod error;
mod exams;
mod feedback;
mod pg;
use error::{Error, check};
mod figures;
mod fixture;
mod grading;
mod graphics;
mod layout;
mod layout_api;
mod limits;
mod origins;
mod papers;
mod placement;
mod printed;
mod progress;
mod prompts;
mod queue;
mod rich;
mod vault;
mod vector;
mod worker;

use auth::User;
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Request, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use std::{
    env,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}
fn id() -> String {
    format!("{:032x}", rand::random::<u128>())
}

struct Service {
    db: PgPool,
    iam: Option<auth::Iam>,
    source: Option<PgPool>,
    vault: vault::Vault,
    origin: String,
    client: reqwest::Client,
    flows: std::sync::Mutex<auth::Flows>,
    rendering: tokio::sync::Semaphore,
    pools: queue::Pools,
}
type App = Arc<Service>;

async fn guard(State(s): State<App>, r: Request, next: Next) -> Result<Response> {
    if !matches!(
        *r.method(),
        axum::http::Method::GET | axum::http::Method::HEAD
    ) && (r
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        != Some(&s.origin)
        || r.headers().get("x-judge").is_none_or(|v| v != "1"))
    {
        return Err(Error::denied());
    }
    let mut reply = next.run(r).await;
    let h = reply.headers_mut();
    h.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    Ok(reply)
}
async fn health(State(s): State<App>) -> Reply {
    sqlx::query("SELECT 1 FROM exams LIMIT 1")
        .execute(&s.db)
        .await?;
    if let Some(iam) = &s.iam {
        sqlx::query("SELECT judge.teacher('')")
            .execute(&iam.portal)
            .await?;
        sqlx::query("SELECT * FROM judge.session('','')")
            .execute(&iam.identity)
            .await?;
    }
    if let Some(source) = &s.source {
        sqlx::query("SELECT * FROM judge.papers('')")
            .execute(source)
            .await?;
    }
    Ok(Json(json!({"ok":true,"version":env!("CARGO_PKG_VERSION")})))
}
fn router(s: App) -> Router {
    let upload =
        |r: axum::routing::MethodRouter<App>| r.layer(DefaultBodyLimit::max(42 * 1024 * 1024));
    Router::new()
        .route("/api/health", get(health))
        .route(
            "/api/admin/analysis-prompt",
            get(prompts::get)
                .put(prompts::put)
                .layer(DefaultBodyLimit::max(128 * 1024)),
        )
        .route("/api/exams/{id}/figures/{asset}", get(figures::download))
        .route("/api/exams/{id}/figures", post(figures::crop))
        .route("/api/exams/{id}/pages/{number}", get(figures::page))
        .route(
            "/api/admin/models",
            get(vault::list)
                .put(vault::save)
                .layer(DefaultBodyLimit::max(8192)),
        )
        .route(
            "/api/admin/models/{id}",
            axum::routing::delete(vault::remove),
        )
        .route(
            "/api/admin/models/{id}/thinking",
            axum::routing::put(vault::adjust),
        )
        .route("/api/admin/models/{id}/test", post(vault::probe))
        .route("/api/admin/tasks", post(vault::assign))
        .route("/api/login", get(auth::login))
        .route("/api/callback", get(auth::callback))
        .route("/api/logout", post(auth::logout))
        .route("/api/me", get(auth::me))
        .route(
            "/api/exams",
            get(exams::list).merge(upload(post(exams::create))),
        )
        .route(
            "/api/exams/{id}",
            get(exams::detail).put(exams::save).delete(exams::remove),
        )
        .route("/api/exams/{id}/duplicate", post(exams::duplicate))
        .route("/api/exams/{id}/retry", upload(post(exams::retry)))
        .route("/api/exams/{id}/realign", post(exams::realign))
        .route("/api/exams/{id}/manage", get(exams::manage))
        .route("/api/exams/{id}/progress", get(progress::events))
        .route(
            "/api/exams/{id}/questions/{number}/regrade",
            post(worker::regrade),
        )
        .route("/api/exams/{id}/start", post(attempts::start))
        .route("/api/exams/{id}/results", get(attempts::results))
        .route("/api/exams/{id}/import", upload(post(attempts::import)))
        .route("/api/exams/{id}/files/{slot}", get(papers::download))
        .route(
            "/api/attempts/{id}",
            get(attempts::detail).put(attempts::action),
        )
        .route("/api/attempts/{id}/sheet", upload(post(attempts::sheet)))
        .route(
            "/api/attempts/{id}/review",
            get(attempts::inspect).post(attempts::review),
        )
        .route("/api/attempts/{id}/calculate", post(attempts::calculate))
        .route("/api/attempts/{id}/retry", post(attempts::retry))
        .route("/api/shiku", get(papers::shiku))
        .route("/api/bank", get(exams::bank))
        .layer(middleware::from_fn_with_state(s.clone(), guard))
        .with_state(s)
}
async fn pg(key: &str) -> anyhow::Result<PgPool> {
    Ok(sqlx::postgres::PgPoolOptions::new()
        .max_connections(3)
        .acquire_timeout(Duration::from_secs(5))
        .connect(&env::var(key)?)
        .await?)
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // No DB, IAM login, uploaded paper or other model is needed for this probe.
    if env::args().nth(1).as_deref() == Some("--mineru-smoke") {
        let model = env::args().nth(2).unwrap_or_else(|| "vlm".to_owned());
        return layout_api::smoke(model)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message));
    }
    let dev = cfg!(debug_assertions) && env::var("JUDGE_DEV").as_deref() == Ok("1");
    let origin = env::var("JUDGE_ORIGIN").unwrap_or_else(|_| {
        if dev {
            "http://127.0.0.1:4200"
        } else {
            "https://judge.shitpool.click"
        }
        .into()
    });
    let url = reqwest::Url::parse(&origin)?;
    anyhow::ensure!(
        url.origin().ascii_serialization() == origin
            && if dev {
                url.host_str() == Some("127.0.0.1")
            } else {
                url.scheme() == "https"
            }
    );
    let (iam, source) = if dev {
        (None, None)
    } else {
        (
            Some(auth::Iam {
                portal: pg("IAM_DB").await?,
                identity: pg("IDENTITY_DB").await?,
                secret: env::var("OIDC_SECRET")?,
            }),
            Some(pg("SHIKU_DB").await?),
        )
    };

    let db = pg::open(dev).await?;
    let vault = vault::Vault::open(&db, dev).await?;
    if env::args().nth(1).as_deref() == Some("--verify-storage") {
        vault
            .verify_storage(&db)
            .await
            .map_err(|_| anyhow::anyhow!("Profile verification failed"))?;
        let exams = sqlx::query_as::<_, db::Exam>("SELECT * FROM exams")
            .fetch_all(&db)
            .await?;
        let mut conn = db.acquire().await?;
        for exam in &exams {
            db::questions(&mut conn, &exam.id)
                .await
                .map_err(|_| anyhow::anyhow!("Question verification failed"))?;
        }
        let attempts = sqlx::query_as::<_, db::Attempt>("SELECT * FROM attempts")
            .fetch_all(&mut *conn)
            .await?;
        println!(
            "Verified {} exams and {} attempts, questions and model profiles",
            exams.len(),
            attempts.len()
        );
        return Ok(());
    }
    if env::args().nth(1).as_deref() == Some("--import-config") {
        anyhow::ensure!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM profiles")
                .fetch_one(&db)
                .await?
                > 0,
            "no AI profile imported"
        );
        return Ok(());
    }
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()?;
    let s = Arc::new(Service {
        db,
        iam,
        source,
        vault,
        origin,
        client,
        flows: Default::default(),
        rendering: tokio::sync::Semaphore::new(2),
        pools: Default::default(),
    });
    if env::args().nth(1).as_deref() == Some("--ai-smoke") {
        let models = s
            .vault
            .diagnostics(&s.db, &env::args().skip(2).collect::<Vec<_>>())
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message))?;
        return progress::diagnose(fixture::smoke(&s, models))
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.message));
    }
    let listener = tokio::net::TcpListener::bind(if dev {
        "127.0.0.1:8090"
    } else {
        "0.0.0.0:8090"
    })
    .await?;
    println!(
        "Maggot Judge listening at {} (development={dev})",
        listener.local_addr()?
    );
    worker::spawn(s.clone());
    axum::serve(listener, router(s)).await?;
    Ok(())
}
#[cfg(test)]
mod tests;
