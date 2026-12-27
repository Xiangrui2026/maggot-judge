//! Locate candidate evidence and recognize bubbles on bounded slices. Scans are
//! untrusted. Unknown options, conflicting readings and omissions require review.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize, Serialize, Debug)]
struct Observation {
    number: u32,
    #[serde(default)]
    page: usize,
    answer: Vec<String>,
    #[serde(default)]
    unclear: bool,
}
const READ: &str = r#"只抄录本批学生答卷原页上实写的最终选项，绝不解题或根据规律猜答案。按给定的在线 number 返回 {"observations":[{"number":1,"page":2,"answer":["A"],"unclear":false}]}。page 必须是 pages 中对应的绝对物理页。优先按 source_no 匹配原卷大题号和小问号，number 是系统序号，不能简单把纸上的题号当作在线序号。检查集中涂卡、手写答案、圈选或勾选、穿插在大题过程中的选择与判断。只有明确看见该题的空栏才给 []，页上没出现的题不返回；有涂改、模糊、多处不一致、无法确认题号时 unclear=true。多选每个字母独立一项。判断题正确或勾为 A，错误或叉为 B。印刷选项和示例不是学生选择。无相关题时 observations 为空数组。不要输出姓名、作答原文或任何个人信息。"#;
const FIND: &str = r#"只定位学生答题纸的作答区域，不评分、不解题，不返回身份信息。按给出的试题序号、标题提示和绝对页码返回 {"evidence":[{"number":1,"page":1,"summary":"小问序号和作答线索","uncertain":false}]}。每题每页一条记录。跨页要覆盖推导、结构式、图、表、续写。没有作答的空白页不返回。不确定题号时仅列合理候选并标 uncertain=true。绝对页码以本次输入为准。"#;
fn merge(qs: &[Question], read: Vec<Observation>) -> Result<Scan> {
    let numbers = marks_for(qs, false);
    let mut grouped: BTreeMap<u32, Vec<Observation>> = BTreeMap::new();
    for mut o in read {
        if !numbers.contains(&o.number) {
            return Err(Error::batch("答卷出现无效题号，请核对答题卡版式"));
        }
        let is_bool = qs[o.number as usize - 1].kind == domain::Kind::Bool;
        for v in &mut o.answer {
            *v = match v.trim() {
                "√" | "✓" | "正确" | "对" if is_bool => "A".into(),
                "×" | "✗" | "错误" | "错" if is_bool => "B".into(),
                s => s.to_ascii_uppercase(),
            }
        }
        o.answer.sort();
        grouped.entry(o.number).or_default().push(o);
    }
    let mut answers = Answers::new();
    let mut flagged = vec![];
    let mut record = json!({});
    for n in numbers {
        let rows = grouped.remove(&n).unwrap_or_default();
        let pages = rows.iter().map(|v| v.page).collect::<BTreeSet<_>>();
        let mut answer = rows.first().map(|v| v.answer.clone()).unwrap_or_default();
        let state = if rows.is_empty() {
            "missing"
        } else if rows.iter().any(|v| v.answer != answer) {
            "conflict"
        } else if rows.iter().any(|v| v.unclear)
            || domain::objective(qs, &Answers::from([(n, answer.clone())])).is_err()
        {
            "unclear"
        } else if answer.is_empty() {
            "blank"
        } else {
            "read"
        };
        if !matches!(state, "read" | "blank") {
            flagged.push(n.to_string());
            answer.clear();
        }
        record[n.to_string()] = json!({"state":state,"pages":pages,"answer":answer});
        answers.insert(n, answer);
    }
    let warning = (!flagged.is_empty()).then(|| {
        format!(
            "第 {} 题识别不清、结果冲突或未定位，已暂留空，请对照答卷确认。",
            flagged.join("、")
        )
    });
    Ok(Scan {
        answers,
        warning,
        record,
    })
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
            if stage == "read-check" {
                prompt["focus"]=json!("上轮未能定位，仅复查所列客观小问。检查页边、手写题号、表格和分散在大题中的选择。无清晰依据请留空，禁止推断。");
            }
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
        self.scan_with_check(m, m, qs, pages).await
    }
    pub async fn scan_with_check(
        &self,
        m: &dyn DocumentModel,
        checker: &dyn DocumentModel,
        qs: &[Question],
        pages: &Pages,
    ) -> Result<Scan> {
        check(!pages.is_empty(), "答题纸没有可读页面")?;
        let objective = marks_for(qs, false);
        let mut remaining = objective.clone();
        let mut entries = Vec::new();
        // Send only the answer-sheet schema, never the question, options,
        // rubric or solution. Search missing items once across all pages.
        for stage in ["read", "read-check"] {
            if remaining.is_empty() {
                break;
            }
            let context=remaining.iter().map(|&n|{
                let q=&qs[n as usize-1];
                json!({"number":n,"source_no":q.source_no,"kind":q.kind,"choices":q.options.len()})
            }).collect::<Vec<_>>();
            let mut results = self
                .index(
                    if stage == "read" { m } else { checker },
                    pages,
                    Index {
                        stage,
                        policy: READ,
                        field: "observations",
                        context: &context,
                    },
                    |v, a, b| {
                        let mut obs: Vec<Observation> = typed(v, "答题卡识别格式有误")?;
                        if obs.len() > 600 {
                            return Err(Error::batch("答卷识别结果过多"));
                        }
                        for o in &mut obs {
                            if a == b && o.page == 0 {
                                o.page = a
                            }
                            if !remaining.contains(&o.number)
                                || !(a..=b).contains(&o.page)
                                || o.answer.len() > 12
                                || o.answer.iter().any(|v| v.len() > 16)
                            {
                                return Err(Error::batch("答题卡识别题号、页码或选项格式错误"));
                            }
                        }
                        Ok(obs)
                    },
                )
                .await?;
            let seen = results.iter().map(|o| o.number).collect::<BTreeSet<_>>();
            remaining.retain(|n| !seen.contains(n));
            entries.append(&mut results);
        }
        merge(qs, entries)
    }
    pub(crate) async fn locate(
        &self,
        m: &dyn DocumentModel,
        qs: &[Question],
        pages: &Pages,
    ) -> Result<BTreeMap<u32, Vec<Evidence>>> {
        self.locate_for(m, qs, pages, None).await
    }
    pub(crate) async fn locate_for(
        &self,
        m: &dyn DocumentModel,
        qs: &[Question],
        pages: &Pages,
        only: Option<u32>,
    ) -> Result<BTreeMap<u32, Vec<Evidence>>> {
        let mut ids = marks_for(qs, true);
        ids.retain(|n| only.is_none_or(|v| v == *n));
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
                            visual: false,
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
                // Keep the page-selection signal when the private hint is
                // discarded after marking. Never rely on a model-set flag.
                r.visual = r.summary.contains(['图', '表', '式', '箭', '构']);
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
