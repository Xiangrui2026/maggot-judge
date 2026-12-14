//! Local, conservative matching of digitally typeset papers and answer books.
//! Poppler's TSV never goes into prompts. Only an independently aligned pair
//! of numbered books can replace model-suggested physical page ranges.
use crate::domain::{KeyCheck, Kind, Question};
use std::collections::BTreeSet;

#[derive(Default)]
pub struct Catalog(Vec<Section>);

#[derive(Default)]
struct Entry {
    pages: Vec<usize>,
    // Short local comparison only. Do not log, serialize, or send to a model.
    prefix: String,
    stem: Vec<char>,
    choices: Vec<char>,
    answer: Option<Answer>,
}

#[derive(PartialEq, Eq)]
enum Answer {
    Missing,
    Choice(char),
    Other,
}

pub struct Section {
    pub paper: Vec<usize>,
    pub key: Vec<usize>,
    stem: BTreeSet<(char, char)>,
    choices: Option<usize>,
    answer: Answer,
}

fn ascii(ch: char) -> char {
    match ch {
        '０'..='９' => (b'0' + (ch as u32 - '０' as u32) as u8) as char,
        '．' => '.',
        '：' => ':',
        _ => ch,
    }
}
fn number(s: &str) -> Option<usize> {
    s.parse::<usize>().ok().filter(|n| (1..=200).contains(n))
}
/// Keep an unambiguous printed prefix if a provider omitted source_no.
/// In particular, a decimal, subquestion or coefficient isn't an ordinal.
pub fn simple_number(s: &str) -> Option<usize> {
    let t = s
        .trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '#' | '*'))
        .chars()
        .take(32)
        .map(ascii)
        .collect::<String>();
    if let Some(tail) = t.strip_prefix('第') {
        let (n, _) = tail.split_once('题')?;
        return number(n.trim());
    }
    let end = t.find(|c: char| !c.is_ascii_digit())?;
    let suffix = t[end..].trim_start();
    let body = suffix.strip_prefix(['.', '、'])?;
    if body.trim().is_empty()
        || body.starts_with(|c: char| {
            c.is_ascii_digit() || c.is_ascii_lowercase() || matches!(c, '（' | '(')
        })
    {
        return None;
    }
    number(&t[..end])
}

fn answer(s: &str) -> Answer {
    let key = s.trim_end_matches(['。', '.', '；', ';']);
    if matches!(
        key,
        "未录入答案"
            | "尚未录入"
            | "未提供"
            | "未提供答案"
            | "未录入"
            | "暂无答案"
            | "暂无"
            | "未填写"
            | "未填写答案"
            | "未设置答案"
            | "待补充"
            | "暂缺"
    ) {
        Answer::Missing
    } else if key.len() == 1 && matches!(key.as_bytes()[0], b'A'..=b'L') {
        Answer::Choice(key.as_bytes()[0] as char)
    } else {
        Answer::Other
    }
}
fn han(ch: char) -> bool {
    ('\u{3400}'..='\u{9fff}').contains(&ch)
}

fn record(entries: &mut Vec<Entry>, page: usize, line: &str) -> Option<()> {
    if let Some(n) = line
        .strip_prefix('第')
        .and_then(|s| s.strip_suffix('题'))
        .and_then(number)
    {
        if n != entries.len() + 1 {
            return None;
        }
        entries.push(Entry {
            pages: vec![page],
            ..Default::default()
        });
        return Some(());
    }
    if entries.is_empty()
        || line.is_empty()
        || (line.starts_with('第')
            && line.contains('页')
            && line.contains('共')
            && line.chars().count() <= 24)
    {
        return Some(());
    }
    let item = entries.last_mut()?;
    if item.pages.last() != Some(&page) {
        item.pages.push(page)
    }
    if let Some(content) = line
        .strip_prefix("答案:")
        .or_else(|| line.strip_prefix("参考答案:"))
    {
        if item.answer.is_some() {
            return None;
        }
        item.answer = Some(answer(content));
    } else if item.answer.is_none() {
        for ch in line.chars() {
            if item.prefix.len() < 128 && ch.is_alphanumeric() {
                item.prefix.push(ch)
            }
        }
        let mut it = line.chars().peekable();
        while let Some(ch) = it.next() {
            if ('A'..='L').contains(&ch) && it.peek() == Some(&'.') {
                if item.choices.len() < 13 {
                    item.choices.push(ch)
                }
            } else if item.choices.is_empty() && item.stem.len() < 180 && han(ch) {
                item.stem.push(ch)
            }
        }
    }
    Some(())
}
fn book(tsv: &str, count: usize) -> Option<Vec<Entry>> {
    let mut entries = vec![];
    let mut line = String::new();
    let mut page = 0;
    let mut previous = None;
    for row in tsv.lines().filter(|r| r.starts_with("5\t")) {
        let mut fields = row.splitn(12, '\t');
        fields.next()?;
        let n = fields.next()?.parse::<usize>().ok()?;
        if n == 0 || n > count || n < page {
            return None;
        }
        let id = (n, fields.next()?, fields.next()?, fields.next()?);
        let first = fields.next()? == "0";
        let word = fields.nth(5)?;
        if first || previous != Some(id) {
            record(&mut entries, page, &line)?;
            line.clear();
            previous = Some(id);
            page = n;
        }
        if word.len() + line.len() > 32_768 {
            return None;
        }
        line.extend(word.chars().filter(|c| !c.is_whitespace()).map(ascii));
    }
    record(&mut entries, page, &line)?;
    let covered: BTreeSet<_> = entries
        .iter()
        .flat_map(|e| e.pages.iter().copied())
        .collect();
    (entries.len() >= 2 && covered.len() == count).then_some(entries)
}

