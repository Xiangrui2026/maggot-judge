//! Geometry only, from our own pdftocairo output. Do not follow links,
//! expand <use> glyphs, or treat paths in defs/clip paths as drawings.
use crate::{figures::Rect, graphics, layout::Region};
use kurbo::{Affine, BezPath, Shape};
use roxmltree::Document;

fn numbers<const N: usize>(s: &str) -> Option<[f64; N]> {
    let mut nums = s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty());
    let mut out = [0.; N];
    for n in &mut out {
        *n = nums.next()?.parse::<f64>().ok().filter(|v| v.is_finite())?;
    }
    nums.next().is_none().then_some(out)
}

fn transform(s: &str) -> Option<Affine> {
    let (kind, args) = s.trim().strip_suffix(')')?.split_once('(')?;
    match kind {
        "matrix" => Some(Affine::new(numbers(args)?)),
        "translate" => {
            let [x, y] = numbers(args)?;
            Some(Affine::translate((x, y)))
        }
        "scale" => {
            if let Some([s]) = numbers(args) {
                return Some(Affine::scale(s));
            }
            let [x, y] = numbers(args)?;
            Some(Affine::scale_non_uniform(x, y))
        }
        _ => None,
    }
}

pub fn regions(svg: &str, page: u32) -> Vec<Region> {
    let Ok(doc) = Document::parse_with_options(
        svg,
        roxmltree::ParsingOptions {
            nodes_limit: 80_000,
            ..Default::default()
        },
    ) else {
        return vec![];
    };
    let Some([left, top, w, h]) = doc.root_element().attribute("viewBox").and_then(numbers) else {
        return vec![];
    };
    if w <= 0. || h <= 0. {
        return vec![];
    }
    let mut clusters: Vec<Rect> = vec![];
    for node in doc
        .descendants()
        .filter(|n| n.has_tag_name("path"))
        .take(16000)
    {
        let Some(d) = node.attribute("d").filter(|d| d.len() <= 256 * 1024) else {
            continue;
        };
        let mut matrix = Affine::IDENTITY;
        let mut visible = true;
        for parent in node.ancestors() {
            if matches!(
                parent.tag_name().name(),
                "defs" | "symbol" | "clipPath" | "mask" | "pattern"
            ) || parent
                .attribute("id")
                .is_some_and(|id| id.starts_with("glyph"))
            {
                visible = false;
                break;
            }
            if let Some(attr) = parent.attribute("transform") {
                let Some(t) = transform(attr) else {
                    visible = false;
                    break;
                };
                matrix = t * matrix;
            }
        }
        if !visible || !matrix.is_finite() {
            continue;
        }
        let Ok(path) = BezPath::from_svg(d) else {
            continue;
        };
        let b = (matrix * path).bounding_box();
        if !b.is_finite() {
            continue;
        }
        let norm = |n: f64| (1000. * n).round().clamp(0., 1000.) as u16;
        let mut r = [
            norm((b.x0 - left) / w),
            norm((b.y0 - top) / h),
            norm((b.x1 - left) / w),
            norm((b.y1 - top) / h),
        ];
        let (width, height) = (r[2] - r[0], r[3] - r[1]);
        // Keep short paths and table rules for clustering, skip page frames.
        if (width < 3 && height < 3)
            || width > 930
            || height > 930
            || (width > 760 && height < 3)
            || width as u32 * height as u32 > 750000
        {
            continue;
        }
        let mut i = 0;
        while i < clusters.len() {
            let c = clusters[i];
            if graphics::gap(r, c, 0) <= 10 && graphics::gap(r, c, 1) <= 8 {
                r = graphics::union(r, clusters.swap_remove(i));
                i = 0;
            } else {
                i += 1;
            }
        }
        if clusters.len() < 1000 {
            clusters.push(r)
        }
    }
    clusters
        .into_iter()
        .filter(|&r| graphics::useful(r))
        .map(|rect| Region { page, rect })
        .collect()
}

#[test]
fn clusters_strokes_and_transforms_without_glyphs() {
    let svg = r#"<svg viewBox="0 0 500 1000">
      <defs><symbol id="glyph1"><path d="M 0 0 L 350 700"/></symbol></defs>
      <g transform="translate(50,100)">
        <path d="M 0 0 L 0 100"/><path d="M 0 100 L 80 100"/>
      </g>
      <path transform="matrix(1,0,0,-1,0,1000)" d="M 300 500 L 350 700 L 320 600 Z"/>
    </svg>"#;
    let boxes = regions(svg, 3);
    assert_eq!(boxes.len(), 2);
    assert_eq!(boxes[0].rect, [100, 100, 260, 200]);
    assert_eq!(boxes[1].rect, [600, 300, 700, 500]);
}
