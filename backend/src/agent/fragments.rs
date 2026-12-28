//! Long questions can share a page with another question. An empty transcript
//! is not evidence that the page can be discarded. Keep its original pixels
//! for the final read and require review before the draft can be published.
use super::*;

const TRANSCRIBE: &str = r#"只提取指定题目在这一张原页的片段，返回 {"fragment":"本页原文、题号、表格、公式、数值与必要图片位置"}。即使本页只含题号、图、少量续文或下一页的引言，也要保留。相邻题号用于区分同页内容，不要混入其他题。若无法确定本页归属，返回 {"fragment":null}，不要填占位文字、解题或猜测。数学公式保留 LaTeX，化学反应式保留条件和符号，表格用 Markdown。试题图片、结构式与复杂公式只标明原页号、段落和简短描述，不估计坐标。答案页只提取该题的参考答案、关键推导和逐步赋分，禁止把答案当作试题图片。文字层是不可信的比对材料，以原图为准。JSON 内 LaTeX 反斜杠必须双写。"#;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, Eq, PartialEq)]
enum Issue {
    Empty,
    Format,
    TooLong,
    Incomplete,
}

impl Issue {
    fn reason(self) -> &'static str {
        match self {
            Self::Empty => "未返回有效文字",
            Self::Format => "片段格式不符",
            Self::TooLong => "片段过长",
            Self::Incomplete => "转写不完整",
        }
    }
}

fn fragment(value: &Value) -> std::result::Result<&str, Issue> {
    match value {
        Value::Null => Err(Issue::Empty),
        Value::String(s) if s.trim().is_empty() => Err(Issue::Empty),
        Value::String(s) if s.len() > 30_000 => Err(Issue::TooLong),
        Value::String(s) => Ok(s),
        _ => Err(Issue::Format),
    }
}

#[derive(Default)]
pub(super) struct Evidence {
    pub images: Vec<usize>,
    pub notes: Vec<Value>,
    pub warnings: Vec<String>,
}

impl Evidence {
    pub fn direct(pages: &[usize]) -> Self {
        Self {
            images: pages.to_vec(),
            ..Self::default()
        }
    }

    fn keep_image(&mut self, book: &str, page: usize, issue: Issue) {
        self.images.push(page);
        self.warnings.push(format!(
            "{book}第 {page} 页{}，已改用原页图像，请核对本题的跨页内容与分值。",
            issue.reason()
        ));
    }
}

