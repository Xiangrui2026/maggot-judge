use super::*;

#[tokio::test]
async fn full_paper_wins_over_saved_online_choices_on_submit_and_expiry() {
    for expired in [true, false] {
        let t = Suite::new().await;
        let exam = t.published(false, expired).await;
        let user = "student";
        let id = t.post(user, &format!("{exam}/start"), json!({})).await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let p = format!("attempts/{id}");
        let online = json!({"1":["B"],"2":["A","C"],"3":["B"]});
        let action = |version, act: &str, paper| json!({"action":act,"answers":online,"version":version,"paperAnswers":paper});
        t.call(user, "PUT", &p, action(1, "submit", true), 422)
            .await;
        t.call(user, "PUT", &p, action(1, "save", false), 200).await;
        let r = t
            .post(
                user,
                &format!("{p}/sheet"),
                json!({"meta":{"version":2,"paperAnswers":true},"_files":["sheet"]}),
            )
            .await;
        assert_eq!(r["paperAnswers"], true);
        let before = t.get(user, &p).await;
        assert_eq!(before["answers"], online);
        assert_eq!(before["paperAnswers"], true);
        if expired {
            sqlx::query("UPDATE attempts SET deadline=$1 WHERE id=$2")
                .bind(now() - 1)
                .bind(&id)
                .execute(&t.s.db)
                .await
                .unwrap();
            attempts::expire(&t.s).await.unwrap();
        } else {
            t.call(user, "PUT", &p, action(3, "submit", false), 422)
                .await;
            t.call(user, "PUT", &p, action(3, "save", false), 200).await;
            assert_eq!(t.get(user, &p).await["paperAnswers"], false);
            t.call(user, "PUT", &p, action(4, "save", true), 200).await;
            t.call(user, "PUT", &p, action(5, "submit", true), 200)
                .await;
        }
        let path = format!("{p}/review");
        let pending = t.get("teacher", &path).await;
        assert_eq!(pending["state"], "queued");
        assert!(pending["objective"].is_null());
        assert_eq!(pending["answers"], json!({}));
        assert!(worker::tick(&t.s).await.unwrap());
        let reviewed = t.get("teacher", &path).await;
        assert_eq!(reviewed["state"], "review");
        assert_eq!(reviewed["imported"], false);
        assert_eq!(reviewed["paperAnswers"], true);
        assert_eq!(reviewed["answers"]["1"], json!(["A"]));
        assert_eq!(
            reviewed["scanRecord"]["1"],
            json!({"answer":["A"],"state":"read","pages":[1]})
        );
        assert!(t.get(user, &p).await.get("scanRecord").is_none());
        // A missing response may not be registered as an ordinary confirmed zero.
        sqlx::query("UPDATE attempts SET scan_warning='unread' WHERE id=$1")
            .bind(&id)
            .execute(&t.s.db)
            .await
            .unwrap();
        let mut corrected =
            json!({"version":reviewed["version"],"answers":online,"marks":reviewed["proposed"]});
        t.call("teacher", "POST", &path, corrected.clone(), 422)
            .await;
        corrected["scanConfirmed"] = json!(true);
        t.post("teacher", &path, corrected).await;
        let finalised = t.get("teacher", &path).await;
        assert_eq!(finalised["answers"], online);
        assert_eq!(finalised["objective"], 30.0);
        assert_eq!(finalised["scanRecord"], reviewed["scanRecord"]);
    }
}

#[tokio::test]
async fn missing_parts_are_read_again_without_sharing_solutions() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    struct Reader(AtomicUsize);
    #[async_trait::async_trait]
    impl ai::DocumentModel for Reader {
        async fn step(
            &self,
            _: &str,
            payload: &str,
            pages: &[(&str, &ai::Pages)],
            field: &str,
        ) -> Result<Value> {
            assert_eq!(field, "observations");
            assert_eq!(pages[0].1, &[vec![17u8]]);
            assert!(!payload.contains("do-not-send"));
            let body: Value = serde_json::from_str(payload).unwrap();
            let qs = body["questions"].as_array().unwrap();
            if self.0.fetch_add(1, SeqCst) == 0 {
                assert_eq!(qs.len(), 4);
                assert_eq!(qs[0]["source_no"], "7(2)");
                assert_eq!(qs[0]["number"], 2);
                Ok(json!([{"number":2,"page":1,"answer":["a"]},{"number":4,"page":1,"answer":[] }]))
            } else {
                assert_eq!(qs.len(), 2);
                assert_eq!(qs[0]["source_no"], "7(3)");
                Ok(json!([{"number":3,"page":1,"answer":["×"]}]))
            }
        }
    }
    let t = Suite::new().await;
    let e = t.published(false, false).await;
    let imported = t
        .post(
            "teacher",
            &format!("{e}/import"),
            json!({"meta":{"handle":"other@example.org"},"_files":["sheet"]}),
        )
        .await;
    let id = imported["id"].as_str().unwrap();
    let qs=ai::parse_questions(json!([{
       "kind":"written","points":10,"source_no":"7","text":"do-not-send [[客观1]] [[客观2]]","rubric":"do-not-send",
       "embedded":[{"source_no":"7(2)","kind":"single","points":2,"correct":["B"],"text":"do-not-send","options":["do-not-send","B"]},
        {"source_no":"7(3)","kind":"bool","points":2,"correct":["B"],"text":"do-not-send","options":["正确","错误"]}]},
       {"kind":"single","source_no":"8","points":1,"text":"do-not-send","options":["A","B"],"correct":["A"]},
       {"kind":"single","source_no":"9","points":1,"text":"do-not-send","options":["A","B"],"correct":["A"]}
    ])).unwrap();
    let pages = [vec![17]];
    let model = Reader(AtomicUsize::new(0));
    let run = grading::Run::start(&t.s.db, &e[6..], id, 1, &qs, &pages)
        .await
        .unwrap();
    for _ in 0..2 {
        let scan = run.scan(&model, &qs, &pages).await.unwrap();
        assert_eq!(scan.answers[&2], ["A"]);
        assert_eq!(scan.answers[&3], ["B"]);
        assert_eq!(scan.record["4"]["state"], "blank");
        assert_eq!(scan.record["5"]["state"], "missing");
        assert_eq!(objective(&qs, &scan.answers).unwrap(), 200);
        assert!(scan.warning.unwrap().contains("第 5 题"));
    }
    assert_eq!(model.0.load(SeqCst), 2);
}
