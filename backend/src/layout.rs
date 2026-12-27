//! Keep the actual source pixels even when a model transcribes only the words.
//! Keep PDF words separately when masking ink. Short labels and captions are
//! reattached to the nearest drawing after merging the independent detectors.
use super::*;
use domain::Question;
use figures::{Rect, WHOLE, marker};
use layout_api::{ElementKind, LayoutBox, Source};
use serde::Serialize;
mod fusion;

#[derive(Debug, Serialize, Default)]
pub struct Layout {
    #[serde(skip)]
    pub regions: Vec<Region>,
    #[serde(skip)]
    pub native: Vec<Region>,
    pub scans: Vec<u32>,
    pub candidates: Vec<LayoutBox>,
    #[serde(skip)]
    labels: Vec<LayoutBox>,
    #[serde(skip)]
    pub prose: Vec<Region>,
    #[serde(skip)]
    pub draft_text: Vec<String>,
    #[serde(skip)]
    pub key_text: Vec<String>,
}
#[derive(Clone, Debug, Serialize)]
pub struct Region {
    pub page: u32,
    pub rect: Rect,
}

#[derive(Default)]
struct Text {
    width: f64,
    height: f64,
    words: Vec<([f64; 4], String)>,
    draft: String,
    line: String,
}
fn parse(tsv: &str, count: usize) -> Vec<Text> {
    let mut pages = (0..count).map(|_| Text::default()).collect::<Vec<_>>();
    for line in tsv.lines().skip(1) {
        let fields: Vec<_> = line.splitn(12, '\t').collect();
        if fields.len() < 11 || !matches!(fields[0], "1" | "5") {
            continue;
        }
        let Ok(no) = fields[1].parse::<usize>() else {
            continue;
        };
        let Some(t) = pages.get_mut(no.wrapping_sub(1)) else {
            continue;
        };
        let mut xywh = [0.; 4];
        for (n, item) in xywh.iter_mut().enumerate() {
            *item = fields[n + 6].parse::<f64>().unwrap_or_default();
        }
        if fields[0] == "1" {
            t.width = xywh[2];
            t.height = xywh[3];
        } else if let Some(word) = fields.get(11) {
            let word = word.trim();
            if t.draft.len() < 16000 {
                let id = fields[2..5].join("-");
                if !t.draft.is_empty() {
                    t.draft.push(if id == t.line { ' ' } else { '\n' });
                }
                t.line = id;
                t.draft.extend(word.chars().take(1000));
            }
            t.words.push((xywh, word.chars().take(120).collect()));
        }
    }
    pages
}
pub fn drafts(tsv: &str, count: usize) -> Vec<String> {
    parse(tsv, count).into_iter().map(|t| t.draft).collect()
}
pub fn detect(pages: &[Vec<u8>], tsv: &str) -> Result<Layout> {
    let mut layout = Layout {
        native: graphics::rectangles(tsv),
        ..Default::default()
    };
    for (n, (bytes, text)) in pages.iter().zip(parse(tsv, pages.len())).enumerate() {
        let page = n as u32 + 1;
        let mut image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .map_err(|_| Error::bad("无法读取试卷原页"))?
            .into_luma8();
        let (w, h) = (image.width() as usize, image.height() as usize);
        let pixels = image.as_mut();
        layout.draft_text.push(text.draft);
        let scan = text.width <= 0. || text.height <= 0. || text.words.is_empty();
        if scan && pixels.iter().filter(|x| **x < 170).count() > w * h / 2000 {
            layout.scans.push(page)
        }
        let (rx, ry) = (
            w as f64 / text.width.max(1.),
            h as f64 / text.height.max(1.),
        );
        for ([x, y, dx, dy], word) in text.words {
            if !scan && !word.is_empty() {
                let norm = |n: f64| (n * 1000.).round().clamp(0., 1000.) as u16;
                let rect = [
                    norm(x / text.width),
                    norm(y / text.height),
                    norm((x + dx) / text.width),
                    norm((y + dy) / text.height),
                ];
                let caption = word.starts_with(['图', '表']) && word.chars().count() <= 22;
                if figures::valid(rect) && !caption && word.chars().count() > 4 {
                    layout.prose.push(Region { page, rect });
                } else if rect[0] < rect[2]
                    && rect[1] < rect[3]
                    && (caption || word.chars().count() <= 4)
                {
                    layout.labels.push(LayoutBox {
                        page,
                        id: 0,
                        rect,
                        source: Source::FallbackInk,
                        confidence: 1.,
                        kind: if caption {
                            ElementKind::Caption
                        } else {
                            ElementKind::Text
                        },
                        text: Some(word),
                    });
                }
            }
            let x0 = ((x * rx) as usize).saturating_sub(4).min(w);
            let y0 = ((y * ry) as usize).saturating_sub(4).min(h);
            let x1 = (((x + dx) * rx).ceil() as usize).saturating_add(4).min(w);
            let y1 = (((y + dy) * ry).ceil() as usize).saturating_add(4).min(h);
            if x0 >= x1 {
                continue;
            }
            for row in y0..y1 {
                pixels[row * w + x0..row * w + x1].fill(255);
            }
        }
        let step = (h.max(w) / 160).max(3);
        let (cols, rows) = (w.div_ceil(step), h.div_ceil(step));
        let mut grid = vec![0u32; cols * rows];
        for (i, pixel) in pixels.iter().enumerate() {
            if *pixel < 165 {
                grid[(i / w / step) * cols + i % w / step] += 1
            }
        }
        for seed in 0..grid.len() {
            if grid[seed] < 3 {
                continue;
            }
            let mut pending = vec![seed];
            let (mut x0, mut y0, mut x1, mut y1) = (cols, rows, 0, 0);
            let mut ink = grid[seed];
            grid[seed] = 0;
            while let Some(cell) = pending.pop() {
                let (x, y) = (cell % cols, cell / cols);
                x0 = x0.min(x);
                x1 = x1.max(x + 1);
                y0 = y0.min(y);
                y1 = y1.max(y + 1);
                for row in y.saturating_sub(2)..(y + 3).min(rows) {
                    for col in x.saturating_sub(2)..(x + 3).min(cols) {
                        let j = row * cols + col;
                        if grid[j] >= 3 {
                            pending.push(j);
                            ink += grid[j];
                            grid[j] = 0;
                        }
                    }
                }
            }
            if x1 - x0 < 4
                || y1 - y0 < 3
                || ink < 100
                || scan && (y1 - y0 < 6 || x1 - x0 < 6 || (x1 - x0) > 8 * (y1 - y0))
            {
                continue;
            }
            if x1 - x0 > cols * 9 / 10 && y1 - y0 > rows * 9 / 10 {
                if !layout.scans.contains(&page) {
                    layout.scans.push(page)
                }
                continue;
            }
            let rect = [
                (x0 * 1000 / cols).saturating_sub(12) as u16,
                (y0 * 1000 / rows).saturating_sub(12) as u16,
                (x1 * 1000 / cols + 12).min(1000) as u16,
                (y1 * 1000 / rows + 12).min(1000) as u16,
            ];
            if layout.regions.len() < 400 {
                layout.regions.push(Region { page, rect });
            } else if !layout.scans.contains(&page) {
                layout.scans.push(page)
            }
        }
    }
    layout.fuse(&[], &[]);
    Ok(layout)
}
fn warn(q: &mut Question, why: &str) {
    q.uncertain = true;
    if !q.notice.contains(why) {
        if !q.notice.is_empty() {
            q.notice.push(' ')
        }
        q.notice.push_str(why)
    }
}
// Only use explicit, located markers. A raw connected component is not a
// question illustration. Unknown regions stay in the owner-only source viewer.
pub fn reconcile(qs: &mut [Question], _layout: &Layout, count: usize) -> Result<()> {
    check(
        !qs.is_empty() && qs.len() <= 200,
        "试卷没有有效试题或超过 200 题，请检查原卷并补充解析提示",
    )?;
    for (i, q) in qs.iter_mut().enumerate() {
        if q.page.is_none() && count == 1 {
            q.page = Some(1)
        }
        if q.page.is_none_or(|p| p == 0 || p as usize > count) {
            q.page = None;
            warn(q, "未能确定题干页码，请核对原卷。");
        }
        let raw = std::iter::once(q.text.as_str())
            .chain(q.options.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        let last = raw
            .split("[[图")
            .skip(1)
            .filter_map(|s| s.split_once("]]")?.0.parse::<usize>().ok())
            .max()
            .unwrap_or(0);
        check(
            last.max(q.figures.len()) <= figures::MAX_PER_QUESTION,
            &format!("第 {} 题插图数量或编号超限，单题最多 24 张", i + 1),
        )?;
        let figures = std::mem::take(&mut q.figures);
        for n in 1..=last.max(figures.len()) {
            let tag = marker(n);
            let replacement = if let Some(f) = figures.get(n - 1)
                && f.page > 0
                && (f.page as usize) <= count
                && graphics::useful(f.rect)
                && f.rect != WHOLE
                && raw.contains(&tag)
            {
                let mut f = f.clone();
                f.id.clear();
                f.alt = f.alt.trim().chars().take(120).collect();
                if f.alt.is_empty() {
                    f.alt = format!("插图 {}", q.figures.len() + 1)
                }
                q.figures.push(f);
                marker(q.figures.len())
            } else {
                warn(
                    q,
                    "插图未能同时匹配原页、裁框和题内位置，请对照原件重新框选。",
                );
                String::new()
            };
            if replacement != tag {
                for s in std::iter::once(&mut q.text).chain(q.options.iter_mut()) {
                    if s.contains(&tag) {
                        *s = s.replace(&tag, &replacement);
                        if s.trim().is_empty() {
                            *s = "请对照试题原卷核对此处图形".into()
                        }
                    }
                }
            }
        }
        if q.figures.is_empty() && placement::mentions_picture(q) {
            warn(q, "题目提及图片，未能确认局部图，请对照原件核对。")
        }
        if !q.notice.trim().is_empty() {
            q.uncertain = true
        }
    }
    Ok(())
}
