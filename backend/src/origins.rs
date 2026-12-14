//! Printed question labels survive changes to online order. Only an actual
//! objective question can be the destination of an inline paper reference.
use crate::{Result, check, domain::Question};
use std::collections::{BTreeMap, BTreeSet};

pub const PREFIX: &str = "【客观题 ";
pub fn label_ok(label: &str) -> bool {
    !label.is_empty()
        && label.chars().count() <= 40
        && label.chars().all(|c| c.is_ascii_alphanumeric()
            || "第题问小节部份分卷组单元ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ甲乙丙丁戊己庚辛壬癸一二三四五六七八九十百零〇两上下（）()-.．·—–－、:：/ ①②③④⑤⑥⑦⑧⑨⑩０１２３４５６７８９".contains(c))
        && label.chars().any(|c| c.is_ascii_alphanumeric() || "一二三四五六七八九十百ⅠⅡⅢⅣⅤⅥⅦⅧⅨⅩ①②③④⑤⑥⑦⑧⑨⑩０１２３４５６７８９".contains(c))
}

pub fn marker(label: &str) -> String {
    format!("{PREFIX}{label}】")
}

pub fn labels(q: &Question) -> impl Iterator<Item = &str> {
    q.text
        .split(PREFIX)
        .skip(1)
        .map(|s| s.split_once('】').map(|(label, _)| label).unwrap_or(""))
}

pub fn validate(qs: &[Question]) -> Result<()> {
    let mut destinations: BTreeMap<&str, usize> = BTreeMap::new();
    for q in qs {
        if !q.written() && !q.source_no.is_empty() {
            *destinations.entry(&q.source_no).or_default() += 1;
        }
    }
    let mut seen = BTreeSet::new();
    for (i, q) in qs.iter().enumerate() {
        let n = i + 1;
        check(
            q.source_no.is_empty() || label_ok(&q.source_no),
            &format!("第 {n} 题 · 原卷题号请只填写题号及小问编号，如 4(2)"),
        )?;
        check(
            !q.text.contains("[[客观")
                && q.options
                    .iter()
                    .all(|s| !s.contains(PREFIX) && !s.contains("[[客观")),
            &format!("第 {n} 题 · 客观小问标记不完整或位置不正确"),
        )?;
        for label in labels(q) {
            check(
                q.written() && destinations.get(label) == Some(&1) && seen.insert(label),
                &format!(
                    "第 {n} 题 · 请检查客观小问标记，每个标记只能出现一次且必须对应唯一的客观题原卷题号"
                ),
            )?;
        }
    }
    Ok(())
}
