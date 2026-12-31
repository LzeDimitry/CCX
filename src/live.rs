use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::task::JoinHandle;
use tokio::time::timeout;

const KINDS: [&str; 2] = ["text", "reasoning"];
const EVENTS: [&str; 9] = [
    "session.text.started",
    "session.text.delta",
    "session.text.ended",
    "session.reasoning.started",
    "session.reasoning.delta",
    "session.reasoning.ended",
    "session.step.ended",
    "session.step.failed",
    "session.idle",
];
const WATCH_TTL: Duration = Duration::from_secs(30);
const ACTIVE_TTL: Duration = Duration::from_millis(850);
const GET_TIMEOUT: Duration = Duration::from_secs(2);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const READ_TIMEOUT: Duration = Duration::from_secs(40);
const RETRY_DELAY: Duration = Duration::from_secs(2);
const MAX_PART_BYTES: usize = 200_000;

#[derive(Default)]
pub struct Live {
    inner: Mutex<Inner>,
    refresh: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Inner {
    active: Option<HashSet<String>>,
    checked: Option<Instant>,
    streams: HashMap<String, Stream>,
    watched: HashMap<String, Instant>,
    task: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Stream {
    id: String,
    parts: HashMap<(i64, String), String>,
    at: i64,
}

impl Live {
    pub(crate) fn invalidate(&self) {
        lock(self).checked = None;
    }
    pub async fn watch(self: &Arc<Self>, sid: &str) {
        let mut inner = lock(self);
        inner
            .watched
            .insert(sid.to_owned(), Instant::now() + WATCH_TTL);
        if inner.task.as_ref().is_none_or(|task| task.is_finished()) {
            let live = Arc::clone(self);
            inner.task = Some(tokio::spawn(listen(live)));
        }
    }

    pub async fn snapshot(&self, sid: &str) -> Value {
        let active = active_sessions(self).await.map(|ids| ids.contains(sid));
        let wait = if active == Some(true) {
            waiting(sid).await
        } else {
            ""
        };
        let stream = {
            let inner = lock(self);
            inner
                .streams
                .get(sid)
                .map(stream_json)
                .unwrap_or(Value::Null)
        };
        json!({"stream": stream, "active": active, "wait": wait})
    }
}

fn lock(live: &Live) -> MutexGuard<'_, Inner> {
    live.inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

// Local-only service endpoint, matching the desktop service.json contract.
async fn connection() -> Result<(String, String)> {
    let path = crate::home().join(".local/state/opencode/service.json");
    let raw = tokio::fs::read_to_string(path).await?;
    let cfg: Value = serde_json::from_str(&raw)?;
    let url = cfg
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("invalid OpenCode service"))?;
    let port = url
        .strip_prefix("http://127.0.0.1:")
        .filter(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| anyhow!("OpenCode must be local"))?;
    let password = cfg
        .get("password")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("invalid OpenCode service"))?;
    Ok((format!("http://127.0.0.1:{port}/api"), password.to_owned()))
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(GET_TIMEOUT)
        .build()?)
}

async fn get(path: &str) -> Result<Value> {
    let (base, password) = connection().await?;
    let response = client()?
        .get(format!("{base}{path}"))
        .basic_auth("opencode", Some(password.as_str()))
        .send()
        .await?;
    if response.status() != reqwest::StatusCode::OK {
        bail!("OpenCode unavailable");
    }
    let mut body: Value = serde_json::from_slice(&response.bytes().await?)?;
    body.get_mut("data")
        .map(Value::take)
        .ok_or_else(|| anyhow!("OpenCode unavailable"))
}

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(items) => !items.is_empty(),
    }
}

pub(crate) async fn active_sessions(live: &Live) -> Option<HashSet<String>> {
    let _refresh = live.refresh.lock().await;
    let fresh = {
        let inner = lock(live);
        inner
            .checked
            .is_some_and(|checked| checked.elapsed() <= ACTIVE_TTL)
    };
    if !fresh {
        let active = match get("/session/active").await {
            Ok(Value::Object(states)) => Some(
                states
                    .into_iter()
                    .filter(|(_, state)| {
                        state.get("type").and_then(Value::as_str) == Some("running")
                    })
                    .map(|(sid, _)| sid)
                    .collect::<HashSet<_>>(),
            ),
            _ => None,
        };
        let mut inner = lock(live);
        inner.active = active;
        inner.checked = Some(Instant::now());
    }
    let inner = lock(live);
    inner.active.clone()
}

async fn waiting(sid: &str) -> &'static str {
    let permission = format!("/session/{sid}/permission");
    let form = format!("/session/{sid}/form");
    match tokio::join!(get(&permission), get(&form)) {
        (Ok(perms), Ok(_forms)) if truthy(&perms) => "permission",
        (Ok(_), Ok(forms)) if truthy(&forms) => "form",
        _ => "",
    }
}

fn prune(live: &Live) -> bool {
    let now = Instant::now();
    let mut inner = lock(live);
    let Inner {
        watched, streams, ..
    } = &mut *inner;
    watched.retain(|_, until| *until >= now);
    streams.retain(|sid, _| watched.contains_key(sid));
    !watched.is_empty()
}

