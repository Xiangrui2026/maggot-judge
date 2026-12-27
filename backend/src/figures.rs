//! Figures are server-created crops of the question paper. No remote URLs, HTML,
//! uploaded fragments, or images from the answer key enter student content.
use super::*;
use axum::extract::Path;
use db::*;
use domain::Question;
use image::{GenericImageView, ImageFormat, Pixel, codecs::jpeg::JpegEncoder};
use serde::{Deserialize, Serialize};
use sqlx::types::Json as Data;
use std::collections::HashSet;

pub type Rect = [u16; 4];
pub const WHOLE: Rect = [0, 0, 1000, 1000];
pub const MAX_PER_QUESTION: usize = 24;

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Figure {
    #[serde(default)]
    pub id: String,
    pub page: u32,
    pub rect: Rect,
    #[serde(default)]
    pub alt: String,
}
pub(crate) fn legacy(f: &Figure) -> bool {
    f.alt == format!("原卷第 {} 页插图", f.page)
        || f.alt == format!("试题原卷第 {} 页", f.page)
        || f.rect == WHOLE
        || f.alt == format!("原页 {} · 图表与公式", f.page)
}
pub fn marker(n: usize) -> String {
    format!("[[图{n}]]")
}
pub fn valid([x, y, right, bottom]: Rect) -> bool {
    right <= 1000 && bottom <= 1000 && x.saturating_add(5) <= right && y.saturating_add(5) <= bottom
}
pub fn validate(q: &Question) -> Result<()> {
    check(q.figures.len() <= MAX_PER_QUESTION, "每题最多 24 张插图")?;
    let mut seen = vec![false; q.figures.len()];
    for text in std::iter::once(&q.text).chain(&q.options) {
        for part in text.split("[[图").skip(1) {
            let n = part
                .split_once("]]")
                .and_then(|(s, _)| s.parse::<usize>().ok())
                .filter(|n| *n > 0 && *n <= q.figures.len() && part.starts_with(&format!("{n}]]")))
                .ok_or_else(|| {
                    Error::bad("找不到对应插图，请检查 [[图1]] 等标记，或重新框选插图")
                })?;
            seen[n - 1] = true;
        }
    }
    for (i, f) in q.figures.iter().enumerate() {
        check(
            seen[i],
            &format!(
                "插图 {} 未放入题干或选项，请插入 {} 或移除该图",
                i + 1,
                marker(i + 1)
            ),
        )?;
        check(
            valid(f.rect) && (1..=50).contains(&f.page) && f.alt.chars().count() <= 120,
            "插图位置或说明无效",
        )?;
        check(
            f.id.len() == 32 && f.id.bytes().all(|b| b.is_ascii_hexdigit()),
            "插图尚未保存，请重新框选",
        )?;
    }
    Ok(())
}
fn decode(bytes: &[u8]) -> Result<image::DynamicImage> {
    // Input is always a JPEG produced by our own bounded Poppler renderer.
    image::load_from_memory_with_format(bytes, ImageFormat::Jpeg)
        .map_err(|_| Error::bad("试卷原页读取失败，请重新解析"))
}
fn boundary(image: &image::DynamicImage, rect: Rect) -> [u32; 4] {
    let (w, h) = image.dimensions();
    let [x, y, r, b] = rect.map(u32::from);
    [
        x * w / 1000,
        y * h / 1000,
        (r * w).div_ceil(1000),
        (b * h).div_ceil(1000),
    ]
}
fn clip(image: &image::DynamicImage, rect: Rect) -> Result<Vec<u8>> {
    check(valid(rect), "请在原页范围内框选更大的区域")?;
    let [left, top, right, bottom] = boundary(image, rect);
    let cut = image.crop_imm(left, top, right - left, bottom - top);
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, 94)
        .encode_image(&cut)
        .map_err(|_| Error::bad("裁切插图失败，请重新选择区域"))?;
    Ok(jpeg)
}

