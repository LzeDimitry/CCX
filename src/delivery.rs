//! Delivery of prompts to the local OpenCode and Codex services.
//!
//! Only loopback endpoints are used: OpenCode's HTTP server described by
//! `service.json` and Codex's app-server control Unix socket. Credentials are
//! placed only in the Authorization header of a loopback request and are never
//! included in errors.

use std::fs;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use reqwest::StatusCode;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde::Deserialize;
use serde_json::{Value, json};
use tungstenite::{Message, WebSocket};

use crate::accounts::Account;
use crate::catalog::{self, Chat};

const PICK_FOLDER: &str = "Вибери папку зі списку.";
const UNAVAILABLE_FOLDER: &str = "Ця папка недоступна на ПК. Вибери іншу.";
const STALE: &str = "Запит уже змінився. Перевір чат і спробуй ще раз.";

const OPENCODE_HTTP_TIMEOUT: Duration = Duration::from_secs(12);
const OPENCODE_INTERRUPT_TIMEOUT: Duration = Duration::from_secs(10);
const OPENCODE_RESTART_TIMEOUT: Duration = Duration::from_secs(12);
const CODEX_SESSION_TIMEOUT: Duration = Duration::from_secs(24);
const CODEX_POLL_INTERVAL: Duration = Duration::from_millis(120);
const CODEX_INTERRUPT_POLLS: u32 = 45;
const SERVICE_TIMEOUT: Duration = Duration::from_secs(45);
const SERVICE_POLL_INTERVAL: Duration = Duration::from_millis(10);

static CODEX_LOCK: Mutex<()> = Mutex::new(());

type BusyMarker = Option<Option<i64>>;

/// Deliver a prompt and return the session/thread ID.
///
/// A new chat is addressed by `id = None` and `folder = Some(...)`; the folder
/// must come from the catalog and be an existing directory. Continuing an
/// existing chat uses `id = Some(...)` and `folder = None`.
pub fn send(
    account: Account,
    kind: &str,
    id: Option<&str>,
    text: &str,
    folder: Option<&str>,
) -> Result<String> {
    if !matches!(kind, "opencode" | "codex") {
        bail!("Невідомий тип чату.");
    }

    let create_folder = match (id, folder) {
        (None, Some(folder)) => Some(folder),
        (Some(_), None) => None,
        (None, None) => bail!(PICK_FOLDER),
        (Some(_), Some(_)) => bail!("Не вказуй чат і папку одночасно."),
    };

    if let Some(folder) = create_folder {
        let rows: Vec<_> = catalog::load_desktop()
            .into_iter()
            .filter(|r| r.kind != "codex" || !r.account.detached())
            .collect();
        let home = crate::home();
        let path = resolve_workspace(folder, &rows, &home)?;
        let directory = path.to_str().ok_or_else(|| anyhow!(UNAVAILABLE_FOLDER))?;
        match kind {
            "opencode" => opencode_deliver(None, text, Some(directory)),
            _ => codex_deliver(account, None, text, Some(directory)),
        }
    } else {
        let session = match id {
            Some(session) if !session.is_empty() => session,
            _ => bail!("Не вказано чат."),
        };
        match kind {
            "opencode" => opencode_deliver(Some(session), text, None),
            _ => codex_deliver(account, Some(session), text, None),
        }
    }
}

/// Stop the current turn only if it is still the one identified by `expected`.
pub fn interrupt(
    account: Account,
    kind: &str,
    id: &str,
    expected: &str,
    replacement: Option<&str>,
) -> Result<bool> {
    if id.is_empty() {
        bail!("Не вказано чат.");
    }
    match kind {
        "opencode" => opencode_interrupt(id, expected, replacement),
        "codex" => codex_interrupt(account, id, expected, replacement),
        _ => bail!("Невідомий тип чату."),
    }
}

/// Explicitly start both local agent services without creating any chat.
pub fn start() -> Result<()> {
    let mut failed = Vec::new();
    if start_opencode().is_err() {
        failed.push("opencode");
    }
    if start_codex(Account::A).is_err() {
        failed.push("codex");
    }
    if failed.is_empty() {
        Ok(())
    } else {
        bail!("Service not ready: {}", failed.join(", "));
    }
}

