//! Hyprland window discovery/focus, Kitty launch deduplication, and Codex quota RPC.

use std::collections::{HashMap, HashSet};
use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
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

use crate::accounts::Account;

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

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SessionKey {
    kind: Kind,
    account: Account,
    id: String,
}

impl SessionKey {
    fn new(kind: Kind, account: Account, id: impl Into<String>) -> Self {
        let account = if kind == Kind::Codex {
            account
        } else {
            Account::A
        };
        Self {
            kind,
            account,
            id: id.into(),
        }
    }
}

/// Resolved Codex state locations for one discovery pass. Production fills
/// these from the accounts module; tests inject temporary directories.
#[derive(Clone, Debug)]
struct HomeDir {
    path: PathBuf,
    canonical: Option<PathBuf>,
}

impl HomeDir {
    fn new(path: PathBuf) -> Self {
        let canonical = fs::canonicalize(&path).ok();
        Self { path, canonical }
    }

    fn contains(&self, candidate: &Path) -> bool {
        candidate.starts_with(&self.path)
            || self
                .canonical
                .as_deref()
                .is_some_and(|root| candidate.starts_with(root))
    }

    fn db(&self) -> PathBuf {
        self.path.join("state_5.sqlite")
    }
}

type Windows = HashMap<SessionKey, Option<Window>>;
type Writers = HashSet<(Account, String)>;

#[derive(Clone, Debug)]
struct Homes {
    homes: [Option<HomeDir>; 8],
    opencode: PathBuf,
}

impl Homes {
    fn current() -> Self {
        Self {
            homes: Account::ALL.map(|account| {
                (account == Account::A || account.available()).then(|| HomeDir::new(account.home()))
            }),
            opencode: opencode_db(),
        }
    }

    fn for_account(&self, account: Account) -> Option<&HomeDir> {
        self.homes.get(account.index())?.as_ref()
    }

