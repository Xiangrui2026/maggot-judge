//! Pixel operations on the teacher's *question paper*. These coordinates are
//! proposals for the visual verifier. No detector output is a student figure.
use super::*;
use figures::Rect;
use image::{GrayImage, Rgb, RgbImage, codecs::jpeg::JpegEncoder};
use layout::Region;

fn attr(line: &str, name: &str) -> Option<f64> {
    let tag = format!(" {name}=\"");
    line.split_once(&tag)?
        .1
        .split('"')
        .next()?
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite())
}
pub fn rectangles(xml: &str) -> Vec<Region> {
    let mut out = vec![];
    let mut page = 0;
    let (mut w, mut h) = (0., 0.);
    for line in xml.lines().map(str::trim_start) {
        if line.starts_with("<page ") {
            page = attr(line, "number").unwrap_or_default() as u32;
            w = attr(line, "width").unwrap_or_default();
            h = attr(line, "height").unwrap_or_default();
        } else if line.starts_with("<image ") && (1..=50).contains(&page) && w > 0. && h > 0. {
            let (Some(x), Some(y), Some(dx), Some(dy)) = (
                attr(line, "left"),
                attr(line, "top"),
                attr(line, "width"),
                attr(line, "height"),
            ) else {
                continue;
            };
            // Exclude scans, page backgrounds, tiny glyphs and tiled strips. Never
            // lose the original pixels: the model still sees the entire page.
            if dx < w * 0.027
                || dy < h * 0.016
                || dx > dy * 14.
                || dy > dx * 14.
                || dx * dy > w * h * 0.75
            {
                continue;
            }
            let norm = |n: f64| (1000. * n).round().clamp(0., 1000.) as u16;
            let rect = [
                norm(x / w),
                norm(y / h),
                norm((x + dx) / w),
                norm((y + dy) / h),
            ];
            if figures::valid(rect) && out.len() < 1000 {
                out.push(Region { page, rect });
            }
        }
    }
    out
}

pub fn overlaps(a: Rect, b: Rect) -> f64 {
    let area =
        |r: Rect| f64::from(r[2].saturating_sub(r[0])) * f64::from(r[3].saturating_sub(r[1]));
    let both = area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]);
    both / (area(a) + area(b) - both).max(1.)
}
fn expand(r: Rect, d: u16) -> Rect {
    [
        r[0].saturating_sub(d),
        r[1].saturating_sub(d),
        (r[2] + d).min(1000),
        (r[3] + d).min(1000),
    ]
}
pub fn useful(r: Rect) -> bool {
    if !figures::valid(r) {
        return false;
    }
    let (w, h) = (u32::from(r[2] - r[0]), u32::from(r[3] - r[1]));
    w >= 14
        && h >= 9
        && w * h >= 440
        && w * h < 720000
        && w < 30 * h
        && h < 23 * w
        && r[3] > 32
        && r[1] < 970
}
// A single monochrome map permits projection in either direction. Move each
// edge to the nearest white gutter. Prefer going outwards, but never cross a
// large blank gap in search of additional ink.
fn gutter(projection: &[u32], start: usize, sign: isize) -> usize {
    let span = projection.len();
    let max_shift = (span / 33).max(4);
    let white = (span / 430).max(2);
    let mut best = (usize::MAX, start);
    for i in start.saturating_sub(max_shift)..=(start + max_shift).min(span) {
        let low = i.saturating_sub(white / 2);
        let high = (low + white).min(span);
        if high <= low {
            continue;
        }
        let blanks = projection[low..high].iter().all(|&n| n == 0);
        if !blanks {
            continue;
        }
        let inside = (i as isize - start as isize) * sign < 0;
        let cost = start.abs_diff(i) * if inside { 3 } else { 1 };
        if cost < best.0 {
            best = (cost, i)
        }
    }
    best.1
}

