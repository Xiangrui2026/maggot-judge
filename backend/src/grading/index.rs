//! Locate candidate evidence and recognize bubbles on bounded slices. Scans are
//! untrusted. Unknown options, conflicting readings and omissions require review.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize, Debug)]
struct Observation {
    number: u32,
    answer: Vec<String>,
    #[serde(default)]
    unclear: bool,
}
const READ: &str = r#"只识别这批学生答题纸中实际可见的客观题最终选择。绝不解题。按给定 number 返回 {"observations":[{"number":1,"answer":["A"],"unclear":false}]}。看到明确空白才给 []；有涂改、模糊或题号不明时 unclear=true。完全没有在这些页面出现的题不返回。判断题正确为 A、错误为 B。忽略姓名及个人信息。"#;
const FIND: &str = r#"只定位学生答题纸的作答区域，不评分、不解题，不返回身份信息。按给出的试题序号、标题提示和绝对页码返回 {"evidence":[{"number":1,"page":1,"summary":"小问序号和作答线索","uncertain":false}]}。每题每页一条记录。跨页要覆盖推导、结构式、图、表、续写。没有作答的空白页不返回。不确定题号时仅列合理候选并标 uncertain=true。绝对页码以本次输入为准。"#;
fn merge(qs: &[Question], read: Vec<Observation>) -> Result<Scan> {
    let numbers = marks_for(qs, false);
    let mut answers = Answers::new();
    let mut flagged = BTreeSet::new();
    for mut o in read {
        let n = o.number;
        if !numbers.contains(&n) {
            return Err(Error::batch("答题卡出现无效题号，请核对答题卡版式"));
        }
        o.answer.sort();
        if o.unclear
            || answers.get(&n).is_some_and(|a| a != &o.answer)
            || domain::objective(qs, &Answers::from([(n, o.answer.clone())])).is_err()
        {
            flagged.insert(n);
        }
        answers.insert(n, o.answer);
    }
    for n in numbers {
        if !answers.contains_key(&n) {
            flagged.insert(n);
        }
    }
    for &n in &flagged {
        answers.insert(n, vec![]);
    }
    let warning = (!flagged.is_empty()).then(|| {
        format!(
            "第 {} 题的答题卡识别不清、重复冲突或未定位，已暂留空，请对照答卷确认。",
            flagged
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("、")
        )
    });
    Ok(Scan { answers, warning })
}

impl Run<'_> {
    // Validate every batch and persist its split decision. A restart never sends
    // an oversized parent range or a successful child again.
    async fn index<T, F>(
        &self,
        m: &dyn DocumentModel,
        source: &Pages,
        spec: Index<'_>,
        decode: F,
    ) -> Result<Vec<T>>
    where
        T: Serialize + DeserializeOwned + Send + Sync,
        F: Fn(Value, usize, usize) -> Result<Vec<T>> + Sync,
    {
        let Index {
            stage,
            policy,
            field,
            context,
        } = spec;
        let decode = &decode;
        self.batches(stage, source.len(), 3, |a, b| async move {
            let msg = if a == b {
                format!("答题纸第 {a} 页")
            } else {
                format!("答题纸第 {a}–{b} 页")
            };
            self.progress(stage, &msg, a - 1, source.len()).await?;
            let mut prompt = json!({"pages": (a..=b).collect::<Vec<_>>(), "questions": context});
            if stage == "evidence-check" {
                prompt["focus"] = json!(
                    "只复查未找到的这些题。查找跨页续写、异形编号、页角手写编号和散落的图表。避免把其他题的作答分配给这些题，没有证据就返回空列表。"
                );
            }
            m.step(policy, &prompt.to_string(), &[("学生答题纸", &source[a - 1..b])], field)
                .await
                .and_then(|v| decode(v, a, b))
                .map_err(|e| e.context(&msg))
        }).await
    }
    pub async fn scan(
        &self,
        m: &dyn DocumentModel,
        qs: &[Question],
        pages: &Pages,
    ) -> Result<Scan> {
        check(!pages.is_empty(), "答题纸没有可读页面")?;
        let objective = marks_for(qs, false);
        let context = objective
            .iter()
            .map(|&n| json!({"number":n,"question":reference(&qs[n as usize-1])}))
            .collect::<Vec<_>>();
        let entries = self
            .index(
                m,
                pages,
                Index {
                    stage: "read",
                    policy: READ,
                    field: "observations",
                    context: &context,
                },
                |v, _, _| {
                    let obs: Vec<Observation> = typed(v, "答题卡识别格式有误")?;
                    if obs.len() > 600
                        || obs
                            .iter()
                            .any(|o| !objective.contains(&o.number) || o.answer.len() > 12)
                    {
                        return Err(Error::batch("答题卡识别题号或选项格式错误"));
                    }
                    Ok(obs)
                },
            )
            .await?;
        merge(qs, entries)
    }
    pub(super) async fn locate(
        &self,
        m: &dyn DocumentModel,
        qs: &[Question],
        pages: &Pages,
    ) -> Result<BTreeMap<u32, Vec<Evidence>>> {
        let ids = marks_for(qs, true);
        let mut out = BTreeMap::new();
        if pages.len() <= 2 {
            for n in ids {
                out.insert(
                    n,
                    (1..=pages.len())
                        .map(|page| Evidence {
                            number: n,
                            page,
                            summary: String::new(),
                            uncertain: false,
                        })
                        .collect(),
                );
            }
            return Ok(out);
        }
        // Repeat only for questions the first pass could not place. A missing
        // number is never interpreted as proof of a blank answer.
        let mut subset = ids;
        for stage in ["evidence", "evidence-check"] {
            if subset.is_empty() {
                break;
            }
            let context = subset
                .iter()
                .map(|&n| json!({"number":n,"question":reference(&qs[n as usize-1])}))
                .collect::<Vec<_>>();
            let rows = self
                .index(
                    m,
                    pages,
                    Index {
                        stage,
                        policy: FIND,
                        field: "evidence",
                        context: &context,
                    },
                    |v, a, b| {
                        let rows: Vec<Evidence> = typed(v, "主观题页码匹配格式有误")?;
                        let mut seen = BTreeSet::new();
                        if rows.len() > 600
                            || rows.iter().any(|e| {
                                !subset.contains(&e.number)
                                    || !(a..=b).contains(&e.page)
                                    || e.summary.len() > 1600
                                    || !seen.insert((e.page, e.number))
                            })
                        {
                            return Err(Error::batch("主观题页码不完整或不在当前批次内"));
                        }
                        Ok(rows)
                    },
                )
                .await?;
            for mut r in rows {
                if stage == "evidence-check" {
                    r.uncertain = true;
                }
                out.entry(r.number).or_default().push(r);
            }
            subset.retain(|n| !out.contains_key(n));
        }
        for entries in out.values_mut() {
            entries.sort_by_key(|v| v.page)
        }
        Ok(out)
    }
}
struct Index<'a> {
    stage: &'static str,
    policy: &'static str,
    field: &'static str,
    context: &'a [Value],
}
