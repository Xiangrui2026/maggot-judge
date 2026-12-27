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

pub fn gap(a: Rect, b: Rect, axis: usize) -> u16 {
    a[axis]
        .max(b[axis])
        .saturating_sub(a[axis + 2].min(b[axis + 2]))
}
pub fn union(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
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
        && w * h <= 750000
        && w < 30 * h
        && h < 23 * w
        && r[3] > 32
        && r[1] < 970
}
// A single monochrome map permits projection in either direction. Move each
// edge to the nearest white gutter. Prefer going outwards, but never cross a
// large blank gap in search of additional ink.
fn gutter(projection: &[u32], start: usize, sign: isize, pressed: bool, guard: usize) -> usize {
    let span = projection.len();
    let max_shift = (span / if pressed { 12 } else { 33 }).max(4);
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
        if (pressed && inside) || (!inside && start.abs_diff(i) > guard) {
            continue;
        }
        let cost = start.abs_diff(i) * if inside { 3 } else { 1 };
        if cost < best.0 {
            best = (cost, i)
        }
    }
    best.1
}

/// Boundary detector shared by low-resolution proposals and the final
/// high-resolution JPEG source. The callback also covers pixels just outside.
pub(crate) fn edge_strokes(p: [usize; 4], dark: impl Fn(usize, usize) -> bool) -> [bool; 4] {
    std::array::from_fn(|edge| {
        let axis = edge % 2;
        let start = if edge < 2 {
            p[edge]
        } else {
            p[edge].saturating_sub(1)
        };
        let step = if edge < 2 { 1 } else { -1 };
        let mut streak = 0;
        for t in p[1 - axis]..p[3 - axis] {
            let ink = |d: isize| {
                let Some(k) = start.checked_add_signed(d * step) else {
                    return false;
                };
                if axis == 0 { dark(k, t) } else { dark(t, k) }
            };
            if ink(0) || ink(1) {
                streak += 1;
                if streak >= 3 || ink(0) && ink(1) && (ink(-1) || ink(2)) {
                    return true;
                }
            } else {
                streak = 0
            }
        }
        false
    })
}

