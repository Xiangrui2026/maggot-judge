mod agent;
mod ai;
mod attempts;
mod auth;
mod db;
mod domain;
mod endpoints;
mod exams;
mod figures;
mod fixture;
mod graphics;
mod layout;
mod papers;
mod placement;
mod prompts;
mod stream;
mod vault;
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
use sqlx::{PgPool, SqliteConnection, SqlitePool};
use std::{
    env,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

type Result<T> = std::result::Result<T, Error>;
type Reply = Result<Json<Value>>;
#[derive(Debug)]
struct Error(StatusCode, String);
impl Error {
    fn context(self, stage: &str) -> Self {
        Self(self.0, format!("{stage} · {}", self.1))
    }
    fn bad(m: impl Into<String>) -> Self {
        Self(StatusCode::UNPROCESSABLE_ENTITY, m.into())
    }
    fn denied() -> Self {
        Self(StatusCode::FORBIDDEN, "没有操作权限".into())
    }
    fn login() -> Self {
        Self(
            StatusCode::UNAUTHORIZED,
            "请重新登录，已保存的答案会保留".into(),
        )
    }
    fn missing() -> Self {
        Self(StatusCode::NOT_FOUND, "未找到记录或无权访问".into())
    }
    fn conflict(msg: &str) -> Self {
        Self(StatusCode::CONFLICT, msg.into())
    }
    fn unavailable(msg: &str) -> Self {
        Self(StatusCode::SERVICE_UNAVAILABLE, msg.into())
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::RowNotFound) {
            return Self::missing();
        }
        if let Some(db) = e.as_database_error() {
            if db.is_unique_violation() {
                return Self::conflict("已存在相同记录，请刷新查看");
            }
            eprintln!("database operation failed, code={:?}", db.code());
        } else {
            eprintln!("database operation failed")
        }
        Self::unavailable("数据库暂时不可用，请稍后重试")
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
fn check(ok: bool, msg: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::bad(msg)) }
}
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
    db: SqlitePool,
    iam: Option<auth::Iam>,
    source: Option<PgPool>,
    vault: vault::Vault,
    origin: String,
    client: reqwest::Client,
    flows: std::sync::Mutex<auth::Flows>,
    rendering: tokio::sync::Semaphore,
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
    sqlx::query("SELECT 1").execute(&s.db).await?;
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

    let db = db::open(&env::var("JUDGE_DB").unwrap_or_else(|_| "judge.sqlite".into())).await?;
    let vault = vault::Vault::open(&db, dev).await?;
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
    });
    if env::args().nth(1).as_deref() == Some("--ai-smoke") {
        return fixture::smoke(&s)
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.1));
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