fn display_folder(path: &str, home: &Path) -> String {
    let home_text = home.to_string_lossy();
    let home_text: &str = home_text.as_ref();
    if path == home_text {
        "~".to_owned()
    } else if let Some(rest) = path
        .strip_prefix(home_text)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        format!("~/{rest}")
    } else {
        path.to_owned()
    }
}

fn expand_folder(folder: &str, home: &Path) -> PathBuf {
    if folder == "~" {
        home.to_path_buf()
    } else if let Some(rest) = folder.strip_prefix("~/") {
        // Keep the path below the home directory even for inputs like "~//x".
        home.join(rest.trim_start_matches('/'))
    } else {
        PathBuf::from(folder)
    }
}

fn folder_is_listed(chat: &Chat, folder: &str, resolved: &Path, home: &Path) -> bool {
    let detail = chat.detail.as_str();
    if detail.is_empty() {
        return false;
    }
    detail == folder
        || display_folder(detail, home) == folder
        || expand_folder(detail, home) == resolved
}

fn resolve_workspace(folder: &str, rows: &[Chat], home: &Path) -> Result<PathBuf> {
    if folder.is_empty() {
        bail!(PICK_FOLDER);
    }
    let resolved = expand_folder(folder, home);
    if resolved != home
        && !rows
            .iter()
            .any(|chat| folder_is_listed(chat, folder, &resolved, home))
    {
        bail!(PICK_FOLDER);
    }
    if !resolved.is_absolute()
        || resolved
            .components()
            .any(|part| matches!(part, Component::ParentDir))
        || !resolved.is_dir()
    {
        bail!(UNAVAILABLE_FOLDER);
    }
    Ok(resolved)
}

#[derive(Deserialize)]
struct ServiceFile {
    url: String,
    password: String,
}

enum AttemptError {
    Connect(anyhow::Error),
    Other(anyhow::Error),
}

impl AttemptError {
    fn into_anyhow(self) -> anyhow::Error {
        match self {
            Self::Connect(error) | Self::Other(error) => error,
        }
    }
}

fn is_local_opencode_url(url: &str) -> bool {
    url.strip_prefix("http://127.0.0.1:")
        .is_some_and(|port| !port.is_empty() && port.bytes().all(|byte| byte.is_ascii_digit()))
}

fn valid_opencode_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn load_opencode_service() -> std::result::Result<(String, String), AttemptError> {
    let path = crate::home().join(".local/state/opencode/service.json");
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(AttemptError::Connect(anyhow!("OpenCode недоступний.")));
        }
        Err(_) => return Err(AttemptError::Other(anyhow!("OpenCode недоступний."))),
    };
    let service: ServiceFile = serde_json::from_str(&raw)
        .map_err(|_| AttemptError::Other(anyhow!("Перевір локальний сервер OpenCode.")))?;
    if !is_local_opencode_url(&service.url) {
        return Err(AttemptError::Other(anyhow!(
            "Перевір локальний сервер OpenCode."
        )));
    }
    Ok((service.url, service.password))
}

fn http_client(timeout: Duration) -> Result<reqwest::blocking::Client> {
    reqwest::blocking::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(|_| anyhow!("OpenCode недоступний."))
}

fn http_message(error: reqwest::Error, fallback: &'static str) -> String {
    if error.is_timeout() {
        "OpenCode не відповів вчасно.".to_owned()
    } else {
        fallback.to_owned()
    }
}

fn attempt_failure(error: reqwest::Error, fallback: &'static str) -> AttemptError {
    let connect = error.is_connect();
    let error = anyhow!(http_message(error, fallback));
    if connect {
        AttemptError::Connect(error)
    } else {
        AttemptError::Other(error)
    }
}

fn opencode_deliver(id: Option<&str>, text: &str, folder: Option<&str>) -> Result<String> {
    match opencode_once(id, text, folder) {
        Ok(session) => Ok(session),
        Err(AttemptError::Other(error)) => Err(error),
        Err(AttemptError::Connect(_)) => {
            restart_opencode()?;
            opencode_once(id, text, folder).map_err(AttemptError::into_anyhow)
        }
    }
}

