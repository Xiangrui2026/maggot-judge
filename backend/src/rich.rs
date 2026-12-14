//! Paragraph boundaries shared by diagram placement and teacher-note extraction.
/// Keep original byte offsets. A rich editor often emits a single HTML line
/// with multiple paragraphs. Tables and display math must stay intact.
pub(crate) fn blocks(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut i = 0;
    let mut table = 0u32;
    let mut display = None;
    while i < s.len() {
        let tail = &s[i..];
        if let Some(close) = display {
            if tail.starts_with(close) {
                i += 2;
                display = None;
            } else {
                i += tail.chars().next().unwrap().len_utf8();
            }
            continue;
        }
        if tail.starts_with("$$") || tail.starts_with("\\[") {
            display = Some(if tail.starts_with("$$") { "$$" } else { "\\]" });
            i += 2;
            continue;
        }
        if tail.starts_with("<table>") || tail.starts_with("<table ") {
            table += 1;
        }
        if tail.starts_with("</table>") {
            table = table.saturating_sub(1);
        }
        if table == 0 {
            let end = if let Some(after) = tail.strip_prefix('\n') {
                // One slot for all consecutive rows of a Markdown table.
                let row = s[start..i].rsplit('\n').next().unwrap_or_default();
                let next = after.split('\n').next().unwrap_or_default();
                if row.contains('|') && next.contains('|') {
                    None
                } else {
                    Some(i + 1)
                }
            } else if tail.starts_with('<') {
                [
                    "</p>", "</h1>", "</h2>", "</h3>", "</h4>", "</table>", "</li>", "<br>",
                    "<br/>", "<br />",
                ]
                .iter()
                .find(|token| tail.starts_with(**token))
                .map(|token| i + token.len())
            } else {
                None
            };
            if let Some(end) = end {
                out.push(&s[start..end]);
                start = end;
                i = end;
                continue;
            }
        }
        i += tail.chars().next().unwrap().len_utf8();
    }
    if start < s.len() {
        out.push(&s[start..])
    }
    out
}
