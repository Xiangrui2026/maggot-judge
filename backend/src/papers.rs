use super::*;
use axum::extract::{Multipart, Path};
use db::*;
use serde::{Serialize, de::DeserializeOwned};
use std::{collections::HashMap, process::Stdio};
use tokio::process::Command;
const MAX: usize = 20 * 1024 * 1024;
const PDF_ERROR: &str = "请上传可正常打开、未加密的 PDF，最多 50 页、20 MB";

pub async fn parse<T: DeserializeOwned>(
    mut form: Multipart,
) -> Result<(T, HashMap<String, Vec<u8>>)> {
    let mut meta = None;
    let mut files = HashMap::new();
    while let Some(field) = form.next_field().await.map_err(|_| Error::bad(PDF_ERROR))? {
        let name = field.name().unwrap_or_default().to_owned();
        let bytes = field.bytes().await.map_err(|_| Error::bad(PDF_ERROR))?;
        if name == "meta" && meta.is_none() && bytes.len() <= 1_500_000 {
            meta = Some(
                serde_json::from_slice(&bytes)
                    .map_err(|_| Error::bad("表单信息有误，请检查输入"))?,
            );
        } else {
            check(
                matches!(name.as_str(), "paper" | "key" | "sheet") && !files.contains_key(&name),
                "文件字段无效",
            )?;
            check(bytes.len() <= MAX && bytes.starts_with(b"%PDF-"), PDF_ERROR)?;
            files.insert(name, bytes.to_vec());
        }
    }
    Ok((meta.ok_or_else(|| Error::bad("缺少表单"))?, files))
}
#[derive(sqlx::FromRow, Serialize)]
struct Render {
    id: String,
    title: String,
    has_answers: bool,
    download_until_ms: i64,
}
async fn renders(s: &App, u: &User) -> Result<Vec<Render>> {
    if let Some(pg) = &s.source {
        Ok(sqlx::query_as("SELECT * FROM judge.papers($1)")
            .bind(&u.sub)
            .fetch_all(pg)
            .await?)
    } else {
        Ok(vec![])
    }
}
pub async fn shiku(State(s): State<App>, u: User) -> Reply {
    u.require_teacher()?;
    Ok(Json(json!({"items":renders(&s,&u).await?})))
}
pub async fn source(
    s: &App,
    u: &User,
    file: Option<Vec<u8>>,
    job: Option<String>,
    kind: &str,
) -> Result<(Vec<u8>, String)> {
    let (bytes, label) = match (file, job) {
        (Some(bytes), None) => (bytes, "上传的 PDF".into()),
        (None, Some(job)) if job.len() == 32 && job.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let item = renders(s, u)
                .await?
                .into_iter()
                .find(|r| r.id == job && (kind == "questions" || r.has_answers))
                .ok_or_else(|| Error::bad("石库组卷已过期、无权读取或缺少答案，请重新排版"))?;
            let path = format!("/shiku/{job}-{kind}.pdf");
            let bytes = tokio::fs::read(path)
                .await
                .map_err(|_| Error::unavailable("无法读取石库 PDF，请确认组卷未过期"))?;
            (bytes, format!("石库 · {}", item.title))
        }
        _ => return Err(Error::bad("试卷和答案各需指定一种来源")),
    };
    validate(s, &bytes).await?;
    Ok((bytes, label))
}
pub async fn download(
    State(s): State<App>,
    u: User,
    Path((eid, slot)): Path<(String, String)>,
) -> Result<Response> {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &eid).await?;
    let label = if slot == "key" {
        e.manage(&u)?;
        "answers"
    } else if slot == "paper" {
        if !e.owns(&u) {
            let a = mine(&mut c, &eid, &u.sub)
                .await?
                .ok_or_else(Error::missing)?;
            if !e.admits(Some(&u)) || a.state != "running" || a.expired(&e, now()) {
                return Err(Error::missing());
            }
        }
        "questions"
    } else {
        let a = attempt(&mut c, &slot).await?;
        if a.exam != eid || !(e.owns(&u) || a.student == u.sub) {
            return Err(Error::missing());
        }
        "sheet"
    };
    let bytes = pdf(&mut c, &eid, &slot).await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{label}.pdf\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

