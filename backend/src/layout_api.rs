//! MinerU v4 file upload API. Only a rasterized question page leaves this
//! boundary. Signed URLs, bearer tokens and upstream messages never enter logs,
//! progress, or checkpoints. A saved batch ID can be polled after a restart.
use super::*;
use async_trait::async_trait;
use checkpoint::Resumable;
use futures_util::{StreamExt, stream};
use reqwest::{RequestBuilder, Url};
use serde::{Deserialize, Serialize};
use std::io::{Cursor, Read};
use std::sync::atomic::{AtomicBool, Ordering};

mod geometry;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ElementKind {
    Figure,
    Table,
    Formula,
    Caption,
    Text,
    Header,
    Footer,
    Other,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    LayoutApi,
    PdfImage,
    PdfVector,
    FallbackInk,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayoutBox {
    pub id: usize,
    pub page: u32,
    pub kind: ElementKind,
    pub rect: figures::Rect,
    pub confidence: f32,
    pub source: Source,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

// Only an upstream failure may degrade to the local path. Losing ownership
// of the run or failing to persist a batch must stop further paid calls.
#[derive(Debug)]
pub enum PageError {
    Provider(Error),
    Checkpoint(Error),
}
impl From<Error> for PageError {
    fn from(error: Error) -> Self {
        Self::Provider(error)
    }
}
impl From<PageError> for Error {
    fn from(error: PageError) -> Error {
        match error {
            PageError::Provider(e) | PageError::Checkpoint(e) => e,
        }
    }
}
type Detection = std::result::Result<Vec<LayoutBox>, PageError>;
#[async_trait]
pub trait LayoutProvider: Send + Sync {
    async fn detect_page(&self, page: u32, jpeg: &[u8]) -> Detection;
}
impl agent::Run<'_> {
    pub async fn online(
        &self,
        provider: &dyn LayoutProvider,
        pages: &ai::Pages,
    ) -> Result<Vec<LayoutBox>> {
        let parallel =
            limits::setting("PARSE_CONCURRENCY", 3).min(limits::setting("MINERU_CONCURRENCY", 2));
        let mut work = stream::iter(0..pages.len())
            .map(|i| async move {
                let jpeg = &pages[i];
                let page = i as u32 + 1;
                let key = format!("layout-api-p{page}");
                if let Some(saved) = self.load::<Vec<LayoutBox>>(&key).await? {
                    return Ok::<_, Error>(Some(saved));
                }
                queue::start_part(self.checkpoint().pool, "layout", &key, json!({"page":page}))
                    .await?;
                let _slot = queue::permit().await;
                match provider.detect_page(page, jpeg).await {
                    Ok(boxes) => {
                        self.save(&key, &boxes).await?;
                        Ok(Some(boxes))
                    }
                    Err(PageError::Checkpoint(e)) => Err(e),
                    Err(PageError::Provider(_)) => {
                        queue::local_layout(self.checkpoint().pool, &key).await?;
                        Ok(None)
                    }
                }
            })
            .buffer_unordered(parallel);
        let mut out = vec![];
        let (mut done, mut fallback) = (0, 0);
        self.progress("layout", "正在识别试卷版面", 0, pages.len())
            .await?;
        while let Some(boxes) = work.next().await {
            match boxes? {
                Some(b) => out.extend(b),
                None => fallback += 1,
            }
            done += 1;
            self.progress(
                "layout",
                &format!("已识别 {done} 页版面，其中 {fallback} 页使用本地提取"),
                done,
                pages.len(),
            )
            .await?;
        }
        out.sort_by_key(|b| (b.page, b.id));
        Ok(out)
    }
}

pub fn env_token() -> Option<String> {
    env::var("MINERU_API_KEY")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

pub fn token_valid(token: &str) -> bool {
    (8..=4096).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic())
}

pub async fn smoke(model: String) -> Result<()> {
    let token = env_token().ok_or_else(|| Error::bad("当前进程没有 MINERU_API_KEY，未发送请求"))?;
    let api = MinerU::new(model, token, None)?;
    let page = papers::sample_page().await?;
    let boxes = api.detect_page(1, &page).await?;
    let illustrations = sample_visuals(&boxes)?;
    println!(
        "MinerU synthetic page: {} layout boxes, {} usable visual regions",
        boxes.len(),
        illustrations
    );
    Ok(())
}

/// Both probes use the illustrated fixture. An HTTP success with only
/// text (e.g. a changed coordinate format) cannot validate figure cropping.
pub fn sample_visuals(boxes: &[LayoutBox]) -> Result<usize> {
    let illustrations = boxes
        .iter()
        .filter(|b| {
            matches!(
                b.kind,
                ElementKind::Figure | ElementKind::Table | ElementKind::Formula
            ) && graphics::useful(b.rect)
        })
        .count();
    check(
        illustrations > 0,
        "MinerU 已连通，但合成样卷未返回可用的图表或公式区域",
    )?;
    Ok(illustrations)
}

pub struct MinerU<'a> {
    client: reqwest::Client,
    token: String,
    disabled: AtomicBool,
    model: String,
    gate: Arc<limits::Gate>,
    cache: Option<&'a agent::Run<'a>>,
    #[cfg(test)]
    server: Option<String>,
}

