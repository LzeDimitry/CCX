//! Read-only catalog of local Codex and OpenCode chats.
//!
//! Databases are always opened read-only: a missing database is reported as an
//! error by `messages` and simply contributes no rows to `load`.

use std::collections::{HashMap, HashSet};
use std::env;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use rusqlite::types::{Value as Sql, ValueRef};
use rusqlite::{Connection, OpenFlags, Row};
use serde::{Deserialize, Serialize};
use serde_json::{Map as JsonMap, Value as Json};

use crate::accounts::Account;

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Chat {
    pub kind: String,
    pub id: String,
    pub title: String,
    pub detail: String,
    pub model: String,
    pub extra: String,
    pub updated: i64,
    pub busy: bool,
    #[serde(default)]
    pub opened: bool,
    pub child: bool,
    pub parent: String,
    #[serde(skip)]
    pub account: Account,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Message {
    pub role: String,
    pub text: String,
    #[serde(default)]
    pub at_ms: Option<i64>,
    #[serde(default)]
    pub ordinal: i64,
}

const CODEX_ROWS: &str = r#"
SELECT id, name, agent_nickname, title, model, updated_at, cwd,
       reasoning_effort, agent_role
FROM threads
WHERE COALESCE(archived, 0) = 0
ORDER BY updated_at DESC
"#;

// An idle parent can retain a timestamp from a stopped child. Only a pending
// turn without a newer rollout belongs to the thread's current activity.
const BUSY_CODEX: &str = r#"
SELECT t.thread_id
FROM thread_turns AS t
WHERE t.status = 'inProgress' AND t.completed_at IS NULL
  AND NOT EXISTS (
      SELECT 1 FROM thread_turns AS newer
      WHERE newer.thread_id = t.thread_id
        AND newer.rollout_ordinal > t.rollout_ordinal
  )
"#;

// Child busy timestamps can survive a stopped parent. Count synchronous
// children along active chains.
const BUSY_OPENCODE: &str = r#"
WITH RECURSIVE busy(id, parent_id) AS (
    SELECT id, parent_id FROM session_v2
    WHERE time_archived IS NULL AND time_suspended IS NULL
      AND time_busy IS NOT NULL AND (time_idle IS NULL OR time_busy > time_idle)
), active(id) AS (
    SELECT id FROM busy WHERE parent_id IS NULL
    UNION
    SELECT b.id FROM busy b JOIN active a ON b.parent_id = a.id
)
SELECT id FROM active
"#;

// An idle parent can have a running background job. Follow the owning session
// up to the visible root. Old unfinished messages alone do not imply activity.
const RUNNING_JOBS: &str = r#"
WITH RECURSIVE owners(id) AS (
    SELECT session_id FROM job WHERE status = 'running'
    UNION
    SELECT s.parent_id FROM session_v2 s JOIN owners ON owners.id = s.id
    WHERE s.parent_id IS NOT NULL AND s.time_archived IS NULL
)
SELECT s.id FROM session_v2 s JOIN owners ON owners.id = s.id
WHERE s.time_archived IS NULL
"#;

const OPENCODE_ROWS: &str = r#"
SELECT s.id, s.title, s.directory, s.agent, s.time_updated, s.parent_id,
  CASE WHEN json_valid(s.model) AND json_type(s.model) = 'object'
            AND COALESCE(CAST(json_extract(s.model, '$.id') AS TEXT), '') <> ''
       THEN s.model
       ELSE (SELECT json_extract(m.data, '$.model') FROM session_message m
             WHERE m.session_id = s.id AND m.type = 'assistant' AND json_valid(m.data)
             ORDER BY m.seq DESC LIMIT 1)
  END AS model
FROM session_v2 s
WHERE s.time_archived IS NULL
ORDER BY s.time_updated DESC
"#;

// Used when an older fixture/schema has no session_message table: the model
// stored on the session itself is still useful.
const OPENCODE_ROWS_BASIC: &str = r#"
SELECT s.id, s.title, s.directory, s.agent, s.time_updated, s.parent_id, s.model
FROM session_v2 s
WHERE s.time_archived IS NULL
ORDER BY s.time_updated DESC
"#;

const CODEX_MESSAGES: &str = r#"
SELECT item_type, item_json FROM thread_items
WHERE thread_id = ?1 AND item_type IN ('userMessage', 'agentMessage')
ORDER BY rollout_ordinal
"#;

const OPENCODE_MESSAGES: &str = r#"
SELECT type, data FROM session_message
WHERE session_id = ?1 AND type IN ('user', 'assistant')
ORDER BY seq
"#;

#[derive(Clone, Debug)]
struct CodexLocations {
    state: PathBuf,
    history: PathBuf,
}

#[derive(Clone, Debug)]
struct Locations {
    state: PathBuf,
    history: PathBuf,
    opencode: PathBuf,
    others: HashMap<Account, CodexLocations>,
}

fn codex_locations(home: &Path) -> CodexLocations {
    CodexLocations {
        state: home.join("state_5.sqlite"),
        history: home.join("thread_history_1.sqlite"),
    }
}

fn other_codex_locations() -> HashMap<Account, CodexLocations> {
    Account::ALL
        .into_iter()
        .filter(|account| *account != Account::A && account.available())
        .map(|account| (account, codex_locations(&account.home())))
        .collect()
}

fn a_locations() -> Locations {
    let (state, history, opencode) = paths();
    Locations {
        state,
        history,
        opencode,
        others: HashMap::new(),
    }
}

fn locations() -> Locations {
    let mut loc = a_locations();
    loc.others = other_codex_locations();
    loc
}

impl Locations {
    fn codex_history_for(&self, account: Account) -> Option<&Path> {
        if account == Account::A {
            Some(self.history.as_path())
        } else {
            self.others.get(&account).map(|loc| loc.history.as_path())
        }
    }
}

/// Codex state database, Codex history database, and OpenCode database.
pub fn paths() -> (PathBuf, PathBuf, PathBuf) {
    let codex = codex_home();
    let data = data_home();
    (
        codex.join("state_5.sqlite"),
        codex.join("thread_history_1.sqlite"),
        data.join("opencode").join("opencode.db"),
    )
}

fn env_dir(name: &str) -> Option<PathBuf> {
    let value = env::var_os(name)?;
    if value.is_empty() {
        return None;
    }
    Some(expand_tilde(PathBuf::from(value)))
}

fn expand_tilde(path: PathBuf) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path;
    };
    if text == "~" {
        return crate::home();
    }
    if let Some(rest) = text.strip_prefix("~/") {
        return crate::home().join(rest);
    }
    path
}

fn codex_home() -> PathBuf {
    env_dir("CODEX_HOME").unwrap_or_else(|| crate::home().join(".codex"))
}

fn data_home() -> PathBuf {
    env_dir("XDG_DATA_HOME").unwrap_or_else(|| crate::home().join(".local/share"))
}

