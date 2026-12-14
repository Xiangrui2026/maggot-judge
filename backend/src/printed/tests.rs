use super::*;
use crate::{ai, domain::*};
use serde_json::json;

fn text(pages: &[&str]) -> String {
    let mut out = String::new();
    for (p, page) in pages.iter().enumerate() {
        for (l, line) in page.lines().enumerate() {
            for (w, word) in line.split_whitespace().enumerate() {
                out.push_str(&format!(
                    "5\t{}\t0\t0\t{l}\t{w}\t8.5\t17\t10\t8\t100\t{word}\n",
                    p + 1
                ));
            }
        }
    }
    out
}

fn books() -> (String, String) {
    (
        text(&[
            "第 １ 题\n请在下列选项中找出颜色不同的一项\nA. 红色\n第 1 页，共 2 页",
            "B. 蓝色\n第 2 题\n请说明你如何得出该结论",
        ]),
        text(&[
            "第1题\n请在下列选项中找出颜色不同的一项\nA. 红色\nB. 蓝色\n答案： B。\n第 ２ 题\n请说明你如何得出该结论",
            "答案：未录入答案",
        ]),
    )
}
#[test]
fn paired_headers_follow_two_independent_page_maps_and_hide_solutions() {
    let (p, k) = books();
    let cat = Catalog::detect(&p, &k, (2, 2));
    assert_eq!(cat.sections().len(), 2);
    let a = &cat.sections()[0];
    let b = &cat.sections()[1];
    assert_eq!(a.paper, [1, 2]);
    assert_eq!(a.key, [1]);
    assert_eq!(a.options(), Some(2));
    assert_eq!(b.paper, [2]);
    assert_eq!(b.key, [1, 2]);
    assert!(b.missing());
    let mut qs=ai::parse_questions(json!([
        {"kind":"single","text":"请在下列选项中找出颜色不同的一项","options":["红色","蓝色"],"correct":["B"],"points":2,"page":2},
        {"kind":"written","text":"请说明你如何得出该结论","rubric":"模型的推测","points":5,"page":1}
    ])).unwrap();
    assert!(!a.mismatch(&qs[0]));
    a.verify(1, &mut qs[..1]);
    b.verify(2, &mut qs[1..]);
    assert_eq!(qs[0].page, Some(1));
    assert_eq!(qs[1].page, Some(2));
    assert_eq!(qs[1].source_no, "2");
    assert_eq!(qs[1].key_pages, [1, 2]);
    assert_eq!(qs[1].key_check, Some(KeyCheck::Missing));
    assert!(qs[1].public().get("key_check").is_none());
    assert!(!qs[0].uncertain);
    validate_questions(&qs).unwrap();
    assert!(validate_publication(&qs).is_err());
    qs[1].uncertain = false;
    validate_publication(&qs).unwrap();
    qs[0].correct = vec!["A".into()];
    a.verify(1, &mut qs[..1]);
    assert_eq!(qs[0].key_check, Some(KeyCheck::Conflict));
    assert_eq!(qs[0].correct, ["A"]);
    assert!(validate_publication(&qs).is_err());
    qs[0].text = "计算每一条曲线覆盖的区域面积并比较它们的差值".into();
    assert!(a.mismatch(&qs[0]));
}
#[test]
fn incomplete_or_mismatched_books_preserve_visual_planning() {
    let (p, k) = books();
    for bad in [
        k.replace("颜色不同", "数量最多"),
        k.replace("第1题", "第3题"),
        k.replace("２", "1"),
        k.replace("B.", "C."),
        k.replace("答案：未录入答案", ""),
        String::new(),
    ] {
        assert!(Catalog::detect(&p, &bad, (2, 2)).sections().is_empty());
    }
    assert!(Catalog::detect(&p, &k, (3, 2)).sections().is_empty());
}
#[test]
fn plain_ordinals_do_not_convert_decimal_formulas_to_question_numbers() {
    for (s, n) in [
        ("第 12 题", 12),
        ("**３． 试计算", 3),
        ("5、选择", 5),
        ("2. A sample", 2),
    ] {
        assert_eq!(simple_number(s), Some(n))
    }
    for s in [
        "4.1 小问",
        "1.5 mL",
        "4(a)",
        "2026. 题目",
        "A. X",
        "2HCl",
        "1.（1）",
        "0.1",
    ] {
        assert_eq!(simple_number(s), None)
    }
}
#[test]
fn blank_keys_can_be_saved_while_publication_remains_blocked() {
    let mut qs = ai::parse_questions(json!([
        {"kind":"single","text":"3. 待录入","options":["X","Y"],"points":2,"correct":[]},
        {"kind":"written","text":"第4题","points":3,"rubric":""}
    ]))
    .unwrap();
    assert!(
        qs.iter()
            .all(|q| q.uncertain && q.key_check == Some(KeyCheck::Missing))
    );
    validate_questions(&qs).unwrap();
    assert!(validate_publication(&qs).is_err());
    qs[0].correct = vec!["B".into()];
    qs[1].rubric = "已补充评分规则".into();
    assert!(validate_publication(&qs).is_err());
    qs.iter_mut().for_each(|q| q.uncertain = false);
    validate_publication(&qs).unwrap();
}