const API: &str = "https://mineru.net/api/v4";
const ZIP_LIMIT: usize = 24 * 1024 * 1024;
const JSON_LIMIT: usize = 4 * 1024 * 1024;
const OCR_PAGE_LIMIT: usize = 64 * 1024;
fn invalid() -> Error {
    Error::bad("MinerU 返回的版面结果无效")
}
fn unavailable() -> Error {
    Error::unavailable("MinerU 暂时不可用或请求超时")
}

impl<'a> MinerU<'a> {
    pub fn new(model: String, token: String, cache: Option<&'a agent::Run<'a>>) -> Result<Self> {
        check(
            matches!(model.as_str(), "vlm" | "pipeline"),
            "请选择 MinerU 的 vlm 或 pipeline 模型",
        )?;
        check(
            token_valid(&token),
            "MinerU 密钥格式无效，请仅配置 Token，不含 Bearer 前缀",
        )?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(35))
            .build()
            .map_err(|_| unavailable())?;
        let gate = limits::gate("mineru", API, &token);
        Ok(Self {
            client,
            token,
            disabled: AtomicBool::new(false),
            model,
            gate,
            cache,
            #[cfg(test)]
            server: None,
        })
    }
    fn api(&self) -> &str {
        #[cfg(test)]
        if let Some(server) = self.server.as_deref() {
            return server;
        }
        API
    }
    fn signed(&self, value: &Value, upload: bool) -> Result<Url> {
        let url = Url::parse(value.as_str().ok_or_else(invalid)?).map_err(|_| invalid())?;
        #[cfg(test)]
        if self
            .server
            .as_ref()
            .is_some_and(|s| s == &url.origin().ascii_serialization())
        {
            return Ok(url);
        }
        let host = url.host_str().unwrap_or_default();
        let storage = matches!(
            host,
            "mineru.oss-cn-shanghai.aliyuncs.com"
                | "oss-mineru.openxlab.org.cn"
                | "mineru.oss-accelerate.aliyuncs.com"
        );
        let download = matches!(host, "cdn-mineru.openxlab.org.cn" | "cdn-mineru.mineru.net");
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !(storage || (!upload && download))
        {
            return Err(invalid());
        }
        Ok(url)
    }
    // Retry transport errors on the same operation. In particular a failed
    // poll or ZIP fetch never starts a fresh extraction.
    async fn request(
        &self,
        build: impl Fn() -> RequestBuilder,
        limit: usize,
        control: bool,
    ) -> Result<Vec<u8>> {
        for attempt in 0..3 {
            let permit = self.gate.acquire().await;
            if self.disabled.load(Ordering::Relaxed) {
                return Err(unavailable());
            }
            let response = build().send().await;
            let mut response = match response {
                Ok(r) if r.status().is_success() => r,
                Ok(r) if matches!(r.status().as_u16(), 408 | 429 | 500..=599) => {
                    let seconds = r
                        .headers()
                        .get(header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()?.parse().ok());
                    permit.throttle(seconds);
                    continue;
                }
                Ok(r) if matches!(r.status().as_u16(), 401 | 403) => {
                    if control {
                        self.disabled.store(true, Ordering::Relaxed);
                    }
                    return Err(Error::bad("MinerU 请求未获授权，请核对密钥与额度"));
                }
                Ok(_) => return Err(invalid()),
                Err(_) => {
                    permit.throttle(None);
                    continue;
                }
            };
            if response.content_length().is_some_and(|v| v > limit as u64) {
                return Err(invalid());
            }
            let mut data = Vec::new();
            loop {
                match response.chunk().await {
                    Ok(Some(chunk)) if data.len() + chunk.len() <= limit => {
                        data.extend_from_slice(&chunk)
                    }
                    Ok(Some(_)) => return Err(invalid()),
                    Ok(None) => {
                        if control
                            && serde_json::from_slice::<Value>(&data)
                                .ok()
                                .is_some_and(|v| {
                                    matches!(
                                        v["code"].as_i64(),
                                        Some(-10001 | -60001 | -60010..=-60007)
                                    )
                                })
                        {
                            permit.throttle(None);
                            break;
                        }
                        permit.success();
                        return Ok(data);
                    }
                    Err(_) => {
                        permit.throttle(None);
                        if attempt == 2 {
                            return Err(unavailable());
                        }
                        break;
                    }
                }
            }
        }
        Err(unavailable())
    }
    async fn control(&self, build: impl Fn() -> RequestBuilder) -> Result<Value> {
        let bytes = self
            .request(|| build().bearer_auth(&self.token), 256 * 1024, true)
            .await?;
        let mut v: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if matches!(v["code"].as_str(), Some("A0202" | "A0211")) {
            self.disabled.store(true, Ordering::Relaxed);
            return Err(Error::bad("MinerU 密钥无效或已过期"));
        }
        match v["code"].as_i64() {
            Some(0) if v["data"].is_object() => Ok(v["data"].take()),
            Some(-60018) => {
                self.disabled.store(true, Ordering::Relaxed);
                Err(Error::bad("MinerU 当日解析额度已用完"))
            }
            _ => Err(Error::bad("MinerU 请求未成功，请检查模型和服务额度")),
        }
    }
    async fn extract(&self, page: u32, jpeg: &[u8]) -> Detection {
        let key = format!("mineru-batch-p{page}");
        let cached = match self.cache {
            Some(run) => run
                .load::<String>(&key)
                .await
                .map_err(PageError::Checkpoint)?,
            None => None,
        };
        let batch = if let Some(batch) = cached {
            batch
        } else {
            let input = json!({"files":[{"name":"page.jpg","is_ocr":true}],
                "model_version":self.model,"enable_table":true,"enable_formula":true,"language":"ch"});
            let r = self
                .control(|| {
                    self.client
                        .post(format!("{}/file-urls/batch", self.api()))
                        .json(&input)
                })
                .await?;
            let batch = r["batch_id"]
                .as_str()
                .filter(|s| valid_batch(s))
                .ok_or_else(invalid)?;
            let target = self.signed(&r["file_urls"][0], true)?;
            // No Authorization or Content-Type on the signed PUT.
            self.request(
                || self.client.put(target.clone()).body(jpeg.to_vec()),
                64 * 1024,
                false,
            )
            .await?;
            if let Some(run) = self.cache {
                run.save(&key, &batch)
                    .await
                    .map_err(PageError::Checkpoint)?;
            }
            batch.to_owned()
        };
        if !valid_batch(&batch) {
            return Err(invalid().into());
        }
        for poll in 0..45 {
            if poll > 0 {
                tokio::time::sleep(Duration::from_secs(if poll < 4 { 2 } else { 4 })).await;
            }
            let data = self
                .control(|| {
                    self.client
                        .get(format!("{}/extract-results/batch/{batch}", self.api()))
                })
                .await?;
            let item = &data["extract_result"][0];
            match item["state"].as_str() {
                Some("waiting-file" | "pending" | "running" | "converting") => continue,
                Some("done") => {
                    let url = self.signed(&item["full_zip_url"], false)?;
                    let zip = self
                        .request(|| self.client.get(url.clone()), ZIP_LIMIT, false)
                        .await?;
                    return tokio::task::spawn_blocking(move || unpack(page, zip))
                        .await
                        .map_err(|_| invalid())?
                        .map_err(PageError::Provider);
                }
                _ => return Err(invalid().into()),
            }
        }
        Err(unavailable().into())
    }
}
fn valid_batch(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|v| v.is_ascii_alphanumeric() || matches!(v, b'-' | b'_'))
}
#[async_trait]
impl LayoutProvider for MinerU<'_> {
    async fn detect_page(&self, page: u32, jpeg: &[u8]) -> Detection {
        let _session = self.gate.session().await;
        if self.disabled.load(Ordering::Relaxed) {
            return Err(unavailable().into());
        }
        tokio::time::timeout(Duration::from_secs(210), self.extract(page, jpeg))
            .await
            .map_err(|_| unavailable())?
    }
}