fn opencode_once(
    id: Option<&str>,
    text: &str,
    folder: Option<&str>,
) -> std::result::Result<String, AttemptError> {
    let (url, password) = load_opencode_service()?;
    let client = http_client(OPENCODE_HTTP_TIMEOUT).map_err(AttemptError::Other)?;
    let base = format!("{url}/api/session");

    let session = if let Some(folder) = folder {
        let payload = json!({
            "location": {"directory": folder},
            "model": {"providerID": "opencode-go", "id": "deepseek-v4.1-flash"},
        });
        let response = client
            .post(&base)
            .basic_auth("opencode", Some(password.as_str()))
            .json(&payload)
            .send()
            .map_err(|error| {
                attempt_failure(error, "OpenCode не створив чат. Перевір папку на ПК.")
            })?;
        if response.status() != StatusCode::OK {
            return Err(AttemptError::Other(anyhow!(
                "OpenCode не створив чат. Перевір папку на ПК."
            )));
        }
        let body: Value = response.json().map_err(|_| {
            AttemptError::Other(anyhow!("OpenCode не створив чат. Перевір папку на ПК."))
        })?;
        let session = body
            .get("data")
            .and_then(|data| data.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| {
                AttemptError::Other(anyhow!("OpenCode не створив чат. Перевір папку на ПК."))
            })?;
        if !valid_opencode_id(session) {
            return Err(AttemptError::Other(anyhow!(
                "Невідомий формат чату OpenCode."
            )));
        }
        session.to_owned()
    } else {
        let session = id.ok_or_else(|| AttemptError::Other(anyhow!("Не вказано чат.")))?;
        if !valid_opencode_id(session) {
            return Err(AttemptError::Other(anyhow!(
                "Невідомий формат чату OpenCode."
            )));
        }
        session.to_owned()
    };

    let prompt_url = format!("{base}/{session}/prompt");
    let request = client
        .post(&prompt_url)
        .basic_auth("opencode", Some(password.as_str()))
        .json(&json!({"text": text, "delivery": "queue"}));
    let response = match request.send() {
        Ok(response) => response,
        Err(error) if error.is_connect() => {
            if folder.is_some() {
                return Err(AttemptError::Other(anyhow!(
                    "Чат створено. Перевір перше повідомлення у списку розмов."
                )));
            }
            return Err(attempt_failure(
                error,
                "OpenCode не підтвердив отримання. Перевір чат.",
            ));
        }
        Err(error) => {
            return Err(AttemptError::Other(anyhow!(http_message(
                error,
                "OpenCode не підтвердив отримання. Перевір чат.",
            ))));
        }
    };
    if response.status() != StatusCode::OK {
        return Err(AttemptError::Other(anyhow!(
            "OpenCode не підтвердив отримання. Перевір чат."
        )));
    }
    let body: Value = response.json().map_err(|_| {
        AttemptError::Other(anyhow!("OpenCode не підтвердив отримання. Перевір чат."))
    })?;
    let confirmed = body
        .get("data")
        .and_then(|data| data.get("sessionID"))
        .and_then(Value::as_str)
        == Some(session.as_str());
    if !confirmed {
        return Err(AttemptError::Other(anyhow!(
            "OpenCode не підтвердив отримання. Перевір чат."
        )));
    }
    Ok(session)
}

fn opencode_busy_marker(session: &str) -> Result<BusyMarker> {
    let (_, _, path) = catalog::paths();
    let connection = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|_| anyhow!("Не вдалося перевірити стан OpenCode."))?;
    connection
        .busy_timeout(Duration::from_secs(1))
        .map_err(|_| anyhow!("Не вдалося перевірити стан OpenCode."))?;
    connection
        .query_row(
            "SELECT time_busy FROM session_v2 WHERE id=?1 AND time_archived IS NULL",
            [session],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()
        .map_err(|_| anyhow!("Не вдалося перевірити стан OpenCode."))
}

fn busy_matches(marker: &BusyMarker, expected: &str) -> bool {
    matches!(marker,Some(Some(time)) if *time>0 && time.to_string()==expected)
}