pub type Asset = (Figure, Vec<u8>);
pub fn materialize(pages: &[Vec<u8>], qs: &mut [Question]) -> Result<Vec<Asset>> {
    let mut assets = vec![];
    for (i, bytes) in pages.iter().enumerate() {
        crop_page(i, bytes, qs, &mut assets)?;
    }
    Ok(assets)
}
pub(crate) fn crop_page(
    i: usize,
    bytes: &[u8],
    qs: &mut [Question],
    assets: &mut Vec<Asset>,
) -> Result<()> {
    let mut total: usize = assets.iter().map(|(_, b)| b.len()).sum();
    let mut source = None;
    let mut flagged = HashSet::new();
    for q in qs.iter_mut() {
        for f in &mut q.figures {
            if f.page as usize != i + 1 {
                continue;
            }
            if let Some((stored, _)) = assets
                .iter()
                .find(|(a, _): &&Asset| a.page == f.page && a.rect == f.rect)
            {
                f.id.clone_from(&stored.id);
                continue;
            }
            let jpeg = if f.rect == WHOLE {
                bytes.to_vec()
            } else {
                if source.is_none() {
                    source = Some(decode(bytes)?);
                }
                let image = source.as_ref().unwrap();
                // Sampling four narrow strips needs no second full-page buffer.
                let bounds = boundary(image, f.rect).map(|p| p as usize);
                let dark = |x: usize, y: usize| {
                    x < image.width() as usize
                        && y < image.height() as usize
                        && image.get_pixel(x as u32, y as u32).to_luma()[0] < 165
                };
                if graphics::edge_strokes(bounds, dark).contains(&true) {
                    flagged.insert(f.rect);
                }
                clip(image, f.rect)?
            };
            total += jpeg.len();
            check(
                assets.len() < 400 && total <= 48 * 1024 * 1024,
                "插图过多，请将试卷分成多场或缩小图片范围",
            )?;
            f.id = id();
            assets.push((f.clone(), jpeg));
        }
        if q.figures
            .iter()
            .any(|f| f.page as usize == i + 1 && flagged.contains(&f.rect))
        {
            placement::add_warning(
                q,
                "高清裁图边缘仍有连续笔画，请核对坐标轴、标记和图注是否完整。",
            );
        }
    }
    Ok(())
}
async fn insert(
    c: &mut PgConnection,
    eid: &str,
    f: &Figure,
    bytes: &[u8],
    linked: bool,
) -> Result<()> {
    sqlx::query("INSERT INTO figures(exam,id,page,rect,jpeg,linked) VALUES($1,$2,$3,$4,$5,$6)")
        .bind(eid)
        .bind(&f.id)
        .bind(i64::from(f.page))
        .bind(Data(f.rect))
        .bind(bytes)
        .bind(linked)
        .execute(c)
        .await?;
    Ok(())
}
pub async fn replace_assets(c: &mut PgConnection, eid: &str, assets: &[Asset]) -> Result<()> {
    sqlx::query("DELETE FROM figures WHERE exam=$1")
        .bind(eid)
        .execute(&mut *c)
        .await?;
    for (f, bytes) in assets {
        insert(c, eid, f, bytes, true).await?;
    }
    Ok(())
}
pub async fn store_pages(c: &mut PgConnection, eid: &str, pages: &[Vec<u8>]) -> Result<()> {
    sqlx::query("DELETE FROM paper_pages WHERE exam=$1")
        .bind(eid)
        .execute(&mut *c)
        .await?;
    for (i, bytes) in pages.iter().enumerate() {
        sqlx::query("INSERT INTO paper_pages(exam,page,jpeg) VALUES($1,$2,$3)")
            .bind(eid)
            .bind(i as i64 + 1)
            .bind(bytes.as_slice())
            .execute(&mut *c)
            .await?;
    }
    Ok(())
}

