//! Synchronous, read-only mobile views over the catalog and the local session stores.
//!
//! The browser-facing JSON shapes match the original Python mobile bridge:
//! chat history (OpenCode and Codex), the child/tool work log, and the catalog listing.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use chrono::{NaiveDate, NaiveDateTime, TimeZone};
use regex::Regex;
use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde_json::{Map, Value, json};

use crate::{accounts::Account, catalog::Chat};

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)password|passwd|secret|token|api[-_]?key|authorization|cookie|bearer|",
        r"private[-_]?key|credential|\.env\b|://[^/\s]+@|\d{7,}:[\w-]{24,}|",
        r"\b(?:sk-|gh[pousr]_|github_pat_|AKIA|xox[baprs]-)[\w-]{8,}|",
        r"(?:^|\s)--(?:user|header|data\S*|auth|proxy-user)(?:\s|=)|",
        r"(?:^|\s)(?:curl|wget|http)\s.*\s?-[uHd]\S*"
    ))
    .unwrap()
});

static URL_QUERY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(https?://[^\s?]+)\?\S+").unwrap());
static ASSIGN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(\b[A-Za-z_][\w.-]*=)(?:"[^"]*"|'[^']*'|[^\s'";&|]+)"#).unwrap()
});
static LONG_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9_+-]{38,}={0,2}").unwrap());
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(?:[\w./-]*/)?([A-Za-z][\w.-]{0,24})(\s)").unwrap());

const OC_HISTORY_SELECT: &str = r#"
SELECT seq, time_created, time_updated, type, id,
       json_extract(data,'$.text'), json_extract(data,'$.model.id'),
       json_extract(data,'$.time.completed'), json_extract(data,'$.finish'),
       json_extract(data,'$.retry.at'), json_extract(data,'$.outcome'),
       json_extract(data,'$.error.status'),
       (SELECT json_group_array(json_object(
          'type',json_extract(value,'$.type'),
          'text',CASE WHEN json_extract(value,'$.type')='text' OR
             (json_extract(value,'$.type')='reasoning' AND
              lower(json_extract(session_message.data,'$.model.id')) LIKE '%deepseek%')
             THEN json_extract(value,'$.text') END,
          'tool',json_extract(value,'$.name'),'state',json_extract(value,'$.state.status'),
          'ordinal',key))
        FROM json_each(session_message.data,'$.content')
        WHERE json_extract(value,'$.type') IN ('text','reasoning','tool'))
FROM session_message WHERE session_id=? AND seq<? AND seq>=? AND json_valid(data)
  AND (type IN ('user','assistant') OR
       (type='idle' AND json_extract(data,'$.outcome') IN ('failed','interrupted')))
"#;

const OC_DIALOG_FILTER: &str = r#"AND (type!='assistant' OR EXISTS (
    SELECT 1 FROM json_each(session_message.data,'$.content')
    WHERE json_extract(value,'$.type')='text' AND length(json_extract(value,'$.text'))>0
))
"#;

const CODEX_ITEMS_SQL: &str = r#"
SELECT rollout_ordinal,created_at_ms,item_type,
 CASE WHEN item_type='agentMessage' THEN json_extract(item_json,'$.text')
 ELSE (SELECT group_concat(json_extract(value,'$.text'),char(10))
       FROM json_each(thread_items.item_json,'$.content')
       WHERE json_extract(value,'$.type')='text') END AS body
 FROM thread_items WHERE thread_id=? AND rollout_ordinal<?
 AND item_type IN ('userMessage','agentMessage') AND json_valid(item_json)
 AND body IS NOT NULL AND length(body)>0 ORDER BY rollout_ordinal DESC LIMIT 41
"#;

const OC_AGENTS_SQL: &str = r#"
WITH RECURSIVE family(id) AS (
    SELECT ? UNION SELECT s.id FROM session_v2 s JOIN family f ON s.parent_id=f.id
    WHERE s.time_archived IS NULL)
    SELECT s.id,s.parent_id,s.title,s.agent,json_extract(s.model,'$.id'),s.time_busy,
      s.time_created,s.time_idle,s.idle_outcome,s.time_updated,
      (SELECT j.status FROM job j WHERE j.child_session_id=s.id ORDER BY j.time_updated DESC LIMIT 1)
    FROM session_v2 s JOIN family ON family.id=s.id WHERE s.id!=?
"#;

const CX_AGENTS_SQL: &str = r#"
WITH RECURSIVE family(id) AS (
    SELECT ? UNION SELECT e.child_thread_id FROM thread_spawn_edges e
    JOIN family f ON e.parent_thread_id=f.id)
    SELECT t.id,e.parent_thread_id,t.agent_nickname,t.agent_role,t.model,
      coalesce(t.created_at_ms,t.created_at*1000),coalesce(t.updated_at_ms,t.updated_at*1000)
    FROM family f JOIN threads t ON t.id=f.id JOIN thread_spawn_edges e ON e.child_thread_id=t.id
    WHERE t.archived=0 AND t.id!=?
"#;

const OC_CALLS_SQL: &str = r#"
SELECT m.session_id,m.seq,x.key,json_extract(x.value,'$.name'),
 json_extract(x.value,'$.state.status'),
 coalesce(json_extract(x.value,'$.time.ran'),json_extract(x.value,'$.time.created'),m.time_created),
 json_extract(x.value,'$.time.completed'),
 CASE WHEN json_extract(x.value,'$.name') IN ('shell','bash','terminal')
      THEN substr(json_extract(x.value,'$.state.input.command'),1,2048)
      WHEN json_extract(x.value,'$.name') IN ('read','write','edit','list')
      THEN substr(json_extract(x.value,'$.state.input.path'),1,512) END,
 json_extract(x.value,'$.state.metadata.exit')
FROM session_message m CROSS JOIN json_each(m.data,'$.content') x
WHERE m.session_id=? AND m.type='assistant' AND json_valid(m.data)
 AND json_extract(x.value,'$.type')='tool'
ORDER BY m.seq DESC LIMIT ?
"#;

const CX_CALLS_SQL: &str = r#"
SELECT thread_id,rollout_ordinal,0,
 CASE item_type WHEN 'commandExecution' THEN 'shell'
      WHEN 'mcpToolCall' THEN json_extract(item_json,'$.tool')
      WHEN 'collabAgentToolCall' THEN json_extract(item_json,'$.tool')
      WHEN 'dynamicToolCall' THEN json_extract(item_json,'$.tool')
      ELSE item_type END,
 json_extract(item_json,'$.status'),coalesce(started_at_ms,created_at_ms),completed_at_ms,
 CASE WHEN item_type='commandExecution' THEN substr(json_extract(item_json,'$.command'),1,2048) END,
 json_extract(item_json,'$.exitCode')