fn opencode_interrupt(session: &str, expected: &str, replacement: Option<&str>) -> Result<bool> {
    if !valid_opencode_id(session) {
        bail!("Невідомий формат чату OpenCode.");
    }
    let (url, password) = load_opencode_service().map_err(AttemptError::into_anyhow)?;
    let client = http_client(OPENCODE_INTERRUPT_TIMEOUT)?;
    if !busy_matches(&opencode_busy_marker(session)?, expected) {
        bail!(STALE);
    }
    let response = client
        .post(format!("{url}/api/session/{session}/interrupt"))
        .query(&[("resume", "false")])
        .basic_auth("opencode", Some(password.as_str()))
        .send()
        .map_err(|error| anyhow!(http_message(error, "OpenCode не підтвердив зупинку.")))?;
    if response.status() != StatusCode::OK {
        bail!("OpenCode не підтвердив зупинку.");
    }
    let body: Value = response
        .json()
        .map_err(|_| anyhow!("OpenCode не підтвердив зупинку."))?;
    let interrupted = body["interrupted"]
        .as_bool()
        .ok_or_else(|| anyhow!("OpenCode не підтвердив зупинку."))?;
    // The interrupt suspended the session. Steer immediately without draining the existing queue.
    if let Some(text) = replacement {
        let sent = client
            .post(format!("{url}/api/session/{session}/prompt"))
            .basic_auth("opencode", Some(password.as_str()))
            .json(&json!({"text":text,"delivery":"steer","resume":true}))
            .send()
            .ok()
            .filter(|r| r.status() == StatusCode::OK)
            .and_then(|r| r.json::<Value>().ok());
        if !sent.is_some_and(|v| v["data"]["sessionID"] == session) {
            bail!("OpenCode не підтвердив нове повідомлення. Перевір чат.");
        }
    }
    Ok(interrupted)
}

enum CommandOutcome {
    Exited { success: bool, stdout: Vec<u8> },
    TimedOut,
}

fn run_command(
    program: &str,
    args: &[&str],
    capture_stdout: bool,
    cwd: Option<&Path>,
    timeout: Duration,
    profile: Option<Account>,
) -> io::Result<CommandOutcome> {
    let mut command = Command::new(program);
    if let Some(account) = profile {
        crate::session::apply_profile_env(&mut command, account, Some(&account.home()));
    }
    command
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command.stdout(if capture_stdout {
        Stdio::piped()
    } else {
        Stdio::null()
    });
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }

    let mut child = command.spawn()?;
    let mut reader = if capture_stdout {
        child.stdout.take().map(|mut pipe| {
            std::thread::spawn(move || {
                let mut stdout = Vec::new();
                let _ = pipe.read_to_end(&mut stdout);
                stdout
            })
        })
    } else {
        None
    };

    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let stdout = reader
                    .take()
                    .and_then(|handle| handle.join().ok())
                    .unwrap_or_default();
                return Ok(CommandOutcome::Exited {
                    success: status.success(),
                    stdout,
                });
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    if let Some(handle) = reader.take() {
                        let _ = handle.join();
                    }
                    return Ok(CommandOutcome::TimedOut);
                }
                std::thread::sleep(SERVICE_POLL_INTERVAL);
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                if let Some(handle) = reader.take() {
                    let _ = handle.join();
                }
                return Err(error);
            }
        }
    }
}

fn start_opencode() -> Result<()> {
    match run_command(
        "opencode",
        &["service", "start"],
        false,
        None,
        SERVICE_TIMEOUT,
        None,
    )? {
        CommandOutcome::Exited { success: true, .. } => Ok(()),
        _ => bail!("opencode service start failed"),
    }
}

fn restart_opencode() -> Result<()> {
    let home = crate::home();
    let started = matches!(
        run_command(
            "opencode",
            &["service", "start"],
            false,
            Some(&home),
            OPENCODE_RESTART_TIMEOUT,
            None,
        ),
        Ok(CommandOutcome::Exited { success: true, .. })
    );
    if !started {
        bail!("OpenCode не вдалося запустити.");
    }
    Ok(())
}

fn start_codex(account: Account) -> Result<()> {
    let running = match run_command(
        "codex",
        &["app-server", "daemon", "version"],
        true,
        None,
        SERVICE_TIMEOUT,
        Some(account),
    )? {
        CommandOutcome::Exited {
            success: true,
            stdout,
        } => serde_json::from_slice::<Value>(&stdout)
            .ok()
            .and_then(|value| {
                value
                    .get("status")
                    .and_then(Value::as_str)
                    .map(|status| status == "running")
            })
            .unwrap_or(false),
        CommandOutcome::Exited { success: false, .. } => false,
        CommandOutcome::TimedOut => bail!("codex app-server daemon version timed out"),
    };
    if running {
        return Ok(());
    }
    match run_command(
        "codex",
        &["app-server", "daemon", "start"],
        false,
        None,
        SERVICE_TIMEOUT,
        Some(account),
    )? {
        CommandOutcome::Exited { success: true, .. } => Ok(()),
        _ => bail!("codex app-server daemon start failed"),
    }
}

