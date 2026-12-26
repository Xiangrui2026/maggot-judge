use super::*;
use axum::{
    extract::{FromRequestParts, Query},
    http::request::Parts,
    response::Redirect,
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;

pub const ISSUER: &str = "https://iam.shitpool.click/identity/realms/maggot-iam";
const CLIENT: &str = "judge";
const SID: &str = "__Host-judge";
const FLOW: &str = "__Host-judge-login";
pub struct Iam {
    pub portal: PgPool,
    pub identity: PgPool,
    pub secret: String,
}
pub struct Flow {
    state: String,
    nonce: String,
    verifier: String,
    until: i64,
    dest: String,
}
pub type Flows = HashMap<String, Flow>;
#[derive(Debug, Clone, Serialize)]
pub struct User {
    #[serde(skip)]
    pub sub: String,
    pub name: String,
    pub teacher: bool,
    pub admin: bool,
    pub strong: bool,
    #[serde(skip)]
    pub email: Option<String>,
}
impl User {
    pub fn require_teacher(&self) -> Result<()> {
        if self.teacher {
            Ok(())
        } else {
            Err(Error::denied())
        }
    }
}
fn dev_user(name: &str) -> Option<User> {
    if !cfg!(debug_assertions)
        || !matches!(name, "teacher" | "student" | "other" | "teacher2" | "admin")
    {
        return None;
    }
    Some(User {
        sub: format!("dev-{name}"),
        name: name.into(),
        admin: name == "admin",
        strong: true,
        teacher: name.starts_with("teacher"),
        email: Some(format!("{name}@example.org")),
    })
}
fn random() -> String {
    B64.encode(rand::random::<[u8; 32]>())
}
fn digest(raw: &str) -> String {
    B64.encode(Sha256::digest(raw.as_bytes()))
}
fn cookie(h: &HeaderMap, key: &str) -> String {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|x| x.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.to_owned())
        .unwrap_or_default()
}
fn set(r: &mut Response, key: &str, v: &str, age: u64, dev: bool) {
    let secure = if dev { "" } else { "Secure;" };
    r.headers_mut().append(
        header::SET_COOKIE,
        format!("{key}={v}; Path=/; {secure} HttpOnly; SameSite=Lax; Max-Age={age}")
            .parse()
            .unwrap(),
    );
}

