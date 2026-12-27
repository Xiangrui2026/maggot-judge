use super::*;
use graphics::{gap, overlaps, union, useful};

fn area(r: Rect) -> u32 {
    u32::from(r[2].saturating_sub(r[0])) * u32::from(r[3].saturating_sub(r[1]))
}
fn contains(a: Rect, b: Rect) -> bool {
    area([
        a[0].max(b[0]),
        a[1].max(b[1]),
        a[2].min(b[2]),
        a[3].min(b[3]),
    ]) * 10
        >= area(b) * 9
}

fn attach(candidates: &mut [LayoutBox], label: &LayoutBox, raw: &[Rect]) {
    let caption = label.kind == ElementKind::Caption;
    let r = label.rect;
    if r[3] <= r[1]
        || r[2] <= r[0]
        || r[3] - r[1] > 40
        || r[2] - r[0] > if caption { 450 } else { 85 }
        || !caption
            && !label.text.as_deref().is_some_and(|s| {
                (1..=4).contains(&s.chars().count())
                    && !s.ends_with(['.', '、', '。', '：', '，', ')', '）', '?', '？'])
            })
    {
        return;
    }
    // Measure against immutable boxes so that a row of short words cannot
    // pull an entire line of surrounding prose into a figure.
    let nearest = raw
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| {
            let (x, y) = (gap(b, r, 0), gap(b, r, 1));
            if (caption && (x != 0 || y > 24)) || (!caption && (x > 14 || y > 12 || x + y > 18)) {
                return None;
            }
            let center = (r[0] + r[2]).abs_diff(b[0] + b[2]);
            Some(((x + y, center), i))
        })
        .min();
    if let Some((_, i)) = nearest {
        let expanded = union(candidates[i].rect, r);
        if useful(expanded) {
            candidates[i].rect = expanded;
        }
    }
}