fn open_readonly(path: &Path, timeout_ms: u64) -> rusqlite::Result<Connection> {
    let connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let _ = connection.busy_timeout(Duration::from_millis(timeout_ms));
    Ok(connection)
}

/// Load every visible Codex and OpenCode chat, including OpenCode children,
/// newest first. Only the A profile is included.
pub fn load() -> Vec<Chat> {
    load_at(&a_locations())
}

fn load_at(loc: &Locations) -> Vec<Chat> {
    let mut chats = load_sources(loc);
    // Stable sort: rows with the same timestamp keep their source order.
    chats.sort_by_key(|a| std::cmp::Reverse(a.updated));
    chats
}

/// Load desktop chats: A Codex plus OpenCode, and B-H Codex only when each
/// profile is available. Non-A profiles never contribute OpenCode rows.
pub fn load_desktop() -> Vec<Chat> {
    load_desktop_at(&locations())
}

fn load_desktop_at(loc: &Locations) -> Vec<Chat> {
    let mut chats = load_sources(loc);
    for account in Account::ALL
        .into_iter()
        .filter(|account| *account != Account::A)
    {
        let Some(codex) = loc.others.get(&account) else {
            continue;
        };
        let codex_busy = codex_busy_ids(&codex.history);
        if let Ok(connection) = open_readonly(&codex.state, 2_000)
            && let Ok(rows) = read_codex(&connection, &codex_busy, account)
        {
            chats.extend(rows);
        }
    }
    // Stable sort: rows with the same timestamp keep their source order
    // (A Codex, A OpenCode, then available B-H Codex in profile order).
    chats.sort_by_key(|a| std::cmp::Reverse(a.updated));
    chats
}

fn load_sources(loc: &Locations) -> Vec<Chat> {
    let mut chats = Vec::new();

    let codex_busy = codex_busy_ids(&loc.history);
    if let Ok(connection) = open_readonly(&loc.state, 2_000)
        && let Ok(rows) = read_codex(&connection, &codex_busy, Account::A)
    {
        chats.extend(rows);
    }

    let opencode_busy = opencode_busy_ids(&loc.opencode);
    if let Ok(connection) = open_readonly(&loc.opencode, 1_000) {
        chats.extend(read_opencode(&connection, &opencode_busy));
    }

    chats
}

fn codex_busy_ids(path: &Path) -> HashSet<String> {
    let mut busy = HashSet::new();
    let Ok(connection) = open_readonly(path, 150) else {
        return busy;
    };
    let Ok(mut statement) = connection.prepare(BUSY_CODEX) else {
        return busy;
    };
    let Ok(mut rows) = statement.query([]) else {
        return busy;
    };
    while let Ok(Some(row)) = rows.next() {
        if let Ok(value) = cell(row, 0) {
            let id = cell_text(&value);
            if !id.trim().is_empty() {
                busy.insert(id);
            }
        }
    }
    busy
}

fn opencode_busy_ids(path: &Path) -> HashSet<String> {
    let mut busy = HashSet::new();
    let Ok(connection) = open_readonly(path, 150) else {
        return busy;
    };
    for query in [BUSY_OPENCODE, RUNNING_JOBS] {
        let Ok(mut statement) = connection.prepare(query) else {
            continue;
        };
        let Ok(mut rows) = statement.query([]) else {
            continue;
        };
        while let Ok(Some(row)) = rows.next() {
            if let Ok(value) = cell(row, 0) {
                let id = cell_text(&value);
                if !id.trim().is_empty() {
                    busy.insert(id);
                }
            }
        }
    }
    busy
}

fn read_codex(
    connection: &Connection,
    busy: &HashSet<String>,
    account: Account,
) -> rusqlite::Result<Vec<Chat>> {
    // A Codex child is also an independently resumable conversation.
    let mut parents = std::collections::HashMap::<String, String>::new();
    if let Ok(mut stmt) =
        connection.prepare("SELECT child_thread_id,parent_thread_id FROM thread_spawn_edges")
        && let Ok(edges) = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
    {
        parents.extend(edges.flatten());
    }
    let mut statement = connection.prepare(CODEX_ROWS)?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();

    while let Some(row) = rows.next()? {
        let id = trimmed(&cell(row, 0)?);
        if id.is_empty() {
            continue;
        }
        let name = trimmed(&cell(row, 1)?);
        let nickname = trimmed(&cell(row, 2)?);
        let raw_title = trimmed(&cell(row, 3)?);
        let model = sanitize_terminal(&trimmed(&cell(row, 4)?));
        let updated = value_i64(&cell(row, 5)?);
        let detail = sanitize_terminal(&trimmed(&cell(row, 6)?));
        let reasoning = trimmed(&cell(row, 7)?);
        let role = trimmed(&cell(row, 8)?);

        let title = if !name.is_empty() {
            name
        } else if !nickname.is_empty() {
            nickname
        } else {
            raw_title
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or("")
                .to_owned()
        };
        let title = if title.is_empty() { id.clone() } else { title };
        let title = sanitize_terminal(&title);
        let title = if title.trim().is_empty() {
            sanitize_terminal(&id)
        } else {
            title
        };

        let extra = if !role.is_empty() { role } else { reasoning };
        let extra = sanitize_terminal(&extra);
        let is_busy = busy.contains(&id);

        out.push(Chat {
            kind: "codex".to_owned(),
            parent: parents.remove(&id).unwrap_or_default(),
            id,
            title,
            detail,
            model,
            extra,
            updated,
            busy: is_busy,
            opened: false,
            child: false,
            account,
        });
    }
    Ok(out)
}

fn read_opencode(connection: &Connection, busy: &HashSet<String>) -> Vec<Chat> {
    read_opencode_query(connection, OPENCODE_ROWS, busy)
        .or_else(|_| read_opencode_query(connection, OPENCODE_ROWS_BASIC, busy))
        .unwrap_or_default()
}

