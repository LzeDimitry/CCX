//! Hyprland window discovery/focus, Kitty launch deduplication, and Codex quota RPC.

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use chrono::{Datelike, TimeZone};
use regex::Regex;
use serde_json::{Value, json};

const PROC_ROOT: &str = "/proc";
const HYPR_TIMEOUT: Duration = Duration::from_millis(700);
const FOCUS_POLL_ATTEMPTS: usize = 5;
const FOCUS_POLL_DELAY: Duration = Duration::from_millis(35);
const LAUNCH_DEDUP_WINDOW: Duration = Duration::from_secs(5);
const QUOTA_TIMEOUT_SECS: u64 = 12;
const QUOTA_ERR: &str = "Не вдалося отримати ліміти.";
const QUOTA_TIMEOUT_ERR: &str = "Ліміти не отримано вчасно.";

const UUID_PATTERN: &str = r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}";

static UUID_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("^{UUID_PATTERN}$")).expect("valid UUID regex"));
static ROLLOUT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!(r"/rollout-[^/]*-({UUID_PATTERN})\.jsonl$")).expect("valid rollout regex")
});
static ADDRESS_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^0x[0-9a-fA-F]+$").expect("valid address regex"));
static OPENCODE_SESSION_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^ses_[A-Za-z0-9]+$").expect("valid session regex"));
static CODEX_TITLE_PREFIX_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new("^[\u{2800}-\u{28FF}◆◇•●◉✓✔✦]+\\s*").expect("valid title regex"));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Codex,
    Opencode,
}

impl Kind {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "codex" => Some(Self::Codex),
            "opencode" => Some(Self::Opencode),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Opencode => "opencode",
        }
    }
}

// ---------------------------------------------------------------------------
// Hyprland helpers
// ---------------------------------------------------------------------------

fn hypr(args: &[&str]) -> String {
    run_capture_timeout("hyprctl", args, HYPR_TIMEOUT)
        .map(|out| out.trim().to_string())
        .unwrap_or_default()
}

fn wait_timeout(child: &mut Child, timeout: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    return None;
                }
                thread::sleep((deadline - now).min(Duration::from_millis(5)));
            }
            Err(_) => return None,
        }
    }
}

fn run_capture_timeout(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let fd = stdout.as_raw_fd();
    let deadline = Instant::now() + timeout;
    let mut output = Vec::new();
    let mut chunk = [0u8; 65536];

    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout_ms = left.as_millis().min(i32::MAX as u128) as i32;
        let ready = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
        if ready < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        if ready == 0 {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let count =
            unsafe { libc::read(fd, chunk.as_mut_ptr().cast::<libc::c_void>(), chunk.len()) };
        if count < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        if count == 0 {
            break;
        }
        output.extend_from_slice(&chunk[..count as usize]);
    }

    drop(stdout);
    let remaining = deadline.saturating_duration_since(Instant::now());
    match wait_timeout(&mut child, remaining) {
        Some(status) if status.success() => String::from_utf8(output).ok(),
        Some(_) => None,
        None => {
            let _ = child.kill();
            let _ = child.wait();
            None
        }
    }
}

#[derive(Clone, Debug)]
struct Window {
    address: String,
    pid: Option<i64>,
    focus: i64,
    title: String,
}

fn json_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(v) => *v,
        Value::Number(v) => v.as_f64().map(|n| n != 0.0).unwrap_or(true),
        Value::String(v) => !v.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

fn parse_clients(raw: &str) -> Vec<Window> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    items.iter().filter_map(parse_client).collect()
}

fn parse_client(value: &Value) -> Option<Window> {
    let obj = value.as_object()?;
    if let Some(mapped) = obj.get("mapped")
        && !json_truthy(mapped)
    {
        return None;
    }
    let address = obj.get("address")?.as_str()?;
    if !ADDRESS_RE.is_match(address) {
        return None;
    }
    let pid = obj.get("pid").and_then(Value::as_i64);
    let focus = obj
        .get("focusHistoryID")
        .and_then(Value::as_i64)
        .unwrap_or(999);
    let title = match obj.get("title") {
        Some(Value::String(title)) => title.clone(),
        _ => String::new(),
    };
    Some(Window {
        address: address.to_string(),
        pid,
        focus,
        title,
    })
}

fn hypr_clients() -> Vec<Window> {
    parse_clients(&hypr(&["clients", "-j"]))
}

// ---------------------------------------------------------------------------
// /proc discovery
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Terminal {
    path: PathBuf,
    kind: Kind,
    explicit: Option<String>,
}

