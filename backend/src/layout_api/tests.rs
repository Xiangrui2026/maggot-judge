use super::*;
use axum::{
    Router,
    body::Bytes,
    routing::{get, post, put},
};
use std::{
    io::Write,
    sync::atomic::{AtomicUsize, Ordering::SeqCst},
};

fn archive(name: &str, data: Value) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
    for (path, bytes) in [
        ("full.md", b"ignored".to_vec()),
        (name, serde_json::to_vec(&data).unwrap()),
        ("images/page.png", vec![2, 3, 4]),
    ] {
        zip.start_file(path, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}
fn sample() -> Vec<u8> {
    archive(
        "page/page_content_list.json",
        json!([
           {"type":"image","img_path":"images/page.png","bbox":[100.6,200,300,555],"page_idx":0,"image_caption":["图1"],"score":0.97},
           {"type":"table","bbox":[0,0,500,500]},
           {"type":"equation","bbox":[500,500,999,999]},
           {"type":"text","bbox":[0,0,100,100],"text":"A"},
           {"type":"header","bbox":[0,0,100,30]},
           {"type":"figure","bbox":[5,6,7,8],"page_idx":1},
           {"type":"image","bbox":[50,100,2002,800]},
           {"type":"image","bbox":[500,200,500,300]}
        ]),
    )
}

#[test]
fn validated_one_page_content_list_and_storage_destinations() {
    let boxes = unpack(13, sample()).unwrap();
    assert_eq!(boxes.len(), 5);
    assert_eq!(boxes[0].rect, [101, 200, 300, 555]);
    assert_eq!(boxes[0].page, 13);
    assert_eq!(boxes[0].text.as_deref(), Some("图1"));
    assert_eq!(boxes[0].source, Source::LayoutApi);
    assert_eq!(boxes[1].kind, ElementKind::Table);
    assert_eq!(boxes[2].kind, ElementKind::Formula);
    assert_eq!(boxes[4].kind, ElementKind::Header);
    assert_eq!(sample_visuals(&boxes).unwrap(), 3);
    assert!(sample_visuals(&boxes[3..]).is_err());
    let mut tiny = boxes[0].clone();
    tiny.rect = [20, 20, 22, 23];
    assert!(sample_visuals(&[tiny]).is_err());
    assert!(unpack(1, vec![]).is_err());
    assert!(unpack(1, archive("../page_content_list.json", json!([]))).is_err());
    assert!(
        unpack(
            1,
            archive(
                "content_list.json",
                json!([{"page_idx":1,"bbox":[100,200,300,400]}])
            )
        )
        .is_err()
    );
    assert!(
        unpack(
            1,
            archive(
                "content_list.json",
                json!([{"text":"a".repeat(JSON_LIMIT+1)}])
            )
        )
        .is_err()
    );
    let m = MinerU::new("vlm".into(), "synthetic-key".into(), None).unwrap();
    for invalid_url in [
        "file:///tmp/other",
        "http://mineru.oss-cn-shanghai.aliyuncs.com/file",
        "https://cdn-mineru.openxlab.org.cn.invalid/results",
        "https://127.0.0.1/",
        "https://a@mineru.oss-cn-shanghai.aliyuncs.com/file",
        "https://mineru.oss-cn-shanghai.aliyuncs.com:4443/file",
    ] {
        assert!(m.signed(&json!(invalid_url), false).is_err());
    }
    let cdn = json!("https://cdn-mineru.openxlab.org.cn/sample.zip");
    assert!(m.signed(&cdn, false).is_ok());
    assert!(m.signed(&cdn, true).is_err());
    assert!(
        m.signed(
            &json!("https://mineru.oss-cn-shanghai.aliyuncs.com/api-upload/test?sig=example"),
            true
        )
        .is_ok()
    );
    assert!(!valid_batch("../another"));
    assert!(!valid_batch("task?param=1"));
}

struct Mock {
    url: String,
    apply: AtomicUsize,
    put: AtomicUsize,
    poll: AtomicUsize,
    zip: AtomicUsize,
    invalid_key: AtomicBool,
}

async fn apply(State(s): State<Arc<Mock>>, h: HeaderMap, Json(v): Json<Value>) -> Response {
    assert_eq!(h[header::AUTHORIZATION], "Bearer synthetic-auth");
    assert_eq!(v["files"][0]["name"], "page.jpg");
    assert_eq!(v["model_version"], "vlm");
    assert_eq!(v["enable_table"], true);
    let count = s.apply.fetch_add(1, SeqCst);
    if s.invalid_key.load(SeqCst) {
        return Json(json!({"code":"A0211","msg":"secret-service-echo"})).into_response();
    }
    if count == 0 {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    Json(json!({"code":0,"data":{"batch_id":"test-batch-1","file_urls":[format!("{}/put?signature=temporary",s.url)]}})).into_response()
}
async fn upload(State(s): State<Arc<Mock>>, h: HeaderMap, body: Bytes) -> StatusCode {
    assert!(!h.contains_key(header::AUTHORIZATION));
    assert!(!h.contains_key(header::CONTENT_TYPE));
    assert_eq!(body.as_ref(), b"one synthetic page");
    s.put.fetch_add(1, SeqCst);
    StatusCode::OK
}
async fn poll(State(s): State<Arc<Mock>>, h: HeaderMap) -> Json<Value> {
    assert_eq!(h[header::AUTHORIZATION], "Bearer synthetic-auth");
    let n = s.poll.fetch_add(1, SeqCst);
    let item = if n == 0 {
        json!({"state":"running"})
    } else {
        json!({"state":"done","full_zip_url":format!("{}/result?sig=temporary",s.url)})
    };
    Json(json!({"code":0,"data":{"extract_result":[item]}}))
}
async fn result(State(s): State<Arc<Mock>>, h: HeaderMap) -> Vec<u8> {
    assert!(!h.contains_key(header::AUTHORIZATION));
    if s.zip.fetch_add(1, SeqCst) == 0 {
        return b"interrupted".to_vec();
    }
    sample()
}

#[tokio::test]
async fn mineru_signed_upload_throttling_resume_and_partial_fallback() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let state = Arc::new(Mock {
        url: format!("http://{}", listener.local_addr().unwrap()),
        apply: 0.into(),
        put: 0.into(),
        poll: 0.into(),
        zip: 0.into(),
        invalid_key: false.into(),
    });
    let server = Router::new()
        .route("/file-urls/batch", post(apply))
        .route("/put", put(upload))
        .route("/extract-results/batch/test-batch-1", get(poll))
        .route("/result", get(result))
        .with_state(state.clone());
    let task = tokio::spawn(async move { axum::serve(listener, server).await.unwrap() });
    let db = pg::open(true).await.unwrap();
    sqlx::query("INSERT INTO exams(id,owner,author,settings,state,created,paper_source,key_source) VALUES('x','t','T','{}','analyzing',0,'p','k')")
        .execute(&db).await.unwrap();
    let run = agent::Run::isolated(&db, "x").await.unwrap();
    let mut m = MinerU::new("vlm".into(), "synthetic-auth".into(), Some(&run)).unwrap();
    m.server = Some(state.url.clone());
    m.client = reqwest::Client::builder().no_proxy().build().unwrap();
    let pages = [b"one synthetic page".to_vec()];
    // Failed download retains the remote batch, not a bad page result.
    assert!(run.online(&m, &pages).await.unwrap().is_empty());
    assert_eq!(state.apply.load(SeqCst), 2);
    assert_eq!(state.put.load(SeqCst), 1);
    assert_eq!(
        run.load::<String>("mineru-batch-p1")
            .await
            .unwrap()
            .as_deref(),
        Some("test-batch-1")
    );
    assert!(
        run.load::<Vec<LayoutBox>>("layout-api-p1")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(run.online(&m, &pages).await.unwrap().len(), 5);
    assert_eq!(run.online(&m, &pages).await.unwrap().len(), 5);
    assert_eq!(state.put.load(SeqCst), 1);
    assert_eq!(state.poll.load(SeqCst), 3);
    assert_eq!(state.zip.load(SeqCst), 2);
    state.invalid_key.store(true, SeqCst);
    let pages = vec![b"one synthetic page".to_vec(); 12];
    let partial = run.online(&m, &pages).await.unwrap();
    assert_eq!(partial.len(), 5);
    assert!(partial.iter().all(|b| b.page == 1));
    let calls = state.apply.load(SeqCst);
    assert!((3..=2 + limits::setting("MINERU_CONCURRENCY", 2)).contains(&calls));
    assert_eq!(state.put.load(SeqCst), 1);
    let parts: Vec<String> = sqlx::query_scalar("SELECT value::text FROM analysis_parts")
        .fetch_all(&db)
        .await
        .unwrap();
    for secret in [
        "synthetic-auth",
        "temporary",
        "secret-service-echo",
        "signature",
        "one synthetic page",
    ] {
        assert!(!parts.iter().any(|entry| entry.contains(secret)));
    }
    task.abort();
}

#[test]
fn restored_rotation_and_nested_captions_use_the_uploaded_jpeg_coordinates() {
    let mut zip = zip::ZipWriter::new(Cursor::new(vec![]));
    let blocks =
        json!([{"page_idx":0,"type":"image","bbox":[100,200,300,450],"image_caption":["图1"]}]);
    let middle = json!({
        "extensions":{"mineru_source_transforms":{"0":[[0,-1,1],[1,0,0],[0,0,1]]}},
        "pages":[{"page_idx":0,"blocks":[{"type":"image","bbox":[0.09,0.2,0.3,0.5],
            "content":[{"type":"image_caption","bbox":[0.1,0.46,0.3,0.48]},
            {"type":"image_body","bbox":[0.101,0.2,0.3,0.45]}]},
            {"type":"image","bbox":[0.62,0.2,0.81,0.45]}]}]
    });
    for (name, data) in [("paper_content_list.json", blocks), ("layout.json", middle)] {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&serde_json::to_vec(&data).unwrap()).unwrap();
    }
    let out = unpack(5, zip.finish().unwrap().into_inner()).unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[0].rect, [550, 100, 800, 300]);
    assert_eq!(out[1].rect, [520, 100, 540, 300]);
    assert_eq!(out[1].kind, ElementKind::Caption);
    assert_eq!(out[1].page, 5);
    assert_eq!(out[1].id, 2);
    assert_eq!(out[2].kind, ElementKind::Figure);
    assert_eq!(out[2].rect, [550, 620, 800, 810]);

    let invalid_matrix = json!({"extensions":{"mineru_source_transforms":{"0":[[0,0,0]]}}});
    assert!(unpack(1, archive("layout.json", invalid_matrix)).is_err());
    let older = json!({"pdf_info":[{"page_idx":0,"page_size":[500,800],
        "para_blocks":[{"type":"table","bbox":[45,150,305,465],"blocks":[
            {"type":"table_body","bbox":[50,160,300,400]},
            {"type":"table_caption","bbox":[130,404,220,424]}
        ]}],"discarded_blocks":[{"type":"header","bbox":[0,0,500,40]}]}]});
    let out = unpack(4, archive("page/layout.json", older)).unwrap();
    assert_eq!(out.len(), 3);
    assert_eq!(out[0].kind, ElementKind::Table);
    assert_eq!(out[0].rect, [100, 200, 600, 500]);
    assert_eq!(out[1].rect, [260, 505, 440, 530]);
    assert_eq!(out[2].kind, ElementKind::Header);
}

#[test]
fn large_ocr_output_preserves_geometry_and_short_axis_labels_with_a_page_budget() {
    let block = json!({"type":"text","bbox":[10,100,900,120],"text":"测试".repeat(900)});
    let mut list = vec![block; 64];
    list.push(json!({"type":"text","bbox":[210,700,221,730],"text":"单位"}));
    let out = unpack(1, archive("content_list.json", Value::Array(list))).unwrap();
    assert_eq!(out.len(), 65);
    assert_eq!(out.last().unwrap().text.as_deref(), Some("单位"));
    let retained = out
        .iter()
        .filter_map(|b| b.text.as_ref())
        .map(String::len)
        .sum::<usize>();
    assert!(retained <= OCR_PAGE_LIMIT);
}