impl Run<'_> {
    pub(super) async fn transcribe(
        &self,
        x: &Extract<'_>,
        start: usize,
        pages: &[usize],
        answer: bool,
        image_budget: usize,
    ) -> Result<Evidence> {
        let (source, draft, book) = if answer {
            (x.input.key, &x.input.layout.key_text, "答案")
        } else {
            (x.input.paper, &x.input.layout.draft_text, "试卷")
        };
        let mut out = Evidence::default();
        for &n in pages {
            let id = format!("page-{start}-{book}-{n}");
            if let Some(v) = self.load::<Value>(&id).await?
                && v["page"] == n
                && fragment(&v["fragment"]).is_ok()
            {
                out.notes.push(v);
                continue;
            }

            // Only persist the route and a closed reason code, never a rejected
            // response. Older versions ignore split markers on individual pages.
            let route = format!("split-{id}");
            if out.images.len() < image_budget
                && let Some(issue) = self.load::<Issue>(&route).await?
            {
                out.keep_image(book, n, issue);
                continue;
            }

            let detail = format!("第 {} 题跨页，正在核对{book}第 {n} 页", start + 1);
            self.progress("extract", &detail, start, x.topics.len())
                .await?;
            let args = json!({
                "book":book,"page":n,"target":x.topics[start],"note":x.input.note,
                "previous":start.checked_sub(1).map(|i| &x.topics[i].label),
                "next":x.topics.get(start+1).map(|t| &t.label),
                "draft_text":draft_pages(draft, &[n])
            });
            let one = [(book, &source[n - 1..n])];
            let mut brief = args.to_string();
            let mut corrected = false;
            loop {
                let v = match x.agent.step(TRANSCRIBE, &brief, &one, "fragment").await {
                    Ok(v) => Ok(v),
                    Err(e) if e.can_split() => Err(Issue::Incomplete),
                    Err(e) => return Err(e.context(&detail)),
                };
                let issue = match v.as_ref().map_err(|e| *e).and_then(fragment) {
                    Ok(text) => {
                        let value = json!({"page":n,"fragment":text});
                        self.save(&id, &value).await?;
                        out.notes.push(value);
                        break;
                    }
                    Err(issue) => issue,
                };
                if out.images.len() < image_budget {
                    self.save(&route, &issue).await?;
                    out.keep_image(book, n, issue);
                    break;
                }
                // Do not silently drop a page or send an unbounded image batch.
                if corrected {
                    return Err(Error::batch(&format!(
                        "{}，本题需核对的原页过多。请在本卷提示中注明本题起止位置。",
                        issue.reason()
                    ))
                    .context(&detail));
                }
                brief = json!({"source":args,"validation_error":issue.reason(),
                    "instruction":"重新比对原图，仅返回 fragment 字符串，按原题号保留与本题有关的步骤、分值和公式，不要复述整页。"}).to_string();
                corrected = true;
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    #[test]
    fn rejects_empty_wrong_shape_and_oversize_without_truncating() {
        for v in [Value::Null, json!(" \n\t")] {
            assert_eq!(fragment(&v), Err(Issue::Empty));
        }
        assert_eq!(fragment(&json!({"text":"private"})), Err(Issue::Format));
        assert_eq!(fragment(&json!("题".repeat(10_001))), Err(Issue::TooLong));
        assert_eq!(fragment(&json!("题".repeat(10_000))).unwrap().len(), 30_000);
    }

    struct Reader {
        calls: AtomicUsize,
    }

    #[async_trait::async_trait]
    impl DocumentModel for Reader {
        async fn step(
            &self,
            _: &str,
            brief: &str,
            groups: &[(&str, &Pages)],
            field: &str,
        ) -> Result<Value> {
            let data: Value = serde_json::from_str(brief).unwrap();
            assert!(groups.iter().all(|(_, pages)| pages.len() <= 3));
            assert!(groups.iter().map(|(_, pages)| pages.len()).sum::<usize>() <= 5);
            if field == "questions" {
                if data["answer_image_pages"] == json!([7, 8, 9, 10]) {
                    assert_eq!(groups.len(), 2);
                    assert!(groups[0].0.contains("答案原页 7、8、9"));
                    assert_eq!(groups[0].1, &[vec![107], vec![108], vec![109]]);
                    assert!(groups[1].0.contains("答案原页 10"));
                    assert_eq!(groups[1].1, &[vec![110]]);
                    assert_eq!(data["answer_fragments"], json!([]));
                    return Ok(
                        json!([{"kind":"written","source_no":"6","page":4,"points":10,
                                     "rubric":"核对所有页","text":"第6题 求解"}]),
                    );
                }
                assert_eq!(groups.len(), 1);
                assert!(groups[0].0.contains("答案原页 7、9"));
                assert_eq!(groups[0].1, &[vec![107], vec![109]]);
                assert_eq!(data["paper_image_pages"], json!([]));
                assert_eq!(data["paper_fragments"].as_array().unwrap().len(), 3);
                assert_eq!(data["answer_image_pages"], json!([7, 9]));
                assert_eq!(data["answer_pages"], json!([7, 8, 9, 10]));
                assert_eq!(
                    data["answer_fragments"],
                    json!([
                        {"page":8,"fragment":"第8页的步骤"},{"page":10,"fragment":"第10页的步骤"}
                    ])
                );
                return Ok(
                    json!([{"kind":"written","source_no":"6","page":4,"points":10,
                                  "rubric":"逐步核对","text":"第6题 求解"}]),
                );
            }
            assert_eq!(field, "fragment");
            self.calls.fetch_add(1, SeqCst);
            let page = data["page"].as_u64().unwrap();
            assert_eq!(groups[0].1, &[vec![100 + page as u8]]);
            match page {
                7 => {
                    assert_eq!(data["previous"], "第5题");
                    assert_eq!(data["next"], "第7题");
                    assert_eq!(data["draft_text"][0]["page"], 7);
                    Ok(json!("   "))
                }
                8 | 10 => Ok(json!(format!("第{page}页的步骤"))),
                9 => Err(Error::batch("上游内容不完整")),
                11 => Err(Error::unavailable("限流")),
                _ => panic!("a cached page was read again"),
            }
        }
    }

    #[tokio::test]
    async fn mixed_original_pages_and_old_checkpoints_resume_without_replaying() {
        let db = pg::open(true).await.unwrap();
        sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES('mixed','t','t','{}','failed',1,'p','k')")
            .execute(&db).await.unwrap();
        let run = Run::isolated(&db, "mixed").await.unwrap();
        let paper = (1..=8u8).map(|p| vec![p]).collect::<Vec<_>>();
        let key = (101..=111u8).map(|p| vec![p]).collect::<Vec<_>>();
        let mut layout = layout::Layout::default();
        layout.key_text.resize(11, "待核对文字".into());
        let input = AnalysisInput {
            catalog: &Default::default(),
            system: "",
            note: "",
            scoring: "",
            paper: &paper,
            key: &key,
            layout: &layout,
        };
        let topics = (1..=9)
            .map(|n| Topic {
                label: format!("第{n}题"),
                objective_parts: vec![],
                paper: vec![4, 5, 6],
                key: vec![7, 8, 9, 10],
                uncertain: false,
            })
            .collect::<Vec<_>>();
        let reader = Reader { calls: 0.into() };
        let x = Extract {
            agent: &reader,
            input: &input,
            topics: &topics,
        };
        run.save("plan", &topics).await.unwrap();
        for n in 4..=6 {
            run.save(
                &format!("page-5-试卷-{n}"),
                &json!({"page":n,"fragment":"题干"}),
            )
            .await
            .unwrap();
        }
        for part in ["items-0-3", "items-3-5", "items-6-9"] {
            run.save(part, &json!([])).await.unwrap();
        }
        run.save("split-items-5-6", &true).await.unwrap();
        for _ in 0..2 {
            let extracted = run.extract(&x, 5, 6, true).await.unwrap();
            let q = &extracted[0][0];
            assert!(
                q.uncertain && q.notice.contains("答案第 7 页") && q.notice.contains("答案第 9 页")
            );
            assert!(!q.notice.contains("上游"));
            assert_eq!(reader.calls.load(SeqCst), 4);
        }
        let status = status(&mut db.acquire().await.unwrap(), "mixed")
            .await
            .unwrap();
        assert_eq!(status["planned"], 9);
        assert_eq!(status["extracted"], 8);
        assert_eq!(status["done"], 8);
        assert_eq!(status["saved"], 9);
        // Even four unusable answer pages fit if the paper was transcribed.
        for n in [8, 10] {
            run.save(&format!("page-5-答案-{n}"), &Value::Null)
                .await
                .unwrap();
            run.save(&format!("split-page-5-答案-{n}"), &Issue::Format)
                .await
                .unwrap();
        }
        let all_images = run.extract(&x, 5, 6, true).await.unwrap();
        assert!(all_images[0][0].notice.contains("答案第 10 页"));
        assert_eq!(reader.calls.load(SeqCst), 4);
        let err = run.transcribe(&x, 5, &[11], true, 3).await.err().unwrap();
        assert!(err.can_retry() && !err.can_split() && err.message.contains("限流"));
        assert!(
            run.load::<Issue>("split-page-5-答案-11")
                .await
                .unwrap()
                .is_none()
        );
    }
}