fn session_for(kind: Kind, args: &[&str]) -> Option<String> {
    if args.len() < 2 {
        return None;
    }
    for i in 0..args.len() - 1 {
        let arg = args[i];
        let next = args[i + 1];
        match kind {
            Kind::Codex => {
                if arg == "resume" && UUID_RE.is_match(next) {
                    return Some(next.to_string());
                }
            }
            Kind::Opencode => {
                let value = if let Some(rest) = arg.strip_prefix("--session=") {
                    rest
                } else if arg == "--session" || arg == "-s" {
                    next
                } else {
                    continue;
                };
                if OPENCODE_SESSION_RE.is_match(value) {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

fn inspect_pid(path: &Path, writers: &mut HashSet<String>) -> Option<Terminal> {
    let comm = fs::read_to_string(path.join("comm")).ok()?;
    let kind = Kind::parse(comm.trim())?;

    if kind == Kind::Codex {
        let fds = fs::read_dir(path.join("fd")).ok()?;
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                let target = target.to_string_lossy();
                if let Some(caps) = ROLLOUT_RE.captures(&target)
                    && let Some(sid) = caps.get(1)
                {
                    writers.insert(sid.as_str().to_string());
                }
            }
        }
    }

    let fd0 = fs::read_link(path.join("fd/0")).ok()?;
    if !fd0.to_string_lossy().starts_with("/dev/pts/") {
        return None;
    }

    let cmdline = fs::read(path.join("cmdline")).ok()?;
    let text = String::from_utf8_lossy(&cmdline);
    let args: Vec<&str> = text.split('\0').collect();
    if args.len() > 1
        && matches!(
            args[1],
            "serve" | "app-server" | "exec" | "run" | "mcp-server"
        )
    {
        return None;
    }

    Some(Terminal {
        path: path.to_path_buf(),
        kind,
        explicit: session_for(kind, &args),
    })
}

fn processes(proc_root: &Path) -> io::Result<(Vec<Terminal>, HashSet<String>)> {
    let entries = fs::read_dir(proc_root)?;
    let mut terminals = Vec::new();
    let mut writers = HashSet::new();
    let uid = unsafe { libc::getuid() };

    for entry in entries {
        let Ok(entry) = entry else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = fs::metadata(&path) else {
            continue;
        };
        if meta.uid() != uid {
            continue;
        }
        if let Some(terminal) = inspect_pid(&path, &mut writers) {
            terminals.push(terminal);
        }
    }
    Ok((terminals, writers))
}

fn owner_of(path: &Path, owners: &HashSet<i64>) -> Option<i64> {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        let pid = current
            .file_name()
            .and_then(OsStr::to_str)
            .and_then(|name| name.parse::<i64>().ok());
        if let Some(pid) = pid
            && owners.contains(&pid)
        {
            return Some(pid);
        }
        let stat = fs::read_to_string(current.join("stat")).ok()?;
        let (_, after) = stat.rsplit_once(") ")?;
        let ppid: i64 = after.split_whitespace().nth(1)?.parse().ok()?;
        if ppid <= 1 {
            break;
        }
        current = current.parent()?.join(ppid.to_string());
    }
    None
}

fn opencode_title(raw: &str) -> Option<&str> {
    let title = raw.strip_prefix("OC | ")?.trim();
    if title.is_empty() { None } else { Some(title) }
}

fn codex_title(raw: &str) -> Option<String> {
    let stripped = CODEX_TITLE_PREFIX_RE.replace(raw, "");
    let title = stripped
        .rsplit_once(" | ")
        .map(|(left, _)| left)
        .unwrap_or(stripped.as_ref())
        .trim();
    if title.is_empty() {
        None
    } else {
        Some(title.to_string())
    }
}

fn expand_tilde(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    if bytes == b"~" {
        return crate::home();
    }
    if let Some(rest) = bytes.strip_prefix(b"~/") {
        return crate::home().join(OsStr::from_bytes(rest));
    }
    path.to_path_buf()
}

fn codex_db() -> PathBuf {
    let home = match env::var_os("CODEX_HOME") {
        Some(value) if !value.is_empty() => expand_tilde(Path::new(&value)),
        _ => expand_tilde(Path::new("~/.codex")),
    };
    home.join("state_5.sqlite")
}

fn opencode_db() -> PathBuf {
    let root = match env::var_os("XDG_DATA_HOME") {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => crate::home().join(".local").join("share"),
    };
    root.join("opencode").join("opencode.db")
}

const CODEX_TITLE_QUERY: &str = "SELECT id FROM threads WHERE cwd=? AND coalesce(nullif(name,''),nullif(agent_nickname,''),title)=? AND coalesce(archived,0)=0 LIMIT 2";
const OPENCODE_TITLE_QUERY: &str = "SELECT id FROM session_v2 WHERE directory=? AND title=? AND parent_id IS NULL AND time_archived IS NULL LIMIT 2";

fn query_single(db_path: &Path, sql: &str, first: &str, second: &str) -> Option<String> {
    let db = if db_path.is_absolute() {
        db_path.to_path_buf()
    } else {
        env::current_dir().ok()?.join(db_path)
    };
    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .ok()?;
    conn.busy_timeout(Duration::from_millis(100)).ok()?;
    let mut stmt = conn.prepare(sql).ok()?;
    let mut rows = stmt.query(rusqlite::params![first, second]).ok()?;
    let id: Option<String> = {
        let row = rows.next().ok()??;
        row.get(0).ok()?
    };
    if rows.next().ok()?.is_some() {
        return None;
    }
    match id {
        Some(id) if !id.is_empty() => Some(id),
        _ => None,
    }
}

fn by_title(path: &Path, kind: Kind, title: &str) -> Option<String> {
    let (db, query, title): (PathBuf, &str, String) = match kind {
        Kind::Opencode => (
            opencode_db(),
            OPENCODE_TITLE_QUERY,
            opencode_title(title)?.to_string(),
        ),
        Kind::Codex => (codex_db(), CODEX_TITLE_QUERY, codex_title(title)?),
    };
    let cwd = fs::read_link(path.join("cwd")).ok()?;
    let cwd = cwd.to_string_lossy();
    query_single(&db, query, cwd.as_ref(), &title)
}

type Windows = HashMap<(Kind, String), Option<Window>>;
fn discover(proc_root: &Path) -> io::Result<(Windows, HashSet<String>)> {
    let (terminals, writers) = processes(proc_root)?;
    let clients = if terminals.is_empty() {
        Vec::new()
    } else {
        hypr_clients()
    };
    let owners: HashSet<i64> = clients.iter().filter_map(|window| window.pid).collect();
    let mut found: HashMap<(Kind, String), Option<Window>> = HashMap::new();

    for terminal in &terminals {
        let owner = if owners.is_empty() {
            None
        } else {
            owner_of(&terminal.path, &owners)
        };
        let matches: Vec<&Window> = match owner {
            Some(pid) if pid != 0 => clients
                .iter()
                .filter(|window| window.pid == Some(pid))
                .collect(),
            _ => Vec::new(),
        };
        if matches.is_empty() {
            if let Some(explicit) = &terminal.explicit {
                found
                    .entry((terminal.kind, explicit.clone()))
                    .or_insert(None);
            }
            continue;
        }
        for window in matches.iter().copied() {
            let mut sid = by_title(&terminal.path, terminal.kind, &window.title);
            if sid.is_none() && matches.len() == 1 {
                sid = terminal.explicit.clone();
            }
            let Some(sid) = sid else { continue };
            let key = (terminal.kind, sid);
            let replace = match found.get(&key) {
                None | Some(None) => true,
                Some(Some(previous)) => window.focus < previous.focus,
            };
            if replace {
                found.insert(key, Some(Window::clone(window)));
            }
        }
        if matches.len() > 1
            && let Some(explicit) = &terminal.explicit
        {
            found
                .entry((terminal.kind, explicit.clone()))
                .or_insert(None);
        }
    }
    Ok((found, writers))
}

// ---------------------------------------------------------------------------
// Focus and launch
// ---------------------------------------------------------------------------

fn focus_existing(kind: Kind, sid: &str) -> Result<bool> {
    let (found, _) = discover(Path::new(PROC_ROOT))
        .map_err(|_| anyhow!("Не вдалося перевірити відкриті вікна"))?;
    let key = (kind, sid.to_string());
    let Some(entry) = found.get(&key) else {
        return Ok(false);
    };
    let Some(window) = entry else {
        bail!("Чат уже відкритий, але його вікно не знайдено");
    };
    let address = &window.address;
    if !ADDRESS_RE.is_match(address) {
        bail!("Недійсна адреса вікна");
    }
    let command = format!(r#"hl.dsp.focus({{ window = "address:{address}" }})"#);
    let result = hypr(&["dispatch", command.as_str()]);
    if result.to_lowercase() == "ok" {
        for attempt in 0..FOCUS_POLL_ATTEMPTS {
            if attempt > 0 {
                thread::sleep(FOCUS_POLL_DELAY);
            }
            let active = hypr(&["activewindow", "-j"]);
            if let Ok(value) = serde_json::from_str::<Value>(&active)
                && value.get("address").and_then(Value::as_str) == Some(address.as_str())
            {
                return Ok(true);
            }
        }
    }
    bail!("Чат уже відкритий. Hyprland не перемкнув вікно")
}

struct Pending {
    kind: Kind,
    id: Option<String>,
    started: Instant,
    alive: Arc<AtomicBool>,
}

static PENDING: Mutex<Vec<Pending>> = Mutex::new(Vec::new());

fn lock_pending() -> MutexGuard<'static, Vec<Pending>> {
    PENDING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn track_launch(pending: &mut Vec<Pending>, child: Child, kind: Kind, id: Option<String>) {
    let alive = Arc::new(AtomicBool::new(true));
    let signal = Arc::clone(&alive);
    let started = Instant::now();
    // Waiting in a helper thread reaps the Kitty client as soon as it exits,
    // even if no further session operation is called.
    thread::spawn(move || {
        let mut child = child;
        let _ = child.wait();
        signal.store(false, Ordering::SeqCst);
    });
    pending.push(Pending {
        kind,
        id,
        started,
        alive,
    });
}

fn reap_locked(pending: &mut Vec<Pending>) {
    let now = Instant::now();
    pending.retain(|item| {
        item.alive.load(Ordering::SeqCst) && now.duration_since(item.started) < LAUNCH_DEDUP_WINDOW
    });
}

fn reap_launches() {
    let mut pending = lock_pending();
    reap_locked(&mut pending);
}

fn normalize_session(kind: Kind, id: &str) -> Result<String> {
    match kind {
        Kind::Codex => {
            let parsed = uuid::Uuid::parse_str(id).map_err(|_| anyhow!("invalid session id"))?;
            Ok(parsed.hyphenated().to_string())
        }
        Kind::Opencode => {
            if !OPENCODE_SESSION_RE.is_match(id) {
                bail!("invalid session id");
            }
            Ok(id.to_string())
        }
    }
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    for directory in env::split_paths(&path) {
        let candidate = directory.join(name);
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
            && meta.permissions().mode() & 0o111 != 0
        {
            return Some(candidate);
        }
    }
    None
}

fn ensure_tools(kind: Kind) -> Result<PathBuf> {
    let kitty = find_on_path("kitty").ok_or_else(|| anyhow!("kitty not found"))?;
    if find_on_path(kind.as_str()).is_none() {
        bail!("{} not found", kind.as_str());
    }
    Ok(kitty)
}

fn spawn_kitty(kitty: &Path, directory: &Path, kind: Kind, args: &[String]) -> Result<Child> {
    let mut cmd = Command::new(kitty);
    cmd.arg("--directory")
        .arg(directory)
        .arg(kind.as_str())
        .args(args.iter())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        cmd.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    cmd.spawn()
        .map_err(|err| anyhow!("Не вдалося запустити kitty: {err}"))
}

fn launch_new(kind: Kind) -> Result<()> {
    let directory = env::current_dir().map_err(|err| anyhow!("current directory: {err}"))?;
    let mut pending = lock_pending();
    reap_locked(&mut pending);
    let kitty = ensure_tools(kind)?;
    let child = spawn_kitty(&kitty, &directory, kind, &[])?;
    track_launch(&mut pending, child, kind, None);
    Ok(())
}

/// Return the currently associated `(kind, session id)` pairs.
pub fn opened() -> HashSet<(String, String)> {
    reap_launches();
    match discover(Path::new(PROC_ROOT)) {
        Ok((found, _)) => found
            .into_keys()
            .map(|(kind, sid)| (kind.as_str().to_string(), sid))
            .collect(),
        Err(_) => HashSet::new(),
    }
}

/// Focus an existing session window, or launch it (or a new chat) in Kitty.
pub fn open(kind: &str, row: Option<&crate::catalog::Chat>) -> Result<()> {
    reap_launches();
    let kind = Kind::parse(kind).ok_or_else(|| anyhow!("invalid action"))?;

    let Some(chat) = row else {
        return launch_new(kind);
    };
    if !chat.kind.is_empty() && chat.kind.as_str() != kind.as_str() {
        bail!("invalid action");
    }

    let sid = normalize_session(kind, &chat.id)?;
    if focus_existing(kind, &sid)? {
        return Ok(());
    }

    let mut pending = lock_pending();
    reap_locked(&mut pending);
    let now = Instant::now();
    if pending.iter().any(|item| {
        item.alive.load(Ordering::SeqCst)
            && item.kind == kind
            && item.id.as_deref() == Some(sid.as_str())
            && now.duration_since(item.started) < LAUNCH_DEDUP_WINDOW
    }) {
        bail!("Це вікно вже запускається");
    }

    let (directory, args): (PathBuf, Vec<String>) = match kind {
        Kind::Codex => {
            let candidate = Path::new(&chat.detail);
            let directory = if candidate.is_absolute() && candidate.is_dir() {
                candidate.to_path_buf()
            } else {
                env::current_dir().map_err(|err| anyhow!("current directory: {err}"))?
            };
            (directory, vec!["resume".to_string(), sid.clone()])
        }
        Kind::Opencode => {
            let candidate = Path::new(&chat.detail);
            if !candidate.is_absolute() || !candidate.is_dir() {
                bail!("invalid directory");
            }
            (
                candidate.to_path_buf(),
                vec!["--session".to_string(), sid.clone()],
            )
        }
    };

    let kitty = ensure_tools(kind)?;
    let child = spawn_kitty(&kitty, &directory, kind, &args)?;
    track_launch(&mut pending, child, kind, Some(sid));
    Ok(())
}

// ---------------------------------------------------------------------------
// Codex quota RPC
// ---------------------------------------------------------------------------

struct QuotaProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<ChildStdout>,
    closed: bool,
}

impl QuotaProcess {
    fn spawn() -> Result<Self> {
        let mut cmd = Command::new("codex");
        cmd.arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() == -1 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().map_err(|_| anyhow!(QUOTA_ERR))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            bail!(QUOTA_ERR);
        };
        Ok(Self {
            child,
            stdin: Some(stdin),
            stdout: Some(stdout),
            closed: false,
        })
    }

    fn send(&mut self, value: &Value) -> Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            bail!(QUOTA_ERR);
        };
        let mut line = serde_json::to_vec(value).map_err(|_| anyhow!(QUOTA_ERR))?;
        line.push(b'\n');
        if stdin.write_all(&line).and_then(|_| stdin.flush()).is_err() {
            bail!(QUOTA_ERR);
        }
        Ok(())
    }

    fn close(&mut self) {
        if self.closed {
            return;
        }
        self.closed = true;
        drop(self.stdin.take());
        drop(self.stdout.take());
        if wait_timeout(&mut self.child, Duration::from_millis(350)).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

impl Drop for QuotaProcess {
    fn drop(&mut self) {
        self.close();
    }
}

fn rpc_id_is(id: Option<&Value>, expected: i64) -> bool {
    match id {
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                value == expected
            } else {
                number.as_f64() == Some(expected as f64)
            }
        }
        _ => false,
    }
}