fn read_opencode_query(
    connection: &Connection,
    query: &str,
    busy: &HashSet<String>,
) -> rusqlite::Result<Vec<Chat>> {
    let mut statement = connection.prepare(query)?;
    let mut rows = statement.query([])?;
    let mut out = Vec::new();

    while let Some(row) = rows.next()? {
        let id = cell_text(&cell(row, 0)?);
        if id.trim().is_empty() {
            continue;
        }
        let title_value = cell(row, 1)?;
        let directory_value = cell(row, 2)?;
        let agent_value = cell(row, 3)?;
        let updated_value = cell(row, 4)?;
        let parent_value = cell(row, 5)?;
        let model_value = cell(row, 6)?;

        let (model_id, provider, variant) = model_fields(&model_value);
        let model = if model_id.trim().is_empty() {
            "—".to_owned()
        } else {
            sanitize_terminal(&model_id)
        };
        let model = if model.trim().is_empty() {
            "—".to_owned()
        } else {
            model
        };

        let agent = sql_nonblank(&agent_value);
        let mut parts = Vec::new();
        for part in [provider, variant, agent] {
            let part = sanitize_terminal(&part);
            if !part.trim().is_empty() {
                parts.push(part);
            }
        }
        let extra = parts.join(" · ");

        let (child, parent) = match &parent_value {
            Sql::Null => (false, String::new()),
            _ => (true, cell_text(&parent_value)),
        };

        let title = sanitize_terminal(&cell_text(&title_value));
        let detail = sanitize_terminal(&cell_text(&directory_value));
        let updated = value_i64(&updated_value).div_euclid(1_000);
        let is_busy = busy.contains(&id);

        out.push(Chat {
            kind: "opencode".to_owned(),
            id,
            title,
            detail,
            model,
            extra,
            updated,
            busy: is_busy,
            opened: false,
            child,
            parent,
            account: Account::A,
        });
    }
    Ok(out)
}

/// Reuse the same text visibility filter for local search, stopping on the
/// first match and skipping bulky tool output before JSON parsing.
pub fn contains(chat: &Chat, term: &str, cancel: &std::sync::atomic::AtomicBool) -> Result<bool> {
    contains_at(chat, term, cancel, &locations())
}

fn contains_at(
    chat: &Chat,
    term: &str,
    cancel: &std::sync::atomic::AtomicBool,
    loc: &Locations,
) -> Result<bool> {
    let (path, query) = if chat.kind == "codex" {
        let Some(path) = loc.codex_history_for(chat.account) else {
            anyhow::bail!("Codex account {} is unavailable", chat.account.label())
        };
        (path, CODEX_MESSAGES)
    } else {
        (loc.opencode.as_path(), OPENCODE_MESSAGES)
    };
    let db = open_readonly(path, 500)?;
    let mut stmt = db.prepare(query)?;
    let mut rows = stmt.query([&chat.id])?;
    let term = term.to_lowercase();
    while let Some(row) = rows.next()? {
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            anyhow::bail!("Зупинено")
        }
        let (Ok(tag), Ok(raw)) = (row.get_ref(0)?.as_str(), row.get_ref(1)?.as_str()) else {
            continue;
        };
        if !raw.contains('\\') && !raw.to_lowercase().contains(&term) {
            continue;
        }
        let Ok(Json::Object(data)) = serde_json::from_str(raw) else {
            continue;
        };
        if visible_text(tag, &data).to_lowercase().contains(&term) {
            return Ok(true);
        }
    }
    Ok(false)
}
pub fn outcome(chat: &Chat) -> &'static str {
    outcome_at(chat, &locations())
}

fn outcome_at(chat: &Chat, loc: &Locations) -> &'static str {
    let (path, query) = if chat.kind == "codex" {
        let Some(path) = loc.codex_history_for(chat.account) else {
            return "unknown";
        };
        (
            path,
            "SELECT status FROM thread_turns WHERE thread_id=? ORDER BY rollout_ordinal DESC LIMIT 1",
        )
    } else {
        (
            loc.opencode.as_path(),
            "SELECT CASE WHEN idle_outcome='succeeded' THEN (SELECT CASE WHEN json_valid(data) THEN json_extract(data,'$.finish') END FROM session_message WHERE session_id=?1 AND type='assistant' ORDER BY seq DESC LIMIT 1) ELSE idle_outcome END FROM session_v2 WHERE id=?1",
        )
    };
    match open_readonly(path, 150)
        .and_then(|c| c.query_row(query, [&chat.id], |r| r.get::<_, String>(0)))
        .as_deref()
    {
        Ok("completed" | "stop" | "succeeded") => "answered",
        Ok("interrupted") => "interrupted",
        Ok("failed" | "error") => "failed",
        _ => "unknown",
    }
}

/// Authored user/assistant text for a catalog chat, oldest first.
pub fn messages(chat: &Chat) -> Result<Vec<Message>> {
    messages_at(chat, &locations())
}

fn messages_at(chat: &Chat, loc: &Locations) -> Result<Vec<Message>> {
    read_messages(chat, loc, None)
}

/// Use message time, including for chats resumed on a later date. A legacy
/// schema can still return undated dialogue, but cannot answer a date query.
pub(crate) fn messages_between(chat: &Chat, start: i64, end: i64) -> Result<Vec<Message>> {
    read_messages(chat, &locations(), Some((start, end)))
}

fn read_messages(chat: &Chat, loc: &Locations, window: Option<(i64, i64)>) -> Result<Vec<Message>> {
    let (path, source, legacy, timed): (&Path, &str, &str, &str) = match chat.kind.as_str() {
        "codex" => {
            let Some(path) = loc.codex_history_for(chat.account) else {
                anyhow::bail!("Codex account {} is unavailable", chat.account.label())
            };
            (
                path,
                "Codex",
                CODEX_MESSAGES,
                "SELECT item_type, item_json, created_at_ms, rollout_ordinal FROM thread_items
             WHERE thread_id=?1 AND item_type IN ('userMessage','agentMessage')
             AND created_at_ms >= ?2 AND created_at_ms < ?3 ORDER BY rollout_ordinal",
            )
        }
        "opencode" => (
            loc.opencode.as_path(),
            "OpenCode",
            OPENCODE_MESSAGES,
            "SELECT type, data, time_created, seq FROM session_message
             WHERE session_id=?1 AND type IN ('user','assistant')
             AND time_created >= ?2 AND time_created < ?3 ORDER BY seq",
        ),
        _ => return Ok(Vec::new()),
    };
    let connection =
        open_readonly(path, 1_000).with_context(|| format!("cannot open {source} database"))?;
    let mut statement = match connection.prepare(timed) {
        Ok(stmt) => stmt,
        Err(_) if window.is_none() => connection.prepare(legacy)?,
        Err(e) => return Err(e.into()),
    };
    let dated = statement.column_count() == 4;
    let (start, end) = window.unwrap_or((i64::MIN, i64::MAX));
    let id = &chat.id;
    let mut rows = if dated {
        statement.query(rusqlite::params![id, start, end])
    } else {
        statement.query([id])
    }
    .with_context(|| format!("cannot query {source} messages"))?;
    let mut out = Vec::new();

    while let Some(row) = rows
        .next()
        .with_context(|| format!("cannot read {source} message"))?
    {
        let tag = cell_text(&cell(row, 0)?);
        let Sql::Text(raw) = cell(row, 1)? else {
            continue;
        };
        let Ok(Json::Object(data)) = serde_json::from_str::<Json>(&raw) else {
            continue;
        };
        let text = sanitize_terminal(&visible_text(&tag, &data));
        if text.trim().is_empty() {
            continue;
        }
        let is_user = if chat.kind == "opencode" {
            tag == "user"
        } else {
            tag == "userMessage"
        };
        out.push(Message {
            at_ms: if dated { row.get(2)? } else { None },
            ordinal: if dated { row.get(3)? } else { out.len() as i64 },
            role: if is_user { "user" } else { "assistant" }.to_owned(),
            text,
        });
    }
    Ok(out)
}