FROM thread_items WHERE thread_id=? AND json_valid(item_json)
 AND item_type IN ('commandExecution','fileChange','mcpToolCall','webSearch','collabAgentToolCall','dynamicToolCall')
ORDER BY rollout_ordinal DESC LIMIT ?
"#;

fn open_ro(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .with_context(|| format!("open {}", path.display()))?;
    let _ = conn.busy_timeout(Duration::from_secs(1));
    Ok(conn)
}

fn sql_to_json(v: &SqlValue) -> Value {
    match v {
        SqlValue::Null => Value::Null,
        SqlValue::Integer(i) => Value::Number((*i).into()),
        SqlValue::Real(f) => serde_json::Number::from_f64(*f)
            .map(Value::Number)
            .unwrap_or(Value::Null),
        SqlValue::Text(s) => Value::String(s.clone()),
        SqlValue::Blob(b) => Value::String(String::from_utf8_lossy(b).into_owned()),
    }
}

fn sql_opt_text(v: &SqlValue) -> Option<&str> {
    match v {
        SqlValue::Text(s) => Some(s.as_str()),
        _ => None,
    }
}

fn sql_truthy(v: &SqlValue) -> bool {
    match v {
        SqlValue::Null => false,
        SqlValue::Integer(i) => *i != 0,
        SqlValue::Real(f) => *f != 0.0,
        SqlValue::Text(s) => !s.is_empty(),
        SqlValue::Blob(b) => !b.is_empty(),
    }
}

fn py_float_str(f: f64) -> String {
    if f.is_nan() {
        "nan".to_string()
    } else if f.is_infinite() {
        if f > 0.0 {
            "inf".to_string()
        } else {
            "-inf".to_string()
        }
    } else if f.fract() == 0.0 && f.abs() < 1e16 {
        format!("{f:.1}")
    } else {
        format!("{f}")
    }
}

fn sql_py_str(v: &SqlValue) -> String {
    match v {
        SqlValue::Null => "None".to_string(),
        SqlValue::Integer(i) => i.to_string(),
        SqlValue::Real(f) => py_float_str(*f),
        SqlValue::Text(s) => s.clone(),
        SqlValue::Blob(b) => String::from_utf8_lossy(b).into_owned(),
    }
}

fn value_to_i64(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        Some(i)
    } else if let Some(u) = v.as_u64() {
        i64::try_from(u).ok()
    } else if let Some(f) = v.as_f64() {
        Some(f as i64)
    } else {
        v.as_str().and_then(|s| s.parse::<i64>().ok())
    }
}

fn json_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn truncate_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn first_line(s: &str) -> &str {
    for (i, ch) in s.char_indices() {
        if matches!(
            ch,
            '\n' | '\r'
                | '\u{000b}'
                | '\u{000c}'
                | '\u{001c}'
                | '\u{001d}'
                | '\u{001e}'
                | '\u{0085}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            return &s[..i];
        }
    }
    s
}

fn preview(value: Option<&str>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let line = first_line(trimmed);
    if let Some(sensitive) = PRIVATE.find(line) {
        let mut prefix = String::new();
        if let Some(caps) = NAME.captures(line)
            && let Some(m) = caps.get(1)
            && m.end() <= sensitive.start()
        {
            prefix.push_str(m.as_str());
            prefix.push(' ');
        }
        return format!("{prefix}… [приватні дані]");
    }
    let line = URL_QUERY.replace_all(line, "${1}?…");
    let line = ASSIGN.replace_all(&line, "${1}…");
    let line = LONG_KEY.replace_all(&line, "…");
    let count = line.chars().count();
    let truncated: String = line.chars().take(500).collect();
    if count > 500 || trimmed.contains('\n') {
        format!("{truncated} …")
    } else {
        truncated
    }
}

fn map_state(status: Option<&str>) -> &'static str {
    match status {
        Some("completed" | "succeeded" | "success") => "done",
        Some("running" | "inProgress" | "streaming" | "pending") => "live",
        Some("error" | "failed" | "declined") => "failed",
        Some("interrupted" | "stopped" | "cancelled" | "canceled") => "stopped",
        _ => "idle",
    }
}

fn chat_status(row: &Chat) -> String {
    if row.busy {
        "busy".to_string()
    } else if row.opened {
        "open".to_string()
    } else {
        String::new()
    }
}

fn display_folder(detail: &str) -> String {
    let home = crate::home();
    let home_str = home.to_string_lossy();
    if detail == home_str {
        "~".to_string()
    } else if detail.starts_with(&format!("{home_str}/")) {
        format!("~{}", &detail[home_str.len()..])
    } else {
        detail.to_string()
    }
}

pub(crate) fn is_child(row: &Chat) -> bool {
    row.child
}

fn active_opencode_ids(rows: &[Chat]) -> HashSet<String> {
    rows.iter()
        .filter(|r| r.kind == "opencode" && r.busy)
        .map(|r| r.id.clone())
        .collect()
}

type WorkerKey = (Account, String, String);
fn worker_key(r: &Chat) -> WorkerKey {
    (r.account, r.kind.clone(), r.id.clone())
}
fn worker_counts(rows: &[Chat]) -> HashMap<WorkerKey, i64> {
    let mut edges: HashMap<WorkerKey, WorkerKey> = HashMap::new();
    let mut busy: HashMap<WorkerKey, bool> = HashMap::new();
    for r in rows {
        let key = worker_key(r);
        busy.insert(key.clone(), r.busy);
        if !r.parent.is_empty() {
            edges.insert(key, (r.account, r.kind.clone(), r.parent.clone()));
        }
    }
    let children: Vec<WorkerKey> = edges.keys().cloned().collect();
    let mut workers: HashMap<WorkerKey, i64> = HashMap::new();
    for child in children {
        if !busy.get(&child).copied().unwrap_or(false) {
            continue;
        }
        let mut seen: HashSet<WorkerKey> = HashSet::new();
        seen.insert(child.clone());
        let mut current = child;
        while let Some(parent) = edges.get(&current) {
            if seen.contains(parent) {
                break;
            }
            seen.insert(parent.clone());
            *workers.entry(parent.clone()).or_insert(0) += 1;
            current = parent.clone();
        }
    }
    workers
}

fn load_start_times() -> Result<HashMap<String, Option<i64>>> {
    let (_, _, oc_db) = crate::catalog::paths();
    let conn = open_ro(&oc_db)?;
    let mut stmt = conn.prepare(
        "SELECT id,time_busy FROM session_v2 WHERE time_archived IS NULL AND parent_id IS NULL",
    )?;
    let mapped = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Option<i64>>(1)?))
    })?;
    let mut times = HashMap::new();
    for item in mapped {
        let (id, busy) = item?;
        times.insert(id, busy);
    }
    Ok(times)
}