pub struct Sheet {
    rgb: RgbImage,
    gray: GrayImage,
}
impl Sheet {
    pub fn new(raw: &[u8]) -> Result<Self> {
        let decoded = image::load_from_memory_with_format(raw, image::ImageFormat::Jpeg)
            .map_err(|_| Error::bad("解析配图原页失败"))?;
        let gray = decoded.to_luma8();
        let rgb = decoded.into_rgb8();
        Ok(Self { rgb, gray })
    }
    fn pixels(&self, r: Rect) -> [usize; 4] {
        let (w, h) = self.gray.dimensions();
        let [x, y, a, b] = r.map(u32::from);
        [
            (x * w / 1000) as usize,
            (y * h / 1000) as usize,
            (a * w).div_ceil(1000) as usize,
            (b * h).div_ceil(1000) as usize,
        ]
    }
    // The white gap between a figure and adjacent text can be narrower than
    // the desired margin. Walk just the *new* strips in the same coordinate
    // grid used by the JPEG cropper. A collision puts that edge halfway across
    // the available gap and never erases ink inside the verified content.
    fn padded(&self, content: Rect) -> Rect {
        const MARGIN: u16 = 4;
        let pixels = self.gray.as_raw();
        let width = self.gray.width() as usize;
        let mut out = expand(content, MARGIN);
        let [x, y, right, bottom] = self.pixels(out);
        for (edge, border) in out.iter_mut().enumerate() {
            let mut last = self.pixels(content)[edge];
            for d in 1..=MARGIN {
                let next = self.pixels(expand(content, d))[edge];
                let (a, b) = (last.min(next), last.max(next));
                let clear = if edge % 2 == 0 {
                    (y..bottom).all(|j| {
                        pixels[j * width + a..j * width + b]
                            .iter()
                            .all(|&p| p >= 170)
                    })
                } else {
                    (a..b).all(|j| {
                        pixels[j * width + x..j * width + right]
                            .iter()
                            .all(|&p| p >= 170)
                    })
                };
                if !clear {
                    *border = expand(content, d / 2)[edge];
                    break;
                }
                last = next;
            }
        }
        out
    }
    pub fn refine(&self, coarse: Rect, embedded: &[Rect]) -> Option<Rect> {
        if !useful(coarse) {
            return None;
        }
        let mut r = coarse;
        let best = embedded
            .iter()
            .copied()
            .filter(|b| useful(*b))
            .max_by(|a, b| overlaps(*a, r).total_cmp(&overlaps(*b, r)));
        if let Some(b) = best
            && overlaps(r, b) >= 0.62
        {
            // Preserve any caption the locator deliberately included outside the bitmap.
            r = [
                r[0].min(b[0]),
                r[1].min(b[1]),
                r[2].max(b[2]),
                r[3].max(b[3]),
            ];
        }
        let [x, y, right, bottom] = self.pixels(r);
        let (w, h) = (self.gray.width() as usize, self.gray.height() as usize);
        if right <= x || bottom <= y {
            return None;
        }
        let pixels = self.gray.as_raw();
        let mut rows = vec![0u32; h];
        let mut cols = vec![0u32; w];
        for j in y.saturating_sub(h / 28)..(bottom + h / 28).min(h) {
            rows[j] = pixels[j * w + x..j * w + right]
                .iter()
                .filter(|&&v| v < 170)
                .count() as u32;
        }
        let y0 = gutter(&rows, y, -1);
        let y1 = gutter(&rows, bottom, 1);
        if y1 <= y0 {
            return None;
        }
        for j in y0..y1 {
            for i in x.saturating_sub(w / 28)..(right + w / 28).min(w) {
                if pixels[j * w + i] < 170 {
                    cols[i] += 1
                }
            }
        }
        let x0 = gutter(&cols, x, -1);
        let x1 = gutter(&cols, right, 1);
        if x1 <= x0 {
            return None;
        }
        let (mut l, mut t, mut a, mut b, mut ink) = (x1, y1, x0, y0, 0usize);
        for j in y0..y1 {
            for i in x0..x1 {
                if pixels[j * w + i] < 188 {
                    ink += 1;
                    l = l.min(i);
                    t = t.min(j);
                    a = a.max(i + 1);
                    b = b.max(j + 1);
                }
            }
        }
        let area = (x1 - x0) * (y1 - y0);
        if ink < 30 || ink * 1200 < area || ink * 100 > area * 96 || a <= l || b <= t {
            return None;
        }
        // Avoid removing faint lines, pale photos and labels. Trim only modest excess.
        let xpad = (x1 - x0) / 5;
        let ypad = (y1 - y0) / 5;
        let rect = self.padded([
            (l.min(x0 + xpad) * 1000 / w) as u16,
            (t.min(y0 + ypad) * 1000 / h) as u16,
            (a.max(x1 - xpad) * 1000).div_ceil(w) as u16,
            (b.max(y1 - ypad) * 1000).div_ceil(h) as u16,
        ]);
        useful(rect).then_some(rect)
    }
    // Rulers and boxes exist ONLY on model input copies, never on final crops.
    pub fn guide(&self, boxes: &[Rect]) -> Result<Vec<u8>> {
        let (w, h) = self.rgb.dimensions();
        const M: u32 = 48;
        let mut canvas = RgbImage::from_pixel(w + 2 * M, h + 2 * M, Rgb([250, 251, 253]));
        image::imageops::replace(&mut canvas, &self.rgb, i64::from(M), i64::from(M));
        let blue = Rgb([14, 73, 184]);
        for n in (0..=1000).step_by(25) {
            let x = M + n * w / 1000;
            let y = M + n * h / 1000;
            for d in 0..if n % 100 == 0 { 16 } else { 7 } {
                for u in 0..=1 {
                    canvas.put_pixel(x + u, M - 1 - d, blue);
                    canvas.put_pixel(x + u, h + M + d, blue);
                    canvas.put_pixel(M - 1 - d, y + u, blue);
                    canvas.put_pixel(w + M + d, y + u, blue);
                }
            }
            if n % 100 == 0 {
                label(&mut canvas, n, x - 12, 6, blue);
                label(&mut canvas, n, x - 12, M + h + 22, blue);
                label(&mut canvas, n, 2, y - 7, blue);
                label(&mut canvas, n, M + w + 14, y - 7, blue);
            }
        }
        for (k, &r) in boxes.iter().enumerate() {
            if !figures::valid(r) {
                continue;
            }
            let [x, y, x1, y1] = self.pixels(r).map(|u| u as u32 + M);
            let color = if k % 2 == 0 {
                Rgb([227, 36, 49])
            } else {
                Rgb([0, 132, 124])
            };
            for u in 1..=3 {
                for i in x - 3..=x1 + 3 {
                    canvas.put_pixel(i, y - u, color);
                    canvas.put_pixel(i, y1 + u, color)
                }
                for j in y..=y1 {
                    canvas.put_pixel(x - u, j, color);
                    canvas.put_pixel(x1 + u, j, color)
                }
            }
            for j in y - 23..y - 3 {
                for i in x - 3..x + 23 {
                    canvas.put_pixel(i, j, color)
                }
            }
            label(&mut canvas, k as u32 + 1, x, y - 20, Rgb([255, 255, 255]));
        }
        encode(&canvas)
    }
    pub fn preview(&self, r: Rect) -> Result<Vec<u8>> {
        let [l, t, a, b] = self.pixels(r).map(|n| n as u32);
        let crop = image::imageops::crop_imm(&self.rgb, l, t, a - l, b - t).to_image();
        encode(&crop)
    }
}
fn encode(p: &RgbImage) -> Result<Vec<u8>> {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, 92)
        .encode_image(p)
        .map_err(|_| Error::bad("配图核对预览生成失败"))?;
    Ok(out)
}
fn label(canvas: &mut RgbImage, n: u32, x: u32, y: u32, c: Rgb<u8>) {
    const NUM: [[u8; 5]; 10] = [
        [7, 5, 5, 5, 7],
        [2, 6, 2, 2, 7],
        [7, 1, 7, 4, 7],
        [7, 1, 7, 1, 7],
        [5, 5, 7, 1, 1],
        [7, 4, 7, 1, 7],
        [7, 4, 7, 5, 7],
        [7, 1, 1, 1, 1],
        [7, 5, 7, 5, 7],
        [7, 5, 7, 1, 7],
    ];
    for (k, b) in n.to_string().bytes().enumerate() {
        for (j, row) in NUM[(b - b'0') as usize].iter().enumerate() {
            for i in 0..3 {
                if row & (4 >> i) != 0 {
                    for dx in 0..2 {
                        for dy in 0..3 {
                            let px = x + (8 * k as u32) + 2 * i + dx;
                            let py = y + j as u32 * 3 + dy;
                            if px < canvas.width() && py < canvas.height() {
                                canvas.put_pixel(px, py, c)
                            }
                        }
                    }
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    fn sheet(width: u32, height: u32) -> Sheet {
        Sheet {
            gray: GrayImage::from_pixel(width, height, Luma([255])),
            rgb: RgbImage::new(width, height),
        }
    }
    #[test]
    fn padding_respects_four_neighbours_and_page_edges() {
        let mut page = sheet(1000, 1000);
        let content = [160, 233, 841, 291];
        assert_eq!(page.padded(content), [156, 229, 845, 295]);
        assert_eq!(page.padded([1, 0, 999, 998]), figures::WHOLE);
        for (x, y) in [(157, 244), (370, 229), (841, 256), (350, 292)] {
            page.gray.put_pixel(x, y, Luma([0]));
        }
        assert_eq!(page.padded(content), [159, 231, 841, 292]);
    }

    #[test]
    fn refining_a_wide_table_does_not_pull_in_rows_of_prose() {
        // The rule and the nearest text are less than 4/1000 page height
        // apart. Use a non-square page and the final crop resolution.
        let mut page = sheet(2319, 3000);
        for x in 265..2044 {
            for y in [701, 702, 870, 871] {
                page.gray.put_pixel(x, y, Luma([0]));
            }
            if x % 16 < 5 {
                for y in (669..691).chain(882..905) {
                    page.gray.put_pixel(x, y, Luma([36]));
                }
            }
        }
        let rect = page.refine([113, 232, 883, 292], &[]).unwrap();
        let [left, top, right, bottom] = page.pixels(rect);
        assert!(left < 265 && right > 2044);
        assert!(top > 690 && top < 701, "{rect:?}");
        assert!(bottom > 872 && bottom <= 882, "{rect:?}");
    }
}
