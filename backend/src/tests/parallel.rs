use super::*;
use queue::{Pool, QueueBackend};
use tokio_stream::StreamExt;

async fn exam_with_three_written(t: &Suite) -> String {
    let path = t.published(false, false).await;
    let id = path.strip_prefix("exams/").unwrap();
    let mut c = t.s.db.acquire().await.unwrap();
    let mut qs = db::questions(&mut c, id).await.unwrap();
    for (text, rubric) in [
        ("填空：温度为 ___ 。", "答对给分。"),
        ("描述上述变化。", "说明原因和结论。"),
    ] {
        let q = serde_json::from_value(json!({"text":text,"rubric":rubric,
            "points":6.0,"kind":"written"}))
        .unwrap();
        qs.push(q);
    }
    validate_publication(&qs).unwrap();
    db::set_questions(&mut c, id, &qs).await.unwrap();
    path
}
async fn imported(t: &Suite, p: &str, who: &str) -> String {
    t.post(
        "teacher",
        &format!("{p}/import"),
        json!({"meta":{"handle":who},"_files":["sheet"]}),
    )
    .await["id"]
        .as_str()
        .unwrap()
        .to_owned()
}
async fn count(t: &Suite, query: &str) -> i64 {
    sqlx::query_scalar(query).fetch_one(&t.s.db).await.unwrap()
}
async fn matrix(t: &Suite, p: &str) -> Value {
    t.get("teacher", &format!("{p}/manage")).await["matrix"].clone()
}
async fn run(t: &Suite, pool: Pool) {
    assert!(worker::dispatch(&t.s, pool).await.unwrap(), "{pool:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_consumers_finish_marking_while_a_parse_is_out_of_image_slots() {
    let t = Suite::new().await;
    let p = exam_with_three_written(&t).await;
    // Hold the entire parsing image budget. This gives a deterministic slow
    // parse without injecting delays in production handlers or provider code.
    let blocked =
        t.s.pools
            .reserve_images(Pool::Parse, i64::from(u32::MAX))
            .await;
    let pending = t
        .post(
            "teacher",
            "exams",
            json!({"meta":{"settings":settings(false)},"_files":["paper","key"]}),
        )
        .await;
    let parse_id = pending["id"].as_str().unwrap();
    worker::spawn(t.s.clone());
    let wait = |sql: &'static str, n| {
        let suite = &t;
        async move {
            tokio::time::timeout(Duration::from_secs(40), async {
                while count(suite, sql).await != n {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("did not reach {n}: {sql}"))
        }
    };
    let parsing = "SELECT count(*) FROM parse_jobs WHERE stage='paper' AND status='running'";
    wait(parsing, 1).await;
    tokio::join!(imported(&t, &p, "student"), imported(&t, &p, "other"));
    wait("SELECT count(*) FROM attempts WHERE state='review'", 2).await;
    assert_eq!(count(&t, parsing).await, 1);
    assert_eq!(
        count(&t, "SELECT count(*) FROM question_jobs WHERE status='done'").await,
        6
    );
    assert_eq!(
        count(&t, "SELECT count(*) FROM reduce_jobs WHERE status='done'").await,
        2
    );
    assert_eq!(count(&t, "SELECT count(*) FROM grading_pages").await, 0);
    drop(blocked);
    wait("SELECT count(*) FROM jobs", 0).await;
    assert_eq!(
        t.get("teacher", &format!("exams/{parse_id}/manage")).await["state"],
        "draft"
    );
}

#[tokio::test]
async fn parallel_last_finishers_reduce_once_and_only_regrade_a_changed_rubric() {
    let t = Suite::new().await;
    let p = exam_with_three_written(&t).await;
    let a = imported(&t, &p, "student").await;
    let b = imported(&t, &p, "other").await;
    let api = format!("{p}/questions/5/regrade");
    let version = t.get("teacher", &format!("{p}/manage")).await["version"].clone();
    let mut change = json!({"rubric":"按摄氏度核对数值。","version":version});
    t.call("teacher", "POST", &api, change.clone(), 422).await;
    assert!(!worker::dispatch(&t.s, Pool::Grade).await.unwrap());
    tokio::join!(run(&t, Pool::Prep), run(&t, Pool::Prep));
    let jobs: Vec<(i64, String, i32)> = sqlx::query_as(
        "SELECT question_no,tier,priority FROM question_jobs WHERE attempt=$1 ORDER BY question_no",
    )
    .bind(&a)
    .fetch_all(&t.s.db)
    .await
    .unwrap();
    assert_eq!(
        jobs,
        vec![
            (4, "strong".into(), 20),
            (5, "fast".into(), 20),
            (6, "default".into(), 20)
        ]
    );
    assert_eq!(count(&t, "SELECT count(*) FROM grading_pages").await, 2);
    assert_eq!(
        matrix(&t, &p).await[1],
        json!({"number":5,"done":0,"total":2,"dead":0,"running":0})
    );
    // Fan-in is per sheet, even when two workers finish their last items together.
    futures_util::future::join_all((0..6).map(|_| run(&t, Pool::Grade))).await;
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM reduce_jobs WHERE status='pending'"
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM grading_parts WHERE part LIKE 'mark-%'"
        )
        .await,
        6
    );
    assert!(!worker::dispatch(&t.s, Pool::Grade).await.unwrap());
    tokio::join!(run(&t, Pool::Reduce), run(&t, Pool::Reduce));
    assert_eq!(count(&t, "SELECT count(*) FROM grading_pages").await, 0);
    assert_eq!(count(&t, "SELECT count(*) FROM grading_parts").await, 0);
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM question_jobs
        WHERE json_array_length(evidence)=1 AND (evidence->0->>'page')='1'
        AND evidence->0->'summary' IS NULL"
        )
        .await,
        6
    );
    assert_eq!(matrix(&t, &p).await[0]["done"], 2);
    let review = format!("attempts/{a}/review");
    let r = t.get("teacher", &review).await;
    assert_eq!(r["state"], "review", "{r}");
    let mut marks = r["proposed"].clone();
    marks["4"] = json!({"points":37.5,"comment":"由教师核定"});
    t.post(
        "teacher",
        &review,
        json!({"version":r["version"],"answers":r["answers"],
        "marks":marks,"scanConfirmed":true}),
    )
    .await;
    for who in ["student", "teacher2"] {
        t.call(who, "POST", &api, change.clone(), 404).await;
    }
    t.call(
        "teacher",
        "POST",
        &format!("{p}/questions/1/regrade"),
        change.clone(),
        422,
    )
    .await;
    t.call("teacher", "POST", &api, change.clone(), 422).await;
    assert_eq!(t.get("teacher", &review).await["state"], "graded");
    change["confirmGraded"] = json!(true);
    change["gradedCount"] = json!(0);
    t.call("teacher", "POST", &api, change.clone(), 409).await;
    assert_eq!(t.get("teacher", &review).await["state"], "graded");
    change["gradedCount"] = json!(1);
    // Simulate a pre-migration submission which has no durable job metadata.
    sqlx::query("DELETE FROM question_jobs WHERE attempt=$1")
        .bind(&b)
        .execute(&t.s.db)
        .await
        .unwrap();
    assert_eq!(matrix(&t, &p).await[2]["done"], 2);
    let baseline:Vec<(i64,i64,String)>=sqlx::query_as(
        "SELECT question_no,job,fingerprint FROM question_jobs WHERE attempt=$1 ORDER BY question_no")
        .bind(&a).fetch_all(&t.s.db).await.unwrap();
    let resp = t.post("teacher", &api, change.clone()).await;
    assert_eq!(resp["queued"], 2);
    assert_eq!(resp["graded"], 1);
    t.call("teacher", "POST", &api, change, 409).await;
    let m = matrix(&t, &p).await;
    assert_eq!(m[0]["done"], 2);
    assert_eq!(m[1]["done"], 0);
    assert_eq!(m[2]["done"], 2);
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM attempts WHERE state='queued' AND score IS NULL"
        )
        .await,
        2
    );
    tokio::join!(run(&t, Pool::Prep), run(&t, Pool::Prep));
    assert_eq!(count(&t,"SELECT count(*) FROM question_jobs WHERE status='pending' AND priority=100 AND question_no=5").await,2);
    tokio::join!(run(&t, Pool::Grade), run(&t, Pool::Grade));
    assert_eq!(matrix(&t, &p).await[1]["done"], 2);
    tokio::join!(run(&t, Pool::Reduce), run(&t, Pool::Reduce));
    let updated:Vec<(i64,i64,String)>=sqlx::query_as(
        "SELECT question_no,job,fingerprint FROM question_jobs WHERE attempt=$1 ORDER BY question_no")
        .bind(&a).fetch_all(&t.s.db).await.unwrap();
    assert_eq!(updated[0], baseline[0]);
    assert_ne!(updated[1].2, baseline[1].2);
    assert_eq!(updated[2], baseline[2]);
    let after = t.get("teacher", &review).await;
    assert_eq!(after["state"], "review");
    assert_eq!(after["history"][0]["marks"]["4"], marks["4"]);
    assert_eq!(after["proposed"]["4"], marks["4"]);
    assert_eq!(after["answers"], r["answers"]);
    assert_eq!(after["questions"][4]["rubric"], "按摄氏度核对数值。");
    assert!(!worker::tick(&t.s).await.unwrap());
}