/// Format the catalog rows into the original browser listing shape.
pub fn listing(rows: &[Chat]) -> Result<Value> {
    let workers = worker_counts(rows);
    let active = active_opencode_ids(rows);
    let times = if active.is_empty() {
        HashMap::new()
    } else {
        load_start_times().unwrap_or_default()
    };
    let mut entries: Vec<(i64, Value)> = Vec::new();
    for r in rows.iter().filter(|r| !is_child(r)) {
        let title = if r.title.is_empty() {
            "Без назви"
        } else {
            r.title.as_str()
        };
        let started = if !active.is_empty() && active.contains(&r.id) {
            times
                .get(&r.id)
                .and_then(|v| *v)
                .map(|v| Value::Number(v.into()))
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        let item = json!({
            "kind": r.kind,
            "account": r.account.label(),
            "id": r.id,
            "title": truncate_chars(title, 200),
            "model": r.model,
            "folder": display_folder(&r.detail),
            "missing": !Path::new(&r.detail).is_dir(),
            "workers": workers
                .get(&worker_key(r))
                .copied()
                .unwrap_or(0),
            "started": started,
            "updated": r.updated,
            "status": chat_status(r),
        });
        entries.push((r.updated, item));
    }
    entries.sort_by_key(|a| std::cmp::Reverse(a.0));
    Ok(Value::Array(entries.into_iter().map(|(_, v)| v).collect()))
}

#[derive(Clone)]
struct OcRow {
    seq: i64,
    created: i64,
    updated: Option<i64>,
    kind: String,
    mid: Option<String>,
    text: Option<String>,
    model: Option<String>,
    completed: Option<i64>,
    finish: Option<String>,
    retry: Option<i64>,
    outcome: Option<String>,
    code: SqlValue,
    parts: Option<String>,
}

#[derive(Clone, Debug)]
struct Stream {
    id: String,
    parts: HashMap<(i64, String), String>,
    at: i64,
}

fn parse_stream_key(k: &str) -> Option<(i64, String)> {
    let t = k
        .trim()
        .trim_matches(|c| matches!(c, '(' | ')' | '[' | ']' | ' '));
    let idx = t.find([',', ':', '|'])?;
    let a = t[..idx]
        .trim()
        .trim_matches(|c| matches!(c, '\'' | '"' | ' '));
    let b = t[idx + 1..]
        .trim()
        .trim_matches(|c| matches!(c, '\'' | '"' | ' '));
    let ord = a.parse::<i64>().ok()?;
    Some((ord, b.to_string()))
}

fn stream_parts_from_object(obj: &Map<String, Value>, parts: &mut HashMap<(i64, String), String>) {
    for (k, v) in obj {
        if let Some((ord, part)) = parse_stream_key(k) {
            let chunk = if let Some(s) = v.as_str() {
                Some(s.to_string())
            } else {
                v.as_object().and_then(|o| {
                    o.get("text")
                        .or_else(|| o.get("chunk"))
                        .or_else(|| o.get("delta"))
                        .and_then(Value::as_str)
                        .map(str::to_string)
                })
            };
            if let Some(chunk) = chunk {
                parts.insert((ord, part), chunk);
            }
            continue;
        }
        if let Ok(ord) = k.trim().parse::<i64>() {
            match v {
                Value::String(s) => {
                    parts.insert((ord, "text".to_string()), s.clone());
                }
                Value::Object(o) => {
                    let part = o
                        .get("type")
                        .or_else(|| o.get("part"))
                        .and_then(Value::as_str);
                    let chunk = o
                        .get("text")
                        .or_else(|| o.get("chunk"))
                        .or_else(|| o.get("delta"))
                        .and_then(Value::as_str);
                    if let (Some(part), Some(chunk)) = (part, chunk) {
                        parts.insert((ord, part.to_string()), chunk.to_string());
                    }
                }
                _ => {}
            }
        }
    }
}

fn parse_stream(v: Option<&Value>) -> Option<Stream> {
    let Value::Object(map) = v? else {
        return None;
    };
    let id = map.get("id")?.as_str()?.to_string();
    let at = map.get("at").and_then(value_to_i64).unwrap_or(0);
    let mut parts: HashMap<(i64, String), String> = HashMap::new();
    match map.get("parts") {
        Some(Value::Array(arr)) => {
            for item in arr {
                match item {
                    Value::Array(tuple) if tuple.len() >= 3 => {
                        let ord = value_to_i64(&tuple[0]);
                        let part = tuple[1].as_str();
                        let chunk = tuple[2].as_str();
                        if let (Some(ord), Some(part), Some(chunk)) = (ord, part, chunk) {
                            parts.insert((ord, part.to_string()), chunk.to_string());
                        }
                    }
                    Value::Array(tuple) if tuple.len() == 2 => {
                        if let (Value::Array(key), Some(chunk)) = (&tuple[0], tuple[1].as_str())
                            && key.len() >= 2
                        {
                            let ord = value_to_i64(&key[0]);
                            let part = key[1].as_str();
                            if let (Some(ord), Some(part)) = (ord, part) {
                                parts.insert((ord, part.to_string()), chunk.to_string());
                            }
                        }
                    }
                    Value::Object(obj) => {
                        let ord = obj
                            .get("ordinal")
                            .or_else(|| obj.get("index"))
                            .and_then(value_to_i64);
                        let part = obj
                            .get("type")
                            .or_else(|| obj.get("part"))
                            .and_then(Value::as_str);
                        let chunk = obj
                            .get("text")
                            .or_else(|| obj.get("chunk"))
                            .or_else(|| obj.get("delta"))
                            .and_then(Value::as_str);
                        if let (Some(ord), Some(part), Some(chunk)) = (ord, part, chunk) {
                            parts.insert((ord, part.to_string()), chunk.to_string());
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Value::Object(obj)) => stream_parts_from_object(obj, &mut parts),
        _ => {}
    }
    Some(Stream { id, parts, at })
}

fn oc_rows(con: &Connection, sql: &str, sid: &str, before: i64, since: i64) -> Result<Vec<OcRow>> {
    let mut stmt = con.prepare(sql)?;
    let mapped = stmt.query_map(params![sid, before, since], |row| {
        Ok(OcRow {
            seq: row.get(0)?,
            created: row.get(1)?,
            updated: row.get(2)?,
            kind: row.get(3)?,
            mid: row.get(4)?,
            text: row.get(5)?,
            model: row.get(6)?,
            completed: row.get(7)?,
            finish: row.get(8)?,
            retry: row.get(9)?,
            outcome: row.get(10)?,
            code: row.get::<_, SqlValue>(11)?,
            parts: row.get(12)?,
        })
    })?;
    let mut rows = Vec::new();
    for item in mapped {
        rows.push(item?);
    }
    Ok(rows)
}

fn oc_message(row: &OcRow, stream: Option<&Stream>) -> Result<Value> {
    let mut base = Map::new();
    base.insert("seq".into(), Value::Number(row.seq.into()));
    base.insert(
        "ts".into(),
        Value::Number(row.created.div_euclid(1000).into()),
    );
    base.insert(
        "role".into(),
        Value::String(
            if row.kind == "user" {
                "user"
            } else {
                "assistant"
            }
            .to_string(),
        ),
    );
    base.insert("text".into(), Value::String(String::new()));

    if row.kind == "user" {
        let text = row
            .text
            .as_deref()
            .filter(|s| !s.is_empty())
            .unwrap_or("Вкладення")
            .to_string();
        base.insert("text".into(), Value::String(text));
        return Ok(Value::Object(base));
    }

    if row.kind == "idle" {
        let mut label = if row.outcome.as_deref() == Some("interrupted") {
            "Зупинено користувачем".to_string()
        } else {
            "Помилка OpenCode".to_string()
        };
        if sql_truthy(&row.code) {
            label.push_str(" · HTTP ");
            label.push_str(&sql_py_str(&row.code));
        }
        base.insert("text".into(), Value::String(label));
        base.insert("failed".into(), Value::Bool(true));
        return Ok(Value::Object(base));
    }

    let ds = row
        .model
        .as_deref()
        .map(|m| m.to_lowercase().contains("deepseek"))
        .unwrap_or(false);
    let mut chunks: BTreeMap<(i64, String), String> = BTreeMap::new();
    let mut tools: Vec<Value> = Vec::new();
    let mut phase = "starting".to_string();

    let parts_str = row
        .parts
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or("[]");
    let parts_val: Value = serde_json::from_str(parts_str).unwrap_or(Value::Null);
    if let Value::Array(arr) = parts_val {
        for p in arr {
            let Value::Object(p) = p else {
                continue;
            };
            let Some(t) = p.get("type").and_then(Value::as_str) else {
                continue;
            };
            if t == "text" || t == "reasoning" {
                phase = t.to_string();
                let text = p.get("text").and_then(Value::as_str);
                let ord = p.get("ordinal").and_then(value_to_i64);
                if let (Some(text), Some(ord)) = (text.filter(|s| !s.is_empty()), ord)
                    && (t == "text" || ds)
                {
                    chunks.insert((ord, t.to_string()), text.to_string());
                }
            } else if t == "tool" {
                phase = "tool".to_string();
                let name = match p.get("tool") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => "tool".to_string(),
                };
                let state = p.get("state").cloned().unwrap_or(Value::Null);
                let mut tool_map = Map::new();
                tool_map.insert("name".into(), Value::String(truncate_chars(&name, 72)));
                tool_map.insert("state".into(), state);
                tools.push(Value::Object(tool_map));
            }
        }
    }

    let mut updated = row.updated;
    let overlay = stream.is_some()
        && row.completed.unwrap_or(0) == 0
        && stream
            .map(|s| row.mid.as_deref() == Some(s.id.as_str()))
            .unwrap_or(false);
    if overlay && let Some(st) = stream {
        for (key, chunk) in st.parts.iter() {
            if key.1 == "reasoning" && !ds {
                continue;
            }
            let existing_len = chunks.get(key).map(|s| s.chars().count()).unwrap_or(0);
            if chunk.chars().count() > existing_len {
                chunks.insert(key.clone(), chunk.clone());
            }
        }
        updated = Some(updated.unwrap_or(0).max(st.at));
    }

    let collect = |t: &str| -> String {
        chunks
            .iter()
            .filter(|(k, _)| k.1 == t)
            .map(|(_, v)| v.as_str())
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let text = collect("text");
    let reason = collect("reasoning");

    let completed_truthy = row.completed.map(|v| v != 0).unwrap_or(false);
    if row.retry.map(|v| v != 0).unwrap_or(false) && !completed_truthy {
        phase = "retry".to_string();
    }
    if completed_truthy && row.finish.as_deref() == Some("tool-calls") {
        phase = "next".to_string();
    }

    base.insert("text".into(), Value::String(text));
    base.insert("reason".into(), Value::String(reason));
    base.insert("tools".into(), Value::Array(tools));
    base.insert("phase".into(), Value::String(phase));
    base.insert(
        "model".into(),
        row.model.clone().map(Value::String).unwrap_or(Value::Null),
    );
    base.insert(
        "updated".into(),
        updated
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    base.insert(
        "completed".into(),
        row.completed
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );
    base.insert(
        "failed".into(),
        Value::Bool(row.finish.as_deref() == Some("error")),
    );
    base.insert(
        "retry".into(),
        row.retry
            .map(|v| Value::Number(v.into()))
            .unwrap_or(Value::Null),
    );

    Ok(Value::Object(base))
}

fn oc_history(
    con: &Connection,
    sid: &str,
    before: i64,
    since: i64,
    stream: Option<&Stream>,
    dialog: bool,
) -> Result<Value> {
    let sql = if dialog {
        format!("{OC_HISTORY_SELECT}{OC_DIALOG_FILTER} ORDER BY seq DESC LIMIT 41")
    } else {
        format!("{OC_HISTORY_SELECT} ORDER BY seq DESC LIMIT 41")
    };
    let rows = oc_rows(con, &sql, sid, before, since)?;
    let mut messages: Vec<Value> = Vec::new();
    for row in rows.iter().take(40).rev() {
        messages.push(oc_message(row, stream)?);
    }
    let mut result = Map::new();
    result.insert("messages".into(), Value::Array(messages));
    result.insert("more".into(), Value::Bool(rows.len() > 40));

    if dialog {
        if let Some(arr) = result.get_mut("messages").and_then(Value::as_array_mut) {
            for m in arr.iter_mut() {
                if let Value::Object(o) = m {
                    o.remove("reason");
                    o.remove("tools");
                }
            }
        }
        if before == i64::MAX {
            let newest_sql = format!("{OC_HISTORY_SELECT} ORDER BY seq DESC LIMIT 1");
            let newest = oc_rows(con, &newest_sql, sid, before, 0)?;
            if let Some(row) = newest.first() {
                let latest = oc_message(row, stream)?;
                let mut step_map = latest.as_object().cloned().unwrap_or_default();
                result.insert("_step".into(), latest.clone());
                let text_truthy = latest
                    .get("text")
                    .and_then(Value::as_str)
                    .map(|s| !s.is_empty())
                    .unwrap_or(false);
                let latest_seq = latest
                    .get("seq")
                    .and_then(Value::as_i64)
                    .unwrap_or(i64::MIN);
                let messages_now = result
                    .get("messages")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let seq_after = if messages_now.is_empty() {
                    true
                } else {
                    latest_seq
                        > messages_now
                            .last()
                            .and_then(|m| m.get("seq"))
                            .and_then(Value::as_i64)
                            .unwrap_or(i64::MIN)
                };
                if text_truthy && latest_seq >= since && seq_after {
                    step_map.remove("reason");
                    step_map.remove("tools");
                    if let Some(arr) = result.get_mut("messages").and_then(Value::as_array_mut) {
                        arr.push(Value::Object(step_map));
                    }
                }
            }
        }
    }

    if since != 0 && rows.len() > 40 {
        result.insert("reset".into(), Value::Bool(true));
    }
    if before != i64::MAX {
        return Ok(Value::Object(result));
    }

    let sess = con
        .query_row(
            "SELECT time_busy,time_idle,idle_outcome,time_compacting FROM session_v2 WHERE id=?",
            params![sid],
            |row| {
                Ok((
                    row.get::<_, Option<i64>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, SqlValue>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((start, stop, outcome, compact)) = sess else {
        bail!("OpenCode session not found");
    };

    let mut queue_stmt = con.prepare(
        "SELECT time_created,json_extract(payload,'$.text') FROM session_inbox \
         WHERE session_id=? AND type='user' AND json_valid(payload) ORDER BY enqueued_seq",
    )?;
    let queue_rows = queue_stmt.query_map(params![sid], |row| {
        Ok((
            row.get::<_, Option<i64>>(0)?,
            row.get::<_, Option<String>>(1)?,
        ))
    })?;
    let mut queue: Vec<Value> = Vec::new();
    for item in queue_rows {
        let (ts, text) = item?;
        let text = text
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Вкладення".to_string());
        queue.push(json!({
            "ts": ts.unwrap_or(0).div_euclid(1000),
            "text": text,
        }));
    }
    result.insert("queue".into(), Value::Array(queue));
    result.insert(
        "run".into(),
        json!({
            "start": start,
            "end": stop,
            "outcome": outcome,
            "compacting": sql_truthy(&compact),
        }),
    );

    Ok(Value::Object(result))
}

fn decorate(
    result: &mut Map<String, Value>,
    sid: &str,
    active: Option<&HashSet<String>>,
    wait: &str,
    row_status: &str,
) {
    let run_obj = match result.get("run").and_then(Value::as_object) {
        Some(o) => o.clone(),
        None => return,
    };
    let start = run_obj.get("start").and_then(Value::as_i64).unwrap_or(0);
    let stop = run_obj.get("end").and_then(Value::as_i64).unwrap_or(0);
    let compacting = run_obj
        .get("compacting")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let running = active.map(|set| set.contains(sid)).unwrap_or(false);

    let step = result.remove("_step");
    let last_val = match step {
        Some(v) if json_truthy(&v) => Some(v),
        _ => result
            .get("messages")
            .and_then(Value::as_array)
            .and_then(|a| a.last())
            .cloned(),
    };
    let empty = Map::new();
    let last = last_val
        .as_ref()
        .and_then(Value::as_object)
        .unwrap_or(&empty);

    let last_phase = match last.get("phase") {
        Some(Value::String(s)) => s.clone(),
        _ => "starting".to_string(),
    };
    let phase: String = if running {
        if !wait.is_empty() {
            wait.to_string()
        } else if compacting {
            "compact".to_string()
        } else {
            last_phase
        }
    } else if active.is_none() {
        "offline".to_string()
    } else if result
        .get("queue")
        .and_then(Value::as_array)
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        "queued".to_string()
    } else if start > stop {
        "paused".to_string()
    } else if row_status == "background" {
        "background".to_string()
    } else {
        match run_obj.get("outcome") {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            _ => "idle".to_string(),
        }
    };

    let last_updated = last.get("updated").and_then(Value::as_i64).unwrap_or(0);
    let last_ts = last.get("ts").and_then(Value::as_i64).unwrap_or(0);
    let last_ms = last_updated.max(last_ts.saturating_mul(1000)).max(start);
    let tool = last
        .get("tools")
        .and_then(Value::as_array)
        .and_then(|tools| {
            tools.iter().rev().find_map(|t| {
                let state = t.get("state").and_then(Value::as_str).unwrap_or("");
                if state == "running" || state == "streaming" {
                    Some(t.get("name").cloned().unwrap_or(Value::Null))
                } else {
                    None
                }
            })
        })
        .unwrap_or(Value::Null);

    let mut run_obj = run_obj;
    run_obj.insert("phase".into(), Value::String(phase.clone()));
    run_obj.insert("live".into(), Value::Bool(running));
    run_obj.insert("last".into(), json!(last_ms));
    run_obj.insert("tool".into(), tool);
    result.insert("run".into(), Value::Object(run_obj));

    let status = if running || phase == "background" {
        "busy"
    } else if row_status == "open" {
        "open"
    } else {
        ""
    };
    result.insert("status".into(), Value::String(status.to_string()));
}

#[derive(Clone, Debug)]
struct HistItem {
    seq: i64,
    ts_ms: i64,
    kind: String,
    text: String,
}

fn parse_timestamp_ms(s: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Some(dt.timestamp_millis());
    }
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f%:z",
        "%Y-%m-%dT%H:%M:%S%.f%:z",
        "%Y-%m-%d %H:%M:%S%.f%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
    ] {
        if let Ok(dt) = chrono::DateTime::parse_from_str(s, fmt) {
            return Some(dt.timestamp_millis());
        }
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S%.f", "%Y-%m-%d %H:%M:%S%.f"] {
        if let Ok(nd) = NaiveDateTime::parse_from_str(s, fmt) {
            if let Some(dt) = chrono::Local.from_local_datetime(&nd).single() {
                return Some(dt.timestamp_millis());
            }
            return Some(chrono::Utc.from_utc_datetime(&nd).timestamp_millis());
        }
    }
    if let Ok(date) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let nd = date.and_hms_opt(0, 0, 0)?;
        if let Some(dt) = chrono::Local.from_local_datetime(&nd).single() {
            return Some(dt.timestamp_millis());
        }
        return Some(chrono::Utc.from_utc_datetime(&nd).timestamp_millis());
    }
    None
}

fn resolve_lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(p)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn codex_databases(account: Account) -> (PathBuf, PathBuf) {
    let dir = account.home();
    (
        dir.join("state_5.sqlite"),
        dir.join("thread_history_1.sqlite"),
    )
}

fn previous_format(state_db: &Path, sid: &str) -> Result<Vec<HistItem>> {
    let con = open_ro(state_db)?;
    let mut stmt = con.prepare("select rollout_path from threads where id=? and archived=0")?;
    let paths: Vec<Option<String>> = stmt
        .query_map(params![sid], |row| row.get::<_, Option<String>>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let Some(raw) = paths.first().and_then(|p| p.as_deref()) else {
        return Ok(Vec::new());
    };

    let sessions = state_db
        .parent()
        .context("missing profile root")?
        .join("sessions");
    let sessions_resolved =
        std::fs::canonicalize(&sessions).unwrap_or_else(|_| resolve_lexical(&sessions));
    let Some(file_path) = std::fs::canonicalize(PathBuf::from(raw)).ok() else {
        return Ok(Vec::new());
    };
    if !file_path.starts_with(&sessions_resolved)
        || file_path.extension().and_then(|e| e.to_str()) != Some("jsonl")
        || !file_path.is_file()
    {
        return Ok(Vec::new());
    }

    let file = File::open(&file_path).with_context(|| format!("open {}", file_path.display()))?;
    let reader = BufReader::new(file);
    let mut items: Vec<HistItem> = Vec::new();
    for (n, line_res) in reader.lines().enumerate() {
        let line = line_res?;
        let event: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Value::Object(event_obj) = event else {
            continue;
        };
        if event_obj.get("type").and_then(Value::as_str) != Some("event_msg") {
            continue;
        }
        let Some(Value::Object(payload)) = event_obj.get("payload") else {
            continue;
        };
        let kind = payload.get("type").and_then(Value::as_str);
        if kind != Some("user_message") && kind != Some("agent_message") {
            continue;
        }
        let Some(message) = payload.get("message").and_then(Value::as_str) else {
            continue;
        };
        let Some(timestamp) = event_obj.get("timestamp").and_then(Value::as_str) else {
            continue;
        };
        let Some(ts_ms) = parse_timestamp_ms(timestamp) else {
            continue;
        };
        let role = if kind == Some("user_message") {
            "user"
        } else {
            "assistant"
        };
        items.push(HistItem {
            seq: n as i64,
            ts_ms,
            kind: role.to_string(),
            text: message.to_string(),
        });
    }
    items.reverse();
    Ok(items)
}

fn codex_history(con: &Connection, state_db: &Path, sid: &str, before: i64) -> Result<Value> {
    let mut stmt = con.prepare(CODEX_ITEMS_SQL)?;
    let mapped = stmt.query_map(params![sid, before], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, SqlValue>(3)?,
        ))
    })?;
    let mut items: Vec<HistItem> = Vec::new();
    for item in mapped {
        let (seq, created, kind, body) = item?;
        let text = match body {
            SqlValue::Null => continue,
            SqlValue::Text(s) => s,
            other => sql_py_str(&other),
        };
        items.push(HistItem {
            seq,
            ts_ms: created,
            kind,
            text,
        });
    }
    if items.is_empty() {
        let any: Option<i64> = con
            .query_row(
                "select 1 from thread_items where thread_id=? and \
                 item_type in ('userMessage','agentMessage') limit 1",
                params![sid],
                |row| row.get::<_, i64>(0),
            )
            .optional()?;
        if any.is_none() {
            items = previous_format(state_db, sid)?;
            items.retain(|i| i.seq < before);
            items.truncate(41);
        }
    }

    let turn = con
        .query_row(
            "SELECT turn_id,status FROM thread_turns WHERE thread_id=? \
             ORDER BY rollout_ordinal DESC LIMIT 1",
            params![sid],
            |row| Ok((row.get::<_, SqlValue>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()?;
    let interrupt = match turn {
        Some((turn_id, status)) if status.as_deref() == Some("inProgress") => sql_to_json(&turn_id),
        _ => Value::Null,
    };

    let take = items.len().min(40);
    let mut messages: Vec<Value> = Vec::new();
    for it in items[..take].iter().rev() {
        let role = if it.kind == "user" || it.kind == "userMessage" {
            "user"
        } else {
            "assistant"
        };
        messages.push(json!({
            "seq": it.seq,
            "ts": it.ts_ms.div_euclid(1000),
            "role": role,
            "text": it.text,
        }));
    }
    let more = items.len() > 40;
    let mut result = Map::new();
    result.insert("interruptId".into(), interrupt);
    result.insert("messages".into(), Value::Array(messages));
    result.insert("more".into(), Value::Bool(more));
    Ok(Value::Object(result))
}

fn parse_before(body: &Value) -> Result<i64> {
    match body.get("before") {
        None => Ok(i64::MAX),
        Some(v) => match v.as_i64() {
            Some(n) if (0..=i64::MAX).contains(&n) => Ok(n),
            _ => bail!("invalid before"),
        },
    }
}

fn parse_since(body: &Value, before: i64) -> Result<i64> {
    match body.get("since") {
        None => Ok(0),
        Some(v) => match v.as_i64() {
            Some(n) if n >= 0 && n < before => Ok(n),
            _ => bail!("invalid since"),
        },
    }
}

fn run_start_string(run: &Map<String, Value>) -> Value {
    let live = run.get("live").and_then(Value::as_bool).unwrap_or(false);
    if !live {
        return Value::Null;
    }
    match run.get("start") {
        Some(Value::Number(n)) => {
            let truthy = n
                .as_i64()
                .map(|v| v != 0)
                .unwrap_or_else(|| n.as_f64().map(|f| f != 0.0).unwrap_or(false));
            if truthy {
                Value::String(n.to_string())
            } else {
                Value::Null
            }
        }
        Some(Value::String(s)) if !s.is_empty() => Value::String(s.clone()),
        _ => Value::Null,
    }
}

/// Return one page of mobile chat history in the original browser JSON shape.
pub fn history(row: &Chat, body: &Value, all: &[Chat]) -> Result<Value> {
    let before = parse_before(body)?;

    if row.kind == "opencode" {
        let since = parse_since(body, before)?;
        let stream_val = body.get("stream");
        let stream = parse_stream(stream_val);
        let dialog = body.get("dialog").and_then(Value::as_bool).unwrap_or(false);

        let mut active = active_opencode_ids(all);
        let workers = worker_counts(all)
            .get(&worker_key(row))
            .copied()
            .unwrap_or(0);
        let row_status = chat_status(row);

        let (_, _, oc_db) = crate::catalog::paths();
        let con = open_ro(&oc_db)?;
        con.execute_batch("BEGIN")?;
        let mut result = oc_history(&con, &row.id, before, since, stream.as_ref(), dialog)?;
        let obj = result
            .as_object_mut()
            .ok_or_else(|| anyhow::anyhow!("invalid history result"))?;
        obj.insert("status".into(), Value::String(row_status.clone()));
        obj.insert("workers".into(), json!(workers));
        let decorate_status = if workers > 0 {
            "background".to_string()
        } else {
            row_status
        };
        if let Some(live) = body["active"].as_bool() {
            if live {
                active.insert(row.id.clone());
            } else {
                active.remove(&row.id);
            }
        }
        decorate(
            obj,
            &row.id,
            if body.get("active") == Some(&Value::Null) {
                None
            } else {
                Some(&active)
            },
            body["wait"].as_str().unwrap_or(""),
            &decorate_status,
        );
        let interrupt = obj
            .get("run")
            .and_then(Value::as_object)
            .map(run_start_string)
            .unwrap_or(Value::Null);
        obj.insert("interruptId".into(), interrupt);
        let reset = obj.get("reset").and_then(Value::as_bool).unwrap_or(false);
        if since != 0 && !reset {
            obj.insert("incremental".into(), Value::Bool(true));
        }
        return Ok(result);
    }

    let workers = worker_counts(all)
        .get(&worker_key(row))
        .copied()
        .unwrap_or(0);
    let (state_db, hist_db) = codex_databases(row.account);
    let con = open_ro(&hist_db)?;
    let mut result = codex_history(&con, &state_db, &row.id, before)?;
    let interrupt_present = result.get("interruptId").map(json_truthy).unwrap_or(false);
    let row_status = chat_status(row);
    let status = if interrupt_present {
        "busy"
    } else if row_status == "open" {
        "open"
    } else {
        ""
    };
    let obj = result
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("invalid history result"))?;
    obj.insert("status".into(), Value::String(status.to_string()));
    obj.insert("workers".into(), json!(workers));
    Ok(result)
}

#[derive(Clone)]
struct Agent {
    id: String,
    parent: Option<String>,
    name: String,
    role: String,
    model: String,
    status: String,
    start: Option<i64>,
    end: Option<i64>,
    updated: Option<i64>,
    live: bool,
    sort_start: i64,
}

fn agent_to_json(a: &Agent) -> Value {
    json!({
        "id": a.id,
        "parent": a.parent,
        "name": a.name,
        "role": a.role,
        "model": a.model,
        "status": a.status,
        "start": a.start,
        "end": a.end,
        "updated": a.updated,
    })
}

fn oc_agents(con: &Connection, sid: &str, active: Option<&HashSet<String>>) -> Result<Vec<Agent>> {
    let mut stmt = con.prepare(OC_AGENTS_SQL)?;
    let mapped = stmt.query_map(params![sid, sid], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<i64>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<i64>>(9)?,
            row.get::<_, Option<String>>(10)?,
        ))
    })?;
    let mut agents = Vec::new();
    for item in mapped {
        let (ident, parent, title, agent, model, busy, created, end, outcome, updated, job) = item?;
        let running_active = active.map(|set| set.contains(&ident)).unwrap_or(false);
        let running = running_active || job.as_deref() == Some("running");
        let start = busy.filter(|v| *v != 0).or(created);
        let not_busy = busy.map(|v| v == 0).unwrap_or(true);
        let finished = end.unwrap_or(0) >= busy.unwrap_or(0);
        let status = if running {
            "live"
        } else if not_busy || finished {
            let outcome_or_job = outcome
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(job.as_deref());
            map_state(outcome_or_job)
        } else {
            "idle"
        };
        let name = title
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| agent.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("Субагент");
        let final_end = if running { None } else { end };
        let name = truncate_chars(name, 150);
        agents.push(Agent {
            id: ident,
            parent,
            name,
            role: agent.unwrap_or_default(),
            model: model.unwrap_or_default(),
            status: status.to_string(),
            start,
            end: final_end,
            updated,
            live: status == "live",
            sort_start: start.unwrap_or(0),
        });
    }
    Ok(agents)
}

fn cx_agents(hist_con: &Connection, state_db: &Path, sid: &str) -> Result<Vec<Agent>> {
    let state_con = open_ro(state_db)?;
    let mut stmt = state_con.prepare(CX_AGENTS_SQL)?;
    let mut turn_stmt = hist_con.prepare(
        "SELECT status,started_at,completed_at FROM thread_turns \
         WHERE thread_id=? ORDER BY rollout_ordinal DESC LIMIT 1",
    )?;
    let mapped = stmt.query_map(params![sid, sid], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<String>>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, Option<i64>>(6)?,
        ))
    })?;
    let mut agents = Vec::new();
    for item in mapped {
        let (ident, parent, name, role, model, created, updated) = item?;
        let turn = turn_stmt
            .query_row(params![&ident], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<i64>>(1)?,
                    row.get::<_, Option<i64>>(2)?,
                ))
            })
            .optional()?;
        let (turn_status, started_at, completed_at) = match turn {
            Some((status, start, end)) => (status, start, end),
            None => (None, None, None),
        };
        let status = map_state(turn_status.as_deref());
        let start = match started_at.filter(|v| *v != 0) {
            Some(v) => Some(v * 1000),
            None => created,
        };
        let end = completed_at.filter(|v| *v != 0).map(|v| v * 1000);
        let display_name = name
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| role.as_deref().filter(|s| !s.is_empty()))
            .unwrap_or("Субагент");
        let display_name = truncate_chars(display_name, 150);
        agents.push(Agent {
            id: ident,
            parent,
            name: display_name,
            role: role.unwrap_or_default(),
            model: model.unwrap_or_default(),
            status: status.to_string(),
            start,
            end,
            updated,
            live: status == "live",
            sort_start: start.unwrap_or(0),
        });
    }
    Ok(agents)
}

