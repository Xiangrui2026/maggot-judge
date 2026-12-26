use super::*;
use ai::Vision;
use axum::extract::Path;
use base64::{Engine, engine::general_purpose::STANDARD};
use multi_llm_lib::Thinking;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::Deserialize;
use sqlx::types::Json as Data;

fn effective(provider: &str, value: Option<Data<Thinking>>) -> Thinking {
    value.map(|v| v.0).unwrap_or(if provider == "deepseek" {
        Thinking::Off
    } else {
        Thinking::Default
    })
}
fn validate_thinking(level: Thinking) -> Result<()> {
    check(
        matches!(
            level,
            Thinking::Default | Thinking::Off | Thinking::Low | Thinking::Medium | Thinking::High
        ),
        "请选择有效的思考强度",
    )
}

fn context(provider: &str, endpoint: &str) -> String {
    if endpoint.is_empty() {
        provider.to_owned()
    } else {
        format!("{provider}:{}:{endpoint}", endpoint.len())
    }
}
pub struct Vault {
    key: LessSafeKey,
    pub demo: bool,
}
fn crypto() -> Error {
    Error::unavailable("密钥不可用，请联系服务器管理员")
}
impl Vault {
    pub fn new(key: &[u8], demo: bool) -> anyhow::Result<Self> {
        let key = UnboundKey::new(&AES_256_GCM, key)
            .map_err(|_| anyhow::anyhow!("JUDGE_MASTER must contain 32 random bytes in base64"))?;
        Ok(Self {
            key: LessSafeKey::new(key),
            demo,
        })
    }
    pub async fn open(db: &SqlitePool, dev: bool) -> anyhow::Result<Self> {
        let demo = dev && env::var("JUDGE_DEMO_AI").as_deref() == Ok("1");
        let bytes = match env::var("JUDGE_MASTER") {
            Ok(s) => STANDARD.decode(s)?,
            Err(_) if demo => vec![0u8; 32],
            _ => anyhow::bail!("missing JUDGE_MASTER"),
        };
        let vault = Self::new(&bytes, demo)?;
        // Optional one-time migration. The deployment removes this file after bootstrap.
        if let Ok(secret) = env::var("AI_KEY")
            && !secret.is_empty()
        {
            let mut tx = db.begin().await?;
            let seeded: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM model_audit)")
                .fetch_one(&mut *tx)
                .await?;
            if !seeded {
                let id = id();
                let model = "deepseek-flash";
                let blob = vault
                    .seal(&id, "deepseek", model, secret.trim())
                    .map_err(|_| anyhow::anyhow!("AI bootstrap failed"))?;
                sqlx::query("INSERT INTO profiles(id,provider,model,sealed,updated) VALUES(?,'deepseek',?,?,?)")
                    .bind(&id)
                    .bind(model)
                    .bind(blob)
                    .bind(now())
                    .execute(&mut *tx)
                    .await?;
                sqlx::query("UPDATE tasks SET profile=?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await?;
                audit(&mut tx, "bootstrap", "import", &id).await?;
            }
            tx.commit().await?;
        }
        Ok(vault)
    }
    fn seal(&self, id: &str, provider: &str, model: &str, secret: &str) -> Result<Vec<u8>> {
        let nonce = rand::random::<[u8; 12]>();
        let mut bytes = secret.as_bytes().to_vec();
        self.key
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(format!("{id}:{provider}:{model}")),
                &mut bytes,
            )
            .map_err(|_| crypto())?;
        Ok([nonce.as_slice(), &bytes].concat())
    }
    fn decrypt(&self, id: &str, provider: &str, model: &str, mut bytes: Vec<u8>) -> Result<String> {
        let (nonce, cipher) = bytes.split_at_mut_checked(12).ok_or_else(crypto)?;
        let clear = self
            .key
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).map_err(|_| crypto())?,
                Aad::from(format!("{id}:{provider}:{model}")),
                cipher,
            )
            .map_err(|_| crypto())?;
        String::from_utf8(clear.to_vec()).map_err(|_| crypto())
    }
    async fn model(&self, db: &SqlitePool, task: &str, profile: Option<&str>) -> Result<Vision> {
        type Profile = (
            String,
            String,
            String,
            Vec<u8>,
            String,
            Option<Data<Thinking>>,
        );
        let row:Option<Profile>=sqlx::query_as("SELECT id,provider,model,sealed,endpoint,thinking FROM profiles WHERE id=coalesce(?,(SELECT profile FROM tasks WHERE task=?))").bind(profile).bind(task).fetch_optional(db).await?;
        let (id, provider, model, data, endpoint, thinking) =
            row.ok_or_else(|| Error::bad("该任务尚未配置模型，请联系管理员"))?;
        let secret = self.decrypt(&id, &context(&provider, &endpoint), &model, data)?;
        Vision::new(
            &provider,
            model,
            secret,
            &endpoint,
            effective(&provider, thinking),
        )
    }
    /// An explicit smoke-test selection must never fall back to live task
    /// assignments or write new ones, even if no matching model exists.
    pub async fn diagnostics(&self, db: &SqlitePool, args: &[String]) -> Result<[Vision; 4]> {
        let selected = match args {
            [] => None,
            [provider, model] => {
                let ids: Vec<String> =
                    sqlx::query_scalar("SELECT id FROM profiles WHERE provider=? AND model=?")
                        .bind(provider)
                        .bind(model)
                        .fetch_all(db)
                        .await?;
                check(
                    ids.len() == 1,
                    "找不到唯一匹配的测试模型，请核对服务商和模型名称",
                )?;
                ids.into_iter().next()
            }
            _ => return Err(Error::bad("指定测试模型时请同时填写服务商和模型名称")),
        };
        let id = selected.as_deref();
        Ok([
            self.model(db, "analyze", id).await?,
            self.model(db, "read", id).await?,
            self.model(db, "grade", id).await?,
            self.model(db, "calculate", id).await?,
        ])
    }
    pub async fn analysis(&self, db: &SqlitePool) -> Result<Box<dyn ai::Analysis>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "analyze", None).await?))
    }
    pub async fn recognition(&self, db: &SqlitePool) -> Result<Box<dyn ai::DocumentModel>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "read", None).await?))
    }
    pub async fn calculator(&self, db: &SqlitePool) -> Result<Box<dyn ai::Calculator>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "calculate", None).await?))
    }
    pub async fn grading(&self, db: &SqlitePool) -> Result<Box<dyn ai::DocumentModel>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "grade", None).await?))
    }
}
pub(crate) fn admin(u: &User) -> Result<()> {
    if u.admin && u.strong {
        Ok(())
    } else {
        Err(Error::denied())
    }
}
pub(crate) async fn audit(
    c: &mut SqliteConnection,
    actor: &str,
    op: &str,
    target: &str,
) -> std::result::Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO model_audit(actor,at,operation,target) VALUES(?,?,?,?)")
        .bind(actor)
        .bind(now())
        .bind(op)
        .bind(target)
        .execute(c)
        .await?;
    Ok(())
}
pub async fn list(State(s): State<App>, u: User) -> Reply {
    admin(&u)?;
    let mut tx = s.db.begin().await?;
    let rows = sqlx::query_as::<_, (String, String, String, i64, String, Option<Data<Thinking>>)>(
        "SELECT id,provider,model,updated,endpoint,thinking FROM profiles ORDER BY updated DESC",
    )
    .fetch_all(&mut *tx)
    .await?;
    let tasks: std::collections::BTreeMap<_, _> =
        sqlx::query_as::<_, (String, Option<String>)>("SELECT task,profile FROM tasks")
            .fetch_all(&mut *tx)
            .await?
            .into_iter()
            .collect();
    Ok(Json(
        json!({"demo":s.vault.demo,"items":rows.into_iter().map(|(id,provider,model,updated,endpoint,thinking)|json!({"thinking":effective(&provider,thinking),"endpoint":endpoint,"id":id,"provider":provider,"model":model,"updated":updated})).collect::<Vec<_>>(),"tasks":tasks}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    provider: String,
    model: String,
    key: String,
    #[serde(default)]
    endpoint: String,
    #[serde(default)]
    replace: Option<String>,
    #[serde(default)]
    thinking: Option<Thinking>,
}
pub async fn save(State(s): State<App>, u: User, Json(v): Json<Input>) -> Reply {
    admin(&u)?;
    let secret = v.key.trim();
    let model = v.model.trim();
    check(
        (8..=4096).contains(&secret.len()) && secret.bytes().all(|b| b.is_ascii_graphic()),
        "密钥格式无效",
    )?;
    check(
        !model.is_empty()
            && model.len() <= 128
            && model
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
            && !model.starts_with("sk-")
            && model != secret,
        "请填写模型名称，不要在此处填写密钥",
    )?;
    let endpoint = multi_llm_lib::endpoints::normalize(&v.provider, &v.endpoint)?;
    check(
        !endpoint.contains(secret) && !endpoint.contains("sk-"),
        "请勿在服务地址中包含密钥",
    )?;
    let level = effective(&v.provider, v.thinking.map(Data));
    validate_thinking(level)?;
    let _ = Vision::new(&v.provider, model.into(), secret.into(), &endpoint, level)?;
    let mut tx = db::write(&s).await?;
    let old: Option<String> =
        sqlx::query_scalar("SELECT id FROM profiles WHERE provider=? AND model=? AND endpoint=?")
            .bind(&v.provider)
            .bind(model)
            .bind(&endpoint)
            .fetch_optional(&mut *tx)
            .await?;
    if v.replace
        .as_ref()
        .is_some_and(|id| Some(id) != old.as_ref())
        || (v.provider == "compatible" && old.is_some() && v.replace.is_none())
    {
        return Err(Error::conflict(
            "模型地址或名称已存在，请使用对应模型的「替换密钥」",
        ));
    }
    let id = old.unwrap_or_else(id);
    let data = s
        .vault
        .seal(&id, &context(&v.provider, &endpoint), model, secret)?;
    sqlx::query("INSERT INTO profiles(id,provider,model,sealed,updated,endpoint,thinking) VALUES(?,?,?,?,?,?,?)
      ON CONFLICT(id) DO UPDATE SET sealed=excluded.sealed,updated=excluded.updated,thinking=coalesce(excluded.thinking, profiles.thinking)")
      .bind(&id).bind(&v.provider).bind(model).bind(data).bind(now()).bind(&endpoint).bind(v.thinking.map(Data)).execute(&mut *tx).await?;
    audit(&mut tx, &u.sub, "save", &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preference {
    thinking: Thinking,
}
pub async fn adjust(
    State(s): State<App>,
    u: User,
    Path(id): Path<String>,
    Json(v): Json<Preference>,
) -> Reply {
    admin(&u)?;
    validate_thinking(v.thinking)?;
    let mut tx = db::write(&s).await?;
    let updated = now();
    let n = sqlx::query("UPDATE profiles SET thinking=?,updated=? WHERE id=?")
        .bind(Data(v.thinking))
        .bind(updated)
        .bind(&id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    check(n == 1, "未找到该模型")?;
    audit(&mut tx, &u.sub, "thinking", &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"thinking":v.thinking,"updated":updated})))
}

#[derive(Deserialize, serde::Serialize)]
pub struct Assign {
    analyze: String,
    read: String,
    grade: String,
    calculate: String,
}
pub async fn assign(State(s): State<App>, u: User, Json(v): Json<Assign>) -> Reply {
    admin(&u)?;
    let mut tx = db::write(&s).await?;
    for (task, key) in [
        ("analyze", &v.analyze),
        ("read", &v.read),
        ("grade", &v.grade),
        ("calculate", &v.calculate),
    ] {
        let n=sqlx::query("UPDATE tasks SET profile=? WHERE task=? AND EXISTS (SELECT 1 FROM profiles WHERE id=?)").bind(key).bind(task).bind(key).execute(&mut *tx).await?.rows_affected();
        check(n == 1, "请选择有效模型")?;
    }
    audit(&mut tx, &u.sub, "assign", &json!(v).to_string()).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
pub async fn remove(State(s): State<App>, u: User, Path(id): Path<String>) -> Reply {
    admin(&u)?;
    let mut tx = db::write(&s).await?;
    let n = sqlx::query("DELETE FROM profiles WHERE id=?")
        .bind(&id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    check(n == 1, "未找到该模型")?;
    audit(&mut tx, &u.sub, "delete", &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"ok":true})))
}
pub async fn probe(
    State(s): State<App>,
    u: User,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Response> {
    admin(&u)?;
    let model = s.vault.model(&s.db, "", Some(&id)).await?;
    progress::preview(&headers, async move {
        let (streamed, defaulted) = model.probe().await?;
        Ok(Json(
            json!({"ok":true,"streamed":streamed,"thinkingFallback":defaulted}),
        ))
    })
    .await
}

#[cfg(test)]
#[tokio::test]
async fn upgrades_keep_existing_credentials_assignments_and_student_records() {
    use sqlx::sqlite::SqlitePoolOptions;
    let db = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    for sql in [
        include_str!("../migrations/0001_judge.sql"),
        include_str!("../migrations/0002_models.sql"),
        include_str!("../migrations/0003_calculations.sql"),
    ] {
        sqlx::raw_sql(sql).execute(&db).await.unwrap();
    }
    let vault = Vault::new(&rand::random::<[u8; 32]>(), false).unwrap();
    let secret = id();
    let cipher = vault
        .seal("model-1", "deepseek", "deepseek-flash", &secret)
        .unwrap();
    sqlx::query("INSERT INTO profiles VALUES('model-1','deepseek','deepseek-flash',?,1234)")
        .bind(cipher)
        .execute(&db)
        .await
        .unwrap();
    sqlx::raw_sql("UPDATE tasks SET profile='model-1';
        INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES('q','t','Teacher','{}','published',1,'pdf','pdf');
        INSERT INTO attempts(id,exam,student,name,imported,state,started,deadline,score) VALUES('r','q','s','Student',0,'graded',1,2,8750);").execute(&db).await.unwrap();
    for sql in [
        include_str!("../migrations/0004_illustrations.sql"),
        include_str!("../migrations/0005_endpoints.sql"),
        include_str!("../migrations/0010_thinking.sql"),
    ] {
        let mut tx = db.begin().await.unwrap();
        sqlx::raw_sql(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }
    for task in ["analyze", "grade", "read", "calculate"] {
        vault.model(&db, task, None).await.unwrap();
    }
    let chosen = ["deepseek".to_string(), "deepseek-flash".to_string()];
    assert!(vault.diagnostics(&db, &chosen[..1]).await.is_err());
    assert!(
        vault
            .diagnostics(&db, &["openai".into(), "missing".into()])
            .await
            .is_err()
    );
    sqlx::query("UPDATE tasks SET profile=NULL")
        .execute(&db)
        .await
        .unwrap();
    vault.diagnostics(&db, &chosen).await.unwrap();
    assert!(vault.diagnostics(&db, &[]).await.is_err());
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT score FROM attempts WHERE id='r'")
            .fetch_one(&db)
            .await
            .unwrap(),
        8750
    );
    assert!(
        sqlx::query("PRAGMA foreign_key_check")
            .fetch_all(&db)
            .await
            .unwrap()
            .is_empty()
    );
}