fn element_kind(kind: Option<&str>) -> ElementKind {
    match kind {
        Some("image" | "figure" | "chart" | "image_body" | "chart_body") => ElementKind::Figure,
        Some("table" | "table_body") => ElementKind::Table,
        Some("equation" | "interline_equation" | "display_formula" | "formula") => {
            ElementKind::Formula
        }
        Some(
            "image_caption" | "figure_caption" | "table_caption" | "caption" | "chart_caption",
        ) => ElementKind::Caption,
        Some("text" | "title" | "list") => ElementKind::Text,
        Some("header" | "page_header") => ElementKind::Header,
        Some("footer" | "page_number" | "page_footer" | "page_footnote") => ElementKind::Footer,
        _ => ElementKind::Other,
    }
}

fn member<T: serde::de::DeserializeOwned>(
    zip: &mut zip::ZipArchive<Cursor<Vec<u8>>>,
    name: &str,
) -> Result<T> {
    let file = zip.by_name(name).map_err(|_| invalid())?;
    if file.size() > JSON_LIMIT as u64 || file.enclosed_name().is_none() {
        return Err(invalid());
    }
    let mut src = vec![];
    file.take(JSON_LIMIT as u64 + 1)
        .read_to_end(&mut src)
        .map_err(|_| invalid())?;
    if src.len() > JSON_LIMIT {
        return Err(invalid());
    }
    serde_json::from_slice(&src).map_err(|_| invalid())
}

