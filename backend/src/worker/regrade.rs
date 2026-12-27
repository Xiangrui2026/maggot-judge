//! The only permitted post-submission question edit is the rubric of a
//! specific written item. Historical teacher reviews remain immutable.
use super::*;
use axum::extract::Path;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Request {
    version: i64,
    rubric: String,
    #[serde(default)]
    confirm_graded: bool,
    graded_count: Option<usize>,
}
pub async fn regrade(
    State(s): State<App>,
    u: User,
    Path((exam_id, number)): Path<(String, u32)>,
    Json(v): Json<Request>,
) -> Reply {
    let mut tx = write(&s).await?;
    let e = exam(&mut tx, &exam_id).await?;
    e.manage(&u)?;
    if e.version != v.version {
        return Err(Error::conflict("试卷已更新，请刷新页面"));
    }
    check(e.state == "published", "只能重阅已发布考试的主观题")?;
    let mut qs = questions(&mut tx, &exam_id).await?;
    let q = qs
        .get_mut(number.wrapping_sub(1) as usize)
        .filter(|q| q.written())
        .ok_or_else(|| Error::bad("请选择有效的主观题"))?;
    let rubric = v.rubric.trim();
    check(
        !rubric.is_empty() && !rubric.contains('\0'),
        "评分标准不能为空",
    )?;
    let changed = q.rubric.trim() != rubric;
    q.rubric = rubric.to_owned();
    validate_publication(&qs)?;
    // Submitted state transitions use the same transaction lock. Avoid
    // changing rules beneath an active grade or a recoverable failed sheet.
    let busy: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM attempts WHERE exam=$1 AND state IN ('queued','failed'))",
    )
    .bind(&exam_id)
    .fetch_one(&mut *tx)
    .await?;
    check(!busy, "请等待本场阅卷结束并处理失败答卷后再重阅")?;
    let eligible:Vec<(String,String)>=sqlx::query_as(
        "SELECT a.id,a.state FROM attempts a LEFT JOIN question_jobs q ON q.attempt=a.id AND q.question_no=$2
         WHERE a.exam=$1 AND a.has_sheet AND a.state IN ('review','graded')
           AND ($3 OR q.status='dead') AND coalesce(a.reviewed,a.proposed) IS NOT NULL FOR UPDATE OF a")
        .bind(&exam_id).bind(i64::from(number)).bind(changed).fetch_all(&mut *tx).await?;
    check(
        !eligible.is_empty(),
        if changed {
            "暂无可重阅的答卷"
        } else {
            "请修改评分标准，或选择存在自动评分失败的题目"
        },
    )?;
    let graded = eligible
        .iter()
        .filter(|(_, state)| state == "graded")
        .count();
    if v.graded_count.is_some_and(|count| count != graded) {
        return Err(Error::conflict("已登记成绩数量发生变化，请重新确认"));
    }
    check(
        graded == 0 || v.confirm_graded,
        "包含已登记成绩，需确认暂时撤回并重新复核",
    )?;
    sqlx::query("UPDATE questions SET item=$1 WHERE exam=$2 AND number=$3")
        .bind(Data(&qs[number as usize - 1]))
        .bind(&exam_id)
        .bind(i64::from(number))
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE exams SET version=version+1 WHERE id=$1")
        .bind(&exam_id)
        .execute(&mut *tx)
        .await?;
    // One set-based enqueue for large classes. The reviewed baseline may be
    // more recent than the previous machine suggestion on unrelated items.
    let ids = eligible
        .iter()
        .map(|(id, _)| id.clone())
        .collect::<Vec<_>>();
    sqlx::query(
        "WITH moved AS (
        UPDATE attempts SET state='queued',proposed=coalesce(reviewed,proposed),reviewed=NULL,
        calculation=NULL,score=NULL,error=NULL,version=version+1,retry_question=$1
        WHERE id=ANY($2) RETURNING exam,id)
        INSERT INTO jobs(exam,target,priority,only_question) SELECT exam,id,100,$1 FROM moved",
    )
    .bind(i64::from(number))
    .bind(&ids)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM calculations WHERE attempt=ANY($1)")
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    s.pools.notify(Pool::Prep);
    Ok(Json(
        json!({"queued":ids.len(),"graded":graded,"question":number,"version":e.version+1}),
    ))
}