async fn expire(t: &Suite, ticket: &queue::Ticket) {
    sqlx::query("UPDATE question_jobs SET lease_until=0 WHERE seq=$1 AND worker_id=$2")
        .bind(ticket.seq)
        .bind(&ticket.owner)
        .execute(&t.s.db)
        .await
        .unwrap();
    assert!(!t.s.db.renew(ticket).await.unwrap());
    worker::reap(&t.s).await.unwrap();
}
#[tokio::test]
async fn stale_leases_are_fenced_dead_questions_warn_and_can_be_reopened() {
    let t = Suite::new().await;
    let p = exam_with_three_written(&t).await;
    let a = imported(&t, &p, "student").await;
    let review = format!("attempts/{a}/review");
    run(&t, Pool::Prep).await;
    let db = &t.s.db;
    // SKIP LOCKED must skip an uncommitted row instead of serializing workers.
    let mut tx = db.begin().await.unwrap();
    sqlx::query("SELECT seq FROM question_jobs WHERE question_no=4 FOR UPDATE")
        .execute(&mut *tx)
        .await
        .unwrap();
    let first = tokio::time::timeout(std::time::Duration::from_secs(3), db.claim(Pool::Grade))
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(db.renew(&first).await.unwrap());
    // Simulate a private OCR hint on the worker that stalls. Dead jobs
    // must discard the hint as well, retaining the visual-page preference.
    sqlx::query("UPDATE question_jobs SET evidence=$1 WHERE seq=$2")
        .bind(sqlx::types::Json(
            json!([{"page":1,"number":5,"summary":"private diagram","visual":true}]),
        ))
        .bind(first.seq)
        .execute(db)
        .await
        .unwrap();
    assert_eq!(matrix(&t, &p).await[1]["running"], 1);
    tokio::join!(run(&t, Pool::Grade), run(&t, Pool::Grade));
    assert!(!worker::dispatch(&t.s, Pool::Reduce).await.unwrap());
    expire(&t, &first).await;
    let mut prev = first;
    for tries in 1..queue::MAX_TRIES {
        assert!(db.claim(Pool::Grade).await.unwrap().is_none());
        sqlx::query("UPDATE question_jobs SET due=0 WHERE status='pending'")
            .execute(db)
            .await
            .unwrap();
        let lease = db.claim(Pool::Grade).await.unwrap().unwrap();
        assert_eq!(lease.seq, prev.seq);
        assert_ne!(lease.owner, prev.owner);
        assert_eq!(lease.tries, tries);
        let mut c = db.acquire().await.unwrap();
        assert!(
            queue::scope(&t.s, &prev, queue::fence(&mut c))
                .await
                .is_err()
        );
        assert!(!db.renew(&prev).await.unwrap());
        drop(c);
        expire(&t, &lease).await;
        prev = lease;
    }
    worker::reap(&t.s).await.unwrap();
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM question_jobs WHERE status='dead' AND tries=3
             AND evidence->0->'summary' IS NULL AND (evidence->0->>'visual')='true'"
        )
        .await,
        1
    );
    assert_eq!(count(&t, "SELECT count(*) FROM reduce_jobs").await, 1);
    run(&t, Pool::Reduce).await;
    let v = t.get("teacher", &review).await;
    assert_eq!(v["state"], "review");
    assert_eq!(v["proposed"]["5"]["points"], 0.0);
    assert_eq!(v["proposed"]["4"]["points"], 40.0);
    assert!(v["gradingWarning"].as_str().unwrap().contains("第 5 题"));
    let news = format!("{p}/progress");
    t.call("student", "GET", &news, Value::Null, 404).await;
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
    let data = response
        .into_body()
        .into_data_stream()
        .next()
        .await
        .unwrap()
        .unwrap();
    let event = std::str::from_utf8(&data).unwrap();
    let value: Value =
        serde_json::from_str(event.lines().find_map(|s| s.strip_prefix("data:")).unwrap()).unwrap();
    assert_eq!(
        value["matrix"][1],
        json!({"number":5,"done":1,"total":1,"dead":1,"running":0})
    );
    assert!(
        !event.contains("rubric") && !event.contains("模拟评分") && !event.contains("evidence")
    );
    t.post(
        "teacher",
        &review,
        json!({"version":v["version"],"answers":v["answers"],
        "marks":v["proposed"],"scanConfirmed":true}),
    )
    .await;
    let admin = t.get("teacher", &format!("{p}/manage")).await;
    assert_eq!(admin["matrix"][1]["deadGraded"], 1);
    assert!(admin["matrix"][0]["deadGraded"].is_null());
    let api = format!("{p}/questions/5/regrade");
    let mut again = json!({"rubric":v["questions"][4]["rubric"],"version":admin["version"]});
    t.call("teacher", "POST", &api, again.clone(), 422).await;
    again["confirmGraded"] = json!(true);
    let result = t.post("teacher", &api, again.clone()).await;
    assert_eq!(result["queued"], 1);
    assert!(worker::tick(&t.s).await.unwrap());
    let corrected = t.get("teacher", &review).await;
    assert_eq!(corrected["proposed"]["5"]["points"], 4.0);
    assert!(corrected["gradingWarning"].is_null());
    assert_eq!(matrix(&t, &p).await[1]["dead"], 0);
    again["version"] = result["version"].clone();
    t.call("teacher", "POST", &api, again, 422).await;
}

