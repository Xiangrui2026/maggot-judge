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
    #[serde(default)]
    pub reports_early: bool,
    #[serde(default)]
    pub rules: String,
    #[serde(default)]
    pub scoring: String,
    #[serde(default)]
    pub parse_note: String,
    #[serde(default)]
    pub precheck: bool,
    #[serde(default)]
    pub maximum: Option<f64>,
}
pub fn normalized(s: &str) -> String {
    s.trim().to_lowercase()
}
impl Settings {
    pub fn clean(&mut self) -> Result<()> {
        self.title = self.title.trim().into();
        self.rules = self.rules.trim().into();
        self.scoring = self.scoring.trim().into();
        self.parse_note = self.parse_note.trim().into();
        check(
            self.parse_note.chars().count() <= 4000 && !self.parse_note.contains('\0'),
            "本卷解析提示限 4000 字",
        )?;
        check(
            self.scoring.chars().count() <= 12000,
            "逐题评分说明最多 12000 字",
        )?;
        if !self.scaled() {
            self.maximum = None
        }
        check(
            self.rules.chars().count() <= 12000
                && (!self.scaled() || self.maximum.is_some_and(|v| valid_points(v) && v > 0.0)),
            "折算规则限 12000 字，并请填写折算后满分（0.01–10000）",
        )?;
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
    pub fn scaled(&self) -> bool {
        !self.rules.trim().is_empty()
    }
    pub fn max(&self, qs: &[Question]) -> f64 {
        self.maximum
            .unwrap_or_else(|| units(qs.iter().map(|q| cents(q.points)).sum()))
    }
    pub fn public(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap();
        value.as_object_mut().unwrap().remove("invites");
        value.as_object_mut().unwrap().remove("rules");
        value.as_object_mut().unwrap().remove("scoring");
        value.as_object_mut().unwrap().remove("parse_note");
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
/// A draft may contain a model suggestion even when the source has no solution.
/// This flag is teacher-only and remains until the teacher verifies the item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyCheck {
    Missing,
    Conflict,
}
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Question {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key_check: Option<KeyCheck>,
    /// Instructions directed at the reviewer, kept out of grade reports.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key_note: String,
    /// Original printed number (including subquestion). Never the answer key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub source_no: String,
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
    /// Teacher-only jump targets. Never part of public questions or student reports.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub key_pages: Vec<u32>,
    #[serde(default)]
    pub uncertain: bool,
    #[serde(default)]
    pub notice: String,
    #[serde(default)]
    pub figures: Vec<crate::figures::Figure>,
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
pub(crate) fn valid_points(v: f64) -> bool {
    (0.0..=10000.0).contains(&v) && (v - units(cents(v))).abs() < 1e-8
}
impl Question {
    pub fn flag_key(&mut self, reason: KeyCheck) {
        self.uncertain = true;
        self.key_check = Some(reason);
    }
    pub fn needs_answer(&self) -> bool {
        if self.written() {
            self.rubric.trim().is_empty()
        } else {
            self.correct.is_empty()
        }
    }
    pub fn written(&self) -> bool {
        self.kind == Kind::Written
    }
    pub fn public(&self) -> serde_json::Value {
        serde_json::json!({"source_no":self.source_no,"kind":self.kind,"text":self.text,"options":self.options,"points":self.points,"partial":self.partial,"page":self.page,"figures":self.figures})
    }
    pub(crate) fn selection(&self, a: &[String]) -> bool {
        !self.written()
            && self.options.len() <= 12
            && (self.kind == Kind::Multi || a.len() <= 1)
            && a.iter().collect::<BTreeSet<_>>().len() == a.len()
            && a.iter().all(|s| {
                s.len() == 1 && (b'A'..b'A' + self.options.len() as u8).contains(&s.as_bytes()[0])
            })
    }
    pub fn validate(&self) -> Result<()> {
        check(self.notice.len() <= 3000, "题目核对说明过长")?;
        check(self.key_note.len() <= 30000, "教师补充说明过长")?;
        check(
            self.key_pages.len() <= 50 && self.key_pages.iter().all(|n| (1..=50).contains(n)),
            "参考答案页码超出范围",
        )?;
        crate::figures::validate(self)?;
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
        let pending = self.uncertain && self.key_check.is_some();
        if self.written() {
            check(
                self.options.is_empty()
                    && self.correct.is_empty()
                    && (pending || !self.rubric.trim().is_empty()),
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
                (pending || !self.correct.is_empty()) && self.selection(&self.correct),
                "请检查正确答案与题型、选项是否匹配",
            )
        }
    }
    pub fn award(&self, a: &[String]) -> i64 {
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
    crate::origins::validate(q)?;
    for (i, item) in q.iter().enumerate() {
        item.validate()
            .map_err(|e| Error::bad(format!("第 {} 题 · {}", i + 1, e.message)))?;
    }
    check(
        serde_json::to_vec(q).unwrap().len() <= 1_500_000,
        "试题内容过长，请缩短题干或评分说明",
    )
}
pub fn validate_publication(qs: &[Question]) -> Result<()> {
    validate_questions(qs)?;
    let pending = qs
        .iter()
        .enumerate()
        .filter(|(_, q)| q.key_check.is_some() && q.uncertain || q.needs_answer())
        .map(|(i, _)| (i + 1).to_string())
        .collect::<Vec<_>>();
    check(
        pending.is_empty(),
        &format!(
            "第 {} 题缺少已核实的答案，请确认选项或评分标准并标为已核对后再发布。",
            pending.join("、")
        ),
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
impl Mark {
    pub fn valid_for(&self, item: &Question) -> bool {
        item.written()
            && valid_points(self.points)
            && self.points <= item.points
            && self.comment.len() <= 6000
    }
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
        check(m.valid_for(item), "请检查评分、题号及评语长度")?;
        score += cents(m.points);
    }
    Ok(score)
}
pub fn resumed_deadline(old: i64, paused: i64, now: i64, closes: i64) -> i64 {
    (old + (now - paused).max(0)).min(closes)
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Component {
    pub label: String,
    pub points: f64,
}
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Calculation {
    pub score: f64,
    pub parts: Vec<Component>,
    pub explanation: String,
}
impl Calculation {
    pub fn validate(&self, cfg: &Settings) -> Result<()> {
        check(
            cfg.scaled()
                && valid_points(self.score)
                && self.score <= cfg.maximum.unwrap_or_default()
                && !self.parts.is_empty()
                && self.parts.len() <= 250
                && !self.explanation.trim().is_empty()
                && self.explanation.len() <= 12000,
            "折算总分超出范围或说明不完整",
        )?;
        check(
            self.parts.iter().all(|p| {
                !p.label.trim().is_empty() && p.label.len() <= 600 && valid_points(p.points.abs())
            }) && self.parts.iter().map(|p| cents(p.points)).sum::<i64>() == cents(self.score),
            "折算明细与总分不一致，请检查规则并重试",
        )
    }
}
// Construct the same deterministic breakdown for review, model input and the student.
pub fn breakdown(
    qs: &[Question],
    answers: &Answers,
    marks: &Marks,
) -> Result<(i64, i64, serde_json::Value)> {
    objective(qs, answers)?;
    let mut obj = 0;
    let mut written = 0;
    let mut rows = vec![];
    check(
        marks.keys().all(|n| *n > 0 && *n as usize <= qs.len()),
        "评语题号无效",
    )?;
    for (i, q) in qs.iter().enumerate() {
        let n = i as u32 + 1;
        let chosen = answers.get(&n).map(Vec::as_slice).unwrap_or_default();
        let mark = marks.get(&n);
        let base = q.award(chosen);
        let pts = match mark {
            Some(m) => {
                check(
                    valid_points(m.points) && m.points <= q.points && m.comment.len() <= 6000,
                    "请检查分值和评语长度",
                )?;
                if !q.written() && cents(m.points) != base {
                    check(!m.comment.trim().is_empty(), "调整客观题得分需填写说明")?
                }
                cents(m.points)
            }
            None if q.written() => return Err(Error::bad(format!("第 {n} 题尚未评分"))),
            None => base,
        };
        if q.written() {
            written += pts
        } else {
            obj += pts
        }
        let comment = mark
            .map(|m| m.comment.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| {
                if q.written() {
                    "未作答或未提供评语。"
                } else {
                    &q.rubric
                }
            });
        let mut row = serde_json::json!({"number":n,"question":q.public(),"answer":chosen,"points":units(pts),"comment":comment});
        if !q.written() {
            row["correct"] = serde_json::json!(q.correct);
            row["machine"] = serde_json::json!(units(base));
        }
        rows.push(row)
    }
    Ok((obj, written, serde_json::Value::Array(rows)))
}
