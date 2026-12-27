//! Teacher-only event stream. Its data is counts and allow-listed stage metadata,
//! never the model's tokens, page content, key, candidate marks or reasoning.
use super::*;
use axum::{
    extract::Path,
    response::sse::{Event, KeepAlive, Sse},
};
use sqlx::types::Json as Data;
use std::{convert::Infallible, future::Future};
use tokio_stream::wrappers::ReceiverStream;

type Message = std::result::Result<Event, Infallible>;
type Sender = tokio::sync::mpsc::Sender<Message>;
#[derive(Clone)]
enum Sink {
    Job(PgPool, i64),
    Preview(Sender),
    Smoke,
}
tokio::task_local! {
    static ACTIVE: Sink;
}
pub async fn diagnose<T>(work: impl Future<Output = T>) -> T {
    ACTIVE.scope(Sink::Smoke, work).await
}
pub async fn during<T>(db: &PgPool, job: i64, work: impl Future<Output = T>) -> T {
    ACTIVE.scope(Sink::Job(db.clone(), job), work).await
}
// Called at most once every few seconds from the decoder and never with model text.
pub async fn pulse(phase: &'static str, streamed: bool, bytes: usize) {
    let Ok(sink) = ACTIVE.try_with(Clone::clone) else {
        return;
    };
    let p = json!({"time":now(),"phase":phase,"stream":streamed,"bytes":bytes});
    match sink {
        Sink::Smoke => {
            if phase == "received" {
                println!(
                    "Synthetic model request finished: mode={} bytes={bytes}",
                    if streamed { "SSE" } else { "JSON" }
                );
            }
        }
        Sink::Job(db, seq) => {
            // A late stream must not replace the status of the new owner.
            if let Ok(mut tx) = db.begin().await
                && queue::fence(&mut tx).await.is_ok()
                && sqlx::query("UPDATE jobs SET pulse=$1 WHERE seq=$2")
                    .bind(Data(p))
                    .bind(seq)
                    .execute(&mut *tx)
                    .await
                    .is_ok()
            {
                let _ = tx.commit().await;
            }
        }
        Sink::Preview(sender) => {
            // A slow browser may skip a progress indicator, never the final value.
            let _ = sender.try_send(Ok(Event::default().data(json!({"pulse":p}).to_string())));
        }
    }
}

fn channel() -> (Sender, Response) {
    let (tx, rx) = tokio::sync::mpsc::channel::<Message>(5);
    let res = Sse::new(ReceiverStream::new(rx))
        .keep_alive(KeepAlive::default())
        .into_response();
    (tx, res)
}