struct CodexSession {
    socket: WebSocket<UnixStream>,
    deadline: Instant,
    serial: u64,
}

impl CodexSession {
    fn open(account: Account, deadline: Instant, start: bool) -> Result<Self> {
        if !account.available() || account.detached() {
            bail!("Профіль недоступний")
        }
        let path = account
            .home()
            .join("app-server-control/app-server-control.sock");
        // Start only the chosen profile, before any RPC has been submitted.
        let stream = match UnixStream::connect(&path) {
            Err(err)
                if start
                    && matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) =>
            {
                start_codex(account)?;
                UnixStream::connect(&path)?
            }
            result => result?,
        };
        configure_timeout(&stream, deadline, TimeoutKind::Both)?;
        let (socket, _) = tungstenite::client("ws://localhost/", stream)
            .map_err(|_| anyhow!("Не вдалося підключитися до Codex"))?;
        let mut session = Self {
            socket,
            deadline,
            serial: 0,
        };
        session.rpc(
            "initialize",
            json!({"clientInfo": {"name": "ccx_mobile", "version": "1.0"}}),
        )?;
        session.notify("initialized")?;
        Ok(session)
    }

    fn notify(&mut self, method: &str) -> Result<()> {
        self.write(&json!({"method": method}))
    }

    fn rpc(&mut self, method: &str, params: Value) -> Result<Value> {
        self.serial = self
            .serial
            .checked_add(1)
            .ok_or_else(|| anyhow!("Codex: вичерпано ліміт запитів."))?;
        let id = self.serial;
        self.write(&json!({"method": method, "id": id, "params": params}))?;

        loop {
            configure_timeout(self.socket.get_ref(), self.deadline, TimeoutKind::Read)?;
            let message = self.socket.read().map_err(ws_error)?;
            match message {
                Message::Text(text) => {
                    let Ok(value) = serde_json::from_str::<Value>(text.as_str()) else {
                        continue;
                    };
                    let Some(object) = value.as_object() else {
                        continue;
                    };
                    if object.get("id").and_then(Value::as_u64) != Some(id) {
                        continue;
                    }
                    if object.contains_key("method") {
                        continue;
                    }
                    if object.contains_key("error") {
                        bail!("Codex відхилив запит. Перевір стан розмови на ПК.");
                    }
                    return object
                        .get("result")
                        .cloned()
                        .ok_or_else(|| anyhow!("Codex повернув неочікувану відповідь."));
                }
                Message::Ping(payload) => {
                    configure_timeout(self.socket.get_ref(), self.deadline, TimeoutKind::Write)?;
                    self.socket.send(Message::Pong(payload)).map_err(ws_error)?;
                }
                Message::Close(_) => bail!("Codex закрив з'єднання."),
                _ => {}
            }
        }
    }

    fn write(&mut self, value: &Value) -> Result<()> {
        configure_timeout(self.socket.get_ref(), self.deadline, TimeoutKind::Write)?;
        self.socket
            .send(Message::Text(value.to_string().into()))
            .map_err(ws_error)?;
        self.socket.flush().map_err(ws_error)
    }

    fn latest_turn_status(&mut self, session: &str, expected: &str) -> Result<String> {
        let page = self.rpc(
            "thread/turns/list",
            json!({
                "threadId": session,
                "limit": 1,
                "sortDirection": "desc",
                "itemsView": "notLoaded",
            }),
        )?;
        check_turn_status(&page, expected)
    }

    fn close(mut self) {
        if let Ok(left) = remaining(self.deadline) {
            let _ = self.socket.get_mut().set_write_timeout(Some(left));
            let _ = self.socket.close(None);
            let _ = self.socket.flush();
        }
    }
}

enum TimeoutKind {
    Read,
    Write,
    Both,
}

fn remaining(deadline: Instant) -> Result<Duration> {
    match deadline.checked_duration_since(Instant::now()) {
        Some(left) if !left.is_zero() => Ok(left),
        _ => bail!("Codex не відповів вчасно."),
    }
}

