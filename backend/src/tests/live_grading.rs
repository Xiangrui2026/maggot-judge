use super::*;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use tokio_stream::StreamExt;

#[derive(Default)]
struct Simulated {
    reads: AtomicUsize,
    searches: AtomicUsize,
    fragments: AtomicUsize,
    calls: [AtomicUsize; 8],
}

#[async_trait::async_trait]
impl ai::DocumentModel for Simulated {
    async fn step(
        &self,
        _: &str,
        brief: &str,
        groups: &[(&str, &ai::Pages)],
        field: &str,
    ) -> Result<Value> {
        assert!(groups.iter().all(|(_, g)| g.len() <= 3));
        assert!(groups.iter().map(|(_, g)| g.len()).sum::<usize>() <= 6);
        let data: Value = serde_json::from_str(brief).unwrap();
        let n = data["number"].as_u64().unwrap_or_default() as usize;
        if field != "mark" {
            assert!(!brief.contains("private-rubric") && !brief.contains("correct"));
        }
        match field {
            "observations" => {
                assert!(data["questions"].as_array().unwrap().iter().all(|q| {
                    q.get("title").is_none()
                        && q.get("question").is_none()
                        && q.get("options").is_none()
                }));
                let count = self.reads.fetch_add(1, SeqCst);
                if count == 0 {
                    return Err(Error::batch("上游模型网关超时（HTTP 504）"));
                }
                match groups[0].1[0][0] {
                    1 => Ok(
                        json!([{"number":1,"page":1,"answer":["A"]},{"number":2,"page":1,"answer":["A","C"]}]),
                    ),
                    4 => Ok(json!([{"number":2,"page":4,"answer":["B"]}])),
                    _ => Ok(json!([])),
                }
            }
            "evidence" => {
                self.searches.fetch_add(1, SeqCst);
                let second = data["questions"].as_array().unwrap().len() == 2;
                let mut refs = vec![];
                for img in groups[0].1 {
                    let p = img[0];
                    let question = match p {
                        1 | 2 => 3,
                        3..=7 => 4,
                        8 => 5,
                        9 => 6,
                        _ => unreachable!(),
                    };
                    if (question == 6) == second {
                        refs.push(
                            json!({"number":question,"page":p,"summary":"sensitive-evidence"}),
                        );
                    }
                }
                Ok(json!(refs))
            }
            "fragment" => {
                self.fragments.fetch_add(1, SeqCst);
                assert_eq!(groups[0].1.len(), 1);
                assert_eq!(data["page"], groups[0].1[0][0]);
                Ok(json!("sensitive-fragment"))
            }
            "mark" => {
                let times = self.calls[n].fetch_add(1, SeqCst);
                assert!(brief.contains("private-rubric"));
                match n {
                    3 => assert_eq!(groups[0].1, &[vec![1u8], vec![2u8]]),
                    4 => {
                        assert_eq!(data["transcriptions"].as_array().unwrap().len(), 5);
                        if times == 0 {
                            return Err(Error::unavailable("模型限流"));
                        }
                    }
                    5 if times == 0 => return Ok(json!({"points":9999,"comment":"bad score"})),
                    5 => assert_eq!(data["transcriptions"][0]["page"], 8),
                    6 => assert_eq!(data["evidence"][0]["page"], 9),
                    _ => unreachable!(),
                }
                progress::pulse("receiving", true, 321).await;
                Ok(json!({"points":2.25,"comment":"sensitive-comment"}))
            }
            _ => unreachable!(),
        }
    }
}

