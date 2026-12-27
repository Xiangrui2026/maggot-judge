//! Fixed, synthetic geometry fixtures. Run real Poppler, ink, fusion and edge
//! refinement without calling a model or reading any teacher or student files.
//! The provider proposals below are deliberately imperfect; they are not
//! predictions from a live provider. Evaluate teacher-annotated pairs separately.
use super::*;
use figures::Rect;
use graphics::{Sheet, overlaps, union};
use layout_api::{ElementKind::*, LayoutBox, Source};

struct Case {
    name: &'static str,
    drawing: &'static str,
    proposals: Vec<LayoutBox>,
    expected: Rect,
    merge: bool,
}
fn region(kind: layout_api::ElementKind, rect: Rect, text: &str) -> LayoutBox {
    LayoutBox {
        id: 0,
        page: 1,
        kind,
        rect,
        text: Some(text.to_owned()),
        source: Source::LayoutApi,
        confidence: 0.94,
    }
}

fn samples() -> Vec<Case> {
    let axes = "220 460 m 735 460 l S 490 245 m 490 677 l S";
    let full = [220, 245, 735, 677];
    let mut cases = Vec::new();
    for (edge, name) in ["axis-left", "axis-top", "axis-right", "axis-bottom"]
        .into_iter()
        .enumerate()
    {
        let mut partial = full;
        partial[edge] = if edge < 2 {
            partial[edge] + 54
        } else {
            partial[edge] - 54
        };
        cases.push(Case {
            name,
            drawing: axes,
            expected: full,
            proposals: vec![region(Figure, partial, "")],
            merge: false,
        });
    }
    for (name, drawing, kind, expected) in [
        (
            "ruled-table",
            "160 236 638 270 re S 160 370 m 798 370 l S 450 236 m 450 506 l S",
            Table,
            [160, 236, 798, 506],
        ),
        (
            "diagonal",
            "190 330 m 610 225 l 778 590 l h S",
            Figure,
            [190, 225, 778, 590],
        ),
        (
            "thin-bond",
            "1.2 w 110 410 m 310 235 l 550 410 l 785 235 l S",
            Formula,
            [110, 235, 785, 410],
        ),
        (
            "adjacent-columns",
            "110 213 300 270 re S 426 213 300 270 re S",
            Figure,
            [110, 213, 410, 483],
        ),
        (
            "nearby-text",
            "140 360 640 160 re S 140 530 637 10 re f",
            Table,
            [140, 360, 780, 520],
        ),
    ] {
        cases.push(Case {
            name,
            drawing,
            proposals: vec![region(kind, expected, "")],
            expected,
            merge: false,
        });
    }
    cases.push(Case {
        name: "caption-and-unit",
        drawing: "120 210 500 260 re S 628 320 24 16 re S 240 487 110 22 re S",
        proposals: vec![
            region(Figure, [120, 210, 620, 470], ""),
            region(Text, [628, 320, 652, 336], "kg"),
            region(Caption, [240, 487, 350, 509], "图 1"),
        ],
        expected: [120, 210, 652, 509],
        merge: false,
    });
    cases.push(Case {
        name: "two-piece-reaction",
        drawing: "100 370 201 138 re S 602 370 170 138 re S 340 430 m 550 430 l 520 410 l S",
        proposals: vec![
            region(Figure, [100, 370, 301, 508], ""),
            region(Figure, [602, 370, 772, 508], ""),
        ],
        expected: [100, 370, 772, 508],
        merge: true,
    });
    cases.push(Case {
        name: "local-only-plot",
        drawing: "210 255 m 210 600 l 710 600 l S 210 310 m 285 530 500 580 710 580 c S",
        proposals: vec![],
        expected: [210, 255, 710, 600],
        merge: false,
    });
    cases
}

#[tokio::test]
async fn golden_synthetic_papers_first_pass() {
    let t = Suite::new().await;
    let cases = samples();
    let mut passed = 0;
    let mut missed = 0;
    let mut truncated = 0;
    let mut numbered = 0;
    let mut failures = vec![];
    for (i, c) in cases.iter().enumerate() {
        let n = i + 1;
        let pdf = fixture::document(&format!(
            "BT /F1 14 Tf 40 730 Td ({n}. Read the diagram.) Tj ET\nq .612 0 0 -.792 0 792 cm 0 0 0 RG 2 w {} Q",
            c.drawing
        ));
        let (pages, tsv) = papers::render(&t.s, &pdf).await.unwrap();
        let mut layout = layout::detect(&pages, &tsv).unwrap();
        if printed::simple_number(&layout.draft_text[0]) == Some(n) {
            numbered += 1;
        }
        let vectors = papers::vectors(&t.s, &pdf, 1).await;
        layout.fuse(&c.proposals, &vectors);
        let mut sheet = Sheet::new(&pages[0]).unwrap();
        sheet.avoid(layout.prose.iter().map(|b| b.rect).collect());
        // Emulate keep/merge using provider rank only. No expected rectangle
        // participates in selecting or refining a candidate.
        let preferred = layout.boxes(1).map(|b| b.source).min();
        let mut boxes = layout.boxes(1).filter(|b| Some(b.source) == preferred);
        let selected = boxes.next().and_then(|b| {
            if c.merge {
                boxes.next().map(|other| union(b.rect, other.rect))
            } else {
                Some(b.rect)
            }
        });
        let result = selected.and_then(|r| sheet.refine(r, &[]));
        if let Some(r) = result {
            let cuts = (0..4).any(|e| {
                if e < 2 {
                    r[e] > c.expected[e] + 2
                } else {
                    r[e] + 2 < c.expected[e]
                }
            }) || sheet.pressed(r).contains(&true);
            if cuts {
                truncated += 1;
            }
            if !cuts && overlaps(r, c.expected) >= 0.84 {
                passed += 1;
                continue;
            }
        } else {
            missed += 1;
        }
        eprintln!("{} candidate geometry: {:?}", c.name, layout.candidates);
        failures.push((c.name, selected, result, c.expected));
    }
    let count = cases.len();
    println!(
        "Synthetic, fixed proposals only. First-pass {passed}/{count}, missed {missed}/{count}, clipped {truncated}/{count}, printed numbers {numbered}/{count}"
    );
    assert_eq!(numbered, count);
    assert!(failures.is_empty(), "{failures:?}");
}