impl Layout {
    pub fn boxes(&self, page: u32) -> impl Iterator<Item = &LayoutBox> {
        self.candidates.iter().filter(move |b| b.page == page)
    }
    pub fn fuse(&mut self, cloud: &[LayoutBox], vectors: &[Region]) {
        self.candidates.clear();
        for page in 1..=self.draft_text.len() as u32 {
            let from_cloud = || cloud.iter().filter(|b| b.page == page);
            let ignore = from_cloud()
                .filter(|b| matches!(b.kind, ElementKind::Header | ElementKind::Footer))
                .map(|b| b.rect)
                .collect::<Vec<_>>();
            let mut items = from_cloud()
                .filter(|b| {
                    matches!(
                        b.kind,
                        ElementKind::Figure | ElementKind::Table | ElementKind::Formula
                    )
                })
                .cloned()
                .collect::<Vec<_>>();
            for (regions, source, confidence) in [
                (self.native.as_slice(), Source::PdfImage, 1.),
                (vectors, Source::PdfVector, 0.9),
                (self.regions.as_slice(), Source::FallbackInk, 0.6),
            ] {
                items.extend(
                    regions
                        .iter()
                        .filter(|r| r.page == page)
                        .map(|r| LayoutBox {
                            page,
                            id: 0,
                            rect: r.rect,
                            kind: ElementKind::Figure,
                            source,
                            confidence,
                            text: None,
                        }),
                );
            }
            items.retain(|b| useful(b.rect) && !ignore.iter().any(|&r| contains(r, b.rect)));
            items.sort_by_key(|b| (b.source, std::cmp::Reverse(area(b.rect)), b.rect));
            let mut kept: Vec<LayoutBox> = vec![];
            for b in items {
                if let Some(existing) = kept.iter_mut().find(|c| overlaps(c.rect, b.rect) >= 0.6) {
                    // Ink boxes are deliberately padded and can include parts of
                    // a neighbouring option. Do not inflate a precise boundary.
                    if (b.source <= Source::PdfImage || existing.source == b.source)
                        && useful(union(existing.rect, b.rect))
                    {
                        existing.rect = union(existing.rect, b.rect);
                    }
                    existing.confidence = existing.confidence.max(b.confidence);
                } else if kept.len() < 60
                    && !kept.iter().any(|a| {
                        (a.source < b.source && contains(a.rect, b.rect))
                            || (b.source == Source::FallbackInk && contains(b.rect, a.rect))
                    })
                {
                    kept.push(b);
                }
            }
            // A caption may itself have a vector outline or a connected ink
            // component. It must not win its own nearest-neighbour search.
            let labels = from_cloud()
                .filter(|b| matches!(b.kind, ElementKind::Text | ElementKind::Caption))
                .chain(self.labels.iter().filter(|l| l.page == page))
                .collect::<Vec<_>>();
            kept.retain(|b| {
                b.source <= Source::PdfImage
                    || !labels.iter().any(|label| {
                        contains(label.rect, b.rect)
                            || (contains(b.rect, label.rect)
                                && area(b.rect) <= area(label.rect).saturating_mul(2))
                            || overlaps(b.rect, label.rect) >= 0.55
                    })
            });
            let raw = kept.iter().map(|b| b.rect).collect::<Vec<_>>();
            for label in labels {
                if !ignore.iter().any(|&r| contains(r, label.rect)) {
                    attach(&mut kept, label, &raw);
                }
            }
            // Only impose column order if a real central gutter separates
            // both groups. A full-width table restores ordinary row order.
            let columns = kept.iter().all(|c| c.rect[2] <= 505 || c.rect[0] >= 495)
                && kept.iter().any(|c| c.rect[2] <= 505)
                && kept.iter().any(|c| c.rect[0] >= 495);
            kept.sort_by_key(|c| {
                (
                    columns && c.rect[0] >= 495,
                    c.rect[1],
                    c.rect[0],
                    c.rect[3],
                    c.rect[2],
                )
            });
            for (i, b) in kept.iter_mut().enumerate() {
                b.id = i + 1;
            }
            self.candidates.extend(kept);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn item(kind: ElementKind, rect: Rect, text: &str) -> LayoutBox {
        LayoutBox {
            kind,
            rect,
            text: Some(text.into()),
            page: 1,
            id: 0,
            source: Source::LayoutApi,
            confidence: 0.91,
        }
    }
    #[test]
    fn keeps_axis_and_caption_without_scans_headers_or_glued_ink() {
        use ElementKind::*;
        let cloud = [
            item(Figure, [101, 310, 311, 500], ""),
            item(Figure, [700, 105, 820, 320], ""),
            item(Header, [0, 0, 1000, 90], ""),
            item(Figure, [720, 20, 900, 77], ""),
            item(Text, [91, 504, 101, 518], "O"),
            item(Text, [320, 400, 330, 420], "x"),
            item(Text, [338, 400, 348, 420], "y"),
            item(Text, [91, 307, 154, 320], "很长的正文行"),
            item(Caption, [140, 515, 250, 535], "图1"),
            item(Table, figures::WHOLE, ""),
            item(Figure, [5, 900, 996, 902], ""),
        ];
        let mut layout = Layout {
            draft_text: vec![String::new()],
            native: vec![Region {
                page: 1,
                rect: [98, 310, 310, 500],
            }],
            regions: vec![Region {
                page: 1,
                rect: [80, 100, 840, 520],
            }],
            ..Default::default()
        };
        layout.fuse(
            &cloud,
            &[Region {
                page: 1,
                rect: [139, 514, 251, 536],
            }],
        );
        assert_eq!(layout.candidates.len(), 2);
        let b = &layout.candidates[0];
        assert_eq!(b.source, Source::LayoutApi);
        assert_eq!(b.rect, [91, 310, 330, 535]);
        assert_eq!(b.id, 1);
        assert_eq!(layout.candidates[1].id, 2);
    }
}