/// Only authored text. System prompts, attachments, tool I/O and private
/// reasoning are excluded.
fn visible_text(kind: &str, data: &JsonMap<String, Json>) -> String {
    if json_truthy(data.get("synthetic")) || json_truthy(data.get("ignored")) {
        return String::new();
    }
    if (kind == "agentMessage"
        || kind == "user"
        || (kind == "userMessage" && !data.contains_key("content")))
        && let Some(Json::String(text)) = data.get("text")
    {
        return text.clone();
    }
    let Some(Json::Array(parts)) = data.get("content") else {
        return String::new();
    };
    let mut visible = Vec::new();
    for part in parts {
        let Some(part) = part.as_object() else {
            continue;
        };
        if json_truthy(part.get("synthetic")) || json_truthy(part.get("ignored")) {
            continue;
        }
        if part.get("type").and_then(Json::as_str) != Some("text") {
            continue;
        }
        if let Some(Json::String(text)) = part.get("text") {
            visible.push(text.as_str());
        }
    }
    visible.join("\n")
}

fn cell(row: &Row<'_>, index: usize) -> rusqlite::Result<Sql> {
    Ok(match row.get_ref(index)? {
        ValueRef::Null => Sql::Null,
        ValueRef::Integer(value) => Sql::Integer(value),
        ValueRef::Real(value) => Sql::Real(value),
        ValueRef::Text(bytes) => match std::str::from_utf8(bytes) {
            Ok(text) => Sql::Text(text.to_owned()),
            Err(_) => Sql::Null,
        },
        ValueRef::Blob(bytes) => Sql::Blob(bytes.to_vec()),
    })
}

fn cell_text(value: &Sql) -> String {
    match value {
        Sql::Null => String::new(),
        Sql::Integer(value) => value.to_string(),
        Sql::Real(value) => {
            let mut text = value.to_string();
            if value.is_finite()
                && !text.contains('.')
                && !text.contains('e')
                && !text.contains('E')
            {
                text.push_str(".0");
            }
            text
        }
        Sql::Text(value) => value.clone(),
        Sql::Blob(_) => String::new(),
    }
}

fn trimmed(value: &Sql) -> String {
    cell_text(value).trim().to_owned()
}

fn sql_nonblank(value: &Sql) -> String {
    let text = cell_text(value);
    if text.trim().is_empty() {
        String::new()
    } else {
        text
    }
}

fn value_i64(value: &Sql) -> i64 {
    match value {
        Sql::Integer(value) => *value,
        Sql::Real(value) if value.is_finite() => *value as i64,
        Sql::Text(value) => value.trim().parse::<i64>().unwrap_or(0),
        _ => 0,
    }
}

fn json_truthy(value: Option<&Json>) -> bool {
    match value {
        None | Some(Json::Null) => false,
        Some(Json::Bool(value)) => *value,
        Some(Json::Number(value)) => value.as_f64().map(|v| v != 0.0).unwrap_or(true),
        Some(Json::String(value)) => !value.is_empty(),
        Some(Json::Array(value)) => !value.is_empty(),
        Some(Json::Object(value)) => !value.is_empty(),
    }
}