fn read_rpc(proc: &mut QuotaProcess, deadline: Instant) -> Result<Value> {
    proc.send(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"clientInfo": {"name": "ccx", "version": "0.1"}}
    }))?;

    let mut buf: Vec<u8> = Vec::new();
    let mut stage = 0u8;
    loop {
        while let Some(position) = buf.iter().position(|&byte| byte == b'\n') {
            let line: Vec<u8> = buf.drain(..=position).collect();
            let line = &line[..line.len().saturating_sub(1)];
            let Ok(text) = std::str::from_utf8(line) else {
                continue;
            };
            let Ok(message) = serde_json::from_str::<Value>(text) else {
                continue;
            };
            let Some(obj) = message.as_object() else {
                continue;
            };
            let mid = obj.get("id");
            if obj.contains_key("error") && (rpc_id_is(mid, 1) || rpc_id_is(mid, 2)) {
                bail!(QUOTA_ERR);
            }
            if rpc_id_is(mid, 1) && stage == 0 {
                stage = 1;
                proc.send(&json!({"jsonrpc": "2.0", "method": "initialized"}))?;
                proc.send(&json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "account/rateLimits/read",
                    "params": {}
                }))?;
            } else if rpc_id_is(mid, 2) && stage == 1 {
                return Ok(obj.get("result").cloned().unwrap_or(Value::Null));
            }
        }

        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            bail!(QUOTA_TIMEOUT_ERR);
        }
        let fd = {
            let Some(stdout) = proc.stdout.as_ref() else {
                bail!(QUOTA_ERR);
            };
            stdout.as_raw_fd()
        };
        let mut pollfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout_ms = left.as_millis().min(i32::MAX as u128) as i32;
        let ready = unsafe { libc::poll(&mut pollfd, 1, timeout_ms) };
        if ready < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            bail!(QUOTA_ERR);
        }
        if ready == 0 {
            bail!(QUOTA_TIMEOUT_ERR);
        }
        let mut chunk = [0u8; 65536];
        let count =
            unsafe { libc::read(fd, chunk.as_mut_ptr().cast::<libc::c_void>(), chunk.len()) };
        if count < 0 {
            if io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                continue;
            }
            bail!(QUOTA_ERR);
        }
        if count == 0 {
            bail!(QUOTA_ERR);
        }
        buf.extend_from_slice(&chunk[..count as usize]);
    }
}

