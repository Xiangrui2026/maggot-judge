use crate::{Error, Result, check};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Settings {
    pub title: String,
    #[serde(default)]
    pub description: String,
    pub opens: i64,
    pub closes: i64,
    pub minutes: i64,
    pub private: bool,
    #[serde(default)]
    pub invites: Vec<String>,
    pub pause: bool,
    pub leaderboard: bool,
}
pub fn normalized(s: &str) -> String {
    s.trim().to_lowercase()
}
impl Settings {
    pub fn clean(&mut self) -> Result<()> {
        self.title = self.title.trim().into();
        self.description = self.description.trim().into();
        check(
            !self.title.is_empty()
                && self.title.chars().count() <= 100
                && self.description.chars().count() <= 2000,
            "考试名称应为 1–100 字，说明最多 2000 字",
        )?;
        check(
            self.opens > 0
                && self.closes <= 253402300799
                && self.closes > self.opens
                && (1..=1440).contains(&self.minutes),
            "请检查考试时间，时长为 1–1440 分钟",
        )?;
        if !self.private {
            self.invites.clear();
        }
        self.invites = self
            .invites
            .iter()
            .map(|s| normalized(s))
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        check(
            !self.private
                || (!self.invites.is_empty()
                    && self.invites.len() <= 5000
                    && self
                        .invites
                        .iter()
                        .all(|v| v.len() <= 254 && !v.chars().any(char::is_control))),
            "内部考试需要填写名单，最多 5000 人",
        )?;
        Ok(())
    }
    pub fn admits(&self, name: &str, verified_email: Option<&str>) -> bool {
        !self.private
            || self.invites.iter().any(|v| {
                if v.contains('@') {
                    verified_email.is_some_and(|e| normalized(e) == *v)
                } else {
                    normalized(name) == *v
                }
            })
    }
    pub fn public(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap();
        value.as_object_mut().unwrap().remove("invites");
        value
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Single,
    Multi,
    Bool,
    Written,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    pub kind: Kind,
    pub text: String,
    #[serde(default)]
    pub options: Vec<String>,
    pub points: f64,
    #[serde(default)]
    pub partial: f64,
    #[serde(default)]
    pub correct: Vec<String>,
    #[serde(default)]
    pub rubric: String,
    #[serde(default)]
    pub page: Option<u32>,
}
pub type Answers = BTreeMap<u32, Vec<String>>;
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Mark {
    pub points: f64,
    pub comment: String,
}
pub type Marks = BTreeMap<u32, Mark>;
pub type Questions = Vec<Question>;

// All persisted totals and comparisons are integer hundredths of a point.
pub fn cents(v: f64) -> i64 {
    (v * 100.0).round() as i64
}
pub fn units(n: i64) -> f64 {
    n as f64 / 100.0
}
fn valid_points(v: f64) -> bool {
    (0.0..=10000.0).contains(&v) && (v - units(cents(v))).abs() < 1e-8
}
impl Question {
    pub fn written(&self) -> bool {
        self.kind == Kind::Written
    }
    pub fn public(&self) -> serde_json::Value {
        serde_json::json!({"kind":self.kind,"text":self.text,"options":self.options,"points":self.points,"partial":self.partial,"page":self.page})
    }
    fn selection(&self, a: &[String]) -> bool {
        !self.written()
            && (self.kind == Kind::Multi || a.len() <= 1)
            && a.iter().collect::<BTreeSet<_>>().len() == a.len()
            && a.iter().all(|s| {
                s.len() == 1 && (b'A'..b'A' + self.options.len() as u8).contains(&s.as_bytes()[0])
            })
    }
    pub fn validate(&self) -> Result<()> {
        check(
            !self.text.trim().is_empty() && self.text.len() <= 30000 && self.rubric.len() <= 30000,
            "题干不能为空，题干和评分说明各限 30000 字节",
        )?;
        check(
            valid_points(self.points)
                && self.points > 0.0
                && valid_points(self.partial)
                && (self.partial == 0.0
                    || (self.kind == Kind::Multi && self.partial < self.points)),
            "分值应为正数，漏选分应小于多选题满分，最多两位小数",
        )?;
        check(
            self.page.is_none_or(|p| (1..=50).contains(&p)),
            "试卷页码超出范围",
        )?;
        if self.written() {
            check(
                self.options.is_empty()
                    && self.correct.is_empty()
                    && !self.rubric.trim().is_empty(),
                "主观题请填写参考答案和评分标准，并清空选项",
            )
        } else {
            check(
                (2..=12).contains(&self.options.len())
                    && self
                        .options
                        .iter()
                        .all(|s| !s.trim().is_empty() && s.len() <= 6000),
                "客观题需要 2–12 个非空选项",
            )?;
            check(
                self.kind != Kind::Bool || self.options == ["正确", "错误"],
                "判断题 A 为正确，B 为错误",
            )?;
            check(
                !self.correct.is_empty() && self.selection(&self.correct),
                "请检查正确答案与题型、选项是否匹配",
            )
        }
    }
    fn award(&self, a: &[String]) -> i64 {
        if a.is_empty() || a.iter().any(|k| !self.correct.contains(k)) {
            0
        } else if a.len() == self.correct.len() {
            cents(self.points)
        } else {
            cents(self.partial)
        }
    }
}
pub fn validate_questions(q: &[Question]) -> Result<()> {
    check((1..=200).contains(&q.len()), "请设置 1–200 道题")?;
    for (i, item) in q.iter().enumerate() {
        item.validate()
            .map_err(|e| Error::bad(format!("第 {} 题 · {}", i + 1, e.1)))?;
    }
    check(
        serde_json::to_vec(q).unwrap().len() <= 1_500_000,
        "试题内容过长，请缩短题干或评分说明",
    )
}
pub fn objective(q: &[Question], answers: &Answers) -> Result<i64> {
    let mut score = 0;
    for (&n, values) in answers {
        let item = q
            .get(n.wrapping_sub(1) as usize)
            .ok_or_else(|| Error::bad("题号有误"))?;
        check(item.selection(values), "选项与题型不匹配")?;
        score += item.award(values);
    }
    Ok(score)
}
pub fn subjective(q: &[Question], marks: &Marks) -> Result<i64> {
    check(
        marks.len() == q.iter().filter(|v| v.written()).count(),
        "请为每道主观题评分",
    )?;
    let mut score = 0;
    for (&n, m) in marks {
        let item = q
            .get(n.wrapping_sub(1) as usize)
            .ok_or_else(|| Error::bad("题号有误"))?;
        check(
            item.written()
                && valid_points(m.points)
                && m.points <= item.points
                && m.comment.len() <= 6000,
            "请检查评分、题号及评语长度",
        )?;
        score += cents(m.points);
    }
    Ok(score)
}
pub fn resumed_deadline(old: i64, paused: i64, now: i64, closes: i64) -> i64 {
    (old + (now - paused).max(0)).min(closes)
}