#[tokio::test]
async fn numbered_merge_coarse_zoom_and_only_the_rejected_cell_are_reprocessed() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    #[derive(Default)]
    struct Judge {
        assign: AtomicUsize,
        contact: AtomicUsize,
        coarse: AtomicUsize,
        zoom: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl ai::DocumentModel for Judge {
        async fn step(
            &self,
            system: &str,
            brief: &str,
            pics: &[(&str, &ai::Pages)],
            field: &str,
        ) -> Result<Value> {
            let args: Value = serde_json::from_str(brief).unwrap();
            assert!(!brief.contains("rubric") && !brief.contains("correct"));
            assert_eq!(pics.len(), 1);
            assert_eq!(pics[0].1.len(), 1);
            match field {
                "assignments" => {
                    self.assign.fetch_add(1, SeqCst);
                    assert_eq!(args["boxes"].as_array().unwrap().len(), 3);
                    assert!(!brief.contains("rect"));
                    Ok(json!([
                        {"question":1,"slot":"text","boxes":[1,2],"action":"merge","alt":"反应路线"},
                        {"question":2,"slot":"text","boxes":[3],"action":"keep","alt":"示意图"},
                        {"question":3,"slot":"text","boxes":[],"action":"missing","alt":"遗漏的图"}
                    ]))
                }
                "contact" => {
                    self.contact.fetch_add(1, SeqCst);
                    assert_eq!(args["count"], 3);
                    Ok(json!({"ok":[1,3],"bad":[{"id":2,"reason":"右端图例遗漏","fix":"reframe"}]}))
                }
                "rect" if system.contains("粗略") => {
                    self.coarse.fetch_add(1, SeqCst);
                    assert_eq!(args["slot"]["question"], 3);
                    Ok(json!([150, 675, 380, 800]))
                }
                "rect" => {
                    self.zoom.fetch_add(1, SeqCst);
                    assert!(system.contains("局部"));
                    let img = image::load_from_memory(&pics[0].1[0]).unwrap();
                    assert_eq!(img.width().max(img.height()), 1696);
                    match args["slot"]["question"].as_u64().unwrap() {
                        2 => Ok(json!([100, 100, 975, 900])),
                        3 => Ok(json!([100, 100, 900, 900])),
                        _ => panic!("the accepted merge must not be re-framed"),
                    }
                }
                _ => panic!("unexpected model call"),
            }
        }
    }
    let db = pg::open(true).await.unwrap();
    sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES('geometry','t','t','{}','analyzing',1,'p','k')")
        .execute(&db).await.unwrap();
    let run = agent::Run::isolated(&db, "geometry").await.unwrap();
    let judge = Judge::default();
    let mut image = image::RgbImage::from_pixel(1000, 1000, image::Rgb([255; 3]));
    let boxes = [
        [110, 220, 210, 310],
        [300, 220, 390, 310],
        [570, 280, 810, 410],
    ];
    for [x, y, a, b] in boxes
        .into_iter()
        .chain([[825, 330, 836, 355], [150, 675, 380, 800]])
    {
        for j in u32::from(y)..u32::from(b) {
            for i in u32::from(x)..u32::from(a) {
                if i % 23 < 3
                    || i == u32::from(x)
                    || i + 1 == u32::from(a)
                    || j == u32::from(y)
                    || j + 1 == u32::from(b)
                {
                    image.put_pixel(i, j, image::Rgb([0; 3]));
                }
            }
        }
    }
    let mut jpeg = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 94)
        .encode_image(&image)
        .unwrap();
    let mut layout = layout::Layout::default();
    layout.draft_text.push(String::new());
    layout.fuse(&boxes.map(|b| region(Figure, b, "")), &[]);
    let pages = [jpeg];
    for _ in 0..2 {
        let mut qs: Questions = (1..=3)
            .map(|n| {
                serde_json::from_value(json!({
                    "text":format!("第{n}题 如图所示"),"kind":"written","rubric":"原理",
                    "points":3,"page":1,"source_no":n.to_string()
                }))
                .unwrap()
            })
            .collect();
        run.align(
            placement::Task {
                model: &judge,
                pages: &pages,
                layout: &layout,
                note: "",
                force: false,
            },
            &mut qs,
        )
        .await
        .unwrap();
        assert!(
            qs.iter().all(|q| q.figures.len() == 1 && !q.uncertain),
            "{:?}",
            qs.iter()
                .map(|q| (&q.notice, &q.figures))
                .collect::<Vec<_>>()
        );
        assert!(qs[0].figures[0].rect[0] < 110 && qs[0].figures[0].rect[2] > 390);
        assert!(qs[1].figures[0].rect[2] >= 836);
        assert!(overlaps(qs[2].figures[0].rect, [150, 675, 380, 800]) > 0.85);
    }
    assert_eq!(judge.assign.load(SeqCst), 1);
    assert_eq!(judge.coarse.load(SeqCst), 1);
    assert_eq!(judge.zoom.load(SeqCst), 2);
    assert_eq!(judge.contact.load(SeqCst), 1);
}