pub struct Sheet {
    rgb: RgbImage,
    gray: GrayImage,
    prose: Vec<Rect>,
}
impl Sheet {
    pub fn new(raw: &[u8]) -> Result<Self> {
        let decoded = image::load_from_memory_with_format(raw, image::ImageFormat::Jpeg)
            .map_err(|_| Error::bad("解析配图原页失败"))?;
        let gray = decoded.to_luma8();
        let rgb = decoded.into_rgb8();
        Ok(Self {
            rgb,
            gray,
            prose: Vec::new(),
        })
    }
    pub fn avoid(&mut self, prose: Vec<Rect>) {
        self.prose = prose;
    }
    fn guard(&self, r: Rect, edge: usize) -> usize {
        let axis = edge % 2;
        let border = self.pixels(r)[edge];
        self.prose
            .iter()
            .filter(|&&b| gap(r, b, 1 - axis) == 0)
            .filter_map(|&b| {
                let opposite = self.pixels(b)[(edge + 2) % 4];
                if edge < 2 {
                    border.checked_sub(opposite)
                } else {
                    opposite.checked_sub(border)
                }
            })
            .min()
            .unwrap_or(usize::MAX)
    }
    /// Two outer pixel rows/columns. Detect strokes along the boundary as
    /// well as a thin line passing through it (e.g. a horizontal axis).
    pub fn pressed(&self, r: Rect) -> [bool; 4] {
        if !figures::valid(r) {
            return [true; 4];
        }
        let p = self.pixels(r);
        let (w, h) = (self.gray.width() as usize, self.gray.height() as usize);
        let dark = |x: usize, y: usize| x < w && y < h && self.gray.as_raw()[y * w + x] < 165;
        edge_strokes(p, dark)
    }
    pub fn repair(&self, r: Rect, edge: usize) -> Option<Rect> {
        if edge >= 4 || !useful(r) {
            return None;
        }
        let axis = edge % 2;
        let span = if axis == 0 {
            self.gray.width()
        } else {
            self.gray.height()
        } as usize;
        let guard = self.guard(r, edge);
        let d = (guard.min(span / 12) * 1000 / span).min(35) as u16;
        let mut wider = r;
        wider[edge] = expand(r, d)[edge];
        if wider == r {
            return None;
        }
        // A directional repair may not trim the other three accepted edges.
        // A slightly different white margin alone doesn't resolve a rejection.
        let mut fixed = r;
        fixed[edge] = self.refine(wider, &[])?[edge];
        let old = self.pixels(r);
        let next = self.pixels(fixed);
        let (first, last) = if edge < 2 {
            (next[edge], old[edge])
        } else {
            (old[edge], next[edge])
        };
        if first >= last
            || last - first > guard
            || !useful(fixed)
            || self.pressed(fixed).contains(&true)
        {
            return None;
        }
        let pixels = self.gray.as_raw();
        let width = self.gray.width() as usize;
        let mut ink = 0;
        for t in old[1 - axis]..old[3 - axis] {
            for k in first..last {
                let (x, y) = if axis == 0 { (k, t) } else { (t, k) };
                if pixels[y * width + x] < 170 {
                    ink += 1;
                    if ink >= 3 {
                        return Some(fixed);
                    }
                }
            }
        }
        None
    }
    fn pixels(&self, r: Rect) -> [usize; 4] {
        Self::map_rect(r, self.gray.dimensions())
    }
    fn map_rect(r: Rect, (w, h): (u32, u32)) -> [usize; 4] {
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
        let pressed = self.pressed(r);
        let dy = h / 12 + 8;
        let dx = w / 12 + 8;
        for j in y.saturating_sub(dy)..(bottom + dy).min(h) {
            rows[j] = pixels[j * w + x..j * w + right]
                .iter()
                .filter(|&&v| v < 170)
                .count() as u32;
        }
        let y0 = gutter(&rows, y, -1, pressed[1], self.guard(r, 1));
        let y1 = gutter(&rows, bottom, 1, pressed[3], self.guard(r, 3));
        if y1 <= y0 {
            return None;
        }
        for j in y0..y1 {
            for i in x.saturating_sub(dx)..(right + dx).min(w) {
                if pixels[j * w + i] < 170 {
                    cols[i] += 1
                }
            }
        }
        let x0 = gutter(&cols, x, -1, pressed[0], self.guard(r, 0));
        let x1 = gutter(&cols, right, 1, pressed[2], self.guard(r, 2));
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
        Self::rulers(&self.rgb, boxes, 25)
    }
    fn rulers(rgb: &RgbImage, boxes: &[Rect], tick: usize) -> Result<Vec<u8>> {
        let (w, h) = rgb.dimensions();
        const M: u32 = 48;
        let mut canvas = RgbImage::from_pixel(w + 2 * M, h + 2 * M, Rgb([250, 251, 253]));
        image::imageops::replace(&mut canvas, rgb, i64::from(M), i64::from(M));
        let blue = Rgb([14, 73, 184]);
        for n in (0..=1000).step_by(tick) {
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
            let [x, y, x1, y1] = Self::map_rect(r, (w, h)).map(|u| u as u32 + M);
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
    pub fn zoom(&self, r: Rect) -> Result<(Rect, Vec<u8>)> {
        check(useful(r), "局部精框区域无效")?;
        let dx = ((r[2] - r[0]) * 15 / 100).max(12);
        let dy = ((r[3] - r[1]) * 15 / 100).max(12);
        let region = [
            r[0].saturating_sub(dx),
            r[1].saturating_sub(dy),
            (r[2] + dx).min(1000),
            (r[3] + dy).min(1000),
        ];
        let [l, t, a, b] = self.pixels(region).map(|n| n as u32);
        let crop = image::imageops::crop_imm(&self.rgb, l, t, a - l, b - t);
        let scale = 1600.0 / f64::from((a - l).max(b - t));
        let rgb = image::imageops::resize(
            &*crop,
            ((a - l) as f64 * scale).round().max(1.) as u32,
            ((b - t) as f64 * scale).round().max(1.) as u32,
            image::imageops::FilterType::Triangle,
        );
        Ok((region, Self::rulers(&rgb, &[], 10)?))
    }
    /// Pages of nine numbered cells are sent together in one request. Only
    /// these review copies contain labels or a surrounding border.
    pub fn contact(&self, boxes: &[Rect]) -> Result<Vec<Vec<u8>>> {
        const W: u32 = 576;
        const H: u32 = 512;
        boxes
            .chunks(9)
            .enumerate()
            .map(|(batch, group)| {
                let mut grid =
                    RgbImage::from_pixel(W * 3, H * group.len().div_ceil(3) as u32, Rgb([255; 3]));
                for (i, &r) in group.iter().enumerate() {
                    let [l, t, a, b] = self.pixels(r).map(|n| n as u32);
                    let crop = image::imageops::crop_imm(&self.rgb, l, t, a - l, b - t);
                    let scale = (f64::from(W - 32) / f64::from(a - l))
                        .min(f64::from(H - 52) / f64::from(b - t));
                    let tw = (f64::from(a - l) * scale).round().max(1.) as u32;
                    let th = (f64::from(b - t) * scale).round().max(1.) as u32;
                    let thumb = image::imageops::resize(
                        &*crop,
                        tw,
                        th,
                        image::imageops::FilterType::Triangle,
                    );
                    let (x, y) = (i as u32 % 3 * W, i as u32 / 3 * H);
                    image::imageops::replace(
                        &mut grid,
                        &thumb,
                        (x + (W - tw) / 2).into(),
                        (y + 24 + (H - 24 - th) / 2).into(),
                    );
                    for u in 0..W {
                        grid.put_pixel(x + u, y, Rgb([166, 184, 212]));
                    }
                    for v in 0..H {
                        grid.put_pixel(x, y + v, Rgb([166, 184, 212]));
                    }
                    label(
                        &mut grid,
                        (batch * 9 + i + 1) as u32,
                        x + 10,
                        y + 6,
                        Rgb([12, 58, 176]),
                    );
                }
                encode(&grid)
            })
            .collect()
    }
}
pub fn from_zoom(region: Rect, r: Rect) -> Option<Rect> {
    if !figures::valid(region) || !figures::valid(r) {
        return None;
    }
    let restored = std::array::from_fn(|i| {
        let j = i % 2;
        region[j] + ((u32::from(region[j + 2] - region[j]) * u32::from(r[i]) + 500) / 1000) as u16
    });
    useful(restored).then_some(restored)
}
fn encode(p: &RgbImage) -> Result<Vec<u8>> {
    let mut out = vec![];
    JpegEncoder::new_with_quality(&mut out, 92)
        .encode_image(p)
        .map_err(|_| Error::bad("配图核对预览生成失败"))?;
    Ok(out)
}
pub async fn index_pages(pages: &ai::Pages) -> Result<Vec<Vec<u8>>> {
    let _slot = queue::permit().await;
    let pages = pages.to_vec();
    tokio::task::spawn_blocking(move || {
        pages
            .into_iter()
            .map(|bytes| {
                let Ok(image) =
                    image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg)
                else {
                    return Ok(bytes);
                };
                if image.width().max(image.height()) <= 960 {
                    return Ok(bytes);
                }
                let mut out = vec![];
                JpegEncoder::new_with_quality(&mut out, 72)
                    .encode_image(&image.thumbnail(960, 960))
                    .map_err(|_| Error::bad("页码索引预览生成失败"))?;
                Ok(out)
            })
            .collect()
    })
    .await
    .map_err(|_| Error::unavailable("页码索引预览中断"))?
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
            prose: vec![],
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

    #[test]
    fn thin_strokes_on_all_sides_expand_outward_until_the_first_gutter() {
        let mut page = sheet(1000, 1000);
        // All four strokes extend more than the ordinary 1/33 search radius.
        for n in 151..849 {
            page.gray.put_pixel(n, 500, Luma([0]));
            page.gray.put_pixel(500, n, Luma([0]));
        }
        let c = [210, 210, 790, 790];
        assert_eq!(page.pressed(c), [true; 4]);
        let fixed = page.refine(c, &[]).unwrap();
        assert_eq!(page.pressed(fixed), [false; 4]);
        assert!(fixed[0] < 151 && fixed[1] < 151 && fixed[2] > 849 && fixed[3] > 849);
        // A body-text boundary limits the search, even if a line crosses it.
        page.avoid(vec![[810, 410, 905, 550]]);
        let bounded = page.refine(c, &[]).unwrap();
        assert!(bounded[2] <= 810);
        assert!(page.pressed(bounded)[2]);
        assert!(page.repair(bounded, 2).is_none());
    }

    #[test]
    fn directional_repair_requires_new_ink_and_preserves_the_other_edges() {
        let mut page = sheet(1000, 1000);
        let r = [120, 210, 570, 620];
        for x in 135..550 {
            page.gray.put_pixel(x, 400, Luma([0]));
        }
        assert!(page.repair(r, 2).is_none());
        for y in 335..375 {
            page.gray.put_pixel(591, y, Luma([0]));
        }
        let fixed = page.repair(r, 2).unwrap();
        assert_eq!([fixed[0], fixed[1], fixed[3]], [r[0], r[1], r[3]]);
        assert!(fixed[2] > 591);
        page.avoid(vec![[581, 300, 752, 387]]);
        assert!(page.repair(r, 2).is_none());
    }

    #[test]
    fn final_pixels_recheck_a_thin_cut_and_reused_assets() {
        let mut image = RgbImage::from_pixel(1000, 700, Rgb([255; 3]));
        for x in 20..900 {
            image.put_pixel(x, 354, Rgb([10; 3]));
        }
        let mut qs: domain::Questions = serde_json::from_value(json!([{
            "kind":"written","text":"如图 [[图1]]","points":2,"rubric":"原理",
            "figures":[{"page":1,"rect":[80,400,850,620]}]
        }]))
        .unwrap();
        qs.push(qs[0].clone());
        let assets = figures::materialize(&[encode(&image).unwrap()], &mut qs).unwrap();
        assert_eq!(assets.len(), 1);
        assert!(
            qs.iter()
                .all(|q| q.uncertain && q.notice.contains("高清裁图"))
        );
    }

    #[test]
    fn zoom_reprojects_both_axes_and_contact_batches_after_nine() {
        let page = sheet(800, 1200);
        let (region, image) = page.zoom([100, 200, 500, 700]).unwrap();
        assert_eq!(region, [40, 125, 560, 775]);
        assert_eq!(
            from_zoom(region, [115, 115, 885, 885]),
            Some([100, 200, 500, 700])
        );
        assert!(from_zoom(region, [20, 10, 20, 900]).is_none());
        let preview = image::load_from_memory(&image).unwrap();
        assert_eq!(preview.height(), 1696);
        let cells = page.contact(&[[100, 200, 500, 700]; 10]).unwrap();
        assert_eq!(cells.len(), 2);
        assert_eq!(
            image::load_from_memory(&cells[0]).unwrap().height(),
            3 * 512
        );
        assert_eq!(image::load_from_memory(&cells[1]).unwrap().height(), 512);
    }
}
