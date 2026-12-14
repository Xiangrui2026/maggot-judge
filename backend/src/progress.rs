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
    Job(SqlitePool, i64),
    Preview(Sender),
    Smoke,
}
tokio::task_local! {
    static ACTIVE: Sink;
}
pub async fn diagnose<T>(work: impl Future<Output = T>) -> T {
    ACTIVE.scope(Sink::Smoke, work).await
}
pub async fn during<T>(db: &SqlitePool, job: i64, work: impl Future<Output = T>) -> T {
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
            let _ = sqlx::query("UPDATE jobs SET pulse=? WHERE seq=?")
                .bind(Data(p))
                .bind(seq)
                .execute(&db)
                .await;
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

pub async fn sheets(c: &mut SqliteConnection, exam: &str) -> Result<Value> {
    let rows:Vec<(String,Data<Value>)>=sqlx::query_as(
     "SELECT j.target,json_set(coalesce(g.progress,'{}'),'$.tries',j.tries,'$.due',j.due,'$.pulse',json(j.pulse),
       '$.updated',coalesce(g.updated,0),'$.saved',(SELECT count(*) FROM grading_parts k WHERE k.attempt=j.target))
      FROM jobs j LEFT JOIN grading_runs g ON g.attempt=j.target AND g.job=j.seq
      WHERE j.exam=? AND j.target<>j.exam ORDER BY j.seq")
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