#[tokio::test]
async fn recover_scan_and_marks_and_expose_only_progress() {
    let t = Suite::new().await;
    let path = t.published(false, false).await;
    let eid = path.strip_prefix("exams/").unwrap();
    let batch = t
        .post(
            "teacher",
            &format!("{path}/import"),
            json!({"meta":{"handle":"other@example.org"},"_files":["sheet"]}),
        )
        .await;
    let aid = batch["id"].as_str().unwrap();
    let seq: i64 = sqlx::query_scalar("SELECT seq FROM jobs WHERE target=$1")
        .bind(aid)
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    let written =
        json!({"kind":"written","points":5.0,"text":"question","rubric":"private-rubric"});
    let qs: Questions = serde_json::from_value(json!([
        {"kind":"single","points":1,"text":"1","options":["o","p"],"correct":["A"]},
        {"kind":"multi","points":1,"text":"2","options":["x","y","z"],"correct":["B","C"]},
        written,written,written,written,written
    ]))
    .unwrap();
    let pages = (1u8..=9).map(|n| vec![n]).collect::<Vec<_>>();
    let model = Simulated::default();
    let run = grading::Run::start(&t.s.db, eid, aid, seq, &qs, &pages)
        .await
        .unwrap();
    let result = run.scan(&model, &qs, &pages).await.unwrap();
    assert_eq!(result.record["2"]["state"], "conflict");
    assert_eq!(result.record["2"]["pages"], json!([1, 4]));
    assert_eq!(result.answers[&1], ["A"]);
    assert!(result.answers[&2].is_empty() && result.warning.unwrap().contains('2'));
    assert_eq!(model.reads.load(SeqCst), 5);
    let error = progress::during(&t.s.db, seq, run.written(&model, &qs, &pages))
        .await
        .err()
        .unwrap();
    assert!(error.message.contains("第 4 题") && error.message.contains("限流"));
    let news = format!("{path}/progress");
    for who in ["student", "teacher2", "other"] {
        t.call(who, "GET", &news, Value::Null, 404).await;
    }
    let response = router(t.s.clone())
        .oneshot(
            Request::builder()
                .uri(format!("/api/{news}"))
                .header("cookie", "judge-dev=teacher")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert!(
        response.headers()["cache-control"]
            .to_str()
            .unwrap()
            .contains("no-store")
    );
    let mut stream = response.into_body().into_data_stream();
    let data = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let msg = std::str::from_utf8(&data).unwrap();
    assert!(
        msg.contains(aid) && msg.contains("321") && msg.contains("receiving"),
        "{msg}"
    );
    assert!(!msg.contains("sensitive") && !msg.contains("rubric") && !msg.contains("other"));
    drop(stream);
    let ts = t.get("teacher", &format!("{path}/manage")).await;
    assert!(ts["attempts"][0]["grading"]["saved"].as_u64().unwrap() >= 10);
    let run = grading::Run::start(&t.s.db, eid, aid, seq, &qs, &pages)
        .await
        .unwrap();
    run.scan(&model, &qs, &pages).await.unwrap();
    let draft = run.written(&model, &qs, &pages).await.unwrap();
    assert_eq!(draft.marks[&3].points, 2.25);
    assert_eq!(draft.marks[&5].points, 2.25);
    assert_eq!(draft.marks[&7].points, 0.);
    let notes = draft.warning.unwrap();
    assert!(notes.contains("第 6 题") && notes.contains("第 7 题"));
    assert_eq!(model.reads.load(SeqCst), 5);
    assert_eq!(model.calls[3].load(SeqCst), 1);
    assert_eq!(model.calls[4].load(SeqCst), 2);
    assert_eq!(model.calls[5].load(SeqCst), 2);
    assert_eq!(model.calls[7].load(SeqCst), 0);
    assert_eq!(model.searches.load(SeqCst), 6);
    assert_eq!(model.fragments.load(SeqCst), 6);
    // A changed input must invalidate the old parts, even under the same job ID.
    grading::Run::start(&t.s.db, eid, aid, seq, &qs, &pages[..8])
        .await
        .unwrap();
    let count = sqlx::query_scalar::<_, i64>("select count(*) from grading_parts where attempt=$1")
        .bind(aid)
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert!(worker::tick(&t.s).await.unwrap());
    let count = sqlx::query_scalar::<_, i64>("select count(*) from grading_runs where attempt=$1")
        .bind(aid)
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert_eq!(count, 0);
}

#[tokio::test]
async fn preview_is_streamed_to_requester_and_cannot_commit_partial_output() {
    let mut h = HeaderMap::new();
    h.insert(header::ACCEPT, "text/event-stream".parse().unwrap());
    for valid in [false, true] {
        let res = progress::preview(&h, async move {
            progress::pulse("receiving", true, 98).await;
            if valid {
                Ok(Json(json!({"score":2.25})))
            } else {
                Err(Error::unavailable("断开"))
            }
        })
        .await
        .unwrap();
        let bytes = to_bytes(res.into_body(), 4096).await.unwrap();
        let body = std::str::from_utf8(&bytes).unwrap();
        assert!(body.contains("started") && body.contains("receiving"));
        assert_eq!(body.contains("result"), valid);
        assert_eq!(body.contains("断开"), !valid);
        assert_eq!(body.contains("score"), valid);
    }
}
