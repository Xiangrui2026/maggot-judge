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
    Ok(render(s, bytes, false).await?.0)
}
// TSV provides word rectangles only for local layout detection. Its raw text is
// never sent to another service, and missing text on scanned sheets is normal.
pub async fn render(s: &App, bytes: &[u8], layout: bool) -> Result<(Vec<Vec<u8>>, String)> {
    let _permit = s.rendering.acquire().await.unwrap();
    let (dir, n) = files(bytes).await?;
    let path = dir.path().join("words.tsv");
    let words = if layout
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
        tokio::fs::read_to_string(path).await.unwrap_or_default()
    } else {
        String::new()
    };
    run(
        "pdftoppm",
        &[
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
    let mut paths = vec![];
    let mut entries = tokio::fs::read_dir(dir.path()).await.map_err(storage)?;
    while let Some(entry) = entries.next_entry().await.map_err(storage)? {
        if entry.path().extension().is_some_and(|s| s == "jpg") {
            paths.push(entry.path())
        }
    }
    paths.sort_by_key(|p| {
        p.file_stem()
            .and_then(|v| v.to_str())
            .and_then(|v| v.strip_prefix("page-"))
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(0)
    });
    check(paths.len() == n, PDF_ERROR)?;
    let mut out = vec![];
    let mut size = 0;
    for path in paths {
        let b = tokio::fs::read(path).await.map_err(storage)?;
        size += b.len();
        check(size <= 30 * 1024 * 1024, "图片总量过大，请压缩 PDF 后重试")?;
        out.push(b)
    }
    Ok((out, words))
}