fn duration_label(minutes: i64) -> String {
    if minutes <= 0 {
        return String::new();
    }
    if minutes % 1440 == 0 {
        let days = minutes / 1440;
        let word = if days % 10 == 1 && days % 100 != 11 {
            "день"
        } else if matches!(days % 10, 2..=4) && !matches!(days % 100, 12..=14) {
            "дні"
        } else {
            "днів"
        };
        format!("{days} {word}")
    } else if minutes % 60 == 0 {
        format!("{} год", minutes / 60)
    } else {
        format!("{minutes} хв")
    }
}

fn parse_py_int_str(text: &str) -> Option<i64> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let (negative, digits) = match text.as_bytes()[0] {
        b'+' => (false, &text[1..]),
        b'-' => (true, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut value: i64 = 0;
    for byte in digits.bytes() {
        value = value
            .saturating_mul(10)
            .saturating_add(i64::from(byte - b'0'));
    }
    Some(if negative { -value } else { value })
}

fn py_int(value: Option<&Value>) -> Option<i64> {
    match value {
        None | Some(Value::Null) => Some(0),
        Some(Value::Bool(value)) => Some(if *value { 1 } else { 0 }),
        Some(Value::Number(number)) => {
            if let Some(value) = number.as_i64() {
                Some(value)
            } else if let Some(value) = number.as_u64() {
                Some(i64::try_from(value).unwrap_or(i64::MAX))
            } else {
                number.as_f64().and_then(|value| {
                    if value.is_finite() {
                        Some(value.trunc() as i64)
                    } else {
                        None
                    }
                })
            }
        }
        Some(Value::String(text)) => parse_py_int_str(text),
        _ => None,
    }
}

fn py_float(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Bool(value)) => Some(if *value { 1.0 } else { 0.0 }),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn reset_label(value: Option<&Value>) -> String {
    let Some(raw) = py_float(value) else {
        return String::new();
    };
    if !raw.is_finite() || raw <= 0.0 {
        return String::new();
    }
    let seconds = if raw > 1e12 { raw / 1000.0 } else { raw };
    let stamp = seconds.trunc() as i64;
    let Some(datetime) = chrono::Local.timestamp_opt(stamp, 0).single() else {
        return String::new();
    };
    let now = chrono::Local::now();
    if datetime.year() == now.year() && datetime.ordinal() == now.ordinal() {
        datetime.format("%H:%M").to_string()
    } else {
        datetime.format("%d.%m %H:%M").to_string()
    }
}

fn epoch_value(value: Option<&Value>) -> Value {
    let raw = py_int(value).unwrap_or(0);
    if raw > 1_000_000_000_000 {
        json!((raw as f64) / 1000.0)
    } else if raw != 0 {
        json!(raw)
    } else {
        Value::Null
    }
}

fn parse_quota(result: &Value) -> Result<Value> {
    let Some(limits) = result.get("rateLimits").and_then(Value::as_object) else {
        bail!(QUOTA_ERR);
    };
    let mut windows = Vec::new();
    for key in ["primary", "secondary"] {
        let Some(window) = limits.get(key).and_then(Value::as_object) else {
            continue;
        };
        let label = duration_label(py_int(window.get("windowDurationMins")).unwrap_or(0));
        if label.is_empty() {
            continue;
        }
        let Some(used) = py_float(window.get("usedPercent")) else {
            continue;
        };
        if !used.is_finite() {
            continue;
        }
        let rounded = used.round_ties_even();
        if !rounded.is_finite() {
            continue;
        }
        let used = (rounded as i64).clamp(0, 100) as u8;
        let resets_at = window.get("resetsAt");
        windows.push(json!({
            "label": label,
            "used": used,
            "reset": reset_label(resets_at),
            "epoch": epoch_value(resets_at),
        }));
    }
    if windows.is_empty() {
        bail!(QUOTA_ERR);
    }
    let plan = match limits.get("planType") {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(true)) => "True".to_string(),
        Some(Value::Bool(false)) => "False".to_string(),
        Some(other) => other.to_string(),
    };
    Ok(json!({"plan": plan, "windows": windows}))
}