struct Call {
    id: String,
    owner: String,
    tool: String,
    status: String,
    start_json: Value,
    end_json: Value,
    start_key: i64,
    command_raw: Option<String>,
    exit_json: Value,
}

fn py_or_tool(v: &SqlValue) -> String {
    match v {
        SqlValue::Null => "tool".to_string(),
        SqlValue::Integer(0) => "tool".to_string(),
        SqlValue::Integer(i) => i.to_string(),
        SqlValue::Real(f) => {
            if *f == 0.0 {
                "tool".to_string()
            } else {
                py_float_str(*f)
            }
        }
        SqlValue::Text(s) => {
            if s.is_empty() {
                "tool".to_string()
            } else {
                s.clone()
            }
        }
        SqlValue::Blob(b) => {
            if b.is_empty() {
                "tool".to_string()
            } else {
                String::from_utf8_lossy(b).into_owned()
            }
        }
    }
}

fn sort_num(v: &SqlValue) -> i64 {
    match v {
        SqlValue::Integer(i) => *i,
        SqlValue::Real(f) => *f as i64,
        SqlValue::Text(s) => s.parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn collect_oc_calls(con: &Connection, ident: &str, limit: i64) -> Result<Vec<Call>> {
    let mut stmt = con.prepare(OC_CALLS_SQL)?;
    let mapped = stmt.query_map(params![ident, limit + 1], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, SqlValue>(2)?,
            row.get::<_, SqlValue>(3)?,
            row.get::<_, SqlValue>(4)?,
            row.get::<_, SqlValue>(5)?,
            row.get::<_, SqlValue>(6)?,
            row.get::<_, SqlValue>(7)?,
            row.get::<_, SqlValue>(8)?,
        ))
    })?;
    let mut calls = Vec::new();
    for item in mapped {
        let (src, seq, part, name, status, start, end, value, code) = item?;
        let id = format!("{src}:{seq}:{}", sql_py_str(&part));
        let tool = truncate_chars(&py_or_tool(&name), 80);
        let status_str = map_state(sql_opt_text(&status)).to_string();
        let command_raw = match &value {
            SqlValue::Text(s) => Some(s.clone()),
            _ => None,
        };
        let exit_json = match code {
            SqlValue::Integer(i) => Value::Number(i.into()),
            _ => Value::Null,
        };
        let start_key = sort_num(&start);
        calls.push(Call {
            id,
            owner: src,
            tool,
            status: status_str,
            start_json: sql_to_json(&start),
            end_json: sql_to_json(&end),
            start_key,
            command_raw,
            exit_json,
        });
    }
    Ok(calls)
}