#[tokio::test]
async fn aligned_pair_uses_physical_pages_and_keeps_the_key_check_on_resume() {
    use crate::ai::{Analysis, AnalysisInput, DocumentModel, Pages};
    use serde_json::Value;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    struct Model(AtomicUsize);
    #[async_trait::async_trait]
    impl Analysis for Model {
        fn planner(&self) -> Option<&dyn DocumentModel> {
            Some(self)
        }
        async fn analyze(&self, _: AnalysisInput<'_>) -> crate::Result<Questions> {
            panic!("a verified numbered pair always takes the per-topic path")
        }
    }
    #[async_trait::async_trait]
    impl DocumentModel for Model {
        async fn step(
            &self,
            _: &str,
            brief: &str,
            images: &[(&str, &Pages)],
            field: &str,
        ) -> crate::Result<Value> {
            self.0.fetch_add(1, SeqCst);
            if field == "pages" {
                return Ok(json!([{"page":1,"summary":"题目"},{"page":2,"summary":"续页"}]));
            }
            assert_eq!(field, "questions");
            assert!(!brief.contains("未录入答案"));
            let args: Value = serde_json::from_str(brief).unwrap();
            if args["printed"][0]["source_no"] == "1" {
                assert_eq!(images[0].1, &[vec![1], vec![2]]);
                assert_eq!(images[1].1, &[vec![3]]);
                assert_eq!(args["printed"][0]["choices"], 2);
                Ok(
                    json!([{"kind":"single","page":2,"text":"请在下列选项中找出颜色不同的一项",
                    "options":["红色","蓝色"],"correct":["B"],"points":2,"rubric":"已核对"}]),
                )
            } else {
                assert_eq!(images[0].1, &[vec![2]]);
                assert_eq!(images[1].1, &[vec![3], vec![4]]);
                assert_eq!(args["printed"][0]["missing_key"], true);
                Ok(
                    json!([{"kind":"written","page":1,"text":"请说明你如何得出该结论",
                    "points":4,"rubric":"建议给分点","uncertain":false}]),
                )
            }
        }
    }
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES('paired','t','t','{}','analyzing',1,'paper','key')").execute(&pool).await.unwrap();
    let run = crate::agent::Run::isolated(&pool, "paired").await.unwrap();
    let (p, k) = books();
    let model = Model(AtomicUsize::new(0));
    let input = AnalysisInput {
        catalog: &Catalog::detect(&p, &k, (2, 2)),
        paper: &[vec![1], vec![2]],
        key: &[vec![3], vec![4]],
        scoring: "",
        note: "",
        system: "",
        layout: &Default::default(),
    };
    for _ in 0..2 {
        let qs = run.process(&model, input).await.unwrap();
        assert_eq!(qs.len(), 2);
        assert_eq!(qs[0].source_no, "1");
        assert_eq!(qs[0].page, Some(1));
        assert_eq!(qs[1].source_no, "2");
        assert_eq!(qs[1].page, Some(2));
        assert_eq!(qs[1].key_pages, [1, 2]);
        assert_eq!(qs[1].key_check, Some(KeyCheck::Missing));
        assert!(validate_publication(&qs).is_err());
    }
    assert_eq!(model.0.load(SeqCst), 4);
}
