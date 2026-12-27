use super::*;
use domain::{Answers, Marks, Question, Questions, Settings, units};
use sqlx::{FromRow, Postgres, Transaction, types::Json as Data};

pub async fn write(s: &App) -> Result<Transaction<'static, Postgres>> {
    write_pool(&s.db).await
}
pub async fn write_pool(pool: &PgPool) -> Result<Transaction<'static, Postgres>> {
    Ok(pg::write(pool).await?)
}
#[derive(FromRow)]
pub struct Exam {
    pub id: String,
    pub owner: String,
    pub author: String,
    pub settings: Data<Settings>,
    pub state: String,
    pub created: i64,
    pub version: i64,
    pub prompt_revision: i64,
    pub paper_source: String,
    pub key_source: String,
    pub error: Option<String>,
}
impl Exam {
    pub fn owns(&self, u: &User) -> bool {
        u.teacher && u.sub == self.owner
    }
    pub fn manage(&self, u: &User) -> Result<()> {
        if self.owns(u) {
            Ok(())
        } else {
            Err(Error::missing())
        }
    }
    pub fn admits(&self, u: Option<&User>) -> bool {
        self.state == "published"
            && (!self.settings.private
                || u.is_some_and(|u| self.settings.admits(&u.name, u.email.as_deref())))
    }
    pub fn available(&self, t: i64) -> bool {
        self.settings.opens <= t && t < self.settings.closes
    }
    pub fn summary(&self) -> Value {
        json!({"id":self.id,"author":self.author,"settings":self.settings.public(),"state":self.state,"created":self.created,"version":self.version})
    }
}
#[derive(FromRow)]
pub struct Attempt {
    pub id: String,
    pub exam: String,
    pub student: String,
    pub name: String,
    pub imported: bool,
    pub paper_answers: bool,
    pub scan_record: Option<Data<Value>>,
    pub scan_warning: Option<String>,
    pub grading_warning: Option<String>,
    pub state: String,
    pub started: i64,
    pub deadline: i64,
    pub paused_at: Option<i64>,
    pub submitted: Option<i64>,
    pub answers: Data<Answers>,
    pub has_sheet: bool,
    pub objective: Option<i64>,
    pub proposed: Option<Data<Marks>>,
    pub reviewed: Option<Data<Marks>>,
    pub calculation: Option<Data<domain::Calculation>>,
    pub score: Option<i64>,
    pub error: Option<String>,
    pub version: i64,
}
impl Attempt {
    pub fn reads_paper(&self) -> bool {
        self.imported || self.paper_answers
    }
    pub fn active(&self) -> bool {
        matches!(self.state.as_str(), "running" | "paused")
    }
    pub fn expired(&self, e: &Exam, t: i64) -> bool {
        self.active() && (t >= e.settings.closes || (self.state == "running" && t >= self.deadline))
    }
    pub fn check_version(&self, v: i64) -> Result<()> {
        if self.version != v {
            Err(Error::conflict("答卷已更新，请刷新页面后继续"))
        } else {
            Ok(())
        }
    }
    pub fn summary(&self) -> Value {
        json!({"id":self.id,"state":self.state,"started":self.started,"deadline":self.deadline,"pausedAt":self.paused_at,"submitted":self.submitted,"hasSheet":self.has_sheet,"paperAnswers":self.reads_paper(),"score":self.score.map(units),"version":self.version})
    }
    pub fn for_teacher(&self) -> Value {
        let mut v = self.summary();
        v["name"] = json!(self.name);
        v["imported"] = json!(self.imported);
        v["scanWarning"] = json!(self.scan_warning);
        v["gradingWarning"] = json!(self.grading_warning);
        v["objective"] = json!(self.objective.map(units));
        v["error"] = json!(self.error);
        v
    }
}
pub async fn exam(c: &mut PgConnection, id: &str) -> Result<Exam> {
    Ok(sqlx::query_as("SELECT * FROM exams WHERE id=$1")
        .bind(id)
        .fetch_one(c)
        .await?)
}
pub async fn attempt(c: &mut PgConnection, id: &str) -> Result<Attempt> {
    Ok(sqlx::query_as("SELECT * FROM attempts WHERE id=$1")
        .bind(id)
        .fetch_one(c)
        .await?)
}
pub async fn mine(c: &mut PgConnection, exam: &str, student: &str) -> Result<Option<Attempt>> {
    Ok(
        sqlx::query_as("SELECT * FROM attempts WHERE exam=$1 AND student=$2")
            .bind(exam)
            .bind(student)
            .fetch_optional(c)
            .await?,
    )
}
pub async fn questions(c: &mut PgConnection, exam: &str) -> Result<Questions> {
    Ok(sqlx::query_scalar::<_, Data<Question>>(
        "SELECT item FROM questions WHERE exam=$1 ORDER BY number",
    )
    .bind(exam)
    .fetch_all(c)
    .await?
    .into_iter()
    .map(|q| q.0)
    .collect())
}
pub async fn set_questions(c: &mut PgConnection, exam: &str, qs: &[Question]) -> Result<()> {
    sqlx::query("DELETE FROM questions WHERE exam=$1")
        .bind(exam)
        .execute(&mut *c)
        .await?;
    for (i, q) in qs.iter().enumerate() {
        sqlx::query("INSERT INTO questions VALUES($1,$2,$3)")
            .bind(exam)
            .bind(i as i64 + 1)
            .bind(Data(q))
            .execute(&mut *c)
            .await?;
    }
    Ok(())
}
pub async fn enqueue(c: &mut PgConnection, exam: &str, target: &str) -> Result<()> {
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO jobs(exam,target,priority) VALUES($1,$2,
        CASE WHEN $1=$2 THEN 10 WHEN EXISTS (SELECT 1 FROM attempts WHERE id=$2 AND imported)
        THEN 20 ELSE 50 END) RETURNING seq",
    )
    .bind(exam)
    .bind(target)
    .fetch_one(&mut *c)
    .await?;
    if exam == target {
        sqlx::query("DELETE FROM parse_jobs WHERE exam=$1")
            .bind(exam)
            .execute(&mut *c)
            .await?;
        sqlx::query("INSERT INTO parse_jobs(job,exam,stage,part_key) VALUES($1,$2,'paper','run')")
            .bind(seq)
            .bind(exam)
            .execute(&mut *c)
            .await?;
        prompts::pin(c, exam).await?;
    }
    Ok(())
}
pub async fn put_pdf(c: &mut PgConnection, exam: &str, slot: &str, pdf: &[u8]) -> Result<()> {
    sqlx::query(
        "INSERT INTO documents VALUES($1,$2,$3) ON CONFLICT(exam,slot) DO UPDATE SET pdf=excluded.pdf",
    )
    .bind(exam)
    .bind(slot)
    .bind(pdf)
    .execute(c)
    .await?;
    Ok(())
}
pub async fn pdf(c: &mut PgConnection, exam: &str, slot: &str) -> Result<Vec<u8>> {
    Ok(
        sqlx::query_scalar("SELECT pdf FROM documents WHERE exam=$1 AND slot=$2")
            .bind(exam)
            .bind(slot)
            .fetch_one(c)
            .await?,
    )
}
