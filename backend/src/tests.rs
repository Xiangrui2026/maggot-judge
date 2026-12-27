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
        let db = pg::open(true).await.unwrap();
        let s = Arc::new(Service {
            db,
            iam: None,
            source: None,
            vault: vault::Vault::new(&rand::random::<[u8; 32]>(), true).unwrap(),
            origin: "http://127.0.0.1:4200".into(),
            client: reqwest::Client::new(),
            flows: Default::default(),
            rendering: tokio::sync::Semaphore::new(2),
            pools: Default::default(),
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
    sqlx::query("UPDATE attempts SET deadline=$1")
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
    assert_eq!(list["items"][0]["thinking"], "off");
    let path = format!("admin/models/{}/thinking", r["id"].as_str().unwrap());
    t.call("teacher", "PUT", &path, json!({"thinking":"high"}), 403)
        .await;
    t.call(
        "admin",
        "PUT",
        &path,
        json!({"thinking":{"budget":8192}}),
        422,
    )
    .await;
    t.call("admin", "PUT", &path, json!({"thinking":"high"}), 200)
        .await;
    assert_eq!(
        sqlx::query_scalar::<_, Vec<u8>>("SELECT sealed FROM profiles")
            .fetch_one(&t.s.db)
            .await
            .unwrap(),
        first
    );
    t.call("admin", "PUT", url, input, 200).await;
    assert_eq!(t.get("admin", url).await["items"][0]["thinking"], "high");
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
#[tokio::test]
async fn prompts_are_admin_only_and_frozen_at_submission() {
    let t = Suite::new().await;
    let url = "admin/analysis-prompt";
    for user in ["student", "teacher"] {
        t.call(user, "GET", url, json!(null), 403).await;
        t.call(
            user,
            "PUT",
            url,
            json!({"revision":0,"value":"change"}),
            403,
        )
        .await;
    }
    let initial = t.get("admin", url).await;
    assert!(initial["value"].as_str().unwrap().contains("保留配图"));
    let custom = json!({"revision":0,"value":"按栏阅读，先左后右。"});
    let r = t.call("admin", "PUT", url, custom.clone(), 200).await;
    t.call("admin", "PUT", url, custom, 409).await;
    let mut cfg = settings(false);
    cfg["parse_note"] = json!("第 1 题两个选项是图片。");
    let id = t
        .post(
            "teacher",
            "exams",
            json!({"meta":{"settings":cfg},"_files":["paper","key"]}),
        )
        .await;
    let p = format!("exams/{}", id["id"].as_str().unwrap());
    let reset = t
        .call(
            "admin",
            "PUT",
            url,
            json!({"revision":r["revision"],"reset":true,"value":""}),
            200,
        )
        .await;
    assert_eq!(initial["value"], reset["value"]);
    let system: String = sqlx::query_scalar("SELECT analysis_system FROM jobs")
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert_eq!(system, r["value"]);
    let (sys, user) = ai::AnalysisInput {
        catalog: &Default::default(),
        system: &system,
        scoring: "每题两分",
        note: cfg["parse_note"].as_str().unwrap(),
        layout: &layout::Layout::default(),
        paper: &[],
        key: &[],
    }
    .messages();
    assert!(sys.contains(&system) && sys.contains("figures") && !sys.contains("每题两分"));
    assert!(user.contains("每题两分") && user.contains("两个选项是图片"));
    worker::tick(&t.s).await.unwrap();
    let m = format!("{p}/manage");
    let mut e = t.get("teacher", &m).await;
    assert_eq!(e["promptRevision"], r["revision"]);
    assert_eq!(e["settings"]["parse_note"], cfg["parse_note"]);
    e["settings"]["parse_note"] = json!("new prompt");
    t.call(
        "teacher",
        "PUT",
        &p,
        json!({"version":e["version"],"settings":e["settings"],"publish":true}),
        422,
    )
    .await;
    cfg["precheck"] = json!(false);
    t.post(
        "teacher",
        &format!("{p}/retry"),
        json!({"meta":{"settings":cfg,"version":e["version"]},"_files":[]}),
    )
    .await;
    worker::tick(&t.s).await.unwrap();
    assert_eq!(
        t.get("teacher", &m).await["promptRevision"],
        reset["revision"]
    );
    let view = t.get("student", &p).await;
    assert!(view["settings"].get("parse_note").is_none());
}

#[tokio::test]
async fn compatible_keys_cannot_be_redirected_or_reused_by_another_endpoint() {
    let t = Suite::new().await;
    let key = id();
    let url = "admin/models";
    let mut body = json!({"provider":"compatible","model":"vision-v1","key":key,"endpoint":"https://api.example.org/v1"});
    let a = t.call("admin", "PUT", url, body.clone(), 200).await;
    t.call("admin", "PUT", url, body.clone(), 409).await;
    body["endpoint"] = json!("https://models.example.com/custom");
    let b = t.call("admin", "PUT", url, body.clone(), 200).await;
    assert_ne!(a["id"], b["id"]);
    body["replace"] = a["id"].clone();
    t.call("admin", "PUT", url, body.clone(), 409).await;
    let models = t.get("admin", url).await;
    assert_eq!(models["items"].as_array().unwrap().len(), 2);
    assert!(!models.to_string().contains(&key));
    sqlx::query(
        "UPDATE profiles SET endpoint='https://example.org/v1/chat/completions' WHERE id=$1",
    )
    .bind(a["id"].as_str().unwrap())
    .execute(&t.s.db)
    .await
    .unwrap();
    let test = format!("{url}/{}/test", a["id"].as_str().unwrap());
    let r = t.call("admin", "POST", &test, json!({}), 503).await;
    assert!(r["error"].as_str().unwrap().contains("密钥不可用"));
}

#[tokio::test]
async fn vector_art_table_and_missing_figure_recovery() {
    let t = Suite::new().await;
    let (images, words) = papers::render(&t.s, &fixture::illustrated()).await.unwrap();
    let layout = layout::detect(&images, &words).unwrap();
    assert_eq!(layout.regions.len(), 3, "{layout:?}");
    assert!(layout.scans.is_empty());
    let mut qs:Questions=serde_json::from_value(json!([{"kind":"single","text":"1. Which?","options":["[[图1]]","[[图2]]"],"correct":["B"],"points":2,"page":1,"figures":[layout.regions[0],layout.regions[1]]},{"kind":"written","text":"2. Calculate","rubric":"x=3","points":5,"page":1}])).unwrap();
    layout::reconcile(&mut qs, &layout, 1).unwrap();
    // An unrelated table on the same page must not be appended to the first question.
    assert!(!qs[0].text.contains("[[图3]]"));
    assert_eq!(qs[0].figures.len(), 2);
    assert!(qs[1].figures.is_empty());
    qs[1].text = "2. Use the table\n[[图1]]\nCalculate".into();
    qs[1].figures = serde_json::from_value(json!([layout.regions[2]])).unwrap();
    layout::reconcile(&mut qs, &layout, 1).unwrap();
    let assets = figures::materialize(&images, &mut qs).unwrap();
    validate_questions(&qs).unwrap();
    assert_eq!(assets.len(), 3);
    for (f, b) in &assets {
        let im = image::load_from_memory(b).unwrap();
        assert!(im.width() > 100 && im.height() > 80);
        assert!(im.width() < 1100 && im.height() < 500);
        assert_eq!(f.page, 1);
        assert!(im.to_luma8().iter().filter(|p| **p < 160).count() > 900);
    }
    let scans = layout::detect(&images, "").unwrap();
    assert_eq!(scans.scans, vec![1]);
    qs[1].figures.clear();
    qs[1].text = "如图所示".into();
    layout::reconcile(&mut qs[1..], &scans, 1).unwrap();
    assert!(qs[1].uncertain);
    assert!(qs[1].figures.is_empty());
}

#[tokio::test]
async fn illustrations_obey_pause_submission_release_ownership_and_bank_copy() {
    let t = Suite::new().await;
    let p = t.published(false, false).await;
    let m = format!("{p}/manage");
    let e = t.get("teacher", &m).await;
    let crop = format!("{p}/figures");
    let page = format!("{p}/pages/1");
    let input = json!({"version":e["version"],"page":1,"rect":[10,10,700,500]});
    t.call("teacher2", "POST", &crop, input.clone(), 404).await;
    t.call("student", "GET", &page, json!(null), 404).await;
    t.get("teacher", &page).await;
    let f = t.post("teacher", &crop, input.clone()).await;
    let path = format!("{crop}/{}", f["id"].as_str().unwrap());
    t.call("student", "GET", &path, json!(null), 404).await;
    t.get("teacher", &path).await;
    let mut qs = e["questions"].clone();
    qs[3]["figures"] = json!([f]);
    qs[3]["text"] = json!("测试图表\n[[图1]]");
    let mut update =
        json!({"questions":qs,"settings":e["settings"],"version":e["version"],"publish":true});
    t.call("teacher", "PUT", &p, update.clone(), 200).await;
    let e = t.get("teacher", &m).await;
    let a = t.post("student", &format!("{p}/start"), json!({})).await;
    let sit = format!("attempts/{}", a["id"].as_str().unwrap());
    t.get("student", &path).await;
    t.call("other", "GET", &path, json!(null), 404).await;
    t.call(
        "teacher",
        "POST",
        &crop,
        json!({"version":e["version"],"page":1,"rect":[0,0,500,500]}),
        422,
    )
    .await;
    t.call(
        "student",
        "PUT",
        &sit,
        json!({"version":1,"action":"pause","answers":{}}),
        200,
    )
    .await;
    t.call("student", "GET", &path, json!(null), 404).await;
    t.call(
        "student",
        "PUT",
        &sit,
        json!({"version":2,"action":"resume","answers":{}}),
        200,
    )
    .await;
    t.post(
        "student",
        &format!("{sit}/sheet"),
        json!({"meta":{"version":3},"_files":["sheet"]}),
    )
    .await;
    t.call(
        "student",
        "PUT",
        &sit,
        json!({"version":4,"action":"submit","answers":{}}),
        200,
    )
    .await;
    worker::tick(&t.s).await.unwrap();
    let review = format!("{sit}/review");
    let r = t.get("teacher", &review).await;
    t.post(
        "teacher",
        &review,
        json!({"version":r["version"],"answers":{},"marks":r["proposed"]}),
    )
    .await;
    t.call("student", "GET", &path, json!(null), 404).await;
    let mut cfg = e["settings"].clone();
    cfg["reports_early"] = json!(true);
    t.call(
        "teacher",
        "PUT",
        &p,
        json!({"version":e["version"],"settings":cfg,"publish":true}),
        200,
    )
    .await;
    t.get("student", &path).await;
    let bank = t.get("teacher", "bank").await;
    assert_eq!(bank["items"][0]["question"]["figures"][0]["id"], f["id"]);
    let p2 = t.published(false, false).await;
    let m2 = t.get("teacher", &format!("{p2}/manage")).await;
    update["version"] = m2["version"].clone();
    t.call("teacher", "PUT", &p2, update.clone(), 200).await;
    t.get(
        "teacher",
        &format!("{p2}/figures/{}", f["id"].as_str().unwrap()),
    )
    .await;
    update["version"] = json!(m2["version"].as_i64().unwrap() + 1);
    update["questions"][3]["figures"][0]["id"] = json!(id());
    t.call("teacher", "PUT", &p2, update, 422).await;
}

#[tokio::test]
async fn duplicates_isolate_students_and_failed_reanalysis_keeps_previous_draft() {
    let t = Suite::new().await;
    let source = t.published(true, false).await;
    t.post("student", &format!("{source}/start"), json!({}))
        .await;
    let route = format!("{source}/duplicate");
    t.call("teacher2", "POST", &route, json!({}), 404).await;
    let id = t.post("teacher", &route, json!({})).await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let draft = format!("exams/{id}");
    let path = format!("{draft}/manage");
    let original = t.get("teacher", &format!("{source}/manage")).await;
    let copy = t.get("teacher", &path).await;
    assert_eq!(copy["state"], "draft");
    assert_eq!(copy["settings"]["precheck"], true);
    assert_eq!(copy["settings"]["private"], true);
    assert_eq!(copy["settings"]["invites"], json!([]));
    assert_eq!(copy["questions"], original["questions"]);
    assert_eq!(copy["attempts"], json!([]));
    assert_eq!(original["attempts"].as_array().unwrap().len(), 1);
    t.call("student", "GET", &draft, json!(null), 404).await;
    let mut settings = copy["settings"].clone();
    settings["invites"] = json!(["student"]);
    settings["parse_note"] = json!("换一份全新试题");
    let retry = format!("{draft}/retry");
    t.post(
        "teacher",
        &retry,
        json!({"meta":{"version":copy["version"],"settings":settings},"_files":["paper","key"]}),
    )
    .await;
    // Simulate damage after upload validation but before the worker processes the new file.
    db::put_pdf(
        &mut t.s.db.acquire().await.unwrap(),
        &id,
        "new-paper",
        b"broken",
    )
    .await
    .unwrap();
    worker::tick(&t.s).await.unwrap();
    let restored = t.get("teacher", &path).await;
    assert_eq!(restored["state"], "failed");
    assert!(restored["error"].as_str().unwrap().contains("已恢复"));
    assert_eq!(restored["settings"], copy["settings"]);
    assert_eq!(restored["questions"], copy["questions"]);
    assert_eq!(restored["pageCount"], 1);
    t.post(
        "teacher",
        &retry,
        json!({"meta":{"version":restored["version"],"settings":settings},"_files":["paper"]}),
    )
    .await;
    db::put_pdf(
        &mut t.s.db.acquire().await.unwrap(),
        &id,
        "new-paper",
        &fixture::illustrated(),
    )
    .await
    .unwrap();
    worker::tick(&t.s).await.unwrap();
    let updated = t.get("teacher", &path).await;
    assert_eq!(updated["state"], "draft");
    assert_eq!(updated["settings"], settings);
    assert_eq!(
        db::pdf(&mut t.s.db.acquire().await.unwrap(), &id, "paper")
            .await
            .unwrap(),
        fixture::illustrated()
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM documents WHERE slot LIKE 'new-%'")
            .fetch_one(&t.s.db)
            .await
            .unwrap(),
        0
    );
    let still_live = t.get("teacher", &format!("{source}/manage")).await;
    for key in ["version", "state", "settings", "questions", "attempts"] {
        assert_eq!(original[key], still_live[key]);
    }
}

#[tokio::test]
async fn embedded_color_picture_and_image_only_scan_are_preserved() {
    let t = Suite::new().await;
    for scan in [false, true] {
        let (pages, words) = papers::render(&t.s, &fixture::bitmap(scan)).await.unwrap();
        let layout = layout::detect(&pages, &words).unwrap();
        let mut qs:Questions=serde_json::from_value(json!([{"text":"1. Colors","kind":"written","page":1,"points":3,"rubric":"blue and orange"}])).unwrap();
        layout::reconcile(&mut qs, &layout, 1).unwrap();
        assert!(qs[0].figures.is_empty());
        let sheet = graphics::Sheet::new(&pages[0]).unwrap();
        let rect = sheet.refine([180, 241, 580, 396], &[]).unwrap();
        qs[0].text = "1. [[图1]] Colors".into();
        qs[0].figures = serde_json::from_value(json!([{"page":1,"rect":rect}])).unwrap();
        let crops = figures::materialize(&pages, &mut qs).unwrap();
        validate_questions(&qs).unwrap();
        assert_eq!(crops.len(), 1);
        assert_ne!(crops[0].0.rect, figures::WHOLE);
        let rgb = image::load_from_memory(&crops[0].1).unwrap().to_rgb8();
        let count = |blue: bool| {
            rgb.pixels()
                .filter(|p| {
                    if blue {
                        p[2] > 120 && p[0] < 70
                    } else {
                        p[0] > 160 && p[2] < 80
                    }
                })
                .count()
        };
        assert!(count(true) > 5000 && count(false) > 5000);
    }
}
#[tokio::test]
async fn large_agent_splits_and_resumes_without_replaying_completed_pages() {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    struct Model {
        split: AtomicBool,
        fail: AtomicBool,
        indexes: AtomicUsize,
        plans: AtomicUsize,
        calls: [AtomicUsize; 9],
        fragments: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl ai::Analysis for Model {
        fn planner(&self) -> Option<&dyn ai::DocumentModel> {
            Some(self)
        }
        async fn analyze(&self, _: ai::AnalysisInput<'_>) -> Result<Questions> {
            panic!("27 pages must not be sent at once")
        }
    }
    #[async_trait::async_trait]
    impl ai::DocumentModel for Model {
        async fn step(
            &self,
            _: &str,
            brief: &str,
            groups: &[(&str, &ai::Pages)],
            field: &str,
        ) -> Result<Value> {
            assert!(groups.iter().all(|(_, g)| g.len() <= 3));
            assert!(groups.iter().map(|(_, g)| g.len()).sum::<usize>() <= 5);
            match field {
                "pages" => {
                    self.indexes.fetch_add(1, SeqCst);
                    if self.split.swap(false, SeqCst) {
                        return Err(Error::batch("HTTP 504"));
                    }
                    Ok(json!(groups[0].1.iter().map(|v|json!({"page":v[0],"summary":"原始页码与题号","figures":if v[0]==9{1}else{0}})).collect::<Vec<_>>()))
                }
                "items" => {
                    if self.plans.fetch_add(1, SeqCst) == 0 {
                        return Ok(json!([{"label":"第1题","paper":[1],"key":[1]}]));
                    }
                    assert!(brief.contains("规划遗漏试卷第 2 页"));
                    Ok(json!((1..=9).map(|n|json!({"label":format!("第 {n} 题"),"paper":[n],"key":[n*2-1,n*2]})).collect::<Vec<_>>()))
                }
                "questions" => {
                    let data: Value = serde_json::from_str(brief).unwrap();
                    let n = data["paper_pages"][0].as_u64().unwrap() as usize;
                    self.calls[n - 1].fetch_add(1, SeqCst);
                    if n == 4 && self.fail.swap(false, SeqCst) {
                        return Err(Error::unavailable("模型服务限流"));
                    }
                    if n == 7 && !data["answer_fragments"].as_array().unwrap().is_empty() {
                        assert_eq!(groups.len(), 1);
                        assert_eq!(data["answer_fragments"].as_array().unwrap().len(), 2);
                    } else if n == 7 {
                        return Err(Error::batch("上游超时 HTTP 504"));
                    }
                    if n == 2 {
                        return Ok(
                            json!([{"kind":"written","source_no":"2","page":n,"points":10,"rubric":"评分说明","text":"2. [[客观1]] 再说明理由。",
                            "embedded":[{"kind":"bool","points":2,"source_no":"2(1)","text":"判断","options":["正确","错误"],"correct":["B"]}]}]),
                        );
                    }
                    Ok(
                        json!([{"kind":"written","page":n,"points":10,"rubric":"评分说明","text":format!("第 {n} 题")}]),
                    )
                }
                "fragment" => {
                    self.fragments.fetch_add(1, SeqCst);
                    Ok(json!("参考步骤和公式"))
                }
                _ => panic!("unexpected request"),
            }
        }
    }
    let t = Suite::new().await;
    use queue::{Pool, QueueBackend};
    let queue_exam = t.published(false, true).await;
    let created = t
        .post(
            "teacher",
            "exams",
            json!({"meta":{"settings":settings(false)},"_files":["paper","key"]}),
        )
        .await;
    let eid = created["id"].as_str().unwrap();
    let ticket = t.s.db.claim(Pool::Parse).await.unwrap().unwrap();
    let exam = db::exam(&mut t.s.db.acquire().await.unwrap(), eid)
        .await
        .unwrap();
    let paper = (1u8..=9).map(|n| vec![n]).collect::<Vec<_>>();
    let key = (1u8..=18).map(|n| vec![n]).collect::<Vec<_>>();
    let layout = layout::Layout::default();
    let input = ai::AnalysisInput {
        catalog: &Default::default(),
        system: "测试",
        note: "跨页",
        scoring: "每题十分",
        paper: &paper,
        key: &key,
        layout: &layout,
    };
    let model = Model {
        split: AtomicBool::new(true),
        fail: AtomicBool::new(true),
        indexes: AtomicUsize::new(0),
        plans: AtomicUsize::new(0),
        calls: Default::default(),
        fragments: AtomicUsize::new(0),
    };
    let batch = t
        .post(
            "teacher",
            &format!("{queue_exam}/import"),
            json!({"meta":{"handle":"other@example.org"},"_files":["sheet"]}),
        )
        .await;
    let run = queue::scope(
        &t.s,
        &ticket,
        agent::Run::start(&t.s, &exam, ticket.job, b"Q", b"A", input.system),
    )
    .await
    .unwrap();
    let (result, dispatched) = tokio::join!(
        queue::scope(&t.s, &ticket, run.process(&model, input)),
        worker::tick(&t.s)
    );
    assert!(dispatched.unwrap());
    let e = result.unwrap_err();
    assert!(e.message.contains("限流") && e.message.contains("第 4"));
    let review = t
        .get(
            "teacher",
            &format!("attempts/{}/review", batch["id"].as_str().unwrap()),
        )
        .await;
    assert_eq!(review["state"], "review");
    let status = agent::status(&mut t.s.db.acquire().await.unwrap(), eid)
        .await
        .unwrap();
    assert_eq!(status["stage"], "extract");
    assert!(status["done"].as_u64().unwrap() < 9);
    assert_eq!(status["total"], 9);
    assert_eq!(model.indexes.load(SeqCst), 11);
    // Simulate an interrupted worker after its siblings committed. Recover
    // through the real lease/reaper path, then verify every part's status.
    sqlx::query("UPDATE parse_jobs SET lease_until=0 WHERE job=$1 AND stage='paper'")
        .bind(ticket.job)
        .execute(&t.s.db)
        .await
        .unwrap();
    worker::reap(&t.s).await.unwrap();
    sqlx::query("UPDATE parse_jobs SET due=0 WHERE job=$1 AND status='pending'")
        .bind(ticket.job)
        .execute(&t.s.db)
        .await
        .unwrap();
    let next = t.s.db.claim(Pool::Parse).await.unwrap().unwrap();
    assert_ne!(ticket.owner, next.owner);
    let resumed = queue::scope(
        &t.s,
        &next,
        agent::Run::start(&t.s, &exam, next.job, b"Q", b"A", input.system),
    )
    .await
    .unwrap();
    let qs = queue::scope(&t.s, &next, resumed.process(&model, input))
        .await
        .unwrap();
    let outstanding: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM parse_jobs WHERE job=$1 AND stage<>'paper' AND status<>'done'",
    )
    .bind(next.job)
    .fetch_one(&t.s.db)
    .await
    .unwrap();
    assert_eq!(outstanding, 0);
    assert_eq!(qs.len(), 10);
    assert_eq!(qs[1].points, 8.);
    assert_eq!(qs[2].source_no, "2(1)");
    assert_eq!(qs[2].key_pages, vec![3, 4]);
    assert_eq!(qs[3].key_pages, vec![5, 6]);
    assert!(qs.iter().all(|q| q.public().get("key_pages").is_none()));
    assert!(qs[9].uncertain && !qs[9].text.contains("[[图1]]"));
    assert_eq!(model.indexes.load(SeqCst), 11);
    assert_eq!(model.plans.load(SeqCst), 2);
    assert_eq!(model.fragments.load(SeqCst), 2);
    for (i, c) in model.calls.iter().enumerate() {
        assert_eq!(c.load(SeqCst), if matches!(i, 3 | 6) { 2 } else { 1 });
    }
    // A different answer key must never reuse old private notes.
    let _ = queue::scope(
        &t.s,
        &next,
        agent::Run::start(&t.s, &exam, next.job, b"Q", b"B", input.system),
    )
    .await
    .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM analysis_parts WHERE exam=$1")
        .bind(eid)
        .fetch_one(&t.s.db)
        .await
        .unwrap();
    assert_eq!(n, 0);
}
#[tokio::test]
async fn dense_paper_preserves_144_distinct_graphs_on_their_physical_pages() {
    let t = Suite::new().await;
    let (pages, words) = papers::render(&t.s, &fixture::dense(9)).await.unwrap();
    assert_eq!(pages.len(), 9);
    let layout = layout::detect(&pages, &words).unwrap();
    assert!(layout.scans.is_empty());
    assert_eq!(layout.regions.len(), 9 * 16);
    let mut qs:Questions = (1..=9).map(|page|{
        let art=layout.regions.iter().filter(|r|r.page==page).collect::<Vec<_>>();
        let body=(1..=16).map(|n|format!("{} $k_{{{n}}} = \\frac{{\\ln 2}}{{t_{{1/2}}}}$",figures::marker(n))).collect::<Vec<_>>().join("\n");
        serde_json::from_value(json!({"kind":"written","text":body,"points":16,"rubric":"One point per plot","page":page,"figures":art})).unwrap()
    }).collect();
    layout::reconcile(&mut qs, &layout, 9).unwrap();
    let crops = figures::materialize(&pages, &mut qs).unwrap();
    validate_questions(&qs).unwrap();
    assert_eq!(crops.len(), 144);
    assert_eq!(
        crops
            .iter()
            .map(|a| &a.0.id)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        144
    );
    for (i, q) in qs.iter().enumerate() {
        assert_eq!(q.text.matches("\\frac").count(), 16);
        assert_eq!(q.figures.len(), 16);
        assert!(
            q.figures
                .iter()
                .all(|f| f.page as usize == i + 1 && f.rect != figures::WHOLE)
        );
    }
}
#[tokio::test]
async fn verified_placements_are_in_context_and_do_not_leak_keys() {
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    struct LayoutJudge(AtomicUsize);
    #[async_trait::async_trait]
    impl ai::DocumentModel for LayoutJudge {
        async fn step(
            &self,
            _: &str,
            brief: &str,
            groups: &[(&str, &ai::Pages)],
            field: &str,
        ) -> Result<Value> {
            self.0.fetch_add(1, SeqCst);
            let args: Value = serde_json::from_str(brief).unwrap();
            assert!(!brief.contains("never-send-the-key"));
            assert!(!brief.contains("原卷第 1 页插图"));
            assert!(!brief.contains("do-not-send-asset-id"));
            if field == "contact" {
                assert_eq!(groups.len(), 1);
                assert_eq!(groups[0].1.len(), 1);
                assert_eq!(args["count"], 3);
                let grid = image::load_from_memory(&groups[0].1[0]).unwrap();
                assert_eq!(grid.width(), 3 * 576);
                return Ok(json!({"ok":[3,1,2],"bad":[]}));
            }
            assert_eq!(field, "assignments");
            assert_eq!(groups.len(), 1);
            let idx = |n, field: &str, find: &str| {
                args["slots"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| {
                        s["question"] == n
                            && s["field"] == field
                            && s["content"].as_str().unwrap().contains(find)
                    })
                    .unwrap()["id"]
                    .as_u64()
                    .unwrap()
            };
            let table = idx(2, "text", "Input");
            assert_eq!(args["boxes"].as_array().unwrap().len(), 3);
            Ok(json!([
                {"question":1,"slot":"option_A","boxes":[1],"action":"keep","kind":"option","alt":"triangle"},
                {"question":1,"slot":"option_B","boxes":[2],"action":"keep","kind":"option","alt":"square"},
                {"question":2,"slot":table,"boxes":[3],"action":"keep","kind":"table","alt":"数据表"},
                {"question":2,"slot":table,"boxes":[99],"action":"keep","alt":"invalid"},
                {"question":2,"slot":table,"boxes":[2,2],"action":"merge","alt":"duplicate"}
            ]))
        }
    }
    let t = Suite::new().await;
    let path = t.published(false, false).await;
    let eid = path.strip_prefix("exams/").unwrap();
    let exam = db::exam(&mut t.s.db.acquire().await.unwrap(), eid)
        .await
        .unwrap();
    let raw = fixture::illustrated();
    let (pages, words) = papers::render(&t.s, &raw).await.unwrap();
    let layout = layout::detect(&pages, &words).unwrap();
    let model = LayoutJudge(AtomicUsize::new(0));
    let run = agent::Run::start(&t.s, &exam, 108, &raw, b"key", "visual")
        .await
        .unwrap();
    let original:Questions=serde_json::from_value(json!([
   {"kind":"single","page":1,"text":"Which shape?\n[[图1]]","figures":[{"id":"do-not-send-asset-id","page":1,"rect":[55,120,530,620],"alt":"原卷第 1 页插图"}],"options":["triangle","square"],"points":3,"correct":["B"],"rubric":"never-send-the-key"},
   {"kind":"written","page":1,"text":"Input and output:\nUse these values.","points":4,"rubric":"never-send-the-key"}
 ])).unwrap();
    for _ in 0..2 {
        let mut qs = original.clone();
        run.align(
            placement::Task {
                model: &model,
                pages: &pages,
                layout: &layout,
                note: "",
                force: true,
            },
            &mut qs,
        )
        .await
        .unwrap();
        assert_eq!(qs[0].text, "Which shape?");
        assert_eq!(qs[0].options, ["triangle[[图1]]", "square[[图2]]"]);
        assert!(qs[1].text.contains("Input and output:\n\n[[图1]]"));
        assert_eq!(qs[1].figures.len(), 1);
        assert_eq!(qs[0].rubric, original[0].rubric);
        if model.0.load(SeqCst) != 2 {
            panic!("verified pages must be resumed from cache")
        }
        layout::reconcile(&mut qs, &layout, 1).unwrap();
        let (qs, assets) = papers::crop_assets(&t.s, &raw, &pages, qs).await.unwrap();
        assert_eq!(assets.len(), 3);
        assert!(image::load_from_memory(&assets[0].1).unwrap().height() > 300);
        validate_questions(&qs).unwrap();
    }
}
#[test]
fn embedded_glyphs_and_backgrounds_are_not_illustrations() {
    let r = graphics::rectangles(
        r#"<page number="2" width="1000" height="1000">
 <image top="0" left="0" width="1000" height="1000"/>
 <image top="30" left="42" width="680" height="21"/>
 <image top="330" left="80" width="9" height="16"/>
 <image top="400" left="150" width="260" height="240"/>"#,
    );
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].page, 2);
    assert_eq!(r[0].rect, [150, 400, 410, 640]);
}
#[tokio::test]
async fn realign_only_on_own_unpublished_copy_preserves_other_material() {
    let t = Suite::new().await;
    let source = t.published(false, false).await;
    let exam = t.get("teacher", &format!("{source}/manage")).await;
    t.call(
        "teacher",
        "POST",
        &format!("{source}/realign"),
        json!({"version":exam["version"]}),
        422,
    )
    .await;
    let copy = t
        .post("teacher", &format!("{source}/duplicate"), json!({}))
        .await;
    let id = copy["id"].as_str().unwrap();
    let path = format!("exams/{id}");
    let admin = format!("{path}/manage");
    let retry = format!("{path}/realign");
    let before = t.get("teacher", &admin).await;
    let input = json!({"version":before["version"]});
    t.call("teacher2", "POST", &retry, input.clone(), 404).await;
    t.post("teacher", &retry, input.clone()).await;
    t.call("teacher", "POST", &retry, input, 409).await;
    worker::tick(&t.s).await.unwrap();
    let after = t.get("teacher", &admin).await;
    assert_eq!(after["state"], "draft");
    for k in ["questions", "settings", "promptRevision"] {
        assert_eq!(before[k], after[k]);
    }
    assert_eq!(
        t.get("teacher", &format!("{source}/manage")).await["version"],
        exam["version"]
    );
}
mod live_grading;
mod offline;
#[tokio::test]
async fn manual_key_check_is_required_for_a_draft_with_a_suggested_answer() {
    let t = Suite::new().await;
    let original = t.published(false, true).await;
    let copy = t
        .post("teacher", &format!("{original}/duplicate"), json!({}))
        .await;
    let path = format!("exams/{}", copy["id"].as_str().unwrap());
    let mut draft = t.get("teacher", &format!("{path}/manage")).await;
    let q = &mut draft["questions"][0];
    q["key_check"] = json!("missing");
    q["uncertain"] = json!(true);
    q["rubric"] = json!("参考答案缺失，请教师核对。用排除法解答。");
    let mut changes = json!({"settings":draft["settings"],"questions":draft["questions"],"version":draft["version"],"publish":false});
    t.call("teacher", "PUT", &path, changes.clone(), 200).await;
    t.call("student", "GET", &path, Value::Null, 404).await;
    let current = t.get("teacher", &format!("{path}/manage")).await;
    assert_eq!(current["questions"][0]["rubric"], "用排除法解答。");
    assert_eq!(
        current["questions"][0]["key_note"],
        "参考答案缺失，请教师核对。"
    );
    let saved = db::questions(
        &mut t.s.db.acquire().await.unwrap(),
        copy["id"].as_str().unwrap(),
    )
    .await
    .unwrap();
    assert!(saved[0].rubric.contains("请教师核对"));
    assert!(saved[0].key_note.is_empty());
    changes["questions"] = current["questions"].clone();
    changes["version"] = current["version"].clone();
    changes["publish"] = json!(true);
    t.call("teacher", "PUT", &path, changes.clone(), 422).await;
    let mut without = changes.clone();
    without["questions"] = Value::Null;
    t.call("teacher", "PUT", &path, without, 422).await;
    changes["questions"][0]["uncertain"] = json!(false);
    t.call("teacher", "PUT", &path, changes, 200).await;
    t.get("student", &path).await;
}
mod golden;
mod parallel;