#[tokio::test]
async fn mineru_profile_and_optional_routes_are_isolated_and_write_only() {
    let t = Suite::new().await;
    let url = "admin/models";
    let key = id();
    let data = json!({"provider":"mineru","model":"vlm","key":key});
    let mut invalid = data.clone();
    invalid["endpoint"] = json!("https://example.org/");
    t.call("admin", "PUT", url, invalid, 422).await;
    t.call("teacher", "PUT", url, data.clone(), 403).await;
    let m = t.call("admin", "PUT", url, data, 200).await["id"].clone();
    let sealed: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM profiles WHERE provider='mineru'")
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&sealed).contains(&key));
    let llm = t
        .call(
            "admin",
            "PUT",
            url,
            json!({"provider":"deepseek","model":"deepseek-flash","key":id()}),
            200,
        )
        .await["id"]
        .clone();
    let mut assignment = json!({"analyze":llm,"grade":llm,"read":llm,"calculate":llm,
        "layout":m,"grade_fast":llm,"grade_strong":null});
    let task = "admin/tasks";
    t.call("teacher", "POST", task, json!({"layout":m}), 403)
        .await;
    t.call("admin", "POST", task, json!({"grade":llm}), 422)
        .await;
    t.call("admin", "POST", task, json!({"layout":llm}), 422)
        .await;
    t.post("admin", task, json!({"layout":m})).await;
    let separate = t.get("admin", url).await;
    assert_eq!(separate["tasks"]["layout"], m);
    assert!(separate["tasks"]["analyze"].is_null());
    t.post("admin", task, json!({"layout":null})).await;
    assert!(t.get("admin", url).await["tasks"]["layout"].is_null());
    for (name, profile) in [
        ("grade", &m),
        ("grade_strong", &m),
        ("layout", &llm),
        ("read", &m),
        ("unknown", &m),
    ] {
        let mut bad = assignment.clone();
        bad[name] = profile.clone();
        t.call("admin", "POST", task, bad, 422).await;
        assert!(t.get("admin", url).await["tasks"]["analyze"].is_null());
    }
    t.post("admin", task, assignment.clone()).await;
    let list = t.get("admin", url).await;
    assert!(!list.to_string().contains(&key));
    assert_eq!(list["tasks"], assignment);
    t.s.vault.verify_storage(&t.s.db).await.unwrap();
    assert!(
        t.s.vault
            .layout(&t.s.db, None, None)
            .await
            .unwrap()
            .is_some()
    );
    t.call(
        "admin",
        "POST",
        &format!("admin/models/{}/test", m.as_str().unwrap()),
        json!({}),
        422,
    )
    .await;
    assignment["layout"] = Value::Null;
    t.post("admin", task, assignment).await;
    assert!(
        t.s.vault
            .layout(&t.s.db, None, None)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn page_fanout_and_graders_share_key_capacity_and_preserve_order() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    let t = Suite::new().await;
    let key = id();
    let endpoint = "https://models.example.org/v1";
    let parse_gate = limits::gate("compatible", endpoint, &key);
    let grade_gate = limits::gate("compatible", endpoint, &key);
    assert!(Arc::ptr_eq(&parse_gate, &grade_gate));
    let limit = limits::setting("PROVIDER_CONCURRENCY", 4);
    let active = AtomicUsize::new(0);
    let peak = AtomicUsize::new(0);
    let per_pool = [AtomicUsize::new(0), AtomicUsize::new(0)];
    let per_peak = [AtomicUsize::new(0), AtomicUsize::new(0)];
    const BATCH: usize = 9;
    let paper = queue::Ticket {
        pool: Pool::Parse,
        seq: 1,
        job: 1,
        owner: id(),
        tries: 0,
    };
    let sheet = queue::Ticket {
        pool: Pool::Grade,
        seq: 2,
        job: 2,
        owner: id(),
        tries: 0,
    };
    let items = (0..BATCH).collect::<Vec<_>>();
    let invoke = |idx: usize, n: usize| {
        let gate = if idx == 0 { &parse_gate } else { &grade_gate };
        let active = &active;
        let peak = &peak;
        let running = &per_pool[idx];
        let high = &per_peak[idx];
        async move {
            let _slot = queue::permit().await.unwrap();
            let permit = gate.acquire().await;
            peak.fetch_max(active.fetch_add(1, SeqCst) + 1, SeqCst);
            high.fetch_max(running.fetch_add(1, SeqCst) + 1, SeqCst);
            tokio::time::sleep(Duration::from_millis((BATCH - n) as u64 + 1)).await;
            active.fetch_sub(1, SeqCst);
            running.fetch_sub(1, SeqCst);
            permit.success();
            Ok(n)
        }
    };
    let (a, b) = tokio::join!(
        queue::scope(
            &t.s,
            &paper,
            checkpoint::parallel(items.clone(), BATCH, |n| invoke(0, n))
        ),
        queue::scope(
            &t.s,
            &sheet,
            checkpoint::parallel(items.clone(), BATCH, |n| invoke(1, n))
        )
    );
    assert_eq!(a.unwrap(), items);
    assert_eq!(b.unwrap(), items);
    let parse = Pool::Parse.size().min(BATCH);
    let grade = Pool::Grade.size().min(BATCH);
    assert_eq!(peak.load(SeqCst), limit.min(parse + grade));
    assert!(per_peak[0].load(SeqCst) <= parse);
    assert!(per_peak[1].load(SeqCst) <= grade);
    assert_eq!(active.load(SeqCst), 0);
}