/// Read Codex rate limits through a bounded `codex app-server` JSON-RPC session.
pub fn quota() -> Result<Value> {
    reap_launches();
    let mut proc = QuotaProcess::spawn()?;
    let deadline = Instant::now() + Duration::from_secs(QUOTA_TIMEOUT_SECS);
    let result = read_rpc(&mut proc, deadline)?;
    parse_quota(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Chat;
    use std::os::unix::fs::symlink;

    #[test]
    fn parses_explicit_sessions() {
        let sid = "123e4567-e89b-12d3-a456-426614174000";
        assert_eq!(
            session_for(Kind::Codex, &["codex", "resume", sid, ""]),
            Some(sid.to_string())
        );
        assert_eq!(
            session_for(Kind::Codex, &["codex", "resume", "nope", ""]),
            None
        );
        assert_eq!(
            session_for(Kind::Opencode, &["opencode", "--session=ses_abc123", ""]),
            Some("ses_abc123".to_string())
        );
        assert_eq!(
            session_for(Kind::Opencode, &["opencode", "--session", "ses_abc123", ""]),
            Some("ses_abc123".to_string())
        );
        assert_eq!(
            session_for(Kind::Opencode, &["opencode", "-s", "ses_AbC9", ""]),
            Some("ses_AbC9".to_string())
        );
        assert_eq!(
            session_for(Kind::Opencode, &["opencode", "-s", "ses_bad-id", ""]),
            None
        );
        assert_eq!(
            session_for(Kind::Opencode, &["opencode", "--session=ses_", ""]),
            None
        );
    }

    #[test]
    fn validates_session_ids() {
        assert_eq!(
            normalize_session(Kind::Codex, "123E4567-E89B-12D3-A456-426614174000").unwrap(),
            "123e4567-e89b-12d3-a456-426614174000"
        );
        assert!(normalize_session(Kind::Codex, "not-a-uuid").is_err());
        assert_eq!(
            normalize_session(Kind::Opencode, "ses_Abc123").unwrap(),
            "ses_Abc123"
        );
        assert!(normalize_session(Kind::Opencode, "ses_bad-id").is_err());
        assert!(normalize_session(Kind::Opencode, "ses_").is_err());
    }

    #[test]
    fn parses_clients_and_filters_invalid_windows() {
        let clients = parse_clients(
            r#"[
                {"address":"0xabc","mapped":true,"pid":12,"title":"OC | Title","focusHistoryID":4},
                {"address":"0xdef","mapped":false,"pid":13,"title":"hidden"},
                {"address":"not-an-address","pid":14,"title":"bad"},
                {"address":"0x123","pid":"not-a-pid","title":null}
            ]"#,
        );
        assert_eq!(clients.len(), 2);
        assert_eq!(clients[0].address, "0xabc");
        assert_eq!(clients[0].pid, Some(12));
        assert_eq!(clients[0].focus, 4);
        assert_eq!(clients[0].title, "OC | Title");
        assert_eq!(clients[1].address, "0x123");
        assert_eq!(clients[1].pid, None);
        assert_eq!(clients[1].focus, 999);
        assert_eq!(clients[1].title, "");
    }

    #[test]
    fn recognizes_codex_and_opencode_titles() {
        assert_eq!(opencode_title("OC | Fix bugs"), Some("Fix bugs"));
        assert_eq!(opencode_title("OC |   "), None);
        assert_eq!(opencode_title("Fix bugs"), None);
        assert_eq!(
            codex_title("◆ Fix tests | 2 | repo").as_deref(),
            Some("Fix tests | 2")
        );
        assert_eq!(
            codex_title("✦  Working | branch").as_deref(),
            Some("Working")
        );
        assert_eq!(codex_title("Plain title").as_deref(), Some("Plain title"));
        assert_eq!(codex_title("●   "), None);
    }

    #[test]
    fn discovers_terminals_and_rollout_writers_from_proc() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path();
        let sid = "123e4567-e89b-12d3-a456-426614174000";
        let writer_sid = "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee";

        let codex = proc_root.join("101");
        fs::create_dir_all(codex.join("fd")).unwrap();
        fs::write(codex.join("comm"), "codex\n").unwrap();
        fs::write(codex.join("cmdline"), format!("codex\0resume\0{sid}\0")).unwrap();
        symlink("/dev/pts/4", codex.join("fd/0")).unwrap();
        symlink(
            format!("/sessions/rollout-2025-01-01-{sid}.jsonl"),
            codex.join("fd/7"),
        )
        .unwrap();

        let opencode = proc_root.join("202");
        fs::create_dir_all(opencode.join("fd")).unwrap();
        fs::write(opencode.join("comm"), "opencode\n").unwrap();
        fs::write(opencode.join("cmdline"), b"opencode\0-s\0ses_abc123\0").unwrap();
        symlink("/dev/pts/5", opencode.join("fd/0")).unwrap();

        // Codex app-server still contributes a rollout writer, but is not a TUI.
        let server = proc_root.join("303");
        fs::create_dir_all(server.join("fd")).unwrap();
        fs::write(server.join("comm"), "codex\n").unwrap();
        fs::write(server.join("cmdline"), b"codex\0app-server\0").unwrap();
        symlink("/dev/pts/6", server.join("fd/0")).unwrap();
        symlink(
            format!("/sessions/rollout-2025-01-02-{writer_sid}.jsonl"),
            server.join("fd/8"),
        )
        .unwrap();

        // No controlling terminal: skipped.
        let daemon = proc_root.join("404");
        fs::create_dir_all(daemon.join("fd")).unwrap();
        fs::write(daemon.join("comm"), "opencode\n").unwrap();
        fs::write(daemon.join("cmdline"), b"opencode\0-s\0ses_other\0").unwrap();
        symlink("/dev/null", daemon.join("fd/0")).unwrap();

        // Non-numeric entries are ignored.
        let other = proc_root.join("self");
        fs::create_dir_all(other.join("fd")).unwrap();
        fs::write(other.join("comm"), "codex\n").unwrap();
        fs::write(other.join("cmdline"), format!("codex\0resume\0{sid}\0")).unwrap();
        symlink("/dev/pts/7", other.join("fd/0")).unwrap();

        let (mut terminals, writers) = processes(proc_root).unwrap();
        terminals.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(terminals.len(), 2);
        assert_eq!(terminals[0].kind, Kind::Codex);
        assert_eq!(terminals[0].explicit.as_deref(), Some(sid));
        assert_eq!(terminals[1].kind, Kind::Opencode);
        assert_eq!(terminals[1].explicit.as_deref(), Some("ses_abc123"));
        assert!(writers.contains(sid));
        assert!(writers.contains(writer_sid));
    }

    #[test]
    fn owner_walks_parent_chain() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path();
        for (pid, ppid) in [(30, 20), (20, 10), (10, 1)] {
            let dir = proc_root.join(pid.to_string());
            fs::create_dir_all(&dir).unwrap();
            fs::write(
                dir.join("stat"),
                format!("{pid} (codex) S {ppid} {ppid} 30 0 -1 0"),
            )
            .unwrap();
        }
        let start = proc_root.join("30");
        assert_eq!(owner_of(&start, &HashSet::from([30i64])), Some(30));
        assert_eq!(owner_of(&start, &HashSet::from([20i64])), Some(20));
        assert_eq!(owner_of(&start, &HashSet::from([10i64])), Some(10));
        assert_eq!(owner_of(&start, &HashSet::from([99i64])), None);
    }

    #[test]
    fn formats_quota_window_labels() {
        assert_eq!(duration_label(0), "");
        assert_eq!(duration_label(-5), "");
        assert_eq!(duration_label(90), "90 хв");
        assert_eq!(duration_label(300), "5 год");
        assert_eq!(duration_label(1440), "1 день");
        assert_eq!(duration_label(2880), "2 дні");
        assert_eq!(duration_label(4320), "3 дні");
        assert_eq!(duration_label(8640), "6 днів");
        assert_eq!(duration_label(10080), "7 днів");
        assert_eq!(duration_label(15840), "11 днів");
    }

    #[test]
    fn parses_quota_shape_and_clamps_values() {
        let millis: i64 = 1_700_000_000_000;
        let response = json!({
            "rateLimits": {
                "primary": {
                    "usedPercent": 12.5,
                    "windowDurationMins": 300,
                    "resetsAt": 1_700_000_000
                },
                "secondary": {
                    "usedPercent": 150,
                    "windowDurationMins": 10080,
                    "resetsAt": millis
                }
            }
        });
        let parsed = parse_quota(&response).unwrap();
        assert_eq!(parsed["plan"], "");
        let windows = parsed["windows"].as_array().unwrap();
        assert_eq!(windows.len(), 2);
        assert_eq!(windows[0]["label"], "5 год");
        assert_eq!(windows[0]["used"], 12);
        assert_eq!(windows[0]["epoch"], json!(1_700_000_000i64));
        assert!(!windows[0]["reset"].as_str().unwrap().is_empty());
        assert_eq!(windows[1]["label"], "7 днів");
        assert_eq!(windows[1]["used"], 100);
        assert_eq!(windows[1]["epoch"].as_f64(), Some(1_700_000_000.0));

        let response = json!({
            "rateLimits": {
                "planType": "plus",
                "primary": {
                    "usedPercent": "13.5",
                    "windowDurationMins": "300",
                    "resetsAt": 0
                }
            }
        });
        let parsed = parse_quota(&response).unwrap();
        assert_eq!(parsed["plan"], "plus");
        let window = &parsed["windows"][0];
        assert_eq!(window["label"], "5 год");
        assert_eq!(window["used"], 14);
        assert_eq!(window["reset"], "");
        assert!(window["epoch"].is_null());
    }

    #[test]
    fn rejects_incomplete_quota_payloads() {
        assert!(parse_quota(&json!({})).is_err());
        assert!(parse_quota(&json!({"rateLimits": []})).is_err());
        assert!(
            parse_quota(&json!({
                "rateLimits": {"primary": {"usedPercent": 1}}
            }))
            .is_err()
        );
        assert!(
            parse_quota(&json!({
                "rateLimits": {"primary": {"usedPercent": null, "windowDurationMins": 300}}
            }))
            .is_err()
        );
    }

    #[test]
    fn open_rejects_invalid_inputs_without_spawning() {
        assert!(open("bash", None).is_err());

        let bad_codex = Chat {
            kind: "codex".to_string(),
            id: "not-a-uuid".to_string(),
            ..Default::default()
        };
        assert!(open("codex", Some(&bad_codex)).is_err());

        let bad_opencode = Chat {
            kind: "opencode".to_string(),
            id: "ses_bad-id".to_string(),
            ..Default::default()
        };
        assert!(open("opencode", Some(&bad_opencode)).is_err());

        let mismatch = Chat {
            kind: "opencode".to_string(),
            id: "123e4567-e89b-12d3-a456-426614174000".to_string(),
            ..Default::default()
        };
        assert!(open("codex", Some(&mismatch)).is_err());
    }
}