// No shell, credentials, caller-provided paths or input filenames reach Poppler.
async fn run(tool: &str, args: &[&str], dir: &std::path::Path, seconds: u64) -> Result<Vec<u8>> {
    let mut cmd = Command::new(tool);
    cmd.args(args)
        .env_remove("MINERU_API_KEY")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(unix)]
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/tmp")
        .env("LANG", "C");
    let result = tokio::time::timeout(Duration::from_secs(seconds), cmd.output())
        .await
        .map_err(|_| Error::bad("PDF 处理超时，请压缩后重试"))?
        .map_err(|_| Error::unavailable("PDF 处理组件不可用"))?;
    check(result.status.success(), PDF_ERROR)?;
    Ok(result.stdout)
}
async fn files(bytes: &[u8]) -> Result<(tempfile::TempDir, usize)> {
    check(bytes.starts_with(b"%PDF-") && bytes.len() <= MAX, PDF_ERROR)?;
    let dir = tempfile::tempdir().map_err(storage)?;
    tokio::fs::write(dir.path().join("doc.pdf"), bytes)
        .await
        .map_err(storage)?;
    let raw = run("pdfinfo", &["doc.pdf"], dir.path(), 12).await?;
    let info = String::from_utf8_lossy(&raw);
    let n = info
        .lines()
        .find_map(|l| l.strip_prefix("Pages:")?.trim().parse::<usize>().ok())
        .unwrap_or_default();
    check(
        (1..=50).contains(&n)
            && info.lines().any(|l| {
                l.strip_prefix("Encrypted:")
                    .is_some_and(|v| v.trim() == "no")
            }),
        PDF_ERROR,
    )?;
    Ok((dir, n))
}
fn storage(_: std::io::Error) -> Error {
    Error::unavailable("PDF 临时存储不可用")
}
pub async fn validate(s: &App, bytes: &[u8]) -> Result<()> {
    let _permit = s.rendering.acquire().await.unwrap();
    files(bytes).await?;
    Ok(())
}
pub async fn images(s: &App, bytes: &[u8]) -> Result<Vec<Vec<u8>>> {
    Ok(render_mode(s, bytes, RenderMode::Sheet).await?.0)
}
enum RenderMode {
    Sheet,
    Key,
    Paper,
}
pub async fn answer_key(s: &App, bytes: &[u8]) -> Result<(Vec<Vec<u8>>, String)> {
    render_mode(s, bytes, RenderMode::Key).await
}
// The TSV also supplies bounded page text for the corresponding extraction.
pub async fn render(s: &App, bytes: &[u8]) -> Result<(Vec<Vec<u8>>, String)> {
    render_mode(s, bytes, RenderMode::Paper).await
}