impl Catalog {
    pub fn detect(paper: &str, key: &str, pages: (usize, usize)) -> Self {
        Self::pair(paper, key, pages).unwrap_or_default()
    }
    fn pair(paper: &str, key: &str, pages: (usize, usize)) -> Option<Self> {
        let a = book(paper, pages.0)?;
        let b = book(key, pages.1)?;
        if a.len() != b.len() {
            return None;
        }
        let mut items = Vec::new();
        for (q, k) in a.into_iter().zip(b) {
            if q.answer.is_some()
                || q.prefix.chars().count() < 6
                || !q.prefix.chars().take(24).eq(k.prefix.chars().take(24))
                || q.choices != k.choices
            {
                return None;
            }
            let choices = (q.choices.len() >= 2
                && q.choices
                    .iter()
                    .copied()
                    .eq(('A'..='L').take(q.choices.len())))
            .then_some(q.choices.len());
            // Multiple sets of choices may share a printed heading. Leave
            // their grouping to the visual planner instead of merging them.
            if !q.choices.is_empty() && choices.is_none() {
                return None;
            }
            items.push(Section {
                paper: q.pages,
                key: k.pages,
                choices,
                answer: k.answer?,
                stem: q.stem.windows(2).map(|p| (p[0], p[1])).collect(),
            });
        }
        Some(Self(items))
    }
    pub fn sections(&self) -> &[Section] {
        &self.0
    }
}
impl Section {
    pub fn missing(&self) -> bool {
        self.answer == Answer::Missing
    }
    pub fn options(&self) -> Option<usize> {
        self.choices
    }
    // An extraction pointing at a completely different question should be
    // retried alone before we fall back to a teacher-visible warning.
    pub fn mismatch(&self, q: &Question) -> bool {
        if self.stem.len() < 10 {
            return false;
        }
        let chars = q
            .text
            .chars()
            .filter(|c| han(*c))
            .take(280)
            .collect::<Vec<_>>();
        let body: BTreeSet<_> = chars.windows(2).map(|p| (p[0], p[1])).collect();
        body.len() >= 8
            && body.intersection(&self.stem).count() * 3 < body.len().min(self.stem.len())
    }
    pub fn verify(&self, n: usize, group: &mut [Question]) {
        let single = group.len() == 1;
        for (index, q) in group.iter_mut().enumerate() {
            q.key_pages = self.key.iter().map(|v| *v as u32).collect();
            if index == 0 {
                if !q.source_no.is_empty()
                    && q.source_no != n.to_string()
                    && (simple_number(&q.source_no) != Some(n))
                {
                    warn(
                        q,
                        "模型给出的题号与印刷题号不一致，已按原件定位，请核对内容。",
                    )
                }
                q.source_no = n.to_string();
                q.page = Some(self.paper[0] as u32);
                if self.mismatch(q) {
                    warn(q, "题干与原卷文字差异较大，请核对是否串题。")
                }
                if single && self.choices.is_some_and(|c| c != q.options.len()) {
                    warn(q, "原卷选项数量与提取结果不一致，请核对题型及跨页选项。")
                }
            }
            match self.answer {
                Answer::Missing => q.flag_key(KeyCheck::Missing),
                Answer::Choice(letter)
                    if single
                        && !q.needs_answer()
                        && (q.kind == Kind::Written || q.correct != [letter.to_string()]) =>
                {
                    q.flag_key(KeyCheck::Conflict)
                }
                _ => {}
            }
        }
    }
}
fn warn(q: &mut Question, reason: &str) {
    q.uncertain = true;
    if !q.notice.contains(reason) {
        if !q.notice.is_empty() {
            q.notice.push(' ')
        }
        q.notice.push_str(reason)
    }
}
#[cfg(test)]
mod tests;
