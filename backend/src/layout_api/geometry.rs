//! MinerU content lists use the *corrected* page. Middle JSON supplies the
//! transform back to our JPEG and separate caption boxes omitted by the list.
//! https://opendatalab.github.io/MinerU/reference/output_files/
use super::*;
use figures::Rect;

type Matrix = [[f64; 3]; 3];
fn project([l, t, r, b]: [f64; 4], m: &Matrix) -> Option<Rect> {
    if l >= r || t >= b {
        return None;
    }
    let mut bounds = [1_f64, 1., 0., 0.];
    for (x, y) in [(l, t), (l, b), (r, t), (r, b)] {
        let [u, v, w] = m.map(|row| row[0] * x + row[1] * y + row[2]);
        if !w.is_finite() || w <= 1e-6 {
            return None;
        }
        let (u, v) = (u / w, v / w);
        if !u.is_finite() || !v.is_finite() {
            return None;
        }
        bounds[0] = bounds[0].min(u);
        bounds[1] = bounds[1].min(v);
        bounds[2] = bounds[2].max(u);
        bounds[3] = bounds[3].max(v);
    }
    let result = bounds.map(|n| (n.clamp(0., 1.) * 1000.).round() as u16);
    (result[0] < result[2] && result[1] < result[3]).then_some(result)
}

const IDENTITY: Matrix = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];

pub(super) fn supplement(page: u32, doc: Value, out: &mut Vec<LayoutBox>) -> Result<()> {
    let matrix = match doc.pointer("/extensions/mineru_source_transforms") {
        None | Some(Value::Null) => IDENTITY,
        Some(Value::Object(map)) => match map.get("0") {
            None | Some(Value::Null) => IDENTITY,
            Some(m) => serde_json::from_value::<Matrix>(m.clone()).map_err(|_| invalid())?,
        },
        _ => return Err(invalid()),
    };
    if matrix != IDENTITY {
        out.retain_mut(|item| {
            let Some(rect) = project(item.rect.map(|n| f64::from(n) / 1000.), &matrix) else {
                return false;
            };
            item.rect = rect;
            true
        });
    }

    // Only the first page belongs to this single-image upload. The older PDF
    // structure has absolute page units; current middle JSON uses [0,1].
    let legacy = doc.get("pdf_info").is_some();
    let pages = if legacy { "pdf_info" } else { "pages" };
    let Some(source) = doc
        .get(pages)
        .and_then(Value::as_array)
        .and_then(|p| p.first())
    else {
        return Ok(());
    };
    if source
        .get("page_idx")
        .is_some_and(|p| p.as_u64() != Some(0))
    {
        return Err(invalid());
    }
    let (width, height) = if legacy {
        let Some(w) = source["page_size"][0].as_f64().filter(|n| *n > 0.) else {
            return Ok(());
        };
        let Some(h) = source["page_size"][1].as_f64().filter(|n| *n > 0.) else {
            return Ok(());
        };
        (w, h)
    } else {
        (1., 1.)
    };
    let primary = if !legacy {
        "blocks"
    } else if source["preproc_blocks"]
        .as_array()
        .is_some_and(|a| !a.is_empty())
    {
        "preproc_blocks"
    } else {
        "para_blocks"
    };
    let blocks = |key: &str| {
        source
            .get(key)
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
    };
    for block in blocks(primary).chain(blocks("discarded_blocks")) {
        let children = block[if legacy { "blocks" } else { "content" }].as_array();
        let grouped = matches!(block["type"].as_str(), Some("image" | "table" | "chart"))
            && children.is_some_and(|a| {
                a.iter().any(|b| {
                    matches!(
                        b["type"].as_str(),
                        Some("image_body" | "table_body" | "chart_body")
                    )
                })
            });
        let parts = if grouped {
            children.map(Vec::as_slice).unwrap_or_default()
        } else {
            std::slice::from_ref(block)
        };
        for part in parts {
            let kind = element_kind(part["type"].as_str());
            let visual = matches!(
                kind,
                ElementKind::Figure | ElementKind::Table | ElementKind::Formula
            );
            if !visual
                && !matches!(
                    kind,
                    ElementKind::Header | ElementKind::Footer | ElementKind::Caption
                )
            {
                continue;
            }
            let Some(bounds) = part
                .get("bbox")
                .filter(|v| v.as_array().is_some_and(|a| a.len() == 4))
            else {
                continue;
            };
            let Ok([l, t, r, b]) = serde_json::from_value::<[f64; 4]>(bounds.clone()) else {
                continue;
            };
            let Some(rect) = project([l / width, t / height, r / width, b / height], &matrix)
            else {
                continue;
            };
            // A list can contain one figure and omit another. Match each body
            // individually, keeping the primary box and its OCR when present.
            if out.iter().any(|p| {
                p.kind == kind
                    && (p.rect == rect || (visual && graphics::overlaps(p.rect, rect) >= 0.6))
            }) {
                continue;
            }
            if out.len() >= 4096 {
                return Err(invalid());
            }
            out.push(LayoutBox {
                id: 0,
                page,
                kind,
                rect,
                confidence: 1.,
                source: Source::LayoutApi,
                text: part
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|s| s.chars().take(2048).collect()),
            });
        }
    }
    Ok(())
}