fn configure_timeout(stream: &UnixStream, deadline: Instant, kind: TimeoutKind) -> Result<()> {
    let left = remaining(deadline)?;
    let setup = |result: io::Result<()>| {
        result.map_err(|_| anyhow!("Не вдалося налаштувати з'єднання з Codex."))
    };
    match kind {
        TimeoutKind::Read => setup(stream.set_read_timeout(Some(left))),
        TimeoutKind::Write => setup(stream.set_write_timeout(Some(left))),
        TimeoutKind::Both => {
            setup(stream.set_read_timeout(Some(left)))?;
            setup(stream.set_write_timeout(Some(left)))
        }
    }
}

fn ws_error(error: tungstenite::Error) -> anyhow::Error {
    if let tungstenite::Error::Io(ref cause) = error
        && matches!(
            cause.kind(),
            io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
        )
    {
        return anyhow!("Codex не відповів вчасно.");
    }
    anyhow!("Не вдалося зв'язатися з Codex.")
}

fn check_turn_status(page: &Value, expected: &str) -> Result<String> {
    let turns = page
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Codex повернув неочікувану відповідь."))?;
    let Some(turn) = turns.first() else {
        bail!(STALE);
    };
    if turn.get("id").and_then(Value::as_str) != Some(expected) {
        bail!(STALE);
    }
    turn.get("status")
        .and_then(Value::as_str)
        .map(|status| status.to_owned())
        .ok_or_else(|| anyhow!("Codex повернув неочікувану відповідь."))
}

fn codex_deliver(
    account: Account,
    id: Option<&str>,
    text: &str,
    folder: Option<&str>,
) -> Result<String> {
    let _guard = CODEX_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let deadline = Instant::now() + CODEX_SESSION_TIMEOUT;
    let mut session = CodexSession::open(account, deadline, true)?;

    let thread = if let Some(folder) = folder {
        let result = session.rpc("thread/start", json!({"cwd": folder}))?;
        let thread = result
            .get("thread")
            .and_then(|thread| thread.get("id"))
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Codex не створив чат. Перевір папку на ПК."))?;
        if thread.is_empty() {
            bail!("Codex не створив чат. Перевір папку на ПК.");
        }
        thread.to_owned()
    } else {
        let thread = match id {
            Some(thread) if !thread.is_empty() => thread,
            _ => bail!("Не вказано чат."),
        };
        let loaded = session.rpc("thread/loaded/list", json!({"limit": 100}))?;
        let loaded = loaded
            .get("data")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow!("Codex повернув неочікувану відповідь."))?;
        if !loaded.iter().any(|item| item.as_str() == Some(thread)) {
            session.rpc("thread/resume", json!({"threadId": thread}))?;
        }
        thread.to_owned()
    };

    start_turn(&mut session, &thread, text)?;
    session.close();
    Ok(thread)
}

fn start_turn(connection: &mut CodexSession, thread: &str, text: &str) -> Result<()> {
    connection.rpc(
        "turn/start",
        json!({
            "threadId": thread,
            "input":[{"type":"text","text":text,"text_elements":[]}]
        }),
    )?;
    Ok(())
}

