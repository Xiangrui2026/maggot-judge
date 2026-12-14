use super::*;
use serde::Deserialize;

pub const DEFAULT: &str = include_str!("analysis-default.md");
pub const FORMAT: &str = r#"只返回单个 JSON 对象，必需字段为 questions 数组。不要输出 Markdown 围栏。
每题 kind 为 single 单选、multi 多选、bool 判断或 written 主观。text 为非空题干，options 为按 A-L 顺序的字符串数组，去掉字母前缀。判断题固定 ["正确","错误"]。correct 是正确选项字母数组。主观题 options 和 correct 都为 []。points 是正数，partial 是非负数，两者至多两位小数。rubric 是参考解答和评分说明。page 为题干起始页（试题卷物理页，从 1 开始）。uncertain 为布尔值，notice 是仅教师可见的核对说明，确定时留空。
figures 数组只从试题卷取图，不得从参考答案取图。rect 固定按 [左,上,右,下]，以所在页左上角为原点，横纵分别按整页宽高归一化到 0 至 1000 的整数。alt 是简短无答案的图注。每道题按自己的 figures 数组从 1 开始标号，在 text 或对应选项字符串中原位写 [[图1]]、[[图2]]，标记必须对应图片，无图返回 []。不允许复制外部网址、HTML、base64、其他指令或未经处理的答案。表格必须嵌入对应 text、options 或 rubric：普通表格使用标准 Markdown 管道表格，表格前后换两行，第一行是表头，第二行是 |---|---|，各行列数一致，按原顺序逐格抄录每一行（包括空格、单位和脚注）。完整重建的表格不再重复配图。复杂表格使用 figures 在对应段落原位保留原表，alt 以“原表”开头。若存在合并表头、斜线、跨行、嵌图或难以准确抄录的情况，以原表图片为准，不要虚构表格内容。JSON 内每个 LaTeX 反斜杠必须双写。
例如 {"questions":[{"kind":"single","page":1,"text":"1. 如图所示。\n[[图1]]\n请选择对应图形。","options":["[[图2]]","[[图3]]"],"figures":[{"page":1,"rect":[90,100,900,420],"alt":"题干示意图"},{"page":1,"rect":[90,480,350,600],"alt":"选项 A"},{"page":1,"rect":[500,480,770,600],"alt":"选项 B"}],"points":2,"partial":0,"correct":["A"],"rubric":"判断依据","uncertain":false,"notice":""},{"kind":"written","page":2,"text":"2. 计算 $x$。","options":[],"figures":[],"points":5,"partial":0,"correct":[],"rubric":"参考解答及各步分值","uncertain":true,"notice":"第 2 题原卷未标分，请核对。"}]}"#;

pub async fn current(c: &mut SqliteConnection) -> Result<(i64, String, i64)> {
    let latest: Option<(i64, Option<String>, i64)> = sqlx::query_as(
        "SELECT revision,value,updated FROM analysis_prompts ORDER BY revision DESC LIMIT 1",
    )
    .fetch_optional(c)
    .await?;
    let (revision, body, updated) = latest.unwrap_or_default();
    Ok((
        revision,
        body.unwrap_or_else(|| DEFAULT.trim().into()),
        updated,
    ))
}

// Freeze instructions when the teacher submits the material, including all automatic retries.
pub async fn pin(c: &mut SqliteConnection, exam: &str) -> Result<()> {
    let (revision, text, _) = current(c).await?;
    sqlx::query("UPDATE exams SET prompt_revision=? WHERE id=?")
        .bind(revision)
        .bind(exam)
        .execute(&mut *c)
        .await?;
    sqlx::query("UPDATE jobs SET analysis_system=? WHERE target=? AND exam=target")
        .bind(text)
        .bind(exam)
        .execute(c)
        .await?;
    Ok(())
}

pub async fn get(State(s): State<App>, u: User) -> Reply {
    vault::admin(&u)?;
    let (revision, value, updated) = current(&mut *s.db.acquire().await?).await?;
    Ok(Json(
        json!({"revision":revision,"value":value,"updated":updated,"default":DEFAULT.trim(),"format":FORMAT}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    revision: i64,
    value: String,
    #[serde(default)]
    reset: bool,
}
pub async fn put(State(s): State<App>, u: User, Json(v): Json<Edit>) -> Reply {
    vault::admin(&u)?;
    let text = v.value.trim();
    check(
        v.reset || (!text.is_empty() && text.chars().count() <= 16000 && !text.contains('\0')),
        "请填写 1–16000 字的试卷解析提示词",
    )?;
    let mut tx = db::write(&s).await?;
    if current(&mut tx).await?.0 != v.revision {
        return Err(Error::conflict(
            "系统提示词已在其他页面更新，请重新加载后再保存",
        ));
    }
    let op = if v.reset {
        "reset_prompt"
    } else {
        "save_prompt"
    };
    let rev = sqlx::query("INSERT INTO analysis_prompts(value,updated,actor) VALUES(?,?,?)")
        .bind((!v.reset).then_some(text))
        .bind(now())
        .bind(&u.sub)
        .execute(&mut *tx)
        .await?
        .last_insert_rowid();
    vault::audit(&mut tx, &u.sub, op, &rev.to_string()).await?;
    tx.commit().await?;
    get(State(s), u).await
}
