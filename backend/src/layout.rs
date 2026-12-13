//! Keep the actual source pixels even when a model transcribes only the words.
//! Mask PDF word boxes, then find connected regions of remaining ink. These
//! hints catch vector drawings as well as photographs. Scans remain page images.
use super::*;
use domain::Question;
use figures::{Figure, Rect, WHOLE, marker};
use serde::Serialize;

#[derive(Debug, Serialize, Default)]
pub struct Layout {
    pub regions: Vec<Region>,
    pub scans: Vec<u32>,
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
    words: Vec<[f64; 4]>,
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
        } else {
            t.words.push(xywh);
        }
    }
    pages
}
pub fn detect(pages: &[Vec<u8>], tsv: &str) -> Result<Layout> {
    let mut layout = Layout::default();
    for (n, (bytes, text)) in pages.iter().zip(parse(tsv, pages.len())).enumerate() {
        let page = n as u32 + 1;
        let mut image = image::load_from_memory_with_format(bytes, image::ImageFormat::Jpeg)
            .map_err(|_| Error::bad("无法读取试卷原页"))?
            .into_luma8();
        let (w, h) = (image.width() as usize, image.height() as usize);
        let pixels = image.as_mut();
        if text.width <= 0. || text.height <= 0. || text.words.is_empty() {
            if pixels.iter().filter(|x| **x < 170).count() > w * h / 2000 {
                layout.scans.push(page)
            }
            continue;
        }
        let (rx, ry) = (w as f64 / text.width, h as f64 / text.height);
        for [x, y, dx, dy] in text.words {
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
            if *pixel < 205 {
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
            if x1 - x0 < 4 || y1 - y0 < 3 || ink < 100 {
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
fn coverage(a: Rect, b: Rect) -> f64 {
    let width = a[2].min(b[2]).saturating_sub(a[0].max(b[0]));
    let height = a[3].min(b[3]).saturating_sub(a[1].max(b[1]));
    let area = f64::from(a[2] - a[0]) * f64::from(a[3] - a[1]);
    f64::from(width) * f64::from(height) / area.max(1.)
}
fn page_figure(page: u32, rect: Rect) -> Figure {
    Figure {
        id: String::new(),
        page,
        rect,
        alt: if rect == WHOLE {
            format!("试题原卷第 {page} 页")
        } else {
            format!("原卷第 {page} 页插图")
        },
    }
}
fn attach(q: &mut Question, f: Figure) {
    let n = q.figures.len() + 1;
    q.text.push_str(&format!("\n{}", marker(n)));
    q.figures.push(f);
}
pub fn reconcile(qs: &mut [Question], layout: &Layout, count: usize) -> Result<()> {
    check(
        !qs.is_empty() && qs.len() <= 200,
        "试卷没有有效试题或超过 200 题，请检查原卷并补充解析提示",
    )?;
    for (i, q) in qs.iter_mut().enumerate() {
        if q.page.is_none() && count == 1 {
            q.page = Some(1)
        }
        if q.page.is_none_or(|n| n == 0 || n as usize > count) {
            q.page = None;
            warn(q, "未能确定题干页码，请核对原卷。");
        }
        let page = q.page.unwrap_or(1);
        let content = std::iter::once(q.text.as_str())
            .chain(q.options.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join("\n");
        let largest = content
            .split("[[图")
            .skip(1)
            .filter_map(|s| s.split_once("]]")?.0.parse::<usize>().ok())
            .max()
            .unwrap_or_default();
        check(
            largest.max(q.figures.len()) <= figures::MAX_PER_QUESTION,
            &format!("第 {} 题插图数量或编号超限，单题最多 24 张", i + 1),
        )?;
        while q.figures.len() < largest {
            q.figures.push(page_figure(page, WHOLE));
            warn(q, "插图定位缺失，已保留整页，请重新框选。");
        }
        let mut missing = false;
        for (k, f) in q.figures.iter_mut().enumerate() {
            f.id.clear();
            if f.page == 0 || f.page as usize > count || !figures::valid(f.rect) {
                *f = page_figure(page, WHOLE);
                missing = true;
            }
            if f.rect == WHOLE {
                missing = true;
            }
            f.alt = f.alt.trim().chars().take(120).collect();
            if f.alt.is_empty() {
                f.alt = format!("插图 {}", k + 1)
            }
            if !content.contains(&marker(k + 1)) {
                q.text.push_str(&format!("\n{}", marker(k + 1)));
                missing = true;
            }
        }
        if missing {
            warn(q, "部分插图的位置不确定，请核对试题和选项。");
        }
        if !q.notice.trim().is_empty() {
            q.uncertain = true
        }
        if q.figures.is_empty()
            && [
                "如图",
                "下图",
                "见图",
                "图示",
                "上图",
                "如下表",
                "下表",
                "如表",
                "见表",
                "装置图",
                "结构简图",
            ]
            .iter()
            .any(|s| content.contains(s))
            && !layout.regions.iter().any(|r| r.page == page)
        {
            attach(q, page_figure(page, WHOLE));
            warn(q, "题目引用了图表，未找到局部图，已附原页，请核对。");
        }
    }
    // Keep a source-page fallback for scans where no reliable text layer exists.
    for &page in &layout.scans {
        if !qs.iter().any(|q| q.figures.iter().any(|f| f.page == page)) {
            let q = closest(qs, page);
            if q.figures.len() < figures::MAX_PER_QUESTION {
                attach(q, page_figure(page, WHOLE))
            }
            warn(
                q,
                "原页为扫描图或缺少文字层，已保存原页，请检查是否需要框选配图。",
            );
        }
    }
    for r in &layout.regions {
        let mut covered = false;
        for f in qs
            .iter_mut()
            .flat_map(|q| &mut q.figures)
            .filter(|f| f.page == r.page)
        {
            let ratio = coverage(r.rect, f.rect);
            let inverse = coverage(f.rect, r.rect);
            if ratio > 0.88 {
                covered = true;
                continue;
            }
            // Extend an almost matching crop so graph axes and labels are retained.
            if ratio > 0.55 && inverse > 0.55 {
                f.rect = [
                    f.rect[0].min(r.rect[0]),
                    f.rect[1].min(r.rect[1]),
                    f.rect[2].max(r.rect[2]),
                    f.rect[3].max(r.rect[3]),
                ];
                covered = true;
            }
        }
        if covered {
            continue;
        }
        let q = closest(qs, r.page);
        if q.figures.len() < figures::MAX_PER_QUESTION {
            attach(q, page_figure(r.page, r.rect));
        }
        warn(
            q,
            "发现未匹配的图表区域，已保留原页，请核对归属或移除多余配图。",
        );
    }
    Ok(())
}
fn closest(qs: &mut [Question], page: u32) -> &mut Question {
    let index = qs
        .iter()
        .position(|q| q.page == Some(page))
        .or_else(|| qs.iter().rposition(|q| q.page.is_some_and(|n| n < page)))
        .unwrap_or(0);
    &mut qs[index]
}
