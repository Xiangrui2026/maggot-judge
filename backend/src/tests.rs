use super::*;
use axum::{
    body::{Body, to_bytes},
    http::Request,
};
use domain::*;
use tower::ServiceExt;
struct Suite {
    s: App,
    _tmp: tempfile::TempDir,
}
fn settings(private: bool) -> Value {
    json!({"precheck":true,"title":"化学测验","description":"测试","opens":now()-60,"closes":now()+3600,"minutes":30,"private":private,"pause":true,"leaderboard":false,"invites":[" STUDENT@example.org "]})
}
impl Suite {
    async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db = db::open(dir.path().join("test.sqlite").to_str().unwrap())
            .await
            .unwrap();
        let s = Arc::new(Service {
            db,
            iam: None,
            source: None,
            vault: vault::Vault::new(&rand::random::<[u8; 32]>(), true).unwrap(),
            origin: "http://127.0.0.1:4200".into(),
            client: reqwest::Client::new(),
            flows: Default::default(),
            rendering: tokio::sync::Semaphore::new(2),
        });
        Self { s, _tmp: dir }
    }
    async fn call(
        &self,
        user: &str,
        method: &str,
        path: &str,
        payload: Value,
        status: u16,
    ) -> Value {
        let mut req = Request::builder()
            .uri(format!("/api/{path}"))
            .method(method)
            .header("cookie", format!("judge-dev={user}"))
            .header("origin", &self.s.origin)
            .header("x-judge", "1");
        let body = if let Some(fields) = payload.get("_files") {
            req = req.header("content-type", "multipart/form-data; boundary=testcase");
            let mut buf = format!(
                "--testcase\r\nContent-Disposition: form-data; name=\"meta\"\r\n\r\n{}\r\n",
                payload["meta"]
            )
            .into_bytes();
            for name in fields.as_array().unwrap() {
                buf.extend(format!("--testcase\r\nContent-Disposition: form-data; name={name}; filename=\"test.pdf\"\r\nContent-Type: application/pdf\r\n\r\n").as_bytes());
                buf.extend(fixture::pdf(&["Example exam"]));
                buf.extend(b"\r\n");
            }
            buf.extend(b"--testcase--\r\n");
            Body::from(buf)
        } else {
            req = req.header("content-type", "application/json");
            Body::from(payload.to_string())
        };
        let res = router(self.s.clone())
            .oneshot(req.body(body).unwrap())
            .await
            .unwrap();
        let code = res.status().as_u16();
        let data = to_bytes(res.into_body(), 10_000_000).await.unwrap();
        let data = String::from_utf8_lossy(&data);
        assert_eq!(code, status, "{user} {path}: {data}");
        serde_json::from_str(&data).unwrap_or(Value::Null)
    }
    async fn get(&self, u: &str, path: &str) -> Value {
        self.call(u, "GET", path, Value::Null, 200).await
    }
    async fn post(&self, u: &str, path: &str, data: Value) -> Value {
        self.call(u, "POST", path, data, 200).await
    }
    async fn published(&self, private: bool, only_obj: bool) -> String {
        let setup = settings(private);
        let body = json!({"meta":{"settings":setup},"_files":["paper","key"]});
        self.call("student", "POST", "exams", body.clone(), 403)
            .await;
        let id = self.post("teacher", "exams", body).await["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let path = format!("exams/{id}");
        self.call("student", "GET", &path, Value::Null, 404).await;
        assert!(worker::tick(&self.s).await.unwrap());
        let mut exam = self.get("teacher", &format!("{path}/manage")).await;
        assert_eq!(exam["state"], "draft", "{exam}");
        if only_obj {
            exam["questions"].as_array_mut().unwrap().pop();
        }
        let mut setup = setup;
        setup["pause"] = json!(!only_obj);
        self.call("teacher","PUT",&path,json!({"settings":setup,"questions":exam["questions"],"version":exam["version"],"publish":true}),200).await;
        path
    }
}
#[tokio::test]
async fn private_exam_review_and_results() {
    let t = Suite::new().await;
    let p = t.published(true, false).await;
    for who in ["other", "teacher2", ""] {
        assert_eq!(t.get(who, "exams").await["items"], json!([]));
        t.call(who, "GET", &p, Value::Null, 404).await;
    }
    t.call("other", "POST", &format!("{p}/start"), Value::Null, 404)
        .await;
    t.call("teacher2", "GET", &format!("{p}/manage"), Value::Null, 404)
        .await;
    t.call(
        "student",
        "GET",
        &format!("{p}/files/paper"),
        Value::Null,
        404,
    )
    .await;
    let view = t.get("student", &p).await;
    assert!(view["settings"].get("invites").is_none());
    assert_eq!(
        t.get("teacher", "bank").await["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let a = t.post("student", &format!("{p}/start"), Value::Null).await;
    let path = format!("attempts/{}", a["id"].as_str().unwrap());
    let detail = t.get("student", &path).await;
    assert_eq!(detail["state"], "running");
    assert!(detail["questions"][0].get("correct").is_none());
    assert!(detail["questions"][3].get("rubric").is_none());
    t.get("student", &format!("{p}/files/paper")).await;
    t.call(
        "student",
        "GET",
        &format!("{p}/files/key"),
        Value::Null,
        404,
    )
    .await;
    t.call("other", "GET", &path, Value::Null, 404).await;
    let answers = json!({"1":["B"],"2":["C"],"3":["A"]});
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"submit","version":1,"answers":answers}),
        422,
    )
    .await;
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"pause","version":1,"answers":answers}),
        200,
    )
    .await;
    assert!(t.get("student", &path).await.get("questions").is_none());
    t.call(
        "student",
        "GET",
        &format!("{p}/files/paper"),
        Value::Null,
        404,
    )
    .await;
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"resume","version":2,"answers":{}}),
        200,
    )
    .await;
    assert_eq!(t.get("student", &path).await["answers"], answers);
    t.post(
        "student",
        &format!("{path}/sheet"),
        json!({"meta":{"version":3},"_files":["sheet"]}),
    )
    .await;
    let change = json!({"action":"submit","answers":answers,"version":4});
    t.call("student", "PUT", &path, change.clone(), 200).await;
    t.call("student", "PUT", &path, change, 409).await;
    assert!(worker::tick(&t.s).await.unwrap());
    assert!(!worker::tick(&t.s).await.unwrap());
    let review = format!("{path}/review");
    let r = t.get("teacher", &review).await;
    assert_eq!(r["objective"], 30.0);
    assert_eq!(r["proposed"]["4"]["points"], 40.0);
    let result = format!("{p}/results");
    assert!(t.get("student", &result).await["score"].is_null());
    let mut change = json!({"version":r["version"],"answers":answers,"marks":{"4":{"points":61,"comment":"good"}}});
    t.call("teacher", "POST", &review, change.clone(), 422)
        .await;
    change["marks"]["4"]["points"] = json!(51.5);
    t.call("teacher2", "POST", &review, change.clone(), 404)
        .await;
    t.post("teacher", &review, change).await;
    let r = t.get("student", &result).await;
    assert_eq!(r["score"], 81.5);
    assert_eq!(r["rank"], 1);
    assert!(r.get("board").is_none() && r.get("marks").is_none());
    t.call("other", "GET", &result, Value::Null, 404).await;
}
#[tokio::test]
async fn race_timer_and_scan() {
    let t = Suite::new().await;
    let p = t.published(false, true).await;
    let start = format!("{p}/start");
    let (a, b) = tokio::join!(
        t.post("student", &start, json!({})),
        t.post("student", &start, json!({}))
    );
    assert_eq!(a["id"], b["id"]);
    let aid = a["id"].as_str().unwrap();
    let path = format!("attempts/{aid}");
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"pause","answers":{},"version":1}),
        422,
    )
    .await;
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"save","answers":{"1":["B"]},"version":1}),
        200,
    )
    .await;
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"save","answers":{},"version":1}),
        409,
    )
    .await;
    sqlx::query("UPDATE attempts SET deadline=?")
        .bind(now() - 1)
        .execute(&t.s.db)
        .await
        .unwrap();
    t.call(
        "student",
        "PUT",
        &path,
        json!({"action":"submit","answers":{},"version":2}),
        422,
    )
    .await;
    attempts::expire(&t.s).await.unwrap();
    let result = format!("{p}/results");
    assert_eq!(t.get("student", &result).await["score"], 10.0);
    let batch = format!("{p}/import");
    let file = json!({"meta":{"handle":"other@example.org"},"_files":["sheet"]});
    let scan = t.post("teacher", &batch, file.clone()).await;
    t.call("teacher", "POST", &batch, file, 409).await;
    assert!(worker::tick(&t.s).await.unwrap());
    let review = format!("attempts/{}/review", scan["id"].as_str().unwrap());
    let r = t.get("teacher", &review).await;
    assert_eq!(r["state"], "review");
    assert_eq!(r["answers"]["1"], json!(["A"]));
    t.post(
        "teacher",
        &review,
        json!({"version":r["version"],"answers":{"1":["B"],"2":["C","A"]},"marks":{}}),
    )
    .await;
    let private = t.get("student", &result).await;
    assert_eq!(private["rank"], 2);
    assert!(private.get("board").is_none());
    let mut e = t.get("teacher", &format!("{p}/manage")).await;
    e["settings"]["leaderboard"] = json!(true);
    t.call(
        "teacher",
        "PUT",
        &p,
        json!({"settings":e["settings"],"publish":true,"version":e["version"]}),
        200,
    )
    .await;
    let board = t.get("student", &result).await;
    assert_eq!(board["board"][0], json!({"rank":1,"me":false,"score":30.0}));
    assert_eq!(board["board"][1]["me"], true);
    assert!(!board["board"].to_string().contains("other"));
    assert_eq!(board["board"][1]["rank"], 2);
}
#[tokio::test]
async fn vault_is_write_only_and_authenticated() {
    let t = Suite::new().await;
    let url = "admin/models";
    let key = id();
    let input = json!({"provider":"deepseek","model":"deepseek-flash","key":key});
    t.call("teacher", "PUT", url, input.clone(), 403).await;
    t.call("student", "GET", url, Value::Null, 403).await;
    let r = t.call("admin", "PUT", url, input.clone(), 200).await;
    let first: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM profiles")
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert!(!String::from_utf8_lossy(&first).contains(&key));
    let list = t.get("admin", url).await;
    assert!(!list.to_string().contains(&key));
    assert!(list["items"][0].get("key").is_none());
    t.call("admin", "PUT", url, input, 200).await;
    let second: Vec<u8> = sqlx::query_scalar("SELECT sealed FROM profiles")
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert_ne!(first, second);
    let i = &r["id"];
    t.post(
        "admin",
        "admin/tasks",
        json!({"analyze":i,"read":i,"grade":i,"calculate":i}),
    )
    .await;
    sqlx::query("UPDATE profiles SET provider='openai'")
        .execute(&t.s.db)
        .await
        .unwrap();
    t.call(
        "admin",
        "POST",
        &format!("admin/models/{}/test", i.as_str().unwrap()),
        json!({}),
        503,
    )
    .await;
    t.call(
        "admin",
        "DELETE",
        &format!("admin/models/{}", i.as_str().unwrap()),
        Value::Null,
        200,
    )
    .await;
    assert!(t.get("admin", url).await["tasks"]["grade"].is_null());
}
#[test]
fn rules() {
    let mut cfg: Settings = serde_json::from_value(settings(true)).unwrap();
    cfg.clean().unwrap();
    assert!(!cfg.admits("student@example.org", None));
    assert!(cfg.admits("x", Some("Student@EXAMPLE.ORG")));
    assert_eq!(resumed_deadline(100, 20, 70, 120), 120);
    let qs:Questions=serde_json::from_value(json!([{"kind":"multi","text":"test","options":["a","b","c"],"correct":["B","C"],"points":3.5,"partial":1.25}])).unwrap();
    validate_questions(&qs).unwrap();
    for (value, points) in [
        (json!([]), 0),
        (json!(["C"]), 125),
        (json!(["A", "B"]), 0),
        (json!(["C", "B"]), 350),
    ] {
        assert_eq!(
            objective(&qs, &serde_json::from_value(json!({"1":value})).unwrap()).unwrap(),
            points
        );
    }
    for bad in [json!({"1":["B","B"]}), json!({"1":["Z"]}), json!({"0":[]})] {
        assert!(objective(&qs, &serde_json::from_value(bad).unwrap()).is_err());
    }
}
#[tokio::test]
async fn pending_auto_publish_and_bound_calculation() {
    let t = Suite::new().await;
    let mut cfg = settings(false);
    cfg["precheck"] = json!(false);
    cfg["rules"] = json!("原始分乘以 0.5");
    cfg["maximum"] = json!(50);
    cfg["reports_early"] = json!(true);
    let created = t
        .post(
            "teacher",
            "exams",
            json!({"meta":{"settings":cfg},"_files":["paper","key"]}),
        )
        .await;
    let p = format!("exams/{}", created["id"].as_str().unwrap());
    assert_eq!(
        t.get("teacher", &format!("{p}/manage")).await["state"],
        "analyzing"
    );
    assert_eq!(t.get("", "exams").await["items"], json!([]));
    worker::tick(&t.s).await.unwrap();
    let public = t.get("", &p).await;
    assert_eq!(public["state"], "published");
    assert_eq!(public["points"], 50.0);
    assert!(public["settings"].get("rules").is_none());
    let scan = t
        .post(
            "teacher",
            &format!("{p}/import"),
            json!({"meta":{"handle":"student"},"_files":["sheet"]}),
        )
        .await;
    worker::tick(&t.s).await.unwrap();
    let a = format!("attempts/{}", scan["id"].as_str().unwrap());
    let review = format!("{a}/review");
    let calc = format!("{a}/calculate");
    let r = t.get("teacher", &review).await;
    assert_eq!(r["calculation"]["score"], 30.0);
    let mut input = json!({"version":r["version"],"answers":r["answers"],"marks":r["proposed"]});
    let token = t.post("teacher", &calc, input.clone()).await;
    input["token"] = token["token"].clone();
    input["marks"]["4"] = json!({"points":50,"comment":"复核后报告"});
    t.call("teacher", "POST", &review, input.clone(), 409).await;
    let token = t.post("teacher", &calc, input.clone()).await;
    input["token"] = token["token"].clone();
    let result = t.post("teacher", &review, input.clone()).await;
    assert_eq!(result["score"], 35.0);
    let r = t.get("student", &format!("{p}/results")).await;
    assert_eq!(r["raw"], 70.0);
    assert_eq!(r["report"][3]["comment"], "复核后报告");
    assert_eq!(r["report"].as_array().unwrap().len(), 4);
    assert!(r.get("proposed").is_none());
    let current = t.get("teacher", &review).await;
    input["version"] = current["version"].clone();
    input["marks"]["1"] = json!({"points":10,"comment":"更正识别分数"});
    let token = t.post("teacher", &calc, input.clone()).await;
    input["token"] = token["token"].clone();
    let result = t.post("teacher", &review, input).await;
    assert_eq!(result["score"], 40.0);
    assert_eq!(
        t.get("teacher", &review).await["history"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        t.get("student", &format!("{p}/results")).await["score"],
        40.0
    );
}
#[test]
fn check_calculation_totals() {
    let mut cfg: Settings = serde_json::from_value(settings(false)).unwrap();
    cfg.rules = "scale".into();
    cfg.maximum = Some(15.0);
    let mut calc = Calculation {
        score: 10.5,
        explanation: "加权".into(),
        parts: vec![
            Component {
                label: "卷一".into(),
                points: 12.0,
            },
            Component {
                label: "扣分".into(),
                points: -1.5,
            },
        ],
    };
    assert!(calc.validate(&cfg).is_ok());
    calc.score = 10.0;
    assert!(calc.validate(&cfg).is_err());
    calc.score = 16.0;
    calc.parts[0].points = 17.5;
    assert!(calc.validate(&cfg).is_err());
}