#[tokio::test]
async fn renewal_waiting_on_its_own_checkpoint_does_not_stop_the_commit() {
    let t = Suite::new().await;
    t.post(
        "teacher",
        "exams",
        json!({"meta":{"settings":settings(false)},"_files":["paper","key"]}),
    )
    .await;
    let db = &t.s.db;
    let ticket = db.claim(Pool::Parse).await.unwrap().unwrap();
    let work = async {
        let mut tx = db.begin().await?;
        queue::fence(&mut tx).await?;
        sqlx::query("UPDATE parse_jobs SET lease_until=$1 WHERE stage='paper'")
            .bind(now() + 20)
            .execute(&mut *tx)
            .await?;
        tokio::time::sleep(Duration::from_millis(100)).await;
        tx.commit().await?;
        // A pending heartbeat should now take the lock and extend the lease.
        loop {
            let deadline: i64 =
                sqlx::query_scalar("SELECT lease_until FROM parse_jobs WHERE stage='paper'")
                    .fetch_one(db)
                    .await?;
            if deadline > now() + 40 {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(
        Duration::from_secs(5),
        worker::leased(&t.s, &ticket, Duration::from_millis(15), work),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(db.renew(&ticket).await.unwrap());
}

#[tokio::test]
async fn lost_parse_lease_resumes_only_incomplete_pages_and_fences_old_updates() {
    use checkpoint::Resumable;
    let t = Suite::new().await;
    pg::verify_queues(&t.s.db).await.unwrap();
    let body = json!({"meta":{"settings":settings(false)},"_files":["paper","key"]});
    let exam = t.post("teacher", "exams", body).await["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let db = &t.s.db;
    let e = db::exam(&mut db.acquire().await.unwrap(), &exam)
        .await
        .unwrap();
    let old = db.claim(Pool::Parse).await.unwrap().unwrap();
    let run = queue::scope(
        &t.s,
        &old,
        agent::Run::start(&t.s, &e, old.job, b"paper", b"key", "system"),
    )
    .await
    .unwrap();
    queue::scope(&t.s, &old, async {
        queue::start_part(db, "layout", "layout-api-p1", json!({"page":1}))
            .await
            .unwrap();
        run.save("layout-api-p1", &json!(["accepted"]))
            .await
            .unwrap();
        queue::start_part(db, "layout", "layout-api-p2", json!({"page":2}))
            .await
            .unwrap();
        run.save("mineru-batch-p2", &"already-uploaded")
            .await
            .unwrap();
    })
    .await;
    assert!(db.renew(&old).await.unwrap());
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM parse_jobs WHERE status='running' AND lease_until =
        (SELECT lease_until FROM parse_jobs WHERE stage='paper')"
        )
        .await,
        2
    );
    sqlx::query("UPDATE parse_jobs SET lease_until=0 WHERE stage='paper'")
        .execute(db)
        .await
        .unwrap();
    assert!(!db.renew(&old).await.unwrap());
    worker::reap(&t.s).await.unwrap();
    assert!(db.claim(Pool::Parse).await.unwrap().is_none());
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM parse_jobs WHERE status='pending' AND tries=1 AND due>0"
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM parse_jobs WHERE status='done' AND tries=0"
        )
        .await,
        1
    );
    sqlx::query("UPDATE parse_jobs SET due=0 WHERE status='pending'")
        .execute(db)
        .await
        .unwrap();
    let new = db.claim(Pool::Parse).await.unwrap().unwrap();
    assert_ne!(old.owner, new.owner);
    assert_eq!(old.job, new.job);
    let resumed = queue::scope(
        &t.s,
        &new,
        agent::Run::start(&t.s, &e, new.job, b"paper", b"key", "system"),
    )
    .await
    .unwrap();
    queue::scope(&t.s, &new, async {
        assert_eq!(
            resumed.load::<Value>("layout-api-p1").await.unwrap(),
            Some(json!(["accepted"]))
        );
        assert_eq!(
            resumed
                .load::<String>("mineru-batch-p2")
                .await
                .unwrap()
                .as_deref(),
            Some("already-uploaded")
        );
        queue::start_part(db, "layout", "layout-api-p2", json!({"page":2}))
            .await
            .unwrap();
        resumed
            .save("layout-api-p2", &json!(["resumed"]))
            .await
            .unwrap();
        resumed.progress("layout", "finished", 2, 2).await.unwrap();
    })
    .await;
    queue::scope(&t.s, &old, async {
        assert!(run.save("layout-api-p1", &json!(["stale"])).await.is_err());
        assert!(run.progress("layout", "stale", 0, 2).await.is_err());
        assert!(
            queue::start_part(db, "layout", "layout-api-p3", json!({}))
                .await
                .is_err()
        );
    })
    .await;
    assert_eq!(
        resumed.load::<Value>("layout-api-p1").await.unwrap(),
        Some(json!(["accepted"]))
    );
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM parse_jobs WHERE status='done' AND stage='layout'"
        )
        .await,
        2
    );
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM analysis_runs WHERE progress->>'detail'='finished'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn exhausted_reduction_keeps_each_score_and_sends_sheet_to_manual_review() {
    let t = Suite::new().await;
    let p = exam_with_three_written(&t).await;
    let a = imported(&t, &p, "student").await;
    run(&t, Pool::Prep).await;
    futures_util::future::join_all((0..3).map(|_| run(&t, Pool::Grade))).await;
    sqlx::query("UPDATE reduce_jobs SET tries=2 WHERE status='pending'")
        .execute(&t.s.db)
        .await
        .unwrap();
    let lease = t.s.db.claim(Pool::Reduce).await.unwrap().unwrap();
    sqlx::query("UPDATE reduce_jobs SET lease_until=0 WHERE seq=$1")
        .bind(lease.seq)
        .execute(&t.s.db)
        .await
        .unwrap();
    worker::reap(&t.s).await.unwrap();
    worker::reap(&t.s).await.unwrap();
    let v = t.get("teacher", &format!("attempts/{a}/review")).await;
    assert_eq!(v["state"], "review");
    assert_eq!(v["proposed"]["4"]["points"], 40.0);
    assert_eq!(v["proposed"]["6"]["points"], 4.0);
    assert!(v["gradingWarning"].as_str().unwrap().contains("汇总未完成"));
    assert_eq!(
        count(
            &t,
            "SELECT count(*) FROM reduce_jobs WHERE tries=3 AND status='dead'"
        )
        .await,
        1
    );
    assert_eq!(count(&t, "SELECT count(*) FROM grading_pages").await, 0);
    assert!(!worker::tick(&t.s).await.unwrap());
}