fn clear_streams(live: &Live) {
    lock(live).streams.clear();
}

// Store only displayable text/reasoning for sessions currently watched.
fn ingest(live: &Live, event: &Value) {
    let Some(payload) = event.get("data").filter(|data| data.is_object()) else {
        return;
    };
    let Some(sid) = payload
        .get("sessionID")
        .and_then(Value::as_str)
        .filter(|sid| !sid.is_empty())
    else {
        return;
    };
    let Some(kind) = event.get("type").and_then(Value::as_str) else {
        return;
    };
    if !EVENTS.contains(&kind) {
        return;
    }
    let mut inner = lock(live);
    let now = Instant::now();
    if !inner.watched.get(sid).is_some_and(|until| *until >= now) {
        return;
    }
    if kind == "session.idle" || kind.starts_with("session.step.") {
        inner.streams.remove(sid);
        return;
    }
    let mut fields = kind.split('.');
    let _ = fields.next();
    let part = fields.next().unwrap_or("");
    let action = fields.next().unwrap_or("");
    if !KINDS.contains(&part) {
        return;
    }
    let Some(mid) = payload
        .get("assistantMessageID")
        .and_then(Value::as_str)
        .filter(|mid| !mid.is_empty())
    else {
        return;
    };
    let Some(ordinal) = payload.get("ordinal").and_then(Value::as_i64) else {
        return;
    };
    let stream = inner
        .streams
        .entry(sid.to_owned())
        .and_modify(|stream| {
            if stream.id != mid {
                *stream = Stream {
                    id: mid.to_owned(),
                    ..Stream::default()
                };
            }
        })
        .or_insert_with(|| Stream {
            id: mid.to_owned(),
            ..Stream::default()
        });
    let key = (ordinal, part.to_owned());
    if action == "started" {
        stream.parts.insert(key, String::new());
    } else if action == "ended" {
        let text = payload.get("text").and_then(Value::as_str).unwrap_or("");
        stream.parts.insert(key, text.to_owned());
    } else if let Some(text) = stream.parts.get_mut(&key) {
        // Deltas are relative to a start; unattached fragments are ignored.
        if text.len() < MAX_PART_BYTES
            && let Some(delta) = payload.get("delta").and_then(Value::as_str)
        {
            text.push_str(delta);
        }
    }
    stream.at = event
        .get("created")
        .and_then(Value::as_i64)
        .filter(|created| *created != 0)
        .unwrap_or_else(now_ms);
}

fn stream_json(stream: &Stream) -> Value {
    let mut parts: Vec<_> = stream.parts.iter().collect();
    parts.sort_by(|left, right| left.0.cmp(right.0));
    json!({
        "id": stream.id,
        "parts": parts.into_iter().map(|((ordinal, part), text)| {
            json!({"ordinal": ordinal, "part": part, "text": text})
        }).collect::<Vec<_>>(),
        "at": stream.at,
    })
}

async fn listen(live: Arc<Live>) {
    while prune(&live) {
        if let Ok((base, password)) = connection().await
            && let Ok(client) = reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_TIMEOUT)
                .build()
        {
            let query = EVENTS
                .iter()
                .map(|kind| format!("types={kind}"))
                .collect::<Vec<_>>()
                .join("&");
            let request = client
                .get(format!("{base}/event?{query}"))
                .basic_auth("opencode", Some(password.as_str()));
            if let Ok(Ok(response)) = timeout(READ_TIMEOUT, request.send()).await
                && response.status() == reqwest::StatusCode::OK
                && consume(&live, response).await
            {
                return;
            }
        }
        clear_streams(&live);
        tokio::time::sleep(RETRY_DELAY).await;
    }
}

