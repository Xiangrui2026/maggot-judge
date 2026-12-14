//! Expand a source task after (not during) page matching. The teacher's
//! original total is apportioned once, in cents, even across a batch restart.
use super::*;
use crate::origins;

pub(crate) fn parse(input: Value) -> Result<Vec<Questions>> {
    let Value::Array(mut items) = input else {
        return Err(Error::bad(
            "模型没有返回题目列表，请检查解析提示词与模型的 JSON 支持",
        ));
    };
    check(
        !items.is_empty() && items.len() <= 200,
        "本卷没有识别到题目，或超过 200 题。请核对材料和页码。",
    )?;
    let mut children = Vec::new();
    let mut len = items.len();
    for item in &mut items {
        let raw = item.as_object_mut().and_then(|o| o.remove("embedded"));
        let list = match raw {
            Some(Value::Array(parts)) => parts,
            None | Some(Value::Null) => vec![],
            _ => return Err(Error::bad("混合题的客观小问必须按顺序列出")),
        };
        len += list.len();
        check(len <= 200, "拆分客观小问后超过 200 题，请分卷处理")?;
        children.push(list);
    }
    let qs = parse_plain(Value::Array(items))?;
    qs.into_iter()
        .zip(children)
        .enumerate()
        .map(|(i, (mut q, raw))| {
            if q.source_no.is_empty()
                && let Some(label) = crate::printed::simple_number(&q.text)
            {
                q.source_no = label.to_string();
            }
            if raw.is_empty() {
                return Ok(vec![q]);
            }
            group(q, raw).map_err(|e| e.context(&format!("混合题第 {} 项", i + 1)))
        })
        .collect()
}

fn group(mut q: Question, raw: Vec<Value>) -> Result<Questions> {
    check(
        q.written()
            && raw.iter().all(|v| {
                v.get("embedded")
                    .is_none_or(|a| a.is_null() || a.as_array().is_some_and(Vec::is_empty))
            }),
        "只允许在主观大题里拆分一层客观小问",
    )?;
    let mut parts = parse_plain(Value::Array(raw))?;
    let mut left = cents(q.points);
    let mut last = 0;
    for (i, part) in parts.iter_mut().enumerate() {
        let n = i + 1;
        check(
            !part.written() && origins::label_ok(&part.source_no),
            &format!("第 {n} 个小问必须是客观题并含完整原卷题号，如 4(2)"),
        )?;
        let tag = format!("[[客观{n}]]");
        let Some(pos) = q
            .text
            .find(&tag)
            .filter(|&pos| pos >= last && q.text.matches(&tag).count() == 1)
        else {
            return Err(Error::bad(format!(
                "第 {n} 个客观小问的原位标记遗漏、错序或重复，请在本卷提示中说明小问位置"
            )));
        };
        let label = origins::marker(&part.source_no);
        q.text.replace_range(pos..pos + tag.len(), &label);
        last = pos + label.len();
        left -= cents(part.points);
        part.page = part.page.or(q.page);
    }
    check(
        left > 0,
        "扣除客观小问后没有主观题分值。请写明大题总分和每个小问的分值",
    )?;
    q.points = units(left);
    let mut out = vec![q];
    out.append(&mut parts);
    origins::validate(&out)?;
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Value {
        json!([{
            "source_no":"4", "page":2, "kind":"written","points":8.25,
            "text":"4. 阅读材料\n(1) [[客观1]]\n(2) 写出理由\n(3) [[客观2]]\n(4) 继续计算",
            "rubric":"只看理由和计算", "embedded":[
                {"source_no":"4(1)","kind":"single","text":"选一","options":["x","y"],"points":1.75,"correct":["A"]},
                {"source_no":"4(3)","kind":"multi","text":"选多","options":["x","y","z"],"points":2.4,"partial":1,"correct":["A","C"]}
            ]
        },{"source_no":"5","kind":"bool","points":1,"text":"判断","options":["正确","错误"],"correct":["B"]}])
    }

    #[test]
    fn printed_references_and_scores_survive_reorder_and_roundtrip() {
        let mut qs = parse_questions(source()).unwrap();
        assert_eq!(qs.len(), 4);
        assert_eq!(qs[0].points, 4.1);
        assert_eq!(
            qs[0].text,
            "4. 阅读材料\n(1) 【客观题 4(1)】\n(2) 写出理由\n(3) 【客观题 4(3)】\n(4) 继续计算"
        );
        assert_eq!(qs[1].page, Some(2));
        assert_eq!(qs[2].public()["source_no"], "4(3)");
        assert!(qs[2].public().get("correct").is_none());
        qs.swap(1, 2);
        let qs: Questions = serde_json::from_value(json!(qs)).unwrap();
        validate_questions(&qs).unwrap();
        let a = Answers::from([
            (2, vec!["A".into()]),
            (3, vec!["A".into()]),
            (4, vec!["B".into()]),
        ]);
        assert_eq!(objective(&qs, &a).unwrap(), 375);
        assert_eq!(qs.iter().map(|q| cents(q.points)).sum::<i64>(), 925);
        let mut removed = qs.clone();
        removed.remove(1);
        assert!(validate_questions(&removed).is_err());
    }
    #[test]
    fn ambiguous_anchors_and_overlapping_scores_are_not_published() {
        for (k, v) in [
            ("points", json!(4)),
            ("text", json!("no markers")),
            ("text", json!("[[客观1]] [[客观1]] [[客观2]]")),
            ("text", json!("[[客观2]] [[客观1]]")),
        ] {
            let mut value = source();
            value[0][k] = v;
            assert!(parse_questions(value).is_err())
        }
        for label in ["", "4(1)", "【x】", "4(3)\n"] {
            let mut value = source();
            value[0]["embedded"][1]["source_no"] = json!(label);
            assert_eq!(parse_questions(value).is_ok(), label == "4(3)\n")
        }
    }
}
