//! HTTP boundary for the optional private mobile client. Only registered peers
//! on the pinned Tailscale interface pass the gate, including for static assets.
use crate::{accounts::Account, catalog::Chat, delivery, home, mobiledata};
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    body::Bytes,
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use serde_json::{Value as V, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Mutex, time::timeout};

const PORT: u16 = 8781;
fn config() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("ccx-mobile")
}
fn file_json(name: &str) -> Result<V> {
    Ok(serde_json::from_slice(&std::fs::read(
        config().join(name),
    )?)?)
}
async fn status() -> Result<V> {
    let result = timeout(
        Duration::from_secs(6),
        tokio::process::Command::new("tailscale")
            .args(["status", "--json"])
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    ensure!(result.status.success(), "Tailscale unavailable");
    Ok(serde_json::from_slice(&result.stdout)?)
}
fn address(pc: &V) -> Result<Ipv4Addr> {
    let ip = pc["ip"]
        .as_str()
        .context("Missing Tailscale IP")?
        .parse::<Ipv4Addr>()?;
    ensure!(
        u32::from(ip) >> 22 == u32::from(Ipv4Addr::new(100, 64, 0, 0)) >> 22,
        "Invalid Tailscale address"
    );
    Ok(ip)
}
fn permitted(pc: &V, phones: &V, state: &V) -> Result<HashSet<Ipv4Addr>> {
    let local = address(pc)?;
    let Some(user) = pc["user"].as_u64().filter(|n| *n > 0) else {
        anyhow::bail!("missing owner")
    };
    let id = pc["id"]
        .as_str()
        .filter(|x| !x.is_empty())
        .context("missing computer ID")?;
    ensure!(
        state["BackendState"] == "Running"
            && state["Self"]["ID"] == id
            && state["Self"]["UserID"] == user
            && state["TailscaleIPs"]
                .as_array()
                .is_some_and(|v| v.contains(&pc["ip"])),
        "Tailscale identity mismatch"
    );
    ensure!(
        phones["user"] == user && phones["self"] == id,
        "device pairing mismatch"
    );
    let legacy = vec![phones["id"].clone()];
    let ids = match phones.get("ids") {
        None => &legacy,
        Some(x) => x.as_array().context("bad allowlist")?,
    };
    ensure!(
        !ids.is_empty()
            && ids
                .iter()
                .all(|i| i.as_str().is_some_and(|s| !s.is_empty())),
        "empty device list"
    );
    let mut result = HashSet::from([local]);
    for peer in state["Peer"]
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
    {
        if peer["UserID"] == user
            && ids.contains(&peer["ID"])
            && peer["Expired"] != true
            && peer["OS"]
                .as_str()
                .is_some_and(|s| s.eq_ignore_ascii_case("ios"))
        {
            for ip in peer["TailscaleIPs"].as_array().into_iter().flatten() {
                if let Some(ip) = ip.as_str().and_then(|s| s.parse::<Ipv4Addr>().ok()) {
                    result.insert(ip);
                }
            }
        }
    }
    Ok(result)
}
struct Access {
    pc: V,
    host: String,
    peers: HashSet<Ipv4Addr>,
    updated: Option<Instant>,
}
impl Access {
    async fn check(&mut self, addr: SocketAddr, method: &Method, h: &HeaderMap) -> Result<()> {
        ensure!(
            h.get("host").is_some_and(|x| x == self.host.as_str()),
            "host"
        );
        let origin = format!("http://{}", self.host);
        ensure!(
            (method == Method::GET && !h.contains_key("origin"))
                || h.get("origin").is_some_and(|v| v == origin.as_str()),
            "origin"
        );
        ensure!(
            h.get("sec-fetch-site").is_none_or(|v| v != "cross-site"),
            "cross-site"
        );
        if self
            .updated
            .is_none_or(|v| v.elapsed() > Duration::from_secs(2))
        {
            self.peers.clear();
            self.updated = Some(Instant::now());
            self.peers = permitted(&self.pc, &file_json("iphone.json")?, &status().await?)?;
        }
        ensure!(
            matches!(addr.ip(),std::net::IpAddr::V4(ip) if self.peers.contains(&ip)),
            "device"
        );
        Ok(())
    }
}
type ChatKey = (String, Account, String);
#[derive(Default)]
struct Requests {
    seen: HashMap<(Account, String), (Instant, Option<V>)>,
    sending: HashSet<ChatKey>,
    pending: HashMap<ChatKey, (Instant, Chat)>,
}
type Shared = Arc<Server>;
struct Server {
    live: Arc<crate::live::Live>,
    access: Mutex<Access>,
    requests: Mutex<Requests>,
    rows: Mutex<Option<(Instant, Vec<Chat>)>>,
}
impl Server {
    async fn catalog(&self) -> Result<Vec<Chat>> {
        let mut cache = self.rows.lock().await;
        if cache
            .as_ref()
            .is_none_or(|(t, _)| t.elapsed() > Duration::from_secs(2))
        {
            let (rows, active) = tokio::join!(
                tokio::task::spawn_blocking(crate::session::desktop_chats),
                crate::live::active_sessions(&self.live)
            );
            let mut rows = rows?;
            if let Some(active) = active {
                for row in rows.iter_mut().filter(|r| r.kind == "opencode") {
                    let running = active.contains(&row.id);
                    row.busy = running || (!row.child && row.busy);
                }
            }
            *cache = Some((Instant::now(), rows));
        }
        let mut rows = cache.as_ref().unwrap().1.clone();
        let mut lock = self.requests.lock().await;
        lock.pending.retain(|(kind, account, id), (t, _)| {
            t.elapsed().as_secs() < 45
                && !rows
                    .iter()
                    .any(|r| r.kind == *kind && r.account == *account && r.id == *id)
        });
        for (_, c) in lock.pending.values() {
            rows.insert(0, c.clone());
        }
        Ok(rows)
    }
}
fn asset(path: &str) -> Option<Response> {
    let path = match path {
        "/" => "/index.html",
        "/apple-touch-icon.png" => "/icon.png",
        other => other,
    };
    macro_rules! include_files {($($name:literal => $mime:literal),*)=>{match path{
  $(concat!("/",$name)=>Some(([(header::CONTENT_TYPE,$mime)],include_bytes!(concat!("../web/",$name)).as_slice()).into_response()),)*
  _=>None
 }}}
    include_files!("index.html"=>"text/html; charset=utf-8","app.js"=>"text/javascript","style.css"=>"text/css","content.js"=>"text/javascript","clock.js"=>"text/javascript","windowing.js"=>"text/javascript","markdown.js"=>"text/javascript","icon.png"=>"image/png","tiles.png"=>"image/png","dusk.png"=>"image/png","ember.png"=>"image/png","frost.png"=>"image/png","app.webmanifest"=>"application/manifest+json")
}
fn folder(name: &str, rows: &[Chat]) -> Option<String> {
    let home = home();
    let path = if name == "~" {
        home
    } else if let Some(rest) = name.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(name)
    };
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
        || !path.is_dir()
    {
        return None;
    }
    if name != "~"
        && !rows
            .iter()
            .any(|r| !mobiledata::is_child(r) && Path::new(&r.detail) == path)
    {
        return None;
    }
    path.to_str().map(str::to_owned)
}
fn valid(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
type Api = Result<V, StatusCode>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const BUSY: StatusCode = StatusCode::CONFLICT;
const DOWN: StatusCode = StatusCode::SERVICE_UNAVAILABLE;

fn visible_accounts() -> Vec<Account> {
    Account::ALL
        .into_iter()
        .filter(|a| a.available() && !a.detached())
        .collect()
}

fn parse_account(field: &V, accounts: &[Account]) -> Result<Account, StatusCode> {
    let label = field.as_str().ok_or(BAD)?;
    let account = Account::parse(label)
        .filter(|a| a.label() == label)
        .ok_or(BAD)?;
    accounts
        .contains(&account)
        .then_some(account)
        .ok_or(StatusCode::GONE)
}

async fn api(s: Shared, path: &str, mut body: V) -> Api {
    if !body.is_object() {
        return Err(BAD);
    }
    let accounts = visible_accounts();
    if path == "/api/accounts" {
        let selected = Account::selected();
        let default = accounts
            .iter()
            .find(|&&a| a == selected)
            .or_else(|| accounts.first());
        return Ok(
            json!({"selected":default.map(|a|a.label()),"accounts":accounts.iter().map(|a|a.label()).collect::<Vec<_>>()}),
        );
    }
    if path == "/api/quota" {
        let account = parse_account(&body["account"], &accounts)?;
        return tokio::task::spawn_blocking(move || crate::session::quota_for(account))
            .await
            .map_err(|_| DOWN)?
            .map(|q| json!({"plan":q["plan"],"windows":q["windows"]}))
            .map_err(|_| DOWN);
    }
    // Enforce detachments even for pending threads and cached catalogs.
    let mut rows = s.catalog().await.map_err(|_| DOWN)?;
    rows.retain(|r| r.kind != "codex" || accounts.contains(&r.account));
    if path == "/api/chats" {
        // Unversioned clients did not carry an owner on subsequent requests.
        if body["profiles"] != true {
            rows.retain(|r| r.kind != "codex" || r.account == Account::A);
        }
        return tokio::task::spawn_blocking(move || mobiledata::listing(&rows))
            .await
            .map_err(|_| DOWN)?
            .map_err(|_| DOWN);
    }
    let kind = body["kind"]
        .as_str()
        .filter(|s| matches!(*s, "codex" | "opencode"))
        .ok_or(BAD)?
        .to_owned();
    let creating = path == "/api/create";
    let copying = path == "/api/copy";
    let account = if kind == "codex" {
        parse_account(body.get("account").unwrap_or(&json!("A")), &accounts)?
    } else {
        Account::A
    };
    let target = if copying {
        let target = parse_account(&body["target"], &accounts)?;
        if target == account || kind != "codex" || body.get("text").is_some() {
            return Err(BAD);
        }
        Some(target)
    } else {
        None
    };
    let id = body["id"].as_str().unwrap_or_default().to_owned();
    let mut row = if creating {
        if body.get("id").is_some() {
            return Err(BAD);
        }
        Chat {
            kind: kind.clone(),
            account,
            detail: folder(body["folder"].as_str().ok_or(BAD)?, &rows).ok_or(BAD)?,
            ..Chat::default()
        }
    } else {
        if !valid(&id) {
            return Err(BAD);
        }
        rows.iter()
            .find(|c| {
                !mobiledata::is_child(c) && c.kind == kind && c.account == account && c.id == id
            })
            .cloned()
            .ok_or(StatusCode::NOT_FOUND)?
    };
    if matches!(path, "/api/messages" | "/api/work") {
        let work = path == "/api/work";
        let before = body
            .get("before")
            .map_or(Some(i64::MAX), V::as_i64)
            .ok_or(BAD)?;
        let since = body.get("since").map_or(Some(0), V::as_i64).ok_or(BAD)?;
        if since < 0
            || since >= before
            || body
                .get("owner")
                .is_some_and(|v| v.as_str().is_none_or(|s| s.len() > 160))
            || body
                .get("limit")
                .is_some_and(|v| v.as_u64().is_none_or(|n| !(1..=240).contains(&n)))
        {
            return Err(BAD);
        }
        // Only trust the local OpenCode service for live metadata.
        for k in ["stream", "active", "wait"] {
            body.as_object_mut().unwrap().remove(k);
        }
        if !work && kind == "opencode" && before == i64::MAX {
            s.live.watch(&id).await;
            let snapshot = s.live.snapshot(&id).await;
            for k in ["stream", "active", "wait"] {
                body[k] = snapshot[k].clone();
            }
        }
        return tokio::task::spawn_blocking(move || {
            if work {
                mobiledata::work(&row, &body, &rows)
            } else {
                mobiledata::history(&row, &body, &rows)
            }
        })
        .await
        .map_err(|_| DOWN)?
        .map_err(|_| DOWN);
    }
    let stop = path == "/api/interrupt";
    if !creating && !copying && !stop && path != "/api/send" {
        return Err(StatusCode::NOT_FOUND);
    }
    let nonce = body["nonce"]
        .as_str()
        .filter(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|x| x.is_ascii_hexdigit() && !x.is_ascii_uppercase())
        })
        .ok_or(BAD)?
        .to_owned();
    let nonce = (account, nonce);
    let text = body["text"].as_str().unwrap_or_default().to_owned();
    if !copying
        && (!stop || body.get("text").is_some())
        && (text.trim().is_empty() || text.chars().count() > 16000)
    {
        return Err(BAD);
    }
    let expected = body["expected"].as_str().unwrap_or_default().to_owned();
    if stop && (!valid(&expected) || expected.len() > 128) {
        return Err(BAD);
    }
    let key = (kind.clone(), account, id.clone());
    {
        let mut req = s.requests.lock().await;
        req.seen.retain(|_, (t, _)| t.elapsed().as_secs() < 3600);
        if let Some((_, v)) = req.seen.get(&nonce) {
            return v
                .clone()
                .filter(|v| {
                    (creating || copying)
                        && v["kind"] == kind
                        && v["account"] == target.unwrap_or(account).label()
                })
                .ok_or(BUSY);
        }
        if (kind == "codex" && row.busy && !stop) || !req.sending.insert(key.clone()) {
            return Err(BUSY);
        }
        req.seen.insert(nonce.clone(), (Instant::now(), None));
    }
    if kind == "opencode" && !creating {
        s.live.watch(&id).await;
    }
    // Retain deduplication and release the session even if the browser disconnects.
    tokio::spawn(async move {
        let result = tokio::task::spawn_blocking(move || -> Result<_> {
            if let Some(dest) = target {
                if dest.detached() || account.detached() {
                    anyhow::bail!("Profile unavailable")
                }
                let (copy, clipped) = crate::session::copy_chat(&row, dest)?;
                let list = mobiledata::listing(std::slice::from_ref(&copy))?;
                let mut response = list[0].clone();
                response["clipped"] = json!(clipped);
                return Ok((response, Some(copy)));
            }
            if stop {
                let interrupted = delivery::interrupt(
                    account,
                    &kind,
                    &id,
                    &expected,
                    (!text.is_empty()).then_some(text.as_str()),
                )?;
                return Ok((json!({"ok":true,"interrupted":interrupted}), None));
            }
            if !text.is_empty() {
                let sid = delivery::send(
                    account,
                    &kind,
                    (!creating).then_some(id.as_str()),
                    &text,
                    creating.then_some(row.detail.as_str()),
                )?;
                if creating {
                    row.id = sid;
                    row.model = if kind == "opencode" {
                        "deepseek-v4.1-flash"
                    } else {
                        "Codex"
                    }
                    .into();
                    row.title = text
                        .trim()
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .take(100)
                        .collect();
                    row.updated = chrono::Utc::now().timestamp();
                    row.busy = true;
                    let value = json!({
                        "kind": kind, "id": row.id, "title": row.title, "account": account.label(),
                        "model": row.model, "updated": row.updated, "folder": body["folder"],
                        "status": "busy"
                    });
                    return Ok((value, Some(row)));
                }
            }
            Ok((json!({"ok": true}), None))
        })
        .await;
        if key.0 == "opencode" {
            if let Ok(Ok((_, Some(chat)))) = &result {
                s.live.watch(&chat.id).await;
            }
            s.live.invalidate();
        }
        *s.rows.lock().await = None;
        let mut req = s.requests.lock().await;
        req.sending.remove(&key);
        let (value, new) = result.map_err(|_| DOWN)?.map_err(|_| BUSY)?;
        if let Some(chat) = new {
            req.pending.insert(
                (chat.kind.clone(), chat.account, chat.id.clone()),
                (Instant::now(), chat),
            );
            req.seen
                .insert(nonce, (Instant::now(), Some(value.clone())));
        }
        Ok(value)
    })
    .await
    .map_err(|_| DOWN)?
}
async fn handler(
    State(s): State<Shared>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    h: HeaderMap,
    b: Bytes,
) -> Response {
    let denied = s
        .access
        .lock()
        .await
        .check(addr, &method, &h)
        .await
        .is_err();
    let mut response = if denied {
        StatusCode::FORBIDDEN.into_response()
    } else if method == Method::GET {
        asset(uri.path()).unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
    } else if method != Method::POST
        || h.get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            != Some("application/json")
    {
        BAD.into_response()
    } else {
        let body = serde_json::from_slice(&b).unwrap_or_default();
        match api(s, uri.path(), body).await {
            Ok(value) if matches!(uri.path(), "/api/chats" | "/api/messages" | "/api/work") => {
                let bytes = serde_json::to_vec(&value).expect("JSON value");
                let digest = format!("{:x}", Sha256::digest(&bytes));
                let mut res = if h.get("x-ccx-version").is_some_and(|v| v == digest.as_str()) {
                    StatusCode::NO_CONTENT.into_response()
                } else {
                    ([(header::CONTENT_TYPE, "application/json")], bytes).into_response()
                };
                res.headers_mut()
                    .insert("x-ccx-version", digest.parse().expect("hex digest"));
                res
            }
            Ok(value) => axum::Json(value).into_response(),
            Err(code) => {
                let message = if code == StatusCode::GONE {
                    "Профіль недоступний. Онови список акаунтів Codex."
                } else if code == BUSY {
                    "Перевір стан чату перед повторною спробою."
                } else {
                    "Запит недоступний."
                };
                (code, axum::Json(json!({"message":message}))).into_response()
            }
        }
    };
    let headers = response.headers_mut();
    for (k, v) in [
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        (
            "content-security-policy",
            "default-src 'self'; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; style-src 'self' 'unsafe-inline'",
        ),
    ] {
        headers.insert(k, v.parse().unwrap());
    }
    headers.insert(
        "x-ccx-time",
        chrono::Utc::now()
            .timestamp_millis()
            .to_string()
            .parse()
            .unwrap(),
    );
    response
}
pub async fn serve() -> Result<()> {
    let pc = file_json("computer.json")?;
    let ip = address(&pc)?;
    let peers = permitted(&pc, &file_json("iphone.json")?, &status().await?)?;
    let socket = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    socket.bind_device(Some(b"tailscale0"))?;
    let addr = SocketAddr::new(ip.into(), PORT);
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(64)?;
    socket.set_nonblocking(true)?;
    let state = Arc::new(Server {
        live: Arc::default(),
        access: Mutex::new(Access {
            pc,
            host: addr.to_string(),
            peers,
            updated: Some(Instant::now()),
        }),
        requests: Mutex::default(),
        rows: Mutex::default(),
    });
    let app = Router::new()
        .fallback(handler)
        .layer(DefaultBodyLimit::max(80000))
        .with_state(state);
    axum::serve(
        tokio::net::TcpListener::from_std(socket.into())?,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_visible_canonical_profile_labels_are_accepted() {
        let accounts = [Account::B];
        assert_eq!(parse_account(&json!("B"), &accounts), Ok(Account::B));
        assert_eq!(parse_account(&json!("A"), &accounts), Err(StatusCode::GONE));
        for bad in [json!("b"), json!("../B"), json!(""), json!(null), json!(1)] {
            assert_eq!(parse_account(&bad, &accounts), Err(BAD));
        }
    }

    #[test]
    fn access_requires_matching_pins() {
        let pc = json!({"user":1,"id":"pc","ip":"100.64.0.1"});
        let mut phones = json!({"user":1,"self":"pc","ids":["allowed"]});
        let mut state = json!({"BackendState":"Running","Self":{"ID":"pc","UserID":1},"TailscaleIPs":["100.64.0.1"],"Peer":{"test":{"UserID":1,"ID":"allowed","OS":"ios","TailscaleIPs":["100.64.0.2"]}}});
        assert_eq!(permitted(&pc, &phones, &state).unwrap().len(), 2);
        state["Peer"]["test"]["Expired"] = json!(true);
        assert_eq!(permitted(&pc, &phones, &state).unwrap().len(), 1);
        phones["ids"] = json!([]);
        assert!(permitted(&pc, &phones, &state).is_err());
    }
    #[test]
    fn no_path_escape() {
        assert!(asset("/../Cargo.toml").is_none());
        assert!(folder("~/../", &[]).is_none());
        assert!(asset("/").is_some())
    }
}

#[cfg(test)]
mod http_tests {
    use super::*;

    fn server() -> Shared {
        let rows = vec![
            Chat {
                kind: "codex".into(),
                id: "root".into(),
                ..Default::default()
            },
            Chat {
                kind: "opencode".into(),
                id: "child".into(),
                child: true,
                ..Default::default()
            },
        ];
        Arc::new(Server {
            live: Arc::default(),
            access: Mutex::new(Access {
                pc: V::Null,
                host: "100.64.0.1:8781".into(),
                peers: HashSet::from([Ipv4Addr::new(100, 64, 0, 2)]),
                updated: Some(Instant::now()),
            }),
            requests: Mutex::default(),
            rows: Mutex::new(Some((Instant::now(), rows))),
        })
    }

    #[tokio::test]
    async fn list_is_pinned_and_versioned() {
        let s = server();
        let mut h = HeaderMap::new();
        h.insert("host", "100.64.0.1:8781".parse().unwrap());
        h.insert("origin", "http://100.64.0.1:8781".parse().unwrap());
        h.insert("content-type", "application/json".parse().unwrap());
        let send = |peer: &str, headers| {
            handler(
                State(s.clone()),
                ConnectInfo(peer.parse().unwrap()),
                Method::POST,
                "/api/chats".parse().unwrap(),
                headers,
                Bytes::from_static(b"{}"),
            )
        };
        let peer = "100.64.0.2:10000";
        let response = send(peer, h.clone()).await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(response.headers()["cache-control"], "no-store");
        h.insert("x-ccx-version", response.headers()["x-ccx-version"].clone());
        let bytes = axum::body::to_bytes(response.into_body(), 8192)
            .await
            .unwrap();
        let rows: V = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(rows.as_array().unwrap().len(), 1);
        assert_eq!(rows[0]["id"], "root");
        assert_eq!(send(peer, h.clone()).await.status(), StatusCode::NO_CONTENT);
        assert_eq!(
            send("100.64.0.3:10000", h.clone()).await.status(),
            StatusCode::FORBIDDEN
        );
        h.insert("origin", "https://example.invalid".parse().unwrap());
        assert_eq!(send(peer, h).await.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn reject_writes_to_hidden_or_unknown_sessions() {
        let s = server();
        for id in ["child", "missing"] {
            let result = api(s.clone(), "/api/send", json!({"id":id,"kind":"opencode"})).await;
            assert_eq!(result, Err(StatusCode::NOT_FOUND));
        }
        assert!(s.requests.lock().await.sending.is_empty());
    }
}