// An imported bank item keeps an independent image snapshot, scoped to the new exam.
// A borrowed id is usable only when it belongs to the same teacher.
pub async fn link(c: &mut PgConnection, e: &Exam, qs: &[Question]) -> Result<()> {
    let mut seen = HashSet::new();
    sqlx::query("UPDATE figures SET linked=false WHERE exam=$1 AND linked=true")
        .bind(&e.id)
        .execute(&mut *c)
        .await?;
    let mut total = 0_i64;
    for (i, q) in qs.iter().enumerate() {
        for f in &q.figures {
            if !seen.insert((&f.id, f.page, f.rect)) {
                continue;
            }
            let existing: Option<i64> = sqlx::query_scalar(
                "SELECT length(jpeg)::bigint FROM figures WHERE exam=$1 AND id=$2 AND page=$3 AND rect::jsonb=$4::jsonb",
            )
            .bind(&e.id)
            .bind(&f.id)
            .bind(i64::from(f.page))
            .bind(Data(f.rect))
            .fetch_optional(&mut *c)
            .await?;
            let size = if let Some(size) = existing {
                sqlx::query("UPDATE figures SET linked=true WHERE exam=$1 AND id=$2")
                    .bind(&e.id)
                    .bind(&f.id)
                    .execute(&mut *c)
                    .await?;
                size
            } else {
                let jpeg:Vec<u8>=sqlx::query_scalar("SELECT f.jpeg FROM figures f JOIN exams e ON e.id=f.exam WHERE f.id=$1 AND e.owner=$2 AND f.page=$3 AND f.rect::jsonb=$4::jsonb AND f.linked=true LIMIT 1")
                .bind(&f.id).bind(&e.owner).bind(i64::from(f.page)).bind(Data(f.rect)).fetch_optional(&mut *c).await?
                .ok_or_else(||Error::bad(format!("第 {} 题的插图不存在或已失效，请重新框选",i+1)))?;
                insert(c, &e.id, f, &jpeg, true).await?;
                jpeg.len() as i64
            };
            total += size;
            check(
                seen.len() <= 400 && total <= 48 * 1024 * 1024,
                "试卷插图过多，请减少大图或重复图片",
            )?;
        }
    }
    sqlx::query("DELETE FROM figures WHERE exam=$1 AND linked=false")
        .bind(&e.id)
        .execute(c)
        .await?;
    Ok(())
}

fn jpeg(bytes: Vec<u8>) -> Response {
    (
        [
            (header::CONTENT_TYPE, "image/jpeg"),
            (header::CONTENT_DISPOSITION, "inline"),
        ],
        bytes,
    )
        .into_response()
}
pub async fn download(
    State(s): State<App>,
    u: User,
    Path((eid, asset)): Path<(String, String)>,
) -> Result<Response> {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &eid).await?;
    let owner = e.owns(&u);
    if !owner {
        let a = mine(&mut c, &eid, &u.sub)
            .await?
            .ok_or_else(Error::missing)?;
        let sitting = e.admits(Some(&u)) && a.state == "running" && !a.expired(&e, now());
        let report =
            a.state == "graded" && (e.settings.reports_early || now() >= e.settings.closes);
        if !sitting && !report {
            return Err(Error::missing());
        }
    }
    let bytes: Vec<u8> = sqlx::query_scalar(
        "SELECT jpeg FROM figures WHERE exam=$1 AND id=$2 AND (linked=true OR $3)",
    )
    .bind(eid)
    .bind(asset)
    .bind(owner)
    .fetch_one(&mut *c)
    .await?;
    Ok(jpeg(bytes))
}

