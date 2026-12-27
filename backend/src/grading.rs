//! Resumable, application-controlled scan reading and grading. Each model
//! request receives a small slice of one submission, never the list of students.
//! A validated answer or mark is cached before advancing to the next unit.
use super::*;
use ai::{DocumentModel, Pages};
use checkpoint::{Checkpoint, Resumable, Target};
use domain::{Answers, Mark, Marks, Question};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
mod index;
mod marking;

pub struct Run<'a> {
    db: &'a PgPool,
    target: &'a str,
    exam: &'a str,
    job: i64,
}
#[derive(Clone, Deserialize, Serialize, Debug)]
pub(crate) struct Evidence {
    pub number: u32,
    pub page: usize,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    summary: String,
    #[serde(default)]
    uncertain: bool,
    #[serde(default)]
    visual: bool,
}

pub struct Draft {
    pub marks: Marks,
    pub warning: Option<String>,
}
#[derive(Serialize, Deserialize)]
pub(crate) struct Judgement {
    pub mark: Mark,
    pub note: Option<String>,
}
pub struct Scan {
    pub answers: Answers,
    pub warning: Option<String>,
    pub record: Value,
}
fn typed<T: DeserializeOwned>(v: Value, msg: &str) -> Result<T> {
    serde_json::from_value(v).map_err(|_| Error::batch(msg))
}
fn marks_for(qs: &[Question], written: bool) -> Vec<u32> {
    qs.iter()
        .enumerate()
        .filter(|(_, q)| q.written() == written)
        .map(|(i, _)| i as u32 + 1)
        .collect()
}
/// Legacy automatic crops were often headers or text. Keep validated marker
/// numbers stable, and never edit the published question in place.
fn grading_text(q: &Question) -> std::borrow::Cow<'_, str> {
    let mut text = std::borrow::Cow::Borrowed(q.text.as_str());
    for (i, _) in q
        .figures
        .iter()
        .enumerate()
        .filter(|(_, f)| figures::legacy(f))
    {
        text = std::borrow::Cow::Owned(text.replace(&figures::marker(i + 1), ""));
    }
    text
}
fn reference(q: &Question) -> Value {
    // The key and teacher-only review notes have no place in the locating stage.
    json!({"source_no":q.source_no,"title":grading_text(q).chars().take(110).collect::<String>(),"kind":q.kind,"choices":q.options.len()})
}
impl Resumable for Run<'_> {
    fn checkpoint(&self) -> Checkpoint<'_> {
        Checkpoint {
            pool: self.db,
            target: Target::Sheet(self.target),
            job: self.job,
        }
    }
}
impl<'a> Run<'a> {
    pub(crate) fn resume(db: &'a PgPool, exam: &'a str, target: &'a str, job: i64) -> Self {
        Self {
            db,
            exam,
            target,
            job,
        }
    }
    pub async fn start(
        s: &'a PgPool,
        eid: &'a str,
        attempt: &'a str,
        seq: i64,
        qs: &[Question],
        pages: &Pages,
    ) -> Result<Self> {
        let mut digest = Sha256::new();
        digest.update(b"grading-v2-paper-evidence");
        digest.update(serde_json::to_vec(qs).map_err(|_| Error::bad("读取题目失败"))?);
        for p in pages {
            digest.update((p.len() as u64).to_le_bytes());
            digest.update(p);
        }
        let mut tx = db::write_pool(s).await?;
        queue::fence(&mut tx).await?;
        let profiles: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT task,concat_ws('/',profile,p.updated,p.thinking::text)
            FROM tasks LEFT JOIN profiles p ON p.id=profile WHERE task IN ('read','grade','grade_fast','grade_strong') ORDER BY task",
        )
        .fetch_all(&mut *tx)
        .await?;
        for (key, id) in profiles {
            digest.update(key);
            digest.update(id.unwrap_or_default())
        }
        let hash = format!("{:x}", digest.finalize());
        sqlx::query("DELETE FROM grading_runs WHERE attempt=$1 AND fingerprint<>$2")
            .bind(attempt)
            .bind(&hash)
            .execute(&mut *tx)
            .await?;
        sqlx::query("INSERT INTO grading_runs(attempt,fingerprint,job,updated) VALUES($1,$2,$3,$4) ON CONFLICT(attempt) DO UPDATE SET job=excluded.job,updated=excluded.updated")
      .bind(attempt).bind(hash).bind(seq).bind(now()).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(Self {
            db: s,
            target: attempt,
            exam: eid,
            job: seq,
        })
    }
}

impl Run<'_> {
    pub async fn judge_one(
        &self,
        model: &dyn DocumentModel,
        n: u32,
        q: &Question,
        refs: &[Evidence],
        sheet: &Pages,
    ) -> Result<Judgement> {
        check(
            refs.iter().all(|r| {
                r.number == n
                    && (1..=sheet.len()).contains(&r.page)
                    && !sheet[r.page - 1].is_empty()
            }),
            "作答证据对应页缺失",
        )?;
        self.judge(
            model,
            &marking::Item {
                number: n,
                item: q,
                sheet,
                refs,
                index: 0,
                total: 1,
            },
        )
        .await
    }
    pub async fn written(
        &self,
        m: &dyn DocumentModel,
        qs: &[Question],
        sheet: &Pages,
    ) -> Result<Draft> {
        check(!sheet.is_empty(), "答题纸没有可读页面")?;
        let numbers = marks_for(qs, true);
        let locations = self.locate(m, qs, sheet).await?;
        let mut marks = Marks::new();
        let mut warnings = Vec::new();
        let total = numbers.len();
        let outcomes = checkpoint::parallel(
            numbers.into_iter().enumerate().collect(),
            queue::Pool::Grade.size(),
            |(i, n)| {
                let refs = locations.get(&n).map(Vec::as_slice).unwrap_or_default();
                async move {
                    let k = format!("mark-{n}");
                    let result = if let Some(old) = self.load::<Judgement>(&k).await? {
                        old
                    } else {
                        let target = marking::Item {
                            number: n,
                            item: &qs[n as usize - 1],
                            sheet,
                            refs,
                            index: i,
                            total,
                        };
                        let result = self
                            .judge(m, &target)
                            .await
                            .map_err(|e| e.context(&format!("第 {n} 题")))?;
                        self.save(&k, &result).await?;
                        result
                    };
                    Ok((n, result))
                }
            },
        )
        .await?;
        for (n, result) in outcomes {
            warnings.extend(result.note);
            marks.insert(n, result.mark);
        }
        domain::subjective(qs, &marks)?;
        Ok(Draft {
            marks,
            warning: (!warnings.is_empty()).then(|| warnings.join("\n")),
        })
    }
}

#[test]
fn old_crops_do_not_shift_the_markers_of_verified_images() {
    let q: Question = serde_json::from_value(json!({
        "text":"实验 [[图1]] 结果 [[图2]]","kind":"written","points":10,"rubric":"test",
        "figures":[{"alt":"原卷第 1 页插图","page":1,"rect":[2,2,310,640]},
          {"alt":"反应装置","page":1,"rect":[340,100,550,260]}]
    }))
    .unwrap();
    assert_eq!(grading_text(&q), "实验  结果 [[图2]]");
    assert!(!reference(&q).to_string().contains("[[图1]]"));
    assert!(q.text.contains("[[图1]]"));
}