fn collect_cx_calls(con: &Connection, ident: &str, limit: i64) -> Result<Vec<Call>> {
    let mut stmt = con.prepare(CX_CALLS_SQL)?;
    let mapped = stmt.query_map(params![ident, limit + 1], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, SqlValue>(3)?,
            row.get::<_, SqlValue>(4)?,
            row.get::<_, SqlValue>(5)?,
            row.get::<_, SqlValue>(6)?,
            row.get::<_, SqlValue>(7)?,
            row.get::<_, SqlValue>(8)?,
        ))
    })?;
    let mut calls = Vec::new();
    for item in mapped {
        let (src, seq, name, status, start, end, value, code) = item?;
        let id = format!("{src}:{seq}:0");
        let tool = truncate_chars(&py_or_tool(&name), 80);
        let status_str = map_state(sql_opt_text(&status)).to_string();
        let command_raw = match &value {
            SqlValue::Text(s) => Some(s.clone()),
            _ => None,
        };
        let exit_json = match code {
            SqlValue::Integer(i) => Value::Number(i.into()),
            _ => Value::Null,
        };
        let start_key = sort_num(&start);
        calls.push(Call {
            id,
            owner: src,
            tool,
            status: status_str,
            start_json: sql_to_json(&start),
            end_json: sql_to_json(&end),
            start_key,
            command_raw,
            exit_json,
        });
    }
    Ok(calls)
}

