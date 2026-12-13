use super::*;
use ai::Vision;
use axum::extract::Path;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use serde::Deserialize;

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
                sqlx::query("INSERT INTO profiles VALUES(?,'deepseek',?,?,?)")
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
        let row:Option<(String,String,String,Vec<u8>)>=sqlx::query_as("SELECT id,provider,model,sealed FROM profiles WHERE id=coalesce(?,(SELECT profile FROM tasks WHERE task=?))").bind(profile).bind(task).fetch_optional(db).await?;
        let (id, provider, model, data) =
            row.ok_or_else(|| Error::bad("该任务尚未配置模型，请联系管理员"))?;
        let secret = self.decrypt(&id, &provider, &model, data)?;
        Vision::new(&provider, model, secret)
    }
    pub async fn analysis(&self, db: &SqlitePool) -> Result<Box<dyn ai::Analysis>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "analyze", None).await?))
    }
    pub async fn recognition(&self, db: &SqlitePool) -> Result<Box<dyn ai::Recognition>> {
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
    pub async fn grading(&self, db: &SqlitePool) -> Result<Box<dyn ai::Grading>> {
        #[cfg(any(debug_assertions, test))]
        if self.demo {
            return Ok(Box::new(ai::demo::Demo));
        }
        Ok(Box::new(self.model(db, "grade", None).await?))
    }
}
fn admin(u: &User) -> Result<()> {
    if u.admin && u.strong {
        Ok(())
    } else {
        Err(Error::denied())
    }
}
async fn audit(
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
    let rows = sqlx::query_as::<_, (String, String, String, i64)>(
        "SELECT id,provider,model,updated FROM profiles ORDER BY updated DESC",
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
        json!({"demo":s.vault.demo,"items":rows.into_iter().map(|(id,provider,model,updated)|json!({"id":id,"provider":provider,"model":model,"updated":updated})).collect::<Vec<_>>(),"tasks":tasks}),
    ))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    provider: String,
    model: String,
    key: String,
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
    let _ = Vision::new(&v.provider, model.into(), secret.into())?;
    let mut tx = db::write(&s).await?;
    let old: Option<String> =
        sqlx::query_scalar("SELECT id FROM profiles WHERE provider=? AND model=?")
            .bind(&v.provider)
            .bind(model)
            .fetch_optional(&mut *tx)
            .await?;
    let id = old.unwrap_or_else(id);
    let data = s.vault.seal(&id, &v.provider, model, secret)?;
    sqlx::query("INSERT INTO profiles VALUES(?,?,?,?,?) ON CONFLICT(id) DO UPDATE SET sealed=excluded.sealed,updated=excluded.updated").bind(&id).bind(&v.provider).bind(model).bind(data).bind(now()).execute(&mut *tx).await?;
    audit(&mut tx, &u.sub, "save", &id).await?;
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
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
pub async fn probe(State(s): State<App>, u: User, Path(id): Path<String>) -> Reply {
    admin(&u)?;
    s.vault.model(&s.db, "", Some(&id)).await?.probe().await?;
    Ok(Json(json!({"ok":true})))
}