pub struct Viewer(pub Option<User>);
impl FromRequestParts<App> for Viewer {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, s: &App) -> Result<Self> {
        let Some(iam) = &s.iam else {
            return Ok(Self(dev_user(&cookie(&parts.headers, "judge-dev"))));
        };
        let raw = cookie(&parts.headers, SID);
        if raw.is_empty() {
            return Ok(Self(None));
        }
        let Some((sub, sid)) = sqlx::query_as::<_, (String, String)>(
            "SELECT subject,sid FROM sessions WHERE digest=$1 AND expires>$2",
        )
        .bind(digest(&raw))
        .bind(now())
        .fetch_optional(&s.db)
        .await?
        else {
            return Ok(Self(None));
        };
        let (identity, (teacher, platform)) = tokio::try_join!(
            sqlx::query_as::<_, (String, Option<String>, bool)>(
                "SELECT * FROM judge.session($1,$2)"
            )
            .bind(&sub)
            .bind(&sid)
            .fetch_optional(&iam.identity),
            sqlx::query_as::<_, (bool, bool)>("SELECT judge.teacher($1),judge.admin($1)")
                .bind(&sub)
                .fetch_one(&iam.portal)
        )?;
        Ok(Self(identity.map(|(name, email, strong)| User {
            admin: platform && name == "iam-admin",
            strong,
            sub,
            name,
            email,
            teacher,
        })))
    }
}
impl FromRequestParts<App> for User {
    type Rejection = Error;
    async fn from_request_parts(parts: &mut Parts, s: &App) -> Result<Self> {
        Viewer::from_request_parts(parts, s)
            .await?
            .0
            .ok_or_else(Error::login)
    }
}
// A scan is associated with a stable IAM subject, never with a model's guess.
pub async fn student(s: &App, handle: &str) -> Result<User> {
    let v = domain::normalized(handle);
    check(!v.is_empty() && v.len() <= 254, "请输入用户名或已验证邮箱")?;
    let account = if let Some(iam) = &s.iam {
        sqlx::query_as::<_, (String, String, Option<String>)>("SELECT * FROM judge.resolve($1)")
            .bind(&v)
            .fetch_optional(&iam.identity)
            .await?
            .map(|(sub, name, email)| User {
                sub,
                name,
                email,
                teacher: false,
                admin: false,
                strong: false,
            })
    } else {
        dev_user(v.strip_suffix("@example.org").unwrap_or(&v))
    };
    account.ok_or_else(|| Error::bad("未找到有效的 IAM 账号，请核对用户名或已验证邮箱"))
}
pub async fn me(State(s): State<App>, Viewer(user): Viewer) -> Reply {
    Ok(Json(json!({"user":user,"dev":s.iam.is_none(),"now":now()})))
}
#[derive(Deserialize)]
pub struct Login {
    next: Option<String>,
    as_user: Option<String>,
    strong: Option<bool>,
}
fn path(dest: Option<String>) -> String {
    dest.filter(|v| {
        v.starts_with('/')
            && !v.starts_with("//")
            && v.len() < 300
            && v.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/_=-?&".contains(c))
    })
    .unwrap_or_else(|| "/".into())
}
pub async fn login(State(s): State<App>, Query(q): Query<Login>) -> Result<Response> {
    let dest = path(q.next);
    if s.iam.is_none() {
        let user = dev_user(q.as_user.as_deref().unwrap_or("student")).ok_or_else(Error::denied)?;
        let mut r = Redirect::to(&dest).into_response();
        set(&mut r, "judge-dev", &user.name, 86400, true);
        return Ok(r);
    }
    let redirect = format!("{}/api/callback", s.origin);
    let id = random();
    let flow = Flow {
        state: random(),
        dest,
        nonce: random(),
        verifier: random(),
        until: now() + 300,
    };
    let challenge = B64.encode(Sha256::digest(flow.verifier.as_bytes()));
    let url = reqwest::Url::parse_with_params(
        &format!("{ISSUER}/protocol/openid-connect/auth"),
        [
            ("client_id", CLIENT),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", "openid"),
            (
                "acr_values",
                if q.strong.unwrap_or(false) { "2" } else { "1" },
            ),
            ("state", &flow.state),
            ("nonce", &flow.nonce),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    )
    .unwrap();
    let mut store = s.flows.lock().unwrap();
    store.retain(|_, f| f.until > now());

    if store.len() >= 512 {
        return Err(Error::new(StatusCode::TOO_MANY_REQUESTS, "稍后再试"));
    }
    store.insert(id.clone(), flow);
    let mut r = Redirect::to(url.as_str()).into_response();
    set(&mut r, FLOW, &id, 300, false);
    Ok(r)
}
#[derive(Deserialize)]
pub struct Callback {
    state: String,
    code: String,
    iss: String,
}
#[derive(Deserialize)]
struct Token {
    id_token: String,
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    sid: String,
    nonce: String,

    azp: String,
    typ: String,
    iat: i64,
}
async fn exchange(s: &App, flow: Flow, code: String) -> anyhow::Result<Claims> {
    let base = format!("{ISSUER}/protocol/openid-connect");
    let t: Token = s
        .client
        .post(format!("{base}/token"))
        .basic_auth(CLIENT, Some(&s.iam.as_ref().unwrap().secret))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("code_verifier", &flow.verifier),
            ("redirect_uri", &format!("{}/api/callback", s.origin)),
        ])
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let keys: JwkSet = s
        .client
        .get(format!("{base}/certs"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let kid = decode_header(&t.id_token)?
        .kid
        .ok_or_else(|| anyhow::anyhow!("kid"))?;
    let key = DecodingKey::from_jwk(keys.find(&kid).ok_or_else(|| anyhow::anyhow!("key"))?)?;
    let mut validation = Validation::new(Algorithm::RS256);
    validation.set_audience(&[CLIENT]);
    validation.set_issuer(&[ISSUER]);
    validation.leeway = 0;
    validation.set_required_spec_claims(&["iss", "aud", "exp", "sub"]);
    let c = decode::<Claims>(&t.id_token, &key, &validation)?.claims;
    anyhow::ensure!(
        c.nonce == flow.nonce && c.typ == "ID" && c.azp == CLIENT && c.iat.abs_diff(now()) <= 120
    );

    Ok(c)
}
pub async fn callback(
    State(s): State<App>,
    h: HeaderMap,
    Query(q): Query<Callback>,
) -> Result<Response> {
    let flow = s.flows.lock().unwrap().remove(&cookie(&h, FLOW));
    let failed = || Redirect::to("/?login=failed").into_response();
    let Some(f) = flow.filter(|f| q.iss == ISSUER && q.state == f.state && f.until > now()) else {
        return Ok(failed());
    };
    let dest = f.dest.clone();
    let Ok(c) = exchange(&s, f, q.code).await else {
        return Ok(failed());
    };
    let raw = random();
    let mut tx = s.db.begin().await?;
    sqlx::query("DELETE FROM sessions WHERE expires<=$1 OR digest=$2")
        .bind(now())
        .bind(digest(&cookie(&h, SID)))
        .execute(&mut *tx)
        .await?;
    sqlx::query("INSERT INTO sessions VALUES($1,$2,$3,$4)")
        .bind(digest(&raw))
        .bind(c.sub)
        .bind(c.sid)
        .bind(now() + 86400)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    let mut r = Redirect::to(&dest).into_response();
    set(&mut r, SID, &raw, 86400, false);
    set(&mut r, FLOW, "", 0, false);
    Ok(r)
}
pub async fn logout(State(s): State<App>, h: HeaderMap) -> Result<Response> {
    let dev = s.iam.is_none();
    sqlx::query("DELETE FROM sessions WHERE digest=$1")
        .bind(digest(&cookie(&h, SID)))
        .execute(&s.db)
        .await?;
    let mut r = Json(json!({"ok":true})).into_response();
    set(&mut r, if dev { "judge-dev" } else { SID }, "", 0, dev);
    Ok(r)
}