    fn available(&self) -> impl Iterator<Item = Account> + '_ {
        Account::ALL
            .into_iter()
            .filter(|account| self.for_account(*account).is_some())
    }

    fn only_available(&self) -> Option<Account> {
        let mut available = self.available();
        match (available.next(), available.next()) {
            (Some(account), None) => Some(account),
            _ => None,
        }
    }

    fn account_for_path(&self, candidate: &Path) -> Option<Account> {
        // Prefer the deepest matching home: one profile's custom CODEX_HOME
        // may be a parent of another profile, so narrower matches win.
        self.available()
            .filter_map(|account| {
                let home = self.for_account(account)?;
                home.contains(candidate)
                    .then_some((account, home.path.as_os_str().len()))
            })
            .max_by_key(|(_, depth)| *depth)
            .map(|(account, _)| account)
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
    account: Option<Account>,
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

fn inspect_pid(path: &Path, writers: &mut Writers, homes: &Homes) -> Option<Terminal> {
    let comm = fs::read_to_string(path.join("comm")).ok()?;
    let kind = Kind::parse(comm.trim())?;
    let mut account = None;

    if kind == Kind::Codex {
        let mut rollouts: Vec<(Option<Account>, String)> = Vec::new();
        let fds = fs::read_dir(path.join("fd")).ok()?;
        for fd in fds.flatten() {
            if let Ok(target) = fs::read_link(fd.path()) {
                let target = target.to_string_lossy();
                if let Some(caps) = ROLLOUT_RE.captures(&target)
                    && let Some(sid) = caps.get(1)
                {
                    let owner = homes.account_for_path(Path::new(target.as_ref()));
                    rollouts.push((owner, sid.as_str().to_string()));
                }
            }
        }
        // A rollout file under a non-A home is stronger evidence than A.
        account = rollouts
            .iter()
            .filter_map(|(owner, _)| *owner)
            .max_by_key(|owner| (*owner != Account::A, owner.index()));
        for (owner, sid) in rollouts {
            match owner.or(account) {
                Some(owner) => {
                    writers.insert((owner, sid));
                }
                None => {
                    // Unknown home while several profiles exist: keep every
                    // available profile busy rather than wrongly clearing an
                    // in-progress marker. With only A available this is just A.
                    for account in homes.available() {
                        writers.insert((account, sid.clone()));
                    }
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
        account,
    })
}

fn processes(proc_root: &Path, homes: &Homes) -> io::Result<(Vec<Terminal>, Writers)> {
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
        if let Some(terminal) = inspect_pid(&path, &mut writers, homes) {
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

fn by_title_for(
    path: &Path,
    kind: Kind,
    homes: &Homes,
    account: Account,
    title: &str,
) -> Option<String> {
    let (db, query, title): (PathBuf, &str, String) = match kind {
        Kind::Opencode => (
            homes.opencode.clone(),
            OPENCODE_TITLE_QUERY,
            opencode_title(title)?.to_string(),
        ),
        Kind::Codex => (
            homes.for_account(account)?.db(),
            CODEX_TITLE_QUERY,
            codex_title(title)?,
        ),
    };
    let cwd = fs::read_link(path.join("cwd")).ok()?;
    let cwd = cwd.to_string_lossy();
    query_single(&db, query, cwd.as_ref(), &title)
}

fn canonical_codex_id(id: &str) -> String {
    uuid::Uuid::parse_str(id)
        .map(|parsed| parsed.hyphenated().to_string())
        .unwrap_or_else(|_| id.to_string())
}

fn session_in_codex_db(db: &Path, sid: &str) -> bool {
    let Ok(conn) =
        rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return false;
    };
    let _ = conn.busy_timeout(Duration::from_millis(100));
    let Ok(mut stmt) = conn.prepare("SELECT 1 FROM threads WHERE id=? LIMIT 1") else {
        return false;
    };
    stmt.exists([sid]).unwrap_or(false)
}

/// Attribute a Codex session id to the one profile whose database contains it.
/// Missing from every profile or present in more than one is ambiguous (`None`).
fn session_account(homes: &Homes, sid: &str) -> Option<Account> {
    let sid = canonical_codex_id(sid);
    let mut matches = homes.available().filter(|account| {
        homes
            .for_account(*account)
            .is_some_and(|home| session_in_codex_db(&home.db(), &sid))
    });
    match (matches.next(), matches.next()) {
        (Some(account), None) => Some(account),
        _ => None,
    }
}

/// Match one Codex terminal window to `(account, session id)`.
///
/// With only one profile available this keeps the historical
/// title-then-explicit fallback. When several profiles exist, the terminal's
/// rollout home, per-profile titles and finally its explicit `resume` id
/// (which wins on title ambiguity) are used; anything still ambiguous is
/// skipped instead of guessed.
fn codex_match(
    terminal: &Terminal,
    window: &Window,
    homes: &Homes,
    single_window: bool,
) -> Option<(Account, String)> {
    let explicit = terminal.explicit.as_deref().map(canonical_codex_id);

    if let Some(only) = homes.only_available() {
        let mut sid = by_title_for(&terminal.path, Kind::Codex, homes, only, &window.title);
        if sid.is_none() && single_window {
            sid = explicit;
        }
        return sid.map(|sid| (only, canonical_codex_id(&sid)));
    }

    let hint = terminal
        .account
        .filter(|account| homes.for_account(*account).is_some());
    let titles: Vec<(Account, String)> = homes
        .available()
        .filter_map(|account| {
            by_title_for(&terminal.path, Kind::Codex, homes, account, &window.title)
                .map(|sid| (account, sid))
        })
        .collect();
    let explicit_account = explicit
        .as_deref()
        .and_then(|sid| session_account(homes, sid));

    if let Some(hint) = hint {
        if let Some((_, sid)) = titles.iter().find(|(account, _)| *account == hint) {
            return Some((hint, canonical_codex_id(sid)));
        }
        if titles.iter().any(|(account, _)| *account != hint) {
            // The title resolves to another profile; do not attribute it here.
            return None;
        }
        if single_window {
            return explicit
                .filter(|sid| {
                    !homes
                        .available()
                        .filter(|account| *account != hint)
                        .any(|account| {
                            homes
                                .for_account(account)
                                .is_some_and(|home| session_in_codex_db(&home.db(), sid))
                        })
                })
                .map(|sid| (hint, sid));
        }
        return None;
    }

    // A title found in exactly one profile.
    let unique_title = match titles.as_slice() {
        [(account, sid)] => Some((*account, sid.as_str())),
        _ => None,
    };

    if let Some(account) = explicit_account {
        let sid = explicit.as_deref()?;
        match unique_title {
            // The title resolves to the same profile as the explicit resume
            // id, so both agree.
            Some((title_account, title_sid)) if title_account == account => {
                Some((account, canonical_codex_id(title_sid)))
            }
            // Explicit id names one profile but the title names another (or
            // several): the explicit id wins for a single window; with several
            // windows the title match is skipped so the explicit key remains.
            _ if single_window => Some((account, sid.to_string())),
            _ => None,
        }
    } else {
        unique_title.map(|(account, sid)| (account, canonical_codex_id(sid)))
    }
}

fn resolve_windows(
    terminals: Vec<Terminal>,
    writers: Writers,
    clients: &[Window],
    homes: &Homes,
) -> (Windows, Writers) {
    let owners: HashSet<i64> = clients.iter().filter_map(|window| window.pid).collect();
    let mut found: Windows = HashMap::new();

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
        let explicit_key = |terminal: &Terminal| -> Option<SessionKey> {
            let explicit = terminal.explicit.as_deref()?;
            match terminal.kind {
                Kind::Opencode => Some(SessionKey::new(
                    Kind::Opencode,
                    Account::A,
                    explicit.to_string(),
                )),
                Kind::Codex => {
                    let account = terminal
                        .account
                        .or_else(|| session_account(homes, explicit))?;
                    homes.for_account(account)?;
                    Some(SessionKey::new(
                        Kind::Codex,
                        account,
                        canonical_codex_id(explicit),
                    ))
                }
            }
        };
        if matches.is_empty() {
            if let Some(key) = explicit_key(terminal) {
                found.entry(key).or_insert(None);
            }
            continue;
        }
        for window in matches.iter().copied() {
            let key = match terminal.kind {
                Kind::Opencode => {
                    let mut sid = by_title_for(
                        &terminal.path,
                        Kind::Opencode,
                        homes,
                        Account::A,
                        &window.title,
                    );
                    // Historical fallback: a single OpenCode window whose
                    // title is unknown still matches its explicit --session.
                    if sid.is_none() && matches.len() == 1 {
                        sid = terminal.explicit.clone();
                    }
                    sid.map(|sid| SessionKey::new(Kind::Opencode, Account::A, sid))
                }
                Kind::Codex => codex_match(terminal, window, homes, matches.len() == 1)
                    .map(|(account, sid)| SessionKey::new(Kind::Codex, account, sid)),
            };
            let Some(key) = key else { continue };
            let replace = match found.get(&key) {
                None | Some(None) => true,
                Some(Some(previous)) => window.focus < previous.focus,
            };
            if replace {
                found.insert(key, Some(window.clone()));
            }
        }
        if matches.len() > 1
            && let Some(key) = explicit_key(terminal)
        {
            found.entry(key).or_insert(None);
        }
    }
    (found, writers)
}

/// Injected-input variant for tests: no Hyprland call and no live home.
#[cfg(test)]
fn discover_with(
    proc_root: &Path,
    homes: &Homes,
    clients: &[Window],
) -> io::Result<(Windows, Writers)> {
    let (terminals, writers) = processes(proc_root, homes)?;
    Ok(resolve_windows(terminals, writers, clients, homes))
}

fn discover(proc_root: &Path) -> io::Result<(Windows, Writers)> {
    let homes = Homes::current();
    let (terminals, writers) = processes(proc_root, &homes)?;
    let clients = if terminals.is_empty() {
        Vec::new()
    } else {
        hypr_clients()
    };
    Ok(resolve_windows(terminals, writers, &clients, &homes))
}

// ---------------------------------------------------------------------------
// Focus and launch
// ---------------------------------------------------------------------------

fn focus_existing(kind: Kind, account: Account, sid: &str) -> Result<bool> {
    let (found, _) = discover(Path::new(PROC_ROOT))
        .map_err(|_| anyhow!("Не вдалося перевірити відкриті вікна"))?;
    let key = SessionKey::new(kind, account, sid);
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
    account: Account,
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

fn track_launch(
    pending: &mut Vec<Pending>,
    child: Child,
    kind: Kind,
    account: Account,
    id: Option<String>,
) {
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
        account,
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

/// Variables that would override an isolated profile's own ChatGPT login.
/// They are removed from every non-A child without ever being read.
const ISOLATED_ENV_OVERRIDES: [&str; 3] = ["CODEX_API_KEY", "CODEX_ACCESS_TOKEN", "OPENAI_API_KEY"];

fn codex_env_arg(home: &Path) -> OsString {
    let mut value = OsString::from("CODEX_HOME=");
    value.push(home);
    value
}

/// `env` arguments for a Codex child: CODEX_HOME is always explicit, and every
/// isolated profile additionally unsets API-key/token overrides (even inside a
/// remote Kitty).
fn codex_command_args(home: &Path, account: Account, rest: &[&str]) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    if account != Account::A {
        for name in ISOLATED_ENV_OVERRIDES {
            args.push(OsString::from("-u"));
            args.push(OsString::from(name));
        }
    }
    args.push(codex_env_arg(home));
    args.push(OsString::from("codex"));
    args.extend(rest.iter().map(OsString::from));
    args
}

/// Apply the explicit profile environment to a spawned child only. Never
/// touches the current process environment.
pub(crate) fn apply_profile_env(cmd: &mut Command, account: Account, codex_home: Option<&Path>) {
    if let Some(home) = codex_home {
        cmd.env("CODEX_HOME", home);
    }
    if account != Account::A {
        for name in ISOLATED_ENV_OVERRIDES {
            cmd.env_remove(name);
        }
    }
}

/// Refuse an unavailable isolated profile instead of silently falling back to A.
fn require_codex_home(account: Account) -> Result<PathBuf> {
    if account != Account::A && !account.available() {
        bail!(
            "Профіль Codex {} недоступний. Увійдіть через P → L.",
            account.label()
        );
    }
    Ok(account.home())
}

fn spawn_kitty_command(
    kitty: &Path,
    directory: &Path,
    program: &str,
    args: &[OsString],
    account: Account,
    codex_home: Option<&Path>,
) -> Result<Child> {
    let mut cmd = Command::new(kitty);
    cmd.arg("--directory")
        .arg(directory)
        .arg(program)
        .args(args);
    apply_profile_env(&mut cmd, account, codex_home);
    cmd.stdin(Stdio::null())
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

fn spawn_kitty(
    kitty: &Path,
    directory: &Path,
    kind: Kind,
    account: Account,
    args: &[OsString],
    codex_home: Option<&Path>,
) -> Result<Child> {
    spawn_kitty_command(kitty, directory, kind.as_str(), args, account, codex_home)
}

fn launch_new(kind: Kind, account: Account) -> Result<()> {
    let directory = env::current_dir().map_err(|err| anyhow!("current directory: {err}"))?;
    let mut pending = lock_pending();
    reap_locked(&mut pending);
    let kitty = ensure_tools(kind)?;
    let (args, codex_home) = match kind {
        Kind::Codex => {
            let home = require_codex_home(account)?;
            (codex_command_args(&home, account, &[]), Some(home))
        }
        Kind::Opencode => (Vec::new(), None),
    };
    let child = if kind == Kind::Codex {
        spawn_kitty_command(
            &kitty,
            &directory,
            "env",
            &args,
            account,
            codex_home.as_deref(),
        )?
    } else {
        spawn_kitty(&kitty, &directory, kind, account, &args, None)?
    };
    track_launch(&mut pending, child, kind, account, None);
    Ok(())
}

fn annotate_chats(mut rows: Vec<crate::catalog::Chat>) -> Vec<crate::catalog::Chat> {
    reap_launches();
    if let Ok((opened, writers)) = discover(Path::new(PROC_ROOT)) {
        for row in &mut rows {
            let Some(kind) = Kind::parse(&row.kind) else {
                continue;
            };
            let account = if kind == Kind::Codex {
                row.account
            } else {
                Account::A
            };
            row.opened = opened.contains_key(&SessionKey::new(kind, account, row.id.clone()));
            if kind == Kind::Codex && !row.opened && !writers.contains(&(account, row.id.clone())) {
                row.busy = false;
            }
        }
    }
    rows
}

/// Mobile view: profile A (and OpenCode) only. Combine the local database with
/// terminal ownership; abandoned Codex turns may still have an inProgress
/// marker even after the process has exited.
pub fn current_chats() -> Vec<crate::catalog::Chat> {
    annotate_chats(crate::catalog::load())
}

/// Desktop view: all profiles merged and annotated with window ownership.
pub fn desktop_chats() -> Vec<crate::catalog::Chat> {
    annotate_chats(crate::catalog::load_desktop())
}

/// Legacy entry point: resumes follow the chat owner, a new Codex chat uses
/// the persisted selection.
pub fn open(kind: &str, row: Option<&crate::catalog::Chat>) -> Result<()> {
    open_for(kind, row, Account::selected())
}

/// Focus an existing session window, or launch it (or a new chat) in Kitty.
///
/// Resuming always uses the chat owner's profile, regardless of `account`.
/// A new Codex chat uses `account`; OpenCode always uses A. An unavailable
/// isolated profile is refused, and running chats are never interrupted or switched.
pub fn open_for(kind: &str, row: Option<&crate::catalog::Chat>, account: Account) -> Result<()> {
    reap_launches();
    let kind = Kind::parse(kind).ok_or_else(|| anyhow!("invalid action"))?;

    let Some(chat) = row else {
        let target = match kind {
            Kind::Codex => account,
            Kind::Opencode => Account::A,
        };
        return launch_new(kind, target);
    };
    if !chat.kind.is_empty() && chat.kind.as_str() != kind.as_str() {
        bail!("invalid action");
    }
    let target = match kind {
        Kind::Codex => chat.account,
        Kind::Opencode => Account::A,
    };
    open_chat(kind, chat, target)
}

fn open_chat(kind: Kind, chat: &crate::catalog::Chat, account: Account) -> Result<()> {
    let sid = normalize_session(kind, &chat.id)?;
    let codex_home = if kind == Kind::Codex {
        Some(require_codex_home(account)?)
    } else {
        None
    };
    if focus_existing(kind, account, &sid)? {
        return Ok(());
    }

    let mut pending = lock_pending();
    reap_locked(&mut pending);
    let now = Instant::now();
    if pending.iter().any(|item| {
        item.alive.load(Ordering::SeqCst)
            && item.kind == kind
            && item.account == account
            && item.id.as_deref() == Some(sid.as_str())
            && now.duration_since(item.started) < LAUNCH_DEDUP_WINDOW
    }) {
        bail!("Це вікно вже запускається");
    }

    let (directory, args): (PathBuf, Vec<OsString>) = match kind {
        Kind::Codex => {
            let home = codex_home
                .as_deref()
                .ok_or_else(|| anyhow!("Профіль Codex недоступний"))?;
            let candidate = Path::new(&chat.detail);
            let directory = if candidate.is_absolute() && candidate.is_dir() {
                candidate.to_path_buf()
            } else {
                env::current_dir().map_err(|err| anyhow!("current directory: {err}"))?
            };
            (
                directory,
                codex_command_args(home, account, &["resume", sid.as_str()]),
            )
        }
        Kind::Opencode => {
            let candidate = Path::new(&chat.detail);
            if !candidate.is_absolute() || !candidate.is_dir() {
                bail!("invalid directory");
            }
            (
                candidate.to_path_buf(),
                vec![OsString::from("--session"), OsString::from(sid.as_str())],
            )
        }
    };

    let kitty = ensure_tools(kind)?;
    let child = if kind == Kind::Codex {
        spawn_kitty_command(
            &kitty,
            &directory,
            "env",
            &args,
            account,
            codex_home.as_deref(),
        )?
    } else {
        spawn_kitty(&kitty, &directory, kind, account, &args, None)?
    };
    track_launch(&mut pending, child, kind, account, Some(sid));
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
    /// Spawn `codex app-server` with a child-scoped environment: explicit
    /// CODEX_HOME for the profile and API-key overrides scrubbed for B.
    fn spawn_with(codex_home: &Path, account: Account) -> Result<Self> {
        let mut cmd = Command::new("codex");
        cmd.arg("app-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        apply_profile_env(&mut cmd, account, Some(codex_home));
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

fn initialize(proc: &mut QuotaProcess, deadline: Instant) -> Result<Value> {
    request(
        proc,
        deadline,
        1,
        "initialize",
        json!({"clientInfo":{"name":"ccx","version":"0.1"}}),
    )?;
    proc.send(&json!({"jsonrpc":"2.0","method":"initialized"}))?;
    request(
        proc,
        deadline,
        3,
        "account/read",
        json!({"refreshToken":false}),
    )
}

fn read_rpc(proc: &mut QuotaProcess, deadline: Instant) -> Result<Value> {
    let account = initialize(proc, deadline)?;
    let alias = account
        .pointer("/account/email")
        .and_then(Value::as_str)
        .and_then(|s| s.split_once('@'))
        .map(|(name, _)| {
            name.chars()
                .filter(|c| c.is_alphanumeric() || "._+-".contains(*c))
                .take(48)
                .collect::<String>()
        })
        .filter(|s| !s.is_empty());
    let mut data = match request(proc, deadline, 2, "account/rateLimits/read", json!({}))
        .and_then(|result| parse_quota(&result))
    {
        Ok(q) => q,
        Err(_) if alias.is_some() => json!({"windows":[],"plan":account["account"]["planType"]}),
        Err(_) => bail!(QUOTA_ERR),
    };
    data["alias"] = json!(alias);
    Ok(data)
}

fn transfer_items(messages: Vec<crate::catalog::Message>) -> Result<(Vec<Value>, bool)> {
    let mut items = Vec::new();
    let mut left = 128_000usize;
    let mut clipped = false;
    for m in messages.into_iter().rev() {
        let kind = match m.role.as_str() {
            "user" => "input_text",
            "assistant" => "output_text",
            _ => continue,
        };
        if m.text.trim().is_empty() {
            continue;
        }
        if left == 0 || items.len() == 256 {
            clipped = true;
            break;
        }
        let mut offset = m.text.len().saturating_sub(left);
        while !m.text.is_char_boundary(offset) {
            offset += 1
        }
        clipped |= offset != 0;
        let text = &m.text[offset..];
        left -= text.len();
        items.push(json!({"type":"message","role":m.role,"content":[{"type":kind,"text":text}]}));
    }
    if items.is_empty() {
        bail!("У розмові немає доступного тексту")
    }
    items.reverse();
    Ok((items, clipped))
}

/// Start an independent destination thread without sending a model turn.
pub fn continue_on(chat: &crate::catalog::Chat, target: Account) -> Result<bool> {
    ensure_tools(Kind::Codex)?;
    let (row, clipped) = copy_chat(chat, target)?;
    open_for("codex", Some(&row), target)?;
    Ok(clipped)
}

/// Copy visible context without opening a terminal or submitting a prompt.
pub(crate) fn copy_chat(
    chat: &crate::catalog::Chat,
    target: Account,
) -> Result<(crate::catalog::Chat, bool)> {
    if chat.kind != "codex" || target == chat.account {
        bail!("Обери інший профіль Codex")
    }
    if chat.busy {
        bail!("Дочекайся завершення відповіді")
    }
    normalize_session(Kind::Codex, &chat.id)?;
    let cwd = Path::new(&chat.detail);
    if !cwd.is_absolute() || !cwd.is_dir() {
        bail!("Тека розмови недоступна")
    }
    let home = require_codex_home(target)?;
    let (items, clipped) = transfer_items(crate::catalog::messages(chat)?)?;
    let mut proc = QuotaProcess::spawn_with(&home, target)?;
    let deadline = Instant::now() + Duration::from_secs(30);
    let info = initialize(&mut proc, deadline)?;
    if info["account"].is_null() {
        bail!("Спочатку увійди в обраний профіль")
    }
    let started = request(
        &mut proc,
        deadline,
        4,
        "thread/start",
        json!({"cwd":cwd,"ephemeral":false}),
    )?;
    let id = normalize_session(
        Kind::Codex,
        started["thread"]["id"].as_str().unwrap_or_default(),
    )?;
    let name = format!(
        "↗ {} · {}",
        chat.account.label(),
        chat.title
            .chars()
            .filter(|c| !c.is_control())
            .take(90)
            .collect::<String>()
    );
    if let Err(err) = request(
        &mut proc,
        deadline,
        5,
        "thread/inject_items",
        json!({"threadId":id,"items":items}),
    ) {
        let _ = request(
            &mut proc,
            deadline,
            7,
            "thread/archive",
            json!({"threadId":id}),
        );
        return Err(err);
    }
    let _ = request(
        &mut proc,
        deadline,
        6,
        "thread/name/set",
        json!({"threadId":id,"name":name}),
    );
    drop(proc);
    let row = crate::catalog::Chat {
        id,
        account: target,
        title: name,
        kind: "codex".into(),
        detail: chat.detail.clone(),
        updated: chrono::Utc::now().timestamp(),
        model: "Codex".into(),
        ..Default::default()
    };
    Ok((row, clipped))
}

fn request(
    proc: &mut QuotaProcess,
    deadline: Instant,
    id: u64,
    method: &str,
    params: Value,
) -> Result<Value> {
    proc.send(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
    let mut buf = Vec::<u8>::new();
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
            if message["id"].as_u64() == Some(id) {
                return message
                    .get("result")
                    .cloned()
                    .ok_or_else(|| anyhow!("Codex відхилив {method}"));
            }
        }
        if buf.len() > 8 * 1024 * 1024 {
            bail!("Завелика відповідь Codex")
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

/// Read Codex rate limits through a bounded `codex app-server` JSON-RPC session
/// for profile A (existing behavior, now with an explicit A CODEX_HOME).
pub fn quota() -> Result<Value> {
    quota_for(Account::A)
}

/// Read rate limits for one profile, spawning `codex app-server` with that
/// profile's explicit CODEX_HOME. An isolated profile is refused before
/// spawning unless its directory already exists, so this never creates it.
pub fn quota_for(account: Account) -> Result<Value> {
    let home = require_codex_home(account)?;
    reap_launches();
    let mut proc = QuotaProcess::spawn_with(&home, account)?;
    let deadline = Instant::now() + Duration::from_secs(QUOTA_TIMEOUT_SECS);
    read_rpc(&mut proc, deadline)
}

/// Explicitly create the selected profile and run the official `codex login`
/// in Kitty.
pub fn login(account: Account) -> Result<()> {
    crate::accounts::login(account)
}

#[cfg(test)]
mod tests {
    #[test]
    fn handoff_keeps_only_dialogue_and_preserves_unicode_tail() {
        use crate::catalog::Message;
        let msg = |role: &str, text: &str| Message {
            role: role.into(),
            text: text.into(),
            ..Default::default()
        };
        let (items, cut) = transfer_items(vec![
            msg("system", "skip"),
            msg("user", "один"),
            msg("assistant", "два"),
        ])
        .unwrap();
        assert!(!cut);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["content"][0]["text"], "один");
        assert_eq!(items[1]["content"][0]["type"], "output_text");
        let (items, cut) =
            transfer_items(vec![msg("user", &"ї".repeat(64001)), msg("assistant", "x")]).unwrap();
        assert!(cut);
        assert_eq!(
            items[0]["content"][0]["text"].as_str().unwrap().len(),
            127998
        );
        assert!(transfer_items(vec![]).is_err());
    }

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

        let homes = Homes {
            homes: [
                Some(HomeDir::new(temp.path().join("codex-a"))),
                None,
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            opencode: temp.path().join("opencode").join("opencode.db"),
        };
        let (mut terminals, writers) = processes(proc_root, &homes).unwrap();
        terminals.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(terminals.len(), 2);
        assert_eq!(terminals[0].kind, Kind::Codex);
        assert_eq!(terminals[0].explicit.as_deref(), Some(sid));
        assert_eq!(terminals[1].kind, Kind::Opencode);
        assert_eq!(terminals[1].explicit.as_deref(), Some("ses_abc123"));
        assert!(writers.contains(&(Account::A, sid.to_string())));
        assert!(writers.contains(&(Account::A, writer_sid.to_string())));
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
        assert!(open_for("bash", None, Account::A).is_err());

        let bad_codex = Chat {
            kind: "codex".to_string(),
            id: "not-a-uuid".to_string(),
            ..Default::default()
        };
        assert!(open_for("codex", Some(&bad_codex), Account::A).is_err());
        assert!(open_for("codex", Some(&bad_codex), Account::B).is_err());

        let bad_opencode = Chat {
            kind: "opencode".to_string(),
            id: "ses_bad-id".to_string(),
            ..Default::default()
        };
        assert!(open_for("opencode", Some(&bad_opencode), Account::A).is_err());

        let mismatch = Chat {
            kind: "opencode".to_string(),
            id: "123e4567-e89b-12d3-a456-426614174000".to_string(),
            ..Default::default()
        };
        assert!(open_for("codex", Some(&mismatch), Account::A).is_err());
    }

    const SID_A: &str = "11111111-1111-4111-8111-111111111111";
    const SID_B: &str = "22222222-2222-4222-8222-222222222222";
    const SID_SHARED_A: &str = "33333333-3333-4333-8333-333333333333";
    const SID_SHARED_B: &str = "44444444-4444-4444-8444-444444444444";
    const SID_PLAIN: &str = "55555555-5555-4555-8555-555555555555";

    fn seed_codex_db(path: &Path, rows: &[(&str, &str, &str)]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        let conn = rusqlite::Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE threads (\
                id TEXT, cwd TEXT, name TEXT, agent_nickname TEXT, \
                title TEXT, archived INTEGER DEFAULT 0);",
        )
        .unwrap();
        for (id, cwd, title) in rows {
            conn.execute(
                "INSERT INTO threads (id, cwd, name, agent_nickname, title, archived) \
                 VALUES (?1, ?2, NULL, NULL, ?3, 0)",
                rusqlite::params![id, cwd, title],
            )
            .unwrap();
        }
    }

    fn fake_codex_terminal(proc_root: &Path, pid: u32, cwd: &str, resume: Option<&str>) -> Window {
        let dir = proc_root.join(pid.to_string());
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("comm"), "codex\n").unwrap();
        let cmdline = match resume {
            Some(sid) => format!("codex\0resume\0{sid}\0"),
            None => "codex\0".to_string(),
        };
        fs::write(dir.join("cmdline"), cmdline).unwrap();
        symlink("/dev/pts/1", dir.join("fd/0")).unwrap();
        symlink(cwd, dir.join("cwd")).unwrap();
        Window {
            address: format!("0x{pid}"),
            pid: Some(i64::from(pid)),
            focus: 0,
            title: String::new(),
        }
    }

    fn fixture_homes(root: &Path, with_b: bool) -> Homes {
        let a = root.join("codex-a");
        fs::create_dir_all(&a).unwrap();
        let b = with_b.then(|| {
            let b = root.join("codex-b");
            fs::create_dir_all(&b).unwrap();
            HomeDir::new(b)
        });
        Homes {
            homes: [Some(HomeDir::new(a)), b, None, None, None, None, None, None],
            opencode: root.join("opencode").join("opencode.db"),
        }
    }

    #[test]
    fn session_keys_are_account_scoped() {
        let a = SessionKey::new(Kind::Codex, Account::A, "same");
        let b = SessionKey::new(Kind::Codex, Account::B, "same");
        assert_ne!(a, b);
        // OpenCode has no profiles; it always lives under A.
        assert_eq!(
            SessionKey::new(Kind::Opencode, Account::B, "ses_1"),
            SessionKey::new(Kind::Opencode, Account::A, "ses_1")
        );
        assert_eq!(
            canonical_codex_id("123E4567-E89B-12D3-A456-426614174000"),
            "123e4567-e89b-12d3-a456-426614174000"
        );
        assert_eq!(canonical_codex_id("not-a-uuid"), "not-a-uuid");
    }

    #[test]
    fn homes_attribute_rollout_paths_to_the_right_profile() {
        let temp = tempfile::tempdir().unwrap();
        let homes = fixture_homes(temp.path(), true);
        let b_home = homes.for_account(Account::B).unwrap().path.clone();
        let a_home = homes.for_account(Account::A).unwrap().path.clone();

        assert_eq!(
            homes.account_for_path(&b_home.join("sessions/rollout.jsonl")),
            Some(Account::B)
        );
        assert_eq!(
            homes.account_for_path(&a_home.join("sessions/rollout.jsonl")),
            Some(Account::A)
        );
        assert_eq!(
            homes.account_for_path(Path::new("/elsewhere/rollout.jsonl")),
            None
        );
    }

    #[test]
    fn homes_prefer_b_when_b_is_nested_under_a() {
        let temp = tempfile::tempdir().unwrap();
        let a = HomeDir::new(temp.path().join("ccx"));
        let b = HomeDir::new(temp.path().join("ccx").join("codex-b"));
        let homes = Homes {
            homes: [Some(a), Some(b.clone()), None, None, None, None, None, None],
            opencode: temp.path().join("opencode").join("opencode.db"),
        };
        assert_eq!(
            homes.account_for_path(&b.path.join("sessions/rollout.jsonl")),
            Some(Account::B)
        );
        assert_eq!(
            homes.account_for_path(&temp.path().join("ccx").join("other")),
            Some(Account::A)
        );
    }

    #[test]
    fn unattributed_rollout_writers_keep_both_profiles_busy() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        let dir = proc_root.join("101");
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("comm"), "codex\n").unwrap();
        fs::write(dir.join("cmdline"), b"codex\0app-server\0").unwrap();
        symlink("/dev/pts/1", dir.join("fd/0")).unwrap();
        symlink(
            format!("/outside/sessions/rollout-2025-01-01-{SID_PLAIN}.jsonl"),
            dir.join("fd/7"),
        )
        .unwrap();

        let (_, writers) = processes(&proc_root, &homes).unwrap();
        assert!(writers.contains(&(Account::A, SID_PLAIN.to_string())));
        assert!(writers.contains(&(Account::B, SID_PLAIN.to_string())));
    }

    #[test]
    fn rollout_under_b_home_is_attributed_to_b() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        let b_home = homes.for_account(Account::B).unwrap().path.clone();
        let dir = proc_root.join("101");
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("comm"), "codex\n").unwrap();
        fs::write(dir.join("cmdline"), b"codex\0app-server\0").unwrap();
        symlink("/dev/pts/1", dir.join("fd/0")).unwrap();
        symlink(
            b_home
                .join("sessions")
                .join(format!("rollout-2025-01-01-{SID_PLAIN}.jsonl")),
            dir.join("fd/7"),
        )
        .unwrap();

        let (_, writers) = processes(&proc_root, &homes).unwrap();
        assert!(writers.contains(&(Account::B, SID_PLAIN.to_string())));
        assert!(!writers.contains(&(Account::A, SID_PLAIN.to_string())));
    }

    #[test]
    fn same_title_in_both_profiles_uses_explicit_resume_id() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        let db_a = homes.for_account(Account::A).unwrap().db();
        let db_b = homes.for_account(Account::B).unwrap().db();
        seed_codex_db(&db_a, &[(SID_SHARED_A, "/repo", "Shared")]);
        seed_codex_db(&db_b, &[(SID_SHARED_B, "/repo", "Shared")]);

        let mut client_a = fake_codex_terminal(&proc_root, 101, "/repo", Some(SID_SHARED_A));
        client_a.title = "Shared".to_string();
        let mut client_b = fake_codex_terminal(&proc_root, 102, "/repo", Some(SID_SHARED_B));
        client_b.title = "Shared".to_string();
        let clients = [client_a, client_b];

        let (found, _) = discover_with(&proc_root, &homes, &clients).unwrap();
        let key_a = SessionKey::new(Kind::Codex, Account::A, SID_SHARED_A);
        let key_b = SessionKey::new(Kind::Codex, Account::B, SID_SHARED_B);
        assert_eq!(found[&key_a].as_ref().unwrap().pid, Some(101));
        assert_eq!(found[&key_b].as_ref().unwrap().pid, Some(102));
        assert!(!found.contains_key(&SessionKey::new(Kind::Codex, Account::A, SID_SHARED_B)));
        assert!(!found.contains_key(&SessionKey::new(Kind::Codex, Account::B, SID_SHARED_A)));
    }

    #[test]
    fn same_title_without_explicit_id_is_left_ambiguous() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        seed_codex_db(
            &homes.for_account(Account::A).unwrap().db(),
            &[(SID_SHARED_A, "/repo", "Shared")],
        );
        seed_codex_db(
            &homes.for_account(Account::B).unwrap().db(),
            &[(SID_SHARED_B, "/repo", "Shared")],
        );

        let mut client = fake_codex_terminal(&proc_root, 101, "/repo", None);
        client.title = "Shared".to_string();

        let (found, _) = discover_with(&proc_root, &homes, &[client]).unwrap();
        assert!(found.is_empty());
    }

    #[test]
    fn unique_titles_attribute_windows_without_explicit_ids() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        seed_codex_db(
            &homes.for_account(Account::A).unwrap().db(),
            &[(SID_A, "/repo", "Alpha")],
        );
        seed_codex_db(
            &homes.for_account(Account::B).unwrap().db(),
            &[(SID_B, "/repo", "Beta")],
        );

        let mut client_a = fake_codex_terminal(&proc_root, 101, "/repo", None);
        client_a.title = "◆ Alpha | repo".to_string();
        let mut client_b = fake_codex_terminal(&proc_root, 102, "/repo", None);
        client_b.title = "Beta".to_string();
        let clients = [client_a, client_b];

        let (found, _) = discover_with(&proc_root, &homes, &clients).unwrap();
        let key_a = SessionKey::new(Kind::Codex, Account::A, SID_A);
        let key_b = SessionKey::new(Kind::Codex, Account::B, SID_B);
        assert_eq!(found[&key_a].as_ref().unwrap().pid, Some(101));
        assert_eq!(found[&key_b].as_ref().unwrap().pid, Some(102));
    }

    #[test]
    fn without_b_every_codex_terminal_matches_a() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), false);
        seed_codex_db(
            &homes.for_account(Account::A).unwrap().db(),
            &[(SID_A, "/repo", "Alpha")],
        );

        // No title match: the explicit resume id still identifies the A window.
        let client = fake_codex_terminal(&proc_root, 101, "/repo", Some(SID_A));
        let (found, _) = discover_with(&proc_root, &homes, &[client]).unwrap();
        let key_a = SessionKey::new(Kind::Codex, Account::A, SID_A);
        assert_eq!(found[&key_a].as_ref().unwrap().pid, Some(101));
        assert!(found.keys().all(|key| key.account == Account::A));
    }

    #[test]
    fn explicit_resume_id_beats_conflicting_title_account() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        seed_codex_db(
            &homes.for_account(Account::A).unwrap().db(),
            &[(SID_A, "/repo", "Alpha")],
        );
        seed_codex_db(
            &homes.for_account(Account::B).unwrap().db(),
            &[(SID_B, "/repo", "Beta")],
        );

        // The title resolves only to A, but the process was resumed with B's id.
        let mut client = fake_codex_terminal(&proc_root, 101, "/repo", Some(SID_B));
        client.title = "Alpha".to_string();

        let (found, _) = discover_with(&proc_root, &homes, &[client]).unwrap();
        let key_b = SessionKey::new(Kind::Codex, Account::B, SID_B);
        assert_eq!(found.len(), 1);
        assert_eq!(found[&key_b].as_ref().unwrap().pid, Some(101));
        assert!(!found.contains_key(&SessionKey::new(Kind::Codex, Account::A, SID_A)));
    }

    #[test]
    fn conflicting_title_is_skipped_for_multiple_windows_keeping_explicit_key() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), true);
        seed_codex_db(
            &homes.for_account(Account::A).unwrap().db(),
            &[(SID_A, "/repo", "Alpha")],
        );
        seed_codex_db(
            &homes.for_account(Account::B).unwrap().db(),
            &[(SID_B, "/repo", "Beta")],
        );

        let mut first = fake_codex_terminal(&proc_root, 101, "/repo", Some(SID_B));
        first.title = "Alpha".to_string();
        let mut second = first.clone();
        second.address = "0x999".to_string();

        let (found, _) = discover_with(&proc_root, &homes, &[first, second]).unwrap();
        let key_b = SessionKey::new(Kind::Codex, Account::B, SID_B);
        assert_eq!(found.len(), 1);
        assert!(
            found[&key_b].is_none(),
            "several windows must leave only the unresolved explicit key"
        );
        assert!(!found.contains_key(&SessionKey::new(Kind::Codex, Account::A, SID_A)));
    }

    #[test]
    fn opencode_single_window_without_title_match_falls_back_to_explicit_session() {
        let temp = tempfile::tempdir().unwrap();
        let proc_root = temp.path().join("proc");
        let homes = fixture_homes(temp.path(), false);
        let dir = proc_root.join("202");
        fs::create_dir_all(dir.join("fd")).unwrap();
        fs::write(dir.join("comm"), "opencode\n").unwrap();
        fs::write(dir.join("cmdline"), b"opencode\0--session\0ses_abc123\0").unwrap();
        symlink("/dev/pts/2", dir.join("fd/0")).unwrap();
        symlink("/repo", dir.join("cwd")).unwrap();

        let client = Window {
            address: "0x202".to_string(),
            pid: Some(202),
            focus: 0,
            title: "OC | Untitled".to_string(),
        };
        let (found, _) = discover_with(&proc_root, &homes, &[client]).unwrap();
        let key = SessionKey::new(Kind::Opencode, Account::A, "ses_abc123");
        assert_eq!(found.len(), 1);
        assert_eq!(found[&key].as_ref().unwrap().pid, Some(202));
    }

    #[test]
    fn codex_launch_args_always_set_home_and_scrub_b_overrides() {
        let a_home = Path::new("/home/tester/.codex");
        let args_a = codex_command_args(a_home, Account::A, &["resume", SID_A]);
        assert_eq!(
            args_a,
            vec![
                OsString::from("CODEX_HOME=/home/tester/.codex"),
                OsString::from("codex"),
                OsString::from("resume"),
                OsString::from(SID_A),
            ]
        );

        let b_home = Path::new("/home/tester/.local/share/ccx/codex-b");
        let args_b = codex_command_args(b_home, Account::B, &["resume", SID_B]);
        let rendered: Vec<String> = args_b
            .iter()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            rendered,
            vec![
                "-u",
                "CODEX_API_KEY",
                "-u",
                "CODEX_ACCESS_TOKEN",
                "-u",
                "OPENAI_API_KEY",
                "CODEX_HOME=/home/tester/.local/share/ccx/codex-b",
                "codex",
                "resume",
                SID_B,
            ]
        );
    }

    #[test]
    fn new_chat_args_use_the_profile_home() {
        let home = Path::new("/home/tester/.local/share/ccx/codex-b");
        let args = codex_command_args(home, Account::B, &[]);
        assert_eq!(
            args.last().unwrap(),
            &OsString::from("codex"),
            "new chat runs plain `codex` after env setup"
        );
        assert!(args.contains(&OsString::from(
            "CODEX_HOME=/home/tester/.local/share/ccx/codex-b"
        )));
        assert!(
            !args
                .iter()
                .any(|arg| matches!(arg.to_str(), Some("resume" | "login")))
        );
    }

    /// Complete child environment as key-sorted `(key, value)` pairs, where
    /// `None` is an explicit `env_remove` entry. `Command::get_envs()` returns
    /// the same entries in sorted key order, not insertion order.
    fn sorted_envs(cmd: &Command) -> Vec<(OsString, Option<OsString>)> {
        let mut envs: Vec<(OsString, Option<OsString>)> = cmd
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(OsStr::to_os_string)))
            .collect();
        envs.sort_by(|left, right| left.0.cmp(&right.0));
        envs
    }

    fn sorted_pairs(
        mut pairs: Vec<(OsString, Option<OsString>)>,
    ) -> Vec<(OsString, Option<OsString>)> {
        pairs.sort_by(|left, right| left.0.cmp(&right.0));
        pairs
    }

    #[test]
    fn profile_env_is_child_scoped_and_never_mutates_parent() {
        let home = Path::new("/tmp/ccx-b");
        let mut cmd = Command::new("/bin/true");
        apply_profile_env(&mut cmd, Account::B, Some(home));
        let expected_b = sorted_pairs(vec![
            (OsString::from("CODEX_API_KEY"), None),
            (OsString::from("CODEX_ACCESS_TOKEN"), None),
            (OsString::from("OPENAI_API_KEY"), None),
            (
                OsString::from("CODEX_HOME"),
                Some(home.as_os_str().to_os_string()),
            ),
        ]);
        assert_eq!(sorted_envs(&cmd), expected_b);

        let mut cmd_a = Command::new("/bin/true");
        apply_profile_env(&mut cmd_a, Account::A, Some(Path::new("/tmp/ccx-a")));
        let expected_a = sorted_pairs(vec![(
            OsString::from("CODEX_HOME"),
            Some(OsString::from("/tmp/ccx-a")),
        )]);
        assert_eq!(sorted_envs(&cmd_a), expected_a);

        // Only Command builders were touched, never std::env in this process.
        assert_eq!(env::var_os("CODEX_HOME_TEST_SENTINEL"), None);
    }
}