fn unpack(page: u32, bytes: Vec<u8>) -> Result<Vec<LayoutBox>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| invalid())?;
    if zip.len() > 2048 {
        return Err(invalid());
    }
    // Never unpack paths to disk. Bound and parse at most two JSON members.
    let content = zip
        .file_names()
        .find(|name| {
            name.ends_with("_content_list.json")
                || name.rsplit('/').next() == Some("content_list.json")
        })
        .map(str::to_owned);
    let middle = zip
        .file_names()
        .find(|name| {
            matches!(
                name.rsplit('/').next(),
                Some("layout.json" | "middle_json.json" | "middle.json")
            ) || name.ends_with("_middle.json")
        })
        .map(str::to_owned);
    let list: Vec<Value> = match content.as_deref() {
        Some(name) => member(&mut zip, name)?,
        None if middle.is_some() => Vec::new(),
        None => return Err(invalid()),
    };
    if list.len() > 4096 {
        return Err(invalid());
    }
    let mut out = vec![];
    for v in &list {
        if v.get("page_idx").is_some_and(|p| p.as_u64() != Some(0)) {
            continue;
        }
        let Some(b) = v["bbox"].as_array().filter(|b| b.len() == 4) else {
            continue;
        };
        let mut rect = [0u16; 4];
        if !b.iter().zip(&mut rect).all(|(value, dest)| {
            if let Some(n) = value.as_f64().filter(|v| (0.0..=1000.).contains(v)) {
                *dest = n.round() as u16;
                true
            } else {
                false
            }
        }) || rect[0] >= rect[2]
            || rect[1] >= rect[3]
        {
            continue;
        }
        let kind = element_kind(v["type"].as_str());
        let text = [
            "text",
            "image_caption",
            "table_caption",
            "chart_caption",
            "table_body",
        ]
        .iter()
        .find_map(|k| match &v[*k] {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) if !a.is_empty() => Some(
                a.iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
            _ => None,
        })
        .map(|s| s.trim().chars().take(2048).collect::<String>())
        .filter(|s| !s.is_empty());
        let confidence = v["score"]
            .as_f64()
            .or_else(|| v["confidence"].as_f64())
            .unwrap_or(1.)
            .clamp(0., 1.) as f32;
        out.push(LayoutBox {
            id: out.len() + 1,
            page,
            kind,
            rect,
            confidence,
            source: Source::LayoutApi,
            text,
        });
    }
    let nonempty = !list.is_empty() || content.is_none();
    drop(list);
    if let Some(name) = middle {
        geometry::supplement(page, member(&mut zip, &name)?, &mut out)?;
    }
    if nonempty && out.is_empty() {
        return Err(invalid());
    }
    // Archive members are transient. Bound retained OCR across a long paper,
    // reserving space first for axis labels (at most four Unicode scalars).
    let labels: usize = out
        .iter()
        .filter_map(|b| b.text.as_ref())
        .map(String::len)
        .filter(|&n| n <= 16)
        .sum();
    let mut budget = OCR_PAGE_LIMIT.saturating_sub(labels);
    for (index, item) in out.iter_mut().enumerate() {
        item.id = index + 1;
        if let Some(text) = &item.text
            && text.len() > 16
        {
            if text.len() > budget {
                item.text = None;
            } else {
                budget -= text.len();
            }
        }
    }
    Ok(out)
}