#[tokio::test]
async fn injected_layout_credential_is_opt_in_and_never_serialized() {
    let mut t = Suite::new().await;
    let token = id();
    let master = rand::random::<[u8; 32]>();
    let service = Arc::get_mut(&mut t.s).unwrap();
    service.vault = vault::Vault::new(&master, false)
        .unwrap()
        .with_layout_token(Some(token.clone()));
    let list = t.get("admin", "admin/models").await;
    assert!(!list.to_string().contains(&token));
    assert!(
        list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|v| v["environment"] == true)
    );
    assert!(
        t.s.vault
            .layout(&t.s.db, None, None)
            .await
            .unwrap()
            .is_none()
    );
    let llm = t
        .call(
            "admin",
            "PUT",
            "admin/models",
            json!({"provider":"deepseek","model":"deepseek-flash","key":id()}),
            200,
        )
        .await["id"]
        .clone();
    let mut assignment = json!({"analyze":llm,"grade":llm,"read":llm,"calculate":llm,
        "layout":"env-mineru-vlm","grade_fast":"env-mineru-vlm"});
    t.call("admin", "POST", "admin/tasks", assignment.clone(), 422)
        .await;
    assignment["grade_fast"] = Value::Null;
    t.post("admin", "admin/tasks", assignment).await;
    assert!(
        t.s.vault
            .layout(&t.s.db, None, None)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(
        count(&t, "SELECT COUNT(*) FROM profiles WHERE provider='mineru'").await,
        0
    );
    let list = t.get("admin", "admin/models").await;
    assert_eq!(list["tasks"]["layout"], "env-mineru-vlm");
    assert!(!list.to_string().contains(&token));
    let audit: Vec<String> = sqlx::query_scalar("SELECT target FROM model_audit")
        .fetch_all(&t.s.db)
        .await
        .unwrap();
    assert!(audit.iter().all(|v| !v.contains(&token)));
    Arc::get_mut(&mut t.s).unwrap().vault = vault::Vault::new(&master, false).unwrap();
    let missing = t.get("admin", "admin/models").await;
    assert_eq!(missing["layoutUnavailable"], true);
    assert!(missing["tasks"]["layout"].is_null());
    Arc::get_mut(&mut t.s).unwrap().vault = vault::Vault::new(&master, false)
        .unwrap()
        .with_layout_token(Some(format!("Bearer {token}")));
    let malformed = t.get("admin", "admin/models").await;
    assert_eq!(malformed["layoutUnavailable"], true);
    assert!(!malformed.to_string().contains(&token));
    assert!(
        t.s.vault
            .layout(&t.s.db, None, None)
            .await
            .unwrap()
            .is_none()
    );
}