// SVG is optional. Some Poppler builds lack Cairo. Keep at most one bounded
// SVG per render permit and return just the path geometry, never embedded data.
pub async fn vectors(s: &App, bytes: &[u8], count: usize) -> Vec<layout::Region> {
    let _permit = s.rendering.acquire().await.unwrap();
    let Ok((dir, _)) = files(bytes).await else {
        return vec![];
    };
    let mut out = vec![];
    for page in 1..=count {
        let num = page.to_string();
        let path = dir.path().join("page.svg");
        if run(
            "pdftocairo",
            &["-svg", "-f", &num, "-l", &num, "doc.pdf", "page.svg"],
            dir.path(),
            12,
        )
        .await
        .is_err()
        {
            break;
        }
        if tokio::fs::metadata(&path)
            .await
            .is_ok_and(|f| f.len() <= 8 * 1024 * 1024)
            && let Ok(svg) = tokio::fs::read_to_string(&path).await
            && let Ok(regions) =
                tokio::task::spawn_blocking(move || vector::regions(&svg, page as u32)).await
        {
            out.extend(regions.into_iter().take(128));
        }
        let _ = tokio::fs::remove_file(path).await;
    }
    out
}
async fn render_mode(s: &App, bytes: &[u8], mode: RenderMode) -> Result<(Vec<Vec<u8>>, String)> {
    let _permit = s.rendering.acquire().await.unwrap();
    render_pdf(bytes, mode).await
}
/// Only for the standalone, single-page CLI probe.
pub async fn sample_page() -> Result<Vec<u8>> {
    let (mut pages, _) = render_pdf(&fixture::illustrated(), RenderMode::Sheet).await?;
    pages.pop().ok_or_else(|| Error::bad("未能生成合成试卷页"))
}
async fn render_pdf(bytes: &[u8], mode: RenderMode) -> Result<(Vec<Vec<u8>>, String)> {
    let (dir, n) = files(bytes).await?;
    let path = dir.path().join("words.tsv");
    let mut words = if !matches!(mode, RenderMode::Sheet)
        && run(
            "pdftotext",
            &["-tsv", "-enc", "UTF-8", "doc.pdf", "words.tsv"],
            dir.path(),
            25,
        )
        .await
        .is_ok()
        && tokio::fs::metadata(&path)
            .await
            .is_ok_and(|v| v.len() <= 16 * 1024 * 1024)
    {
        tokio::fs::read_to_string(&path).await.unwrap_or_default()
    } else {
        String::new()
    };
    let _ = tokio::fs::remove_file(path).await;
    // Embedded bitmaps are useful coordinate hints only. Read geometry, never
    // act on external links or keep the XML/embedded image data.
    if matches!(mode, RenderMode::Paper)
        && run(
            "pdftohtml",
            &[
                "-xml",
                "-hidden",
                "-dataurls",
                "-q",
                "doc.pdf",
                "geometry.xml",
            ],
            dir.path(),
            30,
        )
        .await
        .is_ok()
        && tokio::fs::metadata(dir.path().join("geometry.xml"))
            .await
            .is_ok_and(|m| m.len() <= 16 * 1024 * 1024)
        && let Ok(xml) = tokio::fs::read_to_string(dir.path().join("geometry.xml")).await
    {
        for line in xml
            .lines()
            .map(str::trim_start)
            .filter(|l| l.starts_with("<page ") || l.starts_with("<image "))
        {
            words.push('\n');
            words.push_str(line.split(" src=").next().unwrap_or_default());
        }
    }
    let _ = tokio::fs::remove_file(dir.path().join("geometry.xml")).await;
    // The deploy tmpfs is shared by renderers. Consume and unlink a bounded
    // batch before the next Poppler process, even on a 50-page scan.
    let mut out = Vec::with_capacity(n);
    let mut size = 0u64;
    const BATCH: usize = 8;
    for first in (1..=n).step_by(BATCH) {
        let last = (first + BATCH - 1).min(n);
        run(
            "pdftoppm",
            &[
                "-f",
                &first.to_string(),
                "-l",
                &last.to_string(),
                "-scale-to",
                "1754",
                "-jpeg",
                "-jpegopt",
                "quality=82",
                "doc.pdf",
                "page",
            ],
            dir.path(),
            120,
        )
        .await?;
        let mut paths = Vec::new();
        let mut entries = tokio::fs::read_dir(dir.path()).await.map_err(storage)?;
        while let Some(entry) = entries.next_entry().await.map_err(storage)? {
            let path = entry.path();
            let Some(number) = path
                .file_name()
                .and_then(|v| v.to_str())
                .and_then(|v| v.strip_prefix("page-"))
                .and_then(|v| v.strip_suffix(".jpg"))
                .and_then(|v| v.parse::<usize>().ok())
            else {
                continue;
            };
            paths.push((number, path));
        }
        paths.sort_unstable_by_key(|(i, _)| *i);
        check(paths.iter().map(|(i, _)| *i).eq(first..=last), PDF_ERROR)?;
        for (_, path) in paths {
            size += tokio::fs::metadata(&path).await.map_err(storage)?.len();
            check(size <= 30 * 1024 * 1024, "图片总量过大，请压缩 PDF 后重试")?;
            out.push(tokio::fs::read(&path).await.map_err(storage)?);
            tokio::fs::remove_file(&path).await.map_err(storage)?;
        }
    }
    Ok((out, words))
}

// Render at a higher resolution only for pages with approved figures. Process
// one page at a time and use the ordinary original page if upsampling fails.
pub async fn crop_assets(
    s: &App,
    paper: &[u8],
    pages: &[Vec<u8>],
    mut qs: domain::Questions,
) -> Result<(domain::Questions, Vec<figures::Asset>)> {
    let mut assets = Vec::new();
    if qs.iter().all(|q| q.figures.is_empty()) {
        return Ok((qs, assets));
    }
    let _permit = s.rendering.acquire().await.unwrap();
    let (dir, _) = files(paper).await?;
    for (i, source) in pages.iter().enumerate() {
        if !qs
            .iter()
            .flat_map(|q| q.figures.iter())
            .any(|f| f.page as usize == i + 1)
        {
            continue;
        }
        let page = (i + 1).to_string();
        let mut raw = None;
        if run(
            "pdftoppm",
            &[
                "-f",
                &page,
                "-l",
                &page,
                "-scale-to",
                "3000",
                "-singlefile",
                "-jpeg",
                "-jpegopt",
                "quality=95",
                "doc.pdf",
                "detail",
            ],
            dir.path(),
            25,
        )
        .await
        .is_ok()
        {
            raw = tokio::fs::read(dir.path().join("detail.jpg")).await.ok();
        }
        let pixels = raw.unwrap_or_else(|| source.clone());
        (qs, assets) = tokio::task::spawn_blocking(move || {
            figures::crop_page(i, &pixels, &mut qs, &mut assets)?;
            Ok::<_, Error>((qs, assets))
        })
        .await
        .map_err(|_| Error::unavailable("生成高清配图时中断"))??;
    }
    Ok((qs, assets))
}