fn codex_interrupt(
    account: Account,
    session: &str,
    expected: &str,
    replacement: Option<&str>,
) -> Result<bool> {
    let _guard = CODEX_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let deadline = Instant::now() + CODEX_SESSION_TIMEOUT;
    let mut connection = CodexSession::open(account, deadline, false)?;

    let interrupted = connection.latest_turn_status(session, expected)? == "inProgress";
    if interrupted {
        connection.rpc(
            "turn/interrupt",
            json!({"threadId": session, "turnId": expected}),
        )?;
        let mut stopped = false;
        for _ in 0..CODEX_INTERRUPT_POLLS {
            if connection.latest_turn_status(session, expected)? != "inProgress" {
                stopped = true;
                break;
            }
            remaining(deadline)?;
            std::thread::sleep(CODEX_POLL_INTERVAL);
        }
        if !stopped {
            bail!("Codex ще зупиняється. Нове повідомлення не надіслано.");
        }
    }
    if let Some(text) = replacement {
        start_turn(&mut connection, session, text)?;
    }
    connection.close();
    Ok(interrupted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chat(detail: &str) -> Chat {
        Chat {
            kind: "codex".to_owned(),
            detail: detail.to_owned(),
            ..Chat::default()
        }
    }

    #[test]
    fn accepts_only_loopback_opencode_urls() {
        assert!(is_local_opencode_url("http://127.0.0.1:4096"));
        assert!(is_local_opencode_url("http://127.0.0.1:1"));
        assert!(!is_local_opencode_url("http://localhost:4096"));
        assert!(!is_local_opencode_url("https://127.0.0.1:4096"));
        assert!(!is_local_opencode_url("http://127.0.0.1:4096/api"));
        assert!(!is_local_opencode_url("http://127.0.0.1:"));
        assert!(!is_local_opencode_url("http://127.0.0.1:40x6"));
        assert!(!is_local_opencode_url("http://127.0.0.1:4096\n"));
    }

    #[test]
    fn opencode_ids_are_strict() {
        assert!(valid_opencode_id("ses_Ab-12"));
        assert!(!valid_opencode_id(""));
        assert!(!valid_opencode_id(".."));
        assert!(!valid_opencode_id("a/b"));
        assert!(!valid_opencode_id("a?b"));
        assert!(!valid_opencode_id("a b"));
    }

    #[test]
    fn displays_home_as_tilde() {
        let home = Path::new("/home/person");
        assert_eq!(display_folder("/home/person", home), "~");
        assert_eq!(display_folder("/home/person/work/app", home), "~/work/app");
        assert_eq!(
            display_folder("/home/personal/app", home),
            "/home/personal/app"
        );
        assert_eq!(display_folder("/srv/app", home), "/srv/app");
        assert_eq!(expand_folder("~//work", home), home.join("work"));
        assert_eq!(expand_folder("~", home), home);
    }

    #[test]
    fn workspace_must_be_listed_and_exist() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let project = home.join("project");
        let other = tmp.path().join("other");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&other).unwrap();
        let rows = vec![
            chat(project.to_str().unwrap()),
            chat(home.to_str().unwrap()),
        ];

        assert_eq!(resolve_workspace("~", &rows, &home).unwrap(), home);
        assert_eq!(
            resolve_workspace("~/project", &rows, &home).unwrap(),
            project
        );
        assert_eq!(
            resolve_workspace(project.to_str().unwrap(), &rows, &home).unwrap(),
            project
        );

        let unknown = resolve_workspace("~/missing", &rows, &home).unwrap_err();
        assert_eq!(unknown.to_string(), PICK_FOLDER);
        let unlisted = resolve_workspace(other.to_str().unwrap(), &rows, &home).unwrap_err();
        assert_eq!(unlisted.to_string(), PICK_FOLDER);
        let traversal = resolve_workspace("~/../other", &rows, &home).unwrap_err();
        assert_eq!(traversal.to_string(), PICK_FOLDER);
        assert!(resolve_workspace("", &rows, &home).is_err());
    }

    #[test]
    fn listed_but_missing_directory_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let gone = home.join("gone");
        let rows = vec![chat(gone.to_str().unwrap())];

        let error = resolve_workspace("~/gone", &rows, &home).unwrap_err();
        assert_eq!(error.to_string(), UNAVAILABLE_FOLDER);
    }

    #[test]
    fn stale_guard_compares_busy_marker_as_string() {
        let busy: BusyMarker = Some(Some(1_700_000_000_000));
        let idle: BusyMarker = Some(None);
        let missing: BusyMarker = None;

        assert!(busy_matches(&busy, "1700000000000"));
        assert!(!busy_matches(&busy, "1700000000001"));
        assert!(!busy_matches(&idle, "None"));
        assert!(!busy_matches(&missing, "None"));
        assert!(!busy_matches(&busy, ""));
    }

    #[test]
    fn turn_check_requires_the_latest_turn_id() {
        let page = json!({"data": [{"id": "turn-2", "status": "inProgress"}]});
        assert_eq!(check_turn_status(&page, "turn-2").unwrap(), "inProgress");

        let stale = check_turn_status(&page, "turn-1").unwrap_err();
        assert_eq!(stale.to_string(), STALE);

        let empty = json!({"data": []});
        let stale = check_turn_status(&empty, "turn-2").unwrap_err();
        assert_eq!(stale.to_string(), STALE);

        assert!(check_turn_status(&json!({}), "turn-2").is_err());
        assert!(check_turn_status(&json!({"data": [{"id": "turn-2"}]}), "turn-2").is_err());
    }
}