// Returns true when all watches expired and the task should stop.
async fn consume(live: &Live, response: reqwest::Response) -> bool {
    let mut body = Box::pin(response.bytes_stream());
    let mut buffer: Vec<u8> = Vec::new();
    loop {
        let chunk = match timeout(READ_TIMEOUT, body.next()).await {
            Ok(Some(Ok(chunk))) => chunk,
            _ => return false,
        };
        buffer.extend_from_slice(&chunk);
        while let Some(end) = buffer.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = buffer.drain(..=end).collect();
            if !prune(live) {
                return true;
            }
            let line = &line[..line.len() - 1];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if let Some(data) = line.strip_prefix(b"data:") {
                let event = match serde_json::from_slice(data) {
                    Ok(event) => event,
                    Err(_) => return false,
                };
                ingest(live, &event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn watched_live(sid: &str) -> Live {
        let live = Live::default();
        lock(&live)
            .watched
            .insert(sid.to_owned(), Instant::now() + WATCH_TTL);
        live
    }

    fn event(kind: &str, sid: &str, mid: &str, ordinal: i64, extra: Value) -> Value {
        let mut data = json!({"sessionID": sid, "assistantMessageID": mid, "ordinal": ordinal});
        if let (Some(target), Value::Object(source)) = (data.as_object_mut(), extra) {
            target.extend(source);
        }
        json!({"type": kind, "created": 1_700_000_000_000i64, "data": data})
    }

    #[test]
    fn ingests_text_and_reasoning_parts() {
        let live = watched_live("s1");
        ingest(
            &live,
            &event("session.text.started", "s1", "m1", 1, json!({})),
        );
        ingest(
            &live,
            &event("session.text.delta", "s1", "m1", 1, json!({"delta": "Hel"})),
        );
        ingest(
            &live,
            &event("session.text.delta", "s1", "m1", 1, json!({"delta": "lo"})),
        );
        ingest(
            &live,
            &event(
                "session.text.ended",
                "s1",
                "m1",
                1,
                json!({"text": "Hello"}),
            ),
        );
        ingest(
            &live,
            &event("session.reasoning.started", "s1", "m1", 0, json!({})),
        );
        ingest(
            &live,
            &event(
                "session.reasoning.delta",
                "s1",
                "m1",
                0,
                json!({"delta": "Why"}),
            ),
        );
        let inner = lock(&live);
        let out = stream_json(inner.streams.get("s1").unwrap());
        assert_eq!(out["id"], "m1");
        assert_eq!(out["at"], 1_700_000_000_000i64);
        assert_eq!(
            out["parts"],
            json!([
                {"ordinal": 0, "part": "reasoning", "text": "Why"},
                {"ordinal": 1, "part": "text", "text": "Hello"},
            ])
        );
    }

    #[test]
    fn resets_on_new_message_and_ignores_unattached_deltas() {
        let live = watched_live("s1");
        ingest(
            &live,
            &event(
                "session.text.delta",
                "s1",
                "m0",
                1,
                json!({"delta": "orphan"}),
            ),
        );
        {
            let inner = lock(&live);
            let out = stream_json(inner.streams.get("s1").unwrap());
            assert_eq!(out["id"], "m0");
            assert_eq!(out["parts"], json!([]));
        }
        ingest(
            &live,
            &event("session.text.ended", "s1", "m1", 1, json!({"text": "A"})),
        );
        ingest(
            &live,
            &event("session.text.started", "s1", "m1", 1, json!({})),
        );
        {
            let inner = lock(&live);
            let out = stream_json(inner.streams.get("s1").unwrap());
            assert_eq!(
                out["parts"],
                json!([{"ordinal": 1, "part": "text", "text": ""}])
            );
        }
        ingest(
            &live,
            &event("session.text.ended", "s1", "m2", 2, json!({"text": "B"})),
        );
        let inner = lock(&live);
        let out = stream_json(inner.streams.get("s1").unwrap());
        assert_eq!(out["id"], "m2");
        assert_eq!(
            out["parts"],
            json!([{"ordinal": 2, "part": "text", "text": "B"}])
        );
    }

    #[test]
    fn clears_stream_on_idle_and_step_end() {
        let live = watched_live("s1");
        for kind in ["session.step.ended", "session.step.failed", "session.idle"] {
            ingest(
                &live,
                &event("session.text.started", "s1", "m1", 0, json!({})),
            );
            assert!(lock(&live).streams.contains_key("s1"));
            ingest(&live, &event(kind, "s1", "m1", 0, json!({})));
            assert!(!lock(&live).streams.contains_key("s1"));
        }
        assert!(lock(&live).watched.contains_key("s1"));
    }

    #[test]
    fn filters_unwatched_expired_and_non_displayable_events() {
        let live = Live::default();
        ingest(
            &live,
            &event("session.text.ended", "s1", "m1", 1, json!({"text": "x"})),
        );
        assert!(lock(&live).streams.is_empty());

        let live = watched_live("s1");
        lock(&live)
            .watched
            .insert("old".into(), Instant::now() - Duration::from_secs(1));
        ingest(
            &live,
            &event("session.text.ended", "old", "m1", 1, json!({"text": "x"})),
        );
        assert!(lock(&live).streams.is_empty());

        let secret = json!({
            "text": "secret", "delta": "secret", "input": {"cmd": "secret"},
            "output": "secret", "state": {"status": "running"}
        });
        for kind in [
            "session.tool.started",
            "session.tool.delta",
            "session.unknown",
            "session.text.debug",
        ] {
            ingest(&live, &event(kind, "s1", "m1", 1, secret.clone()));
        }
        assert!(lock(&live).streams.is_empty());

        let payload = json!({
            "text": "visible", "tool": {"name": "bash", "input": "secret"},
            "native": {"token": "secret"}, "model": {"id": "native"}, "output": "secret"
        });
        ingest(&live, &event("session.text.ended", "s1", "m1", 1, payload));
        let inner = lock(&live);
        let out = stream_json(inner.streams.get("s1").unwrap());
        assert_eq!(
            out["parts"],
            json!([{"ordinal": 1, "part": "text", "text": "visible"}])
        );
        let rendered = out.to_string();
        for hidden in [
            "bash", "input", "native", "output", "model", "secret", "state",
        ] {
            assert!(!rendered.contains(hidden), "leaked {hidden}");
        }
    }
}