/// A preview is tied to its HTTP client. Only its authorized recipient receives
/// the final validated calculation. No draft text or scoring tokens are streamed.
pub async fn preview(
    headers: &HeaderMap,
    work: impl Future<Output = Reply> + Send + 'static,
) -> Result<Response> {
    if headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()) != Some("text/event-stream") {
        return Ok(work.await?.into_response());
    }
    let (tx, res) = channel();
    tokio::spawn(async move {
        if tx
            .send(Ok(Event::default().data(r#"{"started":true}"#)))
            .await
            .is_err()
        {
            return;
        }
        let reply = tokio::select! {
            _=tx.closed()=> return,
            v=ACTIVE.scope(Sink::Preview(tx.clone()),work)=> v,
        };
        let value = match reply {
            Ok(Json(data)) => json!({"result": data}),
            Err(e) => json!({"status":e.status.as_u16(),"error":e.message}),
        };
        let _ = tx.send(Ok(Event::default().data(value.to_string()))).await;
    });
    Ok(res)
}

pub async fn sheets(c: &mut PgConnection, exam: &str) -> Result<Value> {
    let rows:Vec<(String,Data<Value>)>=sqlx::query_as(
     "SELECT j.target,coalesce(g.progress,'{}')::jsonb || jsonb_build_object(
       'tries',greatest(j.tries,r.tries,q.tries),'due',greatest(j.due,r.due,q.due),'pulse',j.pulse,
       'updated',coalesce(g.updated,0),'saved',(SELECT count(*) FROM grading_parts k WHERE k.attempt=j.target))
      FROM jobs j LEFT JOIN grading_runs g ON g.attempt=j.target AND g.job=j.seq
      LEFT JOIN reduce_jobs r ON r.attempt=j.target AND j.seq=r.job
      LEFT JOIN LATERAL (SELECT max(tries) tries,min(due) due FROM question_jobs
         WHERE job=j.seq AND status='pending' AND tries>0) q ON TRUE
      WHERE j.exam=$1 AND j.target<>j.exam ORDER BY j.seq")
      .bind(exam).fetch_all(c).await?;
    let mut out = json!({});
    for (id, mut p) in rows {
        if p["stage"].is_null() {
            p["stage"] = json!("queued")
        }
        out[id] = p.0;
    }
    Ok(out)
}
/// An exam-wide count, including submitted sheets still being prepared.
/// A pending rubric change masks the previous generation immediately.
pub async fn matrix(c: &mut PgConnection, exam: &str) -> Result<Value> {
    let rows: Vec<Data<Value>>=sqlx::query_scalar(
        "WITH sheets AS (
            SELECT a.id, a.state, j.seq, j.only_question
            FROM attempts a LEFT JOIN jobs j ON j.target=a.id
            WHERE a.exam=$1 AND a.has_sheet AND a.state IN ('queued','review','graded')
        ), totals AS (
            SELECT count(*) n,
              count(*) FILTER(WHERE state <> 'queued' OR only_question IS NOT NULL) settled FROM sheets
        ), reopened AS (
            SELECT only_question, count(*) n FROM sheets
            WHERE only_question IS NOT NULL AND state='queued' GROUP BY only_question
        ), items AS (
            SELECT q.question_no,
              count(*) FILTER(WHERE a.state='queued' AND a.seq=q.job AND q.status IN ('done','dead')) finished,
              count(*) FILTER(WHERE q.status='dead') dead,
              count(*) FILTER(WHERE q.status='dead' AND a.state='graded') dead_graded,
              count(*) FILTER(WHERE q.status='running') running
            FROM question_jobs q JOIN sheets a ON a.id=q.attempt
            WHERE q.exam=$1 AND (a.seq IS NULL OR a.seq=q.job OR a.only_question<>q.question_no)
            GROUP BY q.question_no
        )
        SELECT jsonb_build_object('number',x.number,'total',t.n,
           'done',t.settled-coalesce(r.n,0)+coalesce(i.finished,0),
           'dead',coalesce(i.dead,0),'running',coalesce(i.running,0))
           || CASE WHEN i.dead_graded>0 THEN jsonb_build_object('deadGraded',i.dead_graded) ELSE '{}'::jsonb END
        FROM questions x CROSS JOIN totals t LEFT JOIN items i ON i.question_no=x.number
        LEFT JOIN reopened r ON r.only_question=x.number
        WHERE x.exam=$1 AND x.item->>'kind'='written' AND t.n>0 ORDER BY x.number")
        .bind(exam).fetch_all(c).await?;
    Ok(Value::Array(rows.into_iter().map(|v| v.0).collect()))
}
async fn snapshot(s: &App, eid: &str, teacher: &User) -> Result<Value> {
    let mut tx = s.db.begin().await?;
    let e = db::exam(&mut tx, eid).await?;
    e.manage(teacher)?;
    let mut data = json!({"version":e.version,"state":e.state});
    if e.state == "analyzing" {
        data["analysis"] = agent::status(&mut tx, eid).await?;
    }
    if e.state == "published" {
        data["sheets"] = sheets(&mut tx, eid).await?;
        data["matrix"] = matrix(&mut tx, eid).await?;
    }
    Ok(data)
}
pub async fn events(State(s): State<App>, u: User, Path(eid): Path<String>) -> Result<Response> {
    let first = snapshot(&s, &eid, &u).await?;
    let (tx, res) = channel();
    tokio::spawn(async move {
        let mut last = None;
        let mut data = first;
        // A bounded connection rechecks live IAM authorization on reconnect.
        for _ in 0..30 {
            let active = data["state"] == "analyzing"
                || data["sheets"].as_object().is_some_and(|a| !a.is_empty());
            if last.as_ref() != Some(&data) {
                let event = Event::default()
                    .data(data.to_string())
                    .retry(Duration::from_secs(2));
                if tx.send(Ok(event)).await.is_err() {
                    break;
                }
                last = Some(data);
            }
            if !active {
                break;
            }
            tokio::select! {
              _=tx.closed()=>break,
              _=tokio::time::sleep(Duration::from_secs(2))=>{}
            }
            data = match snapshot(&s, &eid, &u).await {
                Ok(v) => v,
                Err(_) => break,
            };
        }
    });
    Ok(res)
}