fn json_display(value: Option<&Json>) -> String {
    match value {
        None | Some(Json::Null) => String::new(),
        Some(Json::String(value)) => {
            if value.trim().is_empty() {
                String::new()
            } else {
                value.clone()
            }
        }
        Some(Json::Bool(value)) => {
            if *value {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        Some(Json::Number(value)) => value.to_string(),
        Some(Json::Array(_)) | Some(Json::Object(_)) => String::new(),
    }
}

fn model_fields(value: &Sql) -> (String, String, String) {
    let map = match value {
        Sql::Text(text) => serde_json::from_str::<Json>(text)
            .ok()
            .and_then(|parsed| parsed.as_object().cloned()),
        _ => None,
    };
    let field = |key: &str| map.as_ref().and_then(|map| map.get(key));
    (
        json_display(field("id")),
        json_display(field("providerID")),
        json_display(field("variant")),
    )
}

/// Remove terminal escape sequences and non-printing control characters while
/// keeping authored newlines and tabs.
fn sanitize_terminal(input: &str) -> String {
    if !input
        .chars()
        .any(|ch| ch.is_control() && ch != '\n' && ch != '\t')
    {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\u{1b}' => skip_escape(&mut chars),
            '\u{9b}' => skip_csi(&mut chars),
            '\u{9d}' => skip_osc(&mut chars),
            ch if ch.is_control() && ch != '\n' && ch != '\t' => {}
            ch => out.push(ch),
        }
    }
    out
}

fn skip_escape<I: Iterator<Item = char>>(chars: &mut Peekable<I>) {
    match chars.next() {
        None => {}
        Some('[') => skip_csi(chars),
        Some(']') | Some('P') | Some('^') | Some('_') | Some('X') => skip_osc(chars),
        Some(next) => {
            if (' '..='/').contains(&next)
                && let Some(&last) = chars.peek()
                && ('0'..='~').contains(&last)
            {
                chars.next();
            }
        }
    }
}

fn skip_csi<I: Iterator<Item = char>>(chars: &mut Peekable<I>) {
    while let Some(&next) = chars.peek() {
        let code = next as u32;
        if (0x40..=0x7e).contains(&code) {
            chars.next();
            break;
        }
        if (0x20..=0x3f).contains(&code) {
            chars.next();
            continue;
        }
        break;
    }
}

fn skip_osc<I: Iterator<Item = char>>(chars: &mut Peekable<I>) {
    while let Some(next) = chars.next() {
        match next {
            '\u{7}' | '\u{9c}' => break,
            '\u{1b}' => {
                if chars.peek() == Some(&'\\') {
                    chars.next();
                }
                break;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;
    use tempfile::tempdir;

    fn open_fixture(path: &Path) -> Connection {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        Connection::open(path).unwrap()
    }

    fn fixture_locations(root: &Path) -> Locations {
        Locations {
            state: root.join("codex").join("state_5.sqlite"),
            history: root.join("codex").join("thread_history_1.sqlite"),
            opencode: root.join("data").join("opencode").join("opencode.db"),
            others: HashMap::new(),
        }
    }

    fn profile_root(root: &Path, account: Account) -> PathBuf {
        root.join(format!("codex-{}", account.label().to_ascii_lowercase()))
    }

    fn profile_fixture_locations(root: &Path, accounts: &[Account]) -> Locations {
        let mut loc = fixture_locations(root);
        for &account in accounts {
            loc.others
                .insert(account, codex_locations(&profile_root(root, account)));
        }
        loc
    }

    fn b_fixture_locations(root: &Path) -> Locations {
        profile_fixture_locations(root, &[Account::B])
    }

    #[test]
    fn paths_have_expected_names() {
        let (state, history, opencode) = paths();
        assert_eq!(
            state.file_name().and_then(|name| name.to_str()),
            Some("state_5.sqlite")
        );
        assert_eq!(
            history.file_name().and_then(|name| name.to_str()),
            Some("thread_history_1.sqlite")
        );
        assert_eq!(state.parent(), history.parent());
        assert!(opencode.ends_with(Path::new("opencode").join("opencode.db")));
    }

    #[test]
    fn codex_rows_coalesce_nulls_and_detect_busy() {
        let dir = tempdir().unwrap();
        let loc = fixture_locations(dir.path());

        {
            let conn = open_fixture(&loc.state);
            conn.execute_batch(
                r#"
                CREATE TABLE threads (
                    id TEXT, name TEXT, agent_nickname TEXT, title TEXT, model TEXT,
                    updated_at INTEGER, cwd TEXT, reasoning_effort TEXT, agent_role TEXT,
                    archived INTEGER
                );
                "#,
            )
            .unwrap();
            let insert = "INSERT INTO threads (id, name, agent_nickname, title, model, \
                          updated_at, cwd, reasoning_effort, agent_role, archived) \
                          VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)";
            conn.execute(
                insert,
                params![
                    "c1",
                    " Alpha ",
                    Some("nick"),
                    "ignored",
                    " gpt-5 ",
                    300_i64,
                    " cwd-a ",
                    "high",
                    None::<&str>,
                    0_i64
                ],
            )
            .unwrap();
            conn.execute(
                insert,
                params![
                    "c2",
                    None::<&str>,
                    "",
                    "\n  Second title \nmore",
                    None::<&str>,
                    "150",
                    None::<&str>,
                    None::<&str>,
                    " reviewer ",
                    0_i64
                ],
            )
            .unwrap();
            conn.execute(
                insert,
                params![
                    Some("c3"),
                    None::<&str>,
                    None::<&str>,
                    "   ",
                    None::<&str>,
                    None::<i64>,
                    None::<&str>,
                    None::<&str>,
                    None::<&str>,
                    0_i64
                ],
            )
            .unwrap();
            conn.execute(
                insert,
                params![
                    "c4",
                    "Archived",
                    None::<&str>,
                    None::<&str>,
                    None::<&str>,
                    999_i64,
                    None::<&str>,
                    None::<&str>,
                    None::<&str>,
                    1_i64
                ],
            )
            .unwrap();
            conn.execute(
                insert,
                params![
                    None::<&str>,
                    "ghost",
                    None::<&str>,
                    None::<&str>,
                    None::<&str>,
                    500_i64,
                    None::<&str>,
                    None::<&str>,
                    None::<&str>,
                    0_i64
                ],
            )
            .unwrap();
        }
        {
            let conn = open_fixture(&loc.history);
            conn.execute_batch(
                "CREATE TABLE thread_turns (\
                 thread_id TEXT, rollout_ordinal INTEGER, status TEXT, completed_at INTEGER)",
            )
            .unwrap();
            let insert = "INSERT INTO thread_turns (thread_id, rollout_ordinal, status, completed_at) \
                 VALUES (?1, ?2, ?3, ?4)";
            conn.execute(insert, params!["c1", 2_i64, "inProgress", None::<i64>])
                .unwrap();
            conn.execute(insert, params!["c2", 1_i64, "inProgress", None::<i64>])
                .unwrap();
            conn.execute(insert, params!["c2", 2_i64, "completed", None::<i64>])
                .unwrap();
            conn.execute(insert, params!["c3", 1_i64, "inProgress", 10_i64])
                .unwrap();
        }

        let chats = load_at(&loc);
        let ids: Vec<&str> = chats.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(ids, vec!["c1", "c2", "c3"]);

        let c1 = &chats[0];
        assert_eq!(c1.kind, "codex");
        assert_eq!(c1.title, "Alpha");
        assert_eq!(c1.detail, "cwd-a");
        assert_eq!(c1.model, "gpt-5");
        assert_eq!(c1.extra, "high");
        assert_eq!(c1.updated, 300);
        assert!(c1.busy);
        assert!(!c1.child);
        assert_eq!(c1.parent, "");

        let c2 = &chats[1];
        assert_eq!(c2.title, "Second title");
        assert_eq!(c2.detail, "");
        assert_eq!(c2.model, "");
        assert_eq!(c2.extra, "reviewer");
        assert_eq!(c2.updated, 150);
        assert!(!c2.busy);

        let c3 = &chats[2];
        assert_eq!(c3.title, "c3");
        assert_eq!(c3.detail, "");
        assert_eq!(c3.model, "");
        assert_eq!(c3.extra, "");
        assert_eq!(c3.updated, 0);
        assert!(!c3.busy);
    }

    #[test]
    fn opencode_rows_include_children_and_busy_sources() {
        let dir = tempdir().unwrap();
        let loc = fixture_locations(dir.path());

        let conn = open_fixture(&loc.opencode);
        conn.execute_batch(
            r#"
            CREATE TABLE session_v2 (
                id TEXT, title TEXT, directory TEXT, agent TEXT, time_updated INTEGER,
                parent_id TEXT, time_archived INTEGER, time_suspended INTEGER,
                time_busy INTEGER, time_idle INTEGER, model TEXT
            );
            CREATE TABLE session_message (
                session_id TEXT, type TEXT, data TEXT, seq INTEGER
            );
            CREATE TABLE job (
                session_id TEXT, status TEXT
            );
            "#,
        )
        .unwrap();

        let insert = "INSERT INTO session_v2 (id, title, directory, agent, time_updated, \
                      parent_id, time_archived, time_suspended, time_busy, time_idle, model) \
                      VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";
        let row = |id: &str,
                   title: Option<&str>,
                   directory: Option<&str>,
                   agent: Option<&str>,
                   updated: i64,
                   parent: Option<&str>,
                   archived: Option<i64>,
                   suspended: Option<i64>,
                   busy: Option<i64>,
                   idle: Option<i64>,
                   model: Option<&str>| {
            conn.execute(
                insert,
                params![
                    id, title, directory, agent, updated, parent, archived, suspended, busy, idle,
                    model
                ],
            )
            .unwrap();
        };

        row(
            "archived-parent",
            Some("Archived"),
            Some("d"),
            Some("a"),
            9_500_000,
            None,
            Some(1),
            None,
            Some(9_000),
            Some(1_000),
            Some(r#"{"id":"m-arch"}"#),
        );
        row(
            "root-busy",
            Some("Root title"),
            Some("dir-root"),
            Some("build"),
            9_000_000,
            None,
            None,
            None,
            Some(9_000),
            Some(1_000),
            Some(r#"{"id":"m-root","providerID":"openai","variant":"high"}"#),
        );
        row(
            "child-busy",
            None,
            None,
            None,
            8_000_000,
            Some("root-busy"),
            None,
            None,
            Some(8_000),
            Some(1_000),
            Some(r#"{"id":"m-child"}"#),
        );
        row(
            "root-job",
            Some("Job root"),
            Some("dir-job"),
            None,
            7_000_000,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        row(
            "child-job",
            Some("Job child"),
            None,
            Some("plan"),
            6_000_000,
            Some("root-job"),
            None,
            None,
            None,
            None,
            Some(r#"{"id":""}"#),
        );
        row(
            "done-job",
            Some("Done"),
            None,
            None,
            5_000_000,
            None,
            None,
            None,
            None,
            None,
            None,
        );
        row(
            "model-bad",
            None,
            None,
            None,
            4_000_000,
            None,
            None,
            None,
            None,
            None,
            Some("not json"),
        );
        row(
            "suspended-busy",
            Some("Suspended"),
            Some("d"),
            Some("a"),
            3_000_000,
            None,
            None,
            Some(1),
            Some(3_000),
            None,
            Some(r#"{"id":"m-sus"}"#),
        );
        row(
            "idle-later",
            Some("Idle"),
            None,
            None,
            2_000_000,
            None,
            None,
            None,
            Some(2_000),
            Some(3_000),
            Some(r#"{"id":"m-idle"}"#),
        );
        row(
            "orphan-busy",
            Some("Orphan"),
            None,
            None,
            1_000_000,
            Some("archived-parent"),
            None,
            None,
            Some(1_000),
            None,
            Some(r#"{"id":"m-orphan"}"#),
        );

        conn.execute_batch(
            r#"
            INSERT INTO job (session_id, status) VALUES ('child-job', 'running');
            INSERT INTO job (session_id, status) VALUES ('done-job', 'done');
            INSERT INTO session_message (session_id, type, data, seq) VALUES
                ('done-job', 'assistant', '{"model":{"id":"m-old"}}', 1),
                ('done-job', 'user', '{"model":{"id":"m-user"}}', 2),
                ('done-job', 'assistant',
                 '{"model":{"id":"m-fallback","providerID":"prov","variant":"fast"}}', 3),
                ('done-job', 'assistant', 'not json', 4);
            "#,
        )
        .unwrap();

        let chats = load_at(&loc);
        let ids: Vec<&str> = chats.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "root-busy",
                "child-busy",
                "root-job",
                "child-job",
                "done-job",
                "model-bad",
                "suspended-busy",
                "idle-later",
                "orphan-busy",
            ]
        );

        let root_busy = &chats[0];
        assert_eq!(root_busy.kind, "opencode");
        assert_eq!(root_busy.title, "Root title");
        assert_eq!(root_busy.detail, "dir-root");
        assert_eq!(root_busy.model, "m-root");
        assert_eq!(root_busy.extra, "openai · high · build");
        assert_eq!(root_busy.updated, 9_000);
        assert!(root_busy.busy);
        assert!(!root_busy.child);
        assert_eq!(root_busy.parent, "");

        let child_busy = &chats[1];
        assert_eq!(child_busy.title, "");
        assert_eq!(child_busy.detail, "");
        assert_eq!(child_busy.model, "m-child");
        assert_eq!(child_busy.extra, "");
        assert_eq!(child_busy.updated, 8_000);
        assert!(child_busy.busy);
        assert!(child_busy.child);
        assert_eq!(child_busy.parent, "root-busy");

        let root_job = &chats[2];
        assert_eq!(root_job.model, "—");
        assert_eq!(root_job.extra, "");
        assert_eq!(root_job.updated, 7_000);
        assert!(root_job.busy);
        assert!(!root_job.child);

        let child_job = &chats[3];
        assert_eq!(child_job.model, "—");
        assert_eq!(child_job.extra, "plan");
        assert_eq!(child_job.updated, 6_000);
        assert!(child_job.busy);
        assert!(child_job.child);
        assert_eq!(child_job.parent, "root-job");

        let done_job = &chats[4];
        assert_eq!(done_job.model, "m-fallback");
        assert_eq!(done_job.extra, "prov · fast");
        assert!(!done_job.busy);

        let model_bad = &chats[5];
        assert_eq!(model_bad.title, "");
        assert_eq!(model_bad.detail, "");
        assert_eq!(model_bad.model, "—");
        assert_eq!(model_bad.extra, "");
        assert!(!model_bad.busy);

        let suspended = &chats[6];
        assert_eq!(suspended.model, "m-sus");
        assert_eq!(suspended.extra, "a");
        assert!(!suspended.busy);

        let idle = &chats[7];
        assert_eq!(idle.model, "m-idle");
        assert!(!idle.busy);

        let orphan = &chats[8];
        assert_eq!(orphan.model, "m-orphan");
        assert!(!orphan.busy);
        assert!(orphan.child);
        assert_eq!(orphan.parent, "archived-parent");
    }

    #[test]
    fn messages_filter_authored_text_in_order() {
        let dir = tempdir().unwrap();
        let loc = fixture_locations(dir.path());

        {
            let conn = open_fixture(&loc.history);
            conn.execute_batch(
                r#"
                CREATE TABLE thread_items (
                    thread_id TEXT, item_type TEXT, item_json TEXT, rollout_ordinal INTEGER
                );
                "#,
            )
            .unwrap();
            let insert = "INSERT INTO thread_items (thread_id, item_type, item_json, rollout_ordinal) \
                          VALUES (?1, ?2, ?3, ?4)";
            let item = |kind: &str, json: Option<&str>, ordinal: i64| {
                conn.execute(insert, params!["t1", kind, json, ordinal])
                    .unwrap();
            };
            item("userMessage", Some(r#"{"text":"  question  "}"#), 1);
            item("agentMessage", Some(r#"{"text":"answer"}"#), 2);
            item(
                "userMessage",
                Some(r#"{"text":"hidden","synthetic":true}"#),
                3,
            );
            item(
                "agentMessage",
                Some(r#"{"text":"hidden ignored","ignored":true}"#),
                4,
            );
            item(
                "userMessage",
                Some(
                    r#"{"content":[{"type":"text","text":"part one"},{"type":"text","text":"skip synthetic","synthetic":true},{"type":"tool","text":"tool"},{"type":"text","text":"skip ignored","ignored":true},{"type":"text","text":"part two"}]}"#,
                ),
                5,
            );
            item(
                "agentMessage",
                Some(r#"{"content":[{"type":"text","text":"agent content"}]}"#),
                6,
            );
            item("userMessage", Some("not json"), 7);
            item("agentMessage", Some("[]"), 8);
            item("agentMessage", Some(r#"{"text":"   "}"#), 9);
            item(
                "userMessage",
                Some(r#"{"text":"\u001b[31mred\u001b[0m"}"#),
                10,
            );
            item("userMessage", None, 11);
        }
        {
            let conn = open_fixture(&loc.opencode);
            conn.execute_batch(
                r#"
                CREATE TABLE session_message (
                    session_id TEXT, type TEXT, data TEXT, seq INTEGER
                );
                "#,
            )
            .unwrap();
            let insert = "INSERT INTO session_message (session_id, type, data, seq) \
                          VALUES (?1, ?2, ?3, ?4)";
            let message = |kind: &str, data: &str, seq: i64| {
                conn.execute(insert, params!["s1", kind, data, seq])
                    .unwrap();
            };
            message("user", r#"{"text":"hello"}"#, 1);
            message(
                "assistant",
                r#"{"content":[{"type":"text","text":"one"},{"type":"text","text":"secret","synthetic":true},{"type":"text","text":"two","ignored":true},{"type":"text","text":"three"}]}"#,
                2,
            );
            message("assistant", r#"{"text":"not visible for assistant"}"#, 3);
            message("user", r#"{"text":"bald","synthetic":1}"#, 4);
            message("user", "not json", 5);
            message("user", r#"{"text":"  "}"#, 6);
            message("user", r#"{"text":"hidden","ignored":true}"#, 7);
            message(
                "assistant",
                r#"{"content":[{"type":"text","text":"with content"}],"text":"ignored"}"#,
                8,
            );
            message("user", r#"{"text":"\u001b]0;title\u0007kept"}"#, 9);
        }

        let codex_chat = Chat {
            kind: "codex".to_owned(),
            id: "t1".to_owned(),
            ..Default::default()
        };
        let got = messages_at(&codex_chat, &loc).unwrap();
        let pairs: Vec<(&str, &str)> = got
            .iter()
            .map(|message| (message.role.as_str(), message.text.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("user", "  question  "),
                ("assistant", "answer"),
                ("user", "part one\npart two"),
                ("assistant", "agent content"),
                ("user", "red"),
            ]
        );

        let opencode_chat = Chat {
            kind: "opencode".to_owned(),
            id: "s1".to_owned(),
            ..Default::default()
        };
        let got = messages_at(&opencode_chat, &loc).unwrap();
        let pairs: Vec<(&str, &str)> = got
            .iter()
            .map(|message| (message.role.as_str(), message.text.as_str()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("user", "hello"),
                ("assistant", "one\nthree"),
                ("assistant", "with content"),
                ("user", "kept"),
            ]
        );

        let unknown = Chat {
            kind: "other".to_owned(),
            id: "s1".to_owned(),
            ..Default::default()
        };
        assert!(messages_at(&unknown, &loc).unwrap().is_empty());
    }

    #[test]
    fn dated_dialogues_include_start_and_exclude_end_on_both_platforms() {
        let dir = tempdir().unwrap();
        let loc = fixture_locations(dir.path());
        open_fixture(&loc.history).execute_batch(r#"
            CREATE TABLE thread_items(thread_id, item_type, item_json, created_at_ms, rollout_ordinal);
            INSERT INTO thread_items VALUES
              ('a','agentMessage','{"text":"after"}',2000,5),
              ('a','userMessage','{"text":"before"}',999,1),
              ('a','userMessage','{"text":"question"}',1000,2),
              ('a','agentMessage','{"text":"answer"}',1999,4),
              ('a','agentMessage','{"text":"hidden","ignored":true}',1100,3);
        "#).unwrap();
        open_fixture(&loc.opencode)
            .execute_batch(
                r#"
            CREATE TABLE session_message(session_id, type, data, time_created, seq);
            INSERT INTO session_message VALUES
              ('a','assistant','{"content":[{"type":"text","text":"after"}]}',2000,5),
              ('a','user','{"text":"before"}',999,1),
              ('b','user','{"text":"other session"}',1000,1),
              ('a','user','{"text":"question"}',1000,2),
              ('a','assistant','{"content":[{"type":"text","text":"answer"}]}',1999,4),
              ('a','assistant','{"content":[{"type":"reasoning","text":"hidden"}]}',1100,3);
        "#,
            )
            .unwrap();
        for kind in ["codex", "opencode"] {
            let chat = Chat {
                kind: kind.into(),
                id: "a".into(),
                updated: 99999,
                ..Default::default()
            };
            let messages = read_messages(&chat, &loc, Some((1000, 2000))).unwrap();
            assert_eq!(messages.len(), 2);
            assert_eq!(messages[0].text, "question");
            assert_eq!(messages[0].at_ms, Some(1000));
            assert_eq!(messages[1].text, "answer");
            assert_eq!(messages[1].ordinal, 4);
            assert_eq!(messages_at(&chat, &loc).unwrap().len(), 4);
        }
    }

    #[test]
    fn missing_databases_are_never_created() {
        let dir = tempdir().unwrap();
        let loc = Locations {
            state: dir.path().join("none").join("state_5.sqlite"),
            history: dir.path().join("none").join("thread_history_1.sqlite"),
            opencode: dir.path().join("none").join("opencode").join("opencode.db"),
            others: HashMap::new(),
        };

        assert!(load_at(&loc).is_empty());
        assert!(!loc.state.exists());
        assert!(!loc.history.exists());
        assert!(!loc.opencode.exists());
        assert!(!dir.path().join("none").exists());

        let codex = Chat {
            kind: "codex".to_owned(),
            id: "missing".to_owned(),
            ..Default::default()
        };
        assert!(messages_at(&codex, &loc).is_err());
        assert!(!loc.state.exists());

        let opencode = Chat {
            kind: "opencode".to_owned(),
            id: "missing".to_owned(),
            ..Default::default()
        };
        assert!(messages_at(&opencode, &loc).is_err());
        assert!(!loc.opencode.exists());
        assert!(!dir.path().join("none").exists());
    }

    fn create_codex_state(path: &Path, rows: &[(&str, i64)]) {
        let conn = open_fixture(path);
        conn.execute_batch(
            r#"
            CREATE TABLE threads (
                id TEXT, name TEXT, agent_nickname TEXT, title TEXT, model TEXT,
                updated_at INTEGER, cwd TEXT, reasoning_effort TEXT, agent_role TEXT,
                archived INTEGER
            );
            "#,
        )
        .unwrap();
        for &(id, updated) in rows {
            conn.execute(
                "INSERT INTO threads (id, name, title, model, updated_at, archived) \
                 VALUES (?1, ?2, ?3, ?4, ?5, 0)",
                params![
                    id,
                    format!("Name {id}"),
                    format!("Title {id}"),
                    "gpt-5",
                    updated
                ],
            )
            .unwrap();
        }
    }

    fn create_opencode(path: &Path, id: &str, updated_ms: i64) {
        let conn = open_fixture(path);
        conn.execute_batch(
            r#"
            CREATE TABLE session_v2 (
                id TEXT, title TEXT, directory TEXT, agent TEXT, time_updated INTEGER,
                parent_id TEXT, time_archived INTEGER, time_suspended INTEGER,
                time_busy INTEGER, time_idle INTEGER, model TEXT
            );
            CREATE TABLE session_message (
                session_id TEXT, type TEXT, data TEXT, seq INTEGER
            );
            CREATE TABLE job (
                session_id TEXT, status TEXT
            );
            "#,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO session_v2 (id, title, directory, time_updated, model) \
             VALUES (?1, ?2, 'dir', ?3, ?4)",
            params![id, format!("Title {id}"), updated_ms, r#"{"id":"m"}"#],
        )
        .unwrap();
    }

    fn create_codex_history(path: &Path, text: &str, status: &str) {
        let conn = open_fixture(path);
        conn.execute_batch(
            r#"
            CREATE TABLE thread_items (
                thread_id TEXT, item_type TEXT, item_json TEXT, rollout_ordinal INTEGER
            );
            CREATE TABLE thread_turns (
                thread_id TEXT, rollout_ordinal INTEGER, status TEXT, completed_at INTEGER
            );
            "#,
        )
        .unwrap();
        conn.execute(
            "INSERT INTO thread_items VALUES ('same', 'userMessage', ?1, 1)",
            params![format!(r#"{{"text":"{text}"}}"#)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO thread_turns VALUES ('same', 1, ?1, NULL)",
            params![status],
        )
        .unwrap();
    }

    #[test]
    fn desktop_without_b_matches_a_only_load_and_load_excludes_b() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let loc = b_fixture_locations(root);
        create_codex_state(&loc.state, &[("a1", 300)]);
        create_codex_state(&loc.others.get(&Account::B).unwrap().state, &[("b1", 500)]);

        let mut absent = fixture_locations(root);
        absent.others.clear();
        assert_eq!(load_desktop_at(&absent), load_at(&absent));

        // `load()` is `load_at(&a_locations())`: B never appears in A-only loads.
        let loaded = load_at(&loc);
        let ids: Vec<&str> = loaded.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(ids, vec!["a1"]);
        assert!(loaded.iter().all(|chat| chat.account == Account::A));
        assert!(load_desktop_at(&loc).iter().any(|chat| chat.id == "b1"));
    }

    #[test]
    fn desktop_merges_b_codex_sorted_with_stable_ties_and_never_b_opencode() {
        let dir = tempdir().unwrap();
        let root = dir.path();
        let loc = b_fixture_locations(root);
        create_codex_state(&loc.state, &[("a-late", 400), ("tie-a", 300)]);
        let b = loc.others.get(&Account::B).unwrap().clone();
        create_codex_state(&b.state, &[("b-late", 500), ("tie-b", 300)]);
        create_opencode(&loc.opencode, "op", 300_000);
        // A decoy OpenCode database inside the B profile must never be read.
        create_opencode(
            &root.join("codex-b").join("opencode").join("opencode.db"),
            "b-op",
            900_000,
        );

        let desktop = load_desktop_at(&loc);
        let ids: Vec<&str> = desktop.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(ids, vec!["b-late", "a-late", "tie-a", "op", "tie-b"]);
        let accounts: Vec<Account> = desktop.iter().map(|chat| chat.account).collect();
        assert_eq!(
            accounts,
            vec![Account::B, Account::A, Account::A, Account::A, Account::B]
        );
        assert_eq!(desktop[0].title, "Name b-late");
        assert_eq!(desktop[1].title, "Name a-late");
        assert_eq!(desktop[2].title, "Name tie-a");
        assert_eq!(desktop[3].kind, "opencode");
        assert_eq!(desktop[3].title, "Title op");
        assert_eq!(desktop[4].title, "Name tie-b");
        assert!(!desktop.iter().any(|chat| chat.id == "b-op"));

        let a_only = load_at(&loc);
        let a_ids: Vec<&str> = a_only.iter().map(|chat| chat.id.as_str()).collect();
        assert_eq!(a_ids, vec!["a-late", "tie-a", "op"]);
        assert!(a_only.iter().all(|chat| chat.account == Account::A));
    }

    #[test]
    fn same_thread_id_routes_messages_outcome_and_contains_by_account() {
        use std::sync::atomic::AtomicBool;

        let dir = tempdir().unwrap();
        let loc = b_fixture_locations(dir.path());
        create_codex_history(&loc.history, "from A", "completed");
        create_codex_history(
            &loc.others.get(&Account::B).unwrap().history,
            "from B",
            "interrupted",
        );

        let a = Chat {
            kind: "codex".to_owned(),
            id: "same".to_owned(),
            account: Account::A,
            ..Default::default()
        };
        let b = Chat {
            kind: "codex".to_owned(),
            id: "same".to_owned(),
            account: Account::B,
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);

        let a_texts: Vec<String> = messages_at(&a, &loc)
            .unwrap()
            .into_iter()
            .map(|message| message.text)
            .collect();
        let b_texts: Vec<String> = messages_at(&b, &loc)
            .unwrap()
            .into_iter()
            .map(|message| message.text)
            .collect();
        assert_eq!(a_texts, vec!["from A"]);
        assert_eq!(b_texts, vec!["from B"]);

        assert_eq!(outcome_at(&a, &loc), "answered");
        assert_eq!(outcome_at(&b, &loc), "interrupted");

        assert!(contains_at(&a, "from a", &cancel, &loc).unwrap());
        assert!(!contains_at(&a, "from b", &cancel, &loc).unwrap());
        assert!(contains_at(&b, "from b", &cancel, &loc).unwrap());
        assert!(!contains_at(&b, "from a", &cancel, &loc).unwrap());
    }

    #[test]
    fn unavailable_or_missing_b_is_fail_closed() {
        use std::sync::atomic::AtomicBool;

        let dir = tempdir().unwrap();
        let root = dir.path();
        let b = Chat {
            kind: "codex".to_owned(),
            id: "same".to_owned(),
            account: Account::B,
            ..Default::default()
        };
        let cancel = AtomicBool::new(false);

        // B unavailable: no B locations at all.
        let mut loc = fixture_locations(root);
        assert!(messages_at(&b, &loc).is_err());
        assert!(contains_at(&b, "x", &cancel, &loc).is_err());
        assert_eq!(outcome_at(&b, &loc), "unknown");

        // B marked available, but its databases are missing: nothing is created.
        loc.others
            .insert(Account::B, codex_locations(&root.join("missing-b")));
        assert!(messages_at(&b, &loc).is_err());
        assert!(contains_at(&b, "x", &cancel, &loc).is_err());
        assert_eq!(outcome_at(&b, &loc), "unknown");
        assert!(!root.join("missing-b").exists());
    }
}