fn call_to_json(c: Call) -> Value {
    let command = preview(c.command_raw.as_deref());
    json!({
        "id": c.id,
        "owner": c.owner,
        "tool": c.tool,
        "status": c.status,
        "start": c.start_json,
        "end": c.end_json,
        "command": command,
        "exit": c.exit_json,
    })
}

/// Return the child agents and redacted tool calls for one catalog chat.
pub fn work(row: &Chat, body: &Value, all: &[Chat]) -> Result<Value> {
    let owner = match body.get("owner") {
        None => String::new(),
        Some(Value::String(s)) => {
            if s.chars().count() > 160 {
                bail!("invalid owner");
            }
            s.clone()
        }
        Some(_) => bail!("invalid owner"),
    };
    let limit = match body.get("limit") {
        None => 24i64,
        Some(v) => match v.as_i64() {
            Some(n) if (1..=240).contains(&n) => n,
            _ => bail!("invalid limit"),
        },
    };

    let active = active_opencode_ids(all);
    let oc = row.kind == "opencode";
    let (_, _, oc_db) = crate::catalog::paths();
    let (state_db, hist_db) = codex_databases(row.account);
    let db_path = if oc { &oc_db } else { &hist_db };
    let con = open_ro(db_path)?;
    con.execute_batch("PRAGMA query_only=ON; BEGIN")?;

    let mut agents = if oc {
        oc_agents(&con, &row.id, Some(&active))?
    } else {
        cx_agents(&con, &state_db, &row.id)?
    };
    agents.sort_by(|a, b| {
        b.live
            .cmp(&a.live)
            .then_with(|| b.sort_start.cmp(&a.sort_start))
    });

    let mut ids: HashSet<String> = HashSet::new();
    ids.insert(row.id.clone());
    for agent in &agents {
        ids.insert(agent.id.clone());
    }
    if !owner.is_empty() && !ids.contains(&owner) {
        bail!("Субагент недоступний у цьому чаті.");
    }
    let idents: Vec<String> = if !owner.is_empty() {
        vec![owner.clone()]
    } else {
        let mut v: Vec<String> = ids.into_iter().collect();
        v.sort();
        v
    };

    let mut calls: Vec<Call> = Vec::new();
    for ident in &idents {
        let mut found = if oc {
            collect_oc_calls(&con, ident, limit)?
        } else {
            collect_cx_calls(&con, ident, limit)?
        };
        calls.append(&mut found);
    }
    calls.sort_by(|a, b| b.start_key.cmp(&a.start_key).then_with(|| b.id.cmp(&a.id)));
    let more = calls.len() as i64 > limit;
    let page: Vec<Value> = calls
        .into_iter()
        .take(limit as usize)
        .map(call_to_json)
        .collect();
    let agent_values: Vec<Value> = agents.iter().map(agent_to_json).collect();
    Ok(json!({
        "agents": agent_values,
        "commands": page,
        "more": more,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_state_is_separate_from_agent_description() {
        let mut row = Chat {
            extra: "open".into(),
            ..Default::default()
        };
        assert_eq!(chat_status(&row), "");
        row.opened = true;
        assert_eq!(chat_status(&row), "open");
        row.busy = true;
        assert_eq!(chat_status(&row), "busy");
    }

    #[test]
    fn duplicate_thread_ids_have_separate_worker_counts_per_profile() {
        let mut rows = Vec::new();
        for account in [Account::A, Account::B] {
            for (id, parent) in [("root", ""), ("child", "root")] {
                rows.push(Chat {
                    account,
                    kind: "codex".into(),
                    id: id.into(),
                    parent: parent.into(),
                    busy: account == Account::B && id == "child",
                    ..Default::default()
                });
            }
        }
        let list = listing(&rows).unwrap();
        assert_eq!(list[0]["account"], "A");
        assert_eq!(list[0]["workers"], 0);
        assert_eq!(list[2]["account"], "B");
        assert_eq!(list[2]["workers"], 1);
    }

    #[test]
    fn codex_children_are_resumable_and_counted_as_workers() {
        let root = Chat {
            kind: "codex".into(),
            id: "root".into(),
            ..Default::default()
        };
        let child = Chat {
            kind: "codex".into(),
            id: "leaf".into(),
            parent: root.id.clone(),
            busy: true,
            ..Default::default()
        };
        let rows = [root, child];
        let list = listing(&rows).unwrap();
        assert_eq!(list.as_array().unwrap().len(), 2);
        assert_eq!(list[0]["workers"], 1);
        assert_eq!(list[1]["workers"], 0);
    }
}