pub async fn page(
    State(s): State<App>,
    u: User,
    Path((eid, n)): Path<(String, u32)>,
) -> Result<Response> {
    let mut c = s.db.begin().await?;
    let e = exam(&mut c, &eid).await?;
    e.manage(&u)?;
    check((1..=50).contains(&n), "请选择有效的原卷页码")?;
    if let Some(bytes) =
        sqlx::query_scalar("SELECT jpeg FROM paper_pages WHERE exam=$1 AND page=$2")
            .bind(&eid)
            .bind(i64::from(n))
            .fetch_optional(&mut *c)
            .await?
    {
        return Ok(jpeg(bytes));
    }
    // On-demand compatibility for exams created before page images were stored.
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM paper_pages WHERE exam=$1")
        .bind(&eid)
        .fetch_one(&mut *c)
        .await?;
    check(
        count == 0 && e.state != "analyzing",
        "当前页不存在，请检查页码",
    )?;
    let raw = pdf(&mut c, &eid, "paper").await?;
    c.commit().await?;
    let pages = papers::images(&s, &raw).await?;
    let mut tx = write(&s).await?;
    if exam(&mut tx, &eid).await?.version != e.version {
        return Err(Error::conflict("试卷已更新，请刷新页面"));
    }
    store_pages(&mut tx, &eid, &pages).await?;
    tx.commit().await?;
    let bytes = pages
        .into_iter()
        .nth(n as usize - 1)
        .ok_or_else(Error::missing)?;
    Ok(jpeg(bytes))
}
#[derive(Deserialize)]
pub struct Crop {
    version: i64,
    page: u32,
    rect: Rect,
}
async fn editable(c: &mut PgConnection, u: &User, eid: &str, v: i64) -> Result<()> {
    let e = exam(c, eid).await?;
    e.manage(u)?;
    if e.version != v {
        return Err(Error::conflict("试卷已更新，请刷新后重新框选"));
    }
    let locked: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attempts WHERE exam=$1)")
        .bind(eid)
        .fetch_one(&mut *c)
        .await?;
    check(
        !locked && e.state != "analyzing",
        "试卷已锁定，不能修改配图",
    )
}
pub async fn crop(
    State(s): State<App>,
    u: User,
    Path(eid): Path<String>,
    Json(input): Json<Crop>,
) -> Reply {
    check(
        valid(input.rect),
        "请在原页范围内框选图片，宽高至少占该页的 0.5%",
    )?;
    let mut c = s.db.begin().await?;
    editable(&mut c, &u, &eid, input.version).await?;
    let bytes: Vec<u8> =
        sqlx::query_scalar("SELECT jpeg FROM paper_pages WHERE exam=$1 AND page=$2")
            .bind(&eid)
            .bind(i64::from(input.page))
            .fetch_one(&mut *c)
            .await?;
    c.commit().await?;
    let f = Figure {
        id: id(),
        page: input.page,
        rect: input.rect,
        alt: "试题插图".into(),
    };
    let _permit = s.rendering.acquire().await.unwrap();
    let jpeg = tokio::task::spawn_blocking(move || clip(&decode(&bytes)?, input.rect))
        .await
        .map_err(|_| Error::unavailable("裁图任务中断，请重试"))??;
    let mut tx = write(&s).await?;
    editable(&mut tx, &u, &eid, input.version).await?;
    let (count, total): (i64, i64) = sqlx::query_as(
        "SELECT count(*),coalesce(sum(length(jpeg)),0) FROM figures WHERE exam=$1 AND linked=false",
    )
    .bind(&eid)
    .fetch_one(&mut *tx)
    .await?;
    check(
        count < 400 && total + jpeg.len() as i64 <= 48 * 1024 * 1024,
        "未保存的插图过多，请先保存试卷",
    )?;
    insert(&mut tx, &eid, &f, &jpeg, false).await?;
    tx.commit().await?;
    Ok(Json(json!(f)))
}

/// Fetch only the linked crops of this question, preserving the original marker
/// numbers even when a previous release auto-attached a page fragment.
pub async fn grading_images(
    pool: &PgPool,
    eid: &str,
    q: &Question,
) -> Result<(Vec<String>, Vec<Vec<u8>>)> {
    let mut labels = Vec::new();
    let mut bytes = Vec::new();
    for (i, f) in q.figures.iter().enumerate().filter(|(_, f)| !legacy(f)) {
        let jpeg: Vec<u8> =
            sqlx::query_scalar("SELECT jpeg FROM figures WHERE exam=$1 AND id=$2 AND linked=true")
                .bind(eid)
                .bind(&f.id)
                .fetch_one(pool)
                .await?;
        labels.push(marker(i + 1));
        bytes.push(jpeg);
    }
    Ok((labels, bytes))
}
