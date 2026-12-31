mod orbit;
use crate::{
    accounts::Account, art::*, catalog::Chat, planner::Planner, session, settings::Settings,
};
use chrono::{Local, TimeZone};
use crossterm::event::{
    KeyCode as K, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, Clear},
};
use serde_json::{Value, json};
use std::{
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
const ACTIONS: [&str; 4] = [
    "Відкрити розмову",
    "Новий Codex",
    "Новий OpenCode",
    "Ліміти",
];
pub(crate) fn account_index(account: Account) -> usize {
    account.index()
}
fn account_color(account: Account) -> Color {
    [
        CYAN,
        ROSE,
        PURPLE,
        Color::Rgb(125, 240, 193),
        Color::Rgb(255, 182, 110),
        Color::Rgb(145, 174, 255),
        Color::Rgb(244, 142, 206),
        Color::Rgb(199, 229, 133),
    ][account.index()]
}
#[derive(Debug, Clone, Default)]
pub(crate) struct QuotaSlot {
    pub(crate) value: Option<Value>,
    pub(crate) error: Option<String>,
    pub(crate) loaded: bool,
}
pub(crate) fn quota_plan(quota: &Value) -> &str {
    quota
        .get("plan")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("—")
}
pub(crate) fn quota_left(window: &Value) -> Option<f64> {
    window
        .get("used")
        .and_then(Value::as_f64)
        .map(|used| (100. - used.clamp(0., 100.)).clamp(0., 100.))
}
pub(crate) fn quota_label(window: &Value, i: usize) -> &str {
    window
        .get("label")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(match i {
            0 => "5 год",
            1 => "7 днів",
            _ => "—",
        })
}
pub(crate) fn quota_reset(window: &Value) -> &str {
    window
        .get("reset")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("—")
}
pub(crate) fn quota_missing(account: Account, slot: &QuotaSlot) -> String {
    if let Some(error) = &slot.error {
        format!("Помилка: {error}")
    } else if !slot.loaded {
        "Завантаження…".into()
    } else if account == Account::B {
        "Немає даних — L: увійти в Codex B".into()
    } else {
        "Немає даних".into()
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    Search,
    Menu,
    Help,
    Quota,
}
enum Update {
    Catalog(Vec<Chat>),
    Quota(Account, Result<Value, String>),
    Login(Result<(), String>),
    Launch(Result<(), String>),
    Transfer(Result<bool, String>),
}

pub struct App {
    nav: orbit::Nav,
    clock: f64,
    hit: f64,
    mode: Mode,
    tab: usize,
    idx: usize,
    menu: usize,
    filter: String,
    rows: Vec<Chat>,

    visible: Vec<usize>,
    frozen: Option<Chat>,
    prefs: Settings,
    planner: Planner,
    quotas: [QuotaSlot; 8],
    ready: [bool; 8],
    account: Account,
    removed: [bool; 8],
    confirm_remove: Option<Account>,
    add_hit: Rect,
    account_hits: [Rect; 8],
    notice: Option<(Instant, String)>,
    send: Sender<Update>,
    recv: Receiver<Update>,
    refresh: Option<Instant>,
    limits: Option<Instant>,
    catalog_inflight: bool,
    quota_inflight: [bool; 8],
    login_inflight: bool,
    launching: bool,
    page: usize,
    select_fn: fn(Account) -> anyhow::Result<()>,
    open_fn: fn(&str, Option<&Chat>, Account) -> anyhow::Result<()>,
    login_fn: fn(Account) -> anyhow::Result<()>,
    available_fn: fn(Account) -> bool,
    load_catalog: fn() -> Vec<Chat>,
    load_quota: fn(Account) -> anyhow::Result<Value>,
    #[cfg(test)]
    _last_launch: Option<(String, Option<Chat>, Account)>,
}
fn txt(f: &mut Frame<'_>, x: u16, y: u16, len: u16, s: &str, color: Color) {
    if len == 0 || x >= f.area().width || y >= f.area().height {
        return;
    }
    let clean = s.replace(char::is_control, " ");
    f.buffer_mut()
        .set_stringn(x, y, clean, usize::from(len), Style::default().fg(color));
}
fn width(s: &str) -> u16 {
    unicode_width::UnicodeWidthStr::width(s).min(65535) as u16
}
fn sources(rows: &[Chat]) -> Vec<String> {
    let mut kinds: Vec<String> = rows
        .iter()
        .filter(|c| {
            !c.child
                && !c.kind.is_empty()
                && !matches!(c.kind.as_str(), "codex" | "opencode" | "Усі")
        })
        .map(|c| c.kind.clone())
        .collect();
    kinds.sort();
    kinds.dedup();
    let mut tabs = vec!["Усі".into(), "codex".into(), "opencode".into()];
    tabs.extend(kinds);
    tabs
}
fn restore_source(old: &[Chat], tab: usize, rows: &[Chat]) -> usize {
    sources(old)
        .get(tab)
        .and_then(|name| sources(rows).iter().position(|s| s == name))
        .unwrap_or(0)
}
fn visible(rows: &[Chat], tab: usize, filter: &str) -> Vec<usize> {
    let source = if tab >= 3 {
        sources(rows).get(tab).cloned()
    } else {
        None
    };
    let lower = filter.to_lowercase();
    rows.iter()
        .enumerate()
        .filter_map(|(i, c)| {
            if c.child {
                return None;
            }
            match tab {
                0 => {}
                1 if c.kind != "codex" => return None,
                2 if c.kind != "opencode" => return None,
                3.. if source.as_deref() != Some(c.kind.as_str()) => return None,
                _ => {}
            }
            if !lower.is_empty() {
                let fields = format!(
                    "{} {} {} {} {}",
                    c.title, c.detail, c.model, c.extra, c.kind
                )
                .to_lowercase();
                if !lower.split_whitespace().all(|s| fields.contains(s)) {
                    return None;
                }
            }
            Some(i)
        })
        .collect()
}
fn keymap(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    "йцукенгшщзхїфівапролджєячсмитьбю"
        .chars()
        .position(|ch| ch == c)
        .and_then(|i| "qwertyuiop[]asdfghjkl;'zxcvbnm,.".chars().nth(i))
        .unwrap_or(c)
}
fn move_index(i: usize, delta: isize, len: usize) -> usize {
    (i as isize + delta).rem_euclid(len.max(1) as isize) as usize
}
impl App {
    pub fn new(flag: &str) -> Self {
        let mut app = Self::with_state(flag, Planner::new(), Settings::new());
        app.account = Account::selected();
        app.refresh_ready();
        app
    }
    fn refresh_ready(&mut self) {
        let available = self.available_fn;
        self.removed = Account::ALL.map(Account::detached);
        self.ready = Account::ALL.map(|a| !self.removed[a.index()] && available(a));
        if self.removed[self.account.index()]
            && let Some(a) = Account::ALL.into_iter().find(|a| self.ready[a.index()])
        {
            self.account = a;
        }
    }
    fn with_state(flag: &str, planner: Planner, prefs: Settings) -> Self {
        let flag = match flag {
            "settings" => "--settings",
            _ => flag,
        };
        let (send, recv) = mpsc::channel();
        let now = Instant::now();
        Self {
            nav: orbit::Nav::new(flag),
            clock: 0.,
            hit: -10.,
            mode: Mode::List,
            tab: 0,
            idx: 0,
            menu: 0,
            filter: String::new(),
            rows: vec![],

            visible: vec![],
            frozen: None,
            prefs,
            planner,
            quotas: Default::default(),
            ready: Account::ALL.map(|a| a == Account::A),
            account: Account::A,
            removed: [false; 8],
            confirm_remove: None,
            add_hit: Rect::default(),
            account_hits: [Rect::default(); 8],
            notice: None,
            send,
            recv,
            refresh: Some(now),
            limits: Some(now),
            catalog_inflight: false,
            quota_inflight: [false; 8],
            login_inflight: false,
            launching: false,
            page: 10,
            select_fn: |account| account.select(),
            open_fn: |kind, row, account| session::open_for(kind, row, account),
            login_fn: session::login,
            available_fn: |account| account.available(),
            load_catalog: session::desktop_chats,
            load_quota: session::quota_for,
            #[cfg(test)]
            _last_launch: None,
        }
    }
    fn quota_slot(&self, account: Account) -> &QuotaSlot {
        &self.quotas[account_index(account)]
    }
    fn quota_busy(&self) -> bool {
        self.quota_inflight.iter().any(|&busy| busy)
    }
    fn account_ready(&self, account: Account) -> bool {
        self.ready[account_index(account)]
    }
    fn select_account(&mut self, target: Account) {
        if target == self.account {
            return;
        }
        match (self.select_fn)(target) {
            Ok(()) => {
                self.account = target;
                if !self.account_ready(target) {
                    self.tell("Профіль ще не готовий — вхід: P → L");
                }
            }
            Err(e) => self.tell(&format!("Не вдалося обрати Codex {}: {e}", target.label())),
        }
    }
    fn profiles(&self) -> impl Iterator<Item = Account> + '_ {
        Account::ALL.into_iter().filter(|&a| {
            !self.removed[a.index()]
                && (a.index() < 2 || self.account_ready(a) || self.account == a)
        })
    }
    fn pair(&self) -> [Account; 2] {
        let i = self.account.index() & !1;
        [Account::ALL[i], Account::ALL[i + 1]]
    }
    fn toggle_account(&mut self) {
        let next = self
            .profiles()
            .find(|a| a.index() > self.account.index())
            .or_else(|| self.profiles().next())
            .unwrap_or(self.account);
        self.select_account(next)
    }
    fn request_remove(&mut self, a: Account) {
        if !self.account_ready(a) || self.launching || self.login_inflight {
            self.tell("Профіль недоступний");
            return;
        }
        if self.ready.iter().filter(|&&r| r).count() < 2 {
            self.tell("Спочатку додай інший акаунт");
            return;
        }
        self.confirm_remove = Some(a);
    }
    fn remove_from_list(&mut self, a: Account) -> anyhow::Result<()> {
        let next = Account::ALL
            .into_iter()
            .find(|&b| b != a && self.account_ready(b))
            .ok_or_else(|| anyhow::anyhow!("Залиш один акаунт"))?;
        if self.account == a {
            (self.select_fn)(next)?;
            self.account = next;
        }
        a.set_detached(true)?;
        self.ready[a.index()] = false;
        self.removed[a.index()] = true;
        self.quotas[a.index()] = Default::default();
        self.rows.retain(|r| r.kind != "codex" || r.account != a);
        self.frozen = None;
        self.refilter();
        self.mode = Mode::List;
        self.tell("Прибрано з CCX  ·  U повернути");
        Ok(())
    }
    fn restore_profile(&mut self) {
        let Some(a) = Account::ALL.into_iter().find(|a| self.removed[a.index()]) else {
            self.tell("Немає прибраних профілів");
            return;
        };
        if a.set_detached(false).is_err() {
            self.tell("Не вдалося повернути профіль");
            return;
        }
        self.refresh_ready();
        self.select_account(a);
        self.refresh = Some(Instant::now());
        self.limits = Some(Instant::now());
    }
    fn add_profile(&mut self) {
        let next = Account::ALL
            .into_iter()
            .skip(1)
            .find(|a| !self.removed[a.index()] && !self.account_ready(*a));
        if let Some(a) = next {
            self.login_profile(a)
        } else if self.removed.contains(&true) {
            self.tell("Немає вільних слотів · U повернути профіль")
        } else {
            self.tell("Усі 8 профілів додано")
        }
    }
    fn opt(&self, k: &str) -> bool {
        self.prefs.get()[k].as_bool().unwrap_or(true)
    }
    fn selected(&self) -> Option<&Chat> {
        self.visible.get(self.idx).map(|&i| &self.rows[i])
    }
    fn refilter(&mut self) {
        self.visible = visible(&self.rows, self.tab, &self.filter);
        self.idx = self.idx.min(self.visible.len().saturating_sub(1));
    }
    fn tell(&mut self, msg: &str) {
        self.notice = Some((Instant::now(), msg.into()))
    }
    pub fn tick(&mut self) {
        self.planner.tick();
        let now = Instant::now();
        while let Ok(event) = self.recv.try_recv() {
            match event {
                Update::Catalog(rows) => {
                    self.catalog_inflight = false;
                    let selected = self
                        .selected()
                        .map(|r| (r.account, r.kind.clone(), r.id.clone()));
                    let tab = restore_source(&self.rows, self.tab, &rows);
                    self.refresh_ready();
                    self.rows = rows
                        .into_iter()
                        .filter(|r| r.kind != "codex" || !self.removed[r.account.index()])
                        .collect();
                    self.tab = tab;
                    self.refilter();
                    if let Some((account, k, id)) = selected
                        && let Some(i) = self.visible.iter().position(|&i| {
                            let row = &self.rows[i];
                            row.account == account && row.kind == k && row.id == id
                        })
                    {
                        self.idx = i
                    }
                    self.reconcile();
                    if self.refresh.is_none() {
                        self.refresh = Some(now + Duration::from_secs(3));
                    }
                }
                Update::Quota(account, result) => {
                    let idx = account_index(account);
                    self.quota_inflight[idx] = false;
                    let slot = &mut self.quotas[idx];
                    slot.loaded = true;
                    match result {
                        Ok(value) => {
                            slot.value = Some(value);
                            slot.error = None;
                        }
                        Err(error) => {
                            slot.value = None;
                            slot.error = Some(error);
                        }
                    }
                    if !self.quota_busy() && self.limits.is_none() {
                        self.limits = Some(now + Duration::from_secs(120));
                    }
                }
                Update::Login(result) => {
                    self.login_inflight = false;
                    match result {
                        Ok(()) => self.tell(
                            "Вхід Codex: вікно Kitty відкрито — завершіть вхід у браузері, потім натисніть R",
                        ),
                        Err(error) => self.tell(&format!("Вхід Codex: {error}")),
                    }
                }
                Update::Transfer(res) => {
                    self.launching = false;
                    self.refresh = Some(now);
                    self.tell(match &res {
                        Ok(true) => "Копія містить останню частину діалогу",
                        Ok(false) => "Контекст скопійовано. Оригінал збережено",
                        Err(e) => e,
                    });
                }
                Update::Launch(res) => {
                    self.launching = false;
                    if let Err(msg) = res {
                        self.tell(&msg)
                    }
                    self.refresh = Some(now);
                }
            }
        }
        if self.refresh.is_some_and(|t| t <= now) && !self.catalog_inflight {
            self.refresh = None;
            self.catalog_inflight = true;
            let send = self.send.clone();
            let load = self.load_catalog;
            std::thread::spawn(move || {
                let rows = load();
                let _ = send.send(Update::Catalog(rows));
            });
        }
        if self.limits.is_some_and(|t| t <= now) && !self.quota_busy() {
            self.limits = None;
            for account in Account::ALL {
                if !self.account_ready(account) {
                    self.quotas[account.index()] = Default::default();
                    continue;
                }
                let idx = account_index(account);
                self.quota_inflight[idx] = true;
                let send = self.send.clone();
                let load = self.load_quota;
                std::thread::spawn(move || {
                    let result = load(account).map_err(|e| e.to_string());
                    let _ = send.send(Update::Quota(account, result));
                });
            }
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(t, _)| t.elapsed().as_secs() >= 5)
        {
            self.notice = None
        }
        let dt = self.nav.stamp.replace(now).unwrap_or(now);
        if !self.opt("paused") {
            self.clock += now.duration_since(dt).as_secs_f64() * self.nav.speed()
        }
    }
    pub fn focus_gained(&mut self) {
        if self.refresh.is_some() {
            self.refresh = Some(Instant::now());
        }
    }
    fn launch(&mut self, kind: String, row: Option<Chat>) {
        if self.launching {
            return;
        }
        self.launching = true;
        let account = match &row {
            Some(chat) => chat.account,
            None if kind == "codex" => self.account,
            None => Account::A,
        };
        #[cfg(test)]
        {
            self._last_launch = Some((kind.clone(), row.clone(), account));
        }
        let send = self.send.clone();
        let open = self.open_fn;
        std::thread::spawn(move || {
            let result = open(&kind, row.as_ref(), account).map_err(|e| e.to_string());
            let _ = send.send(Update::Launch(result));
        });
    }
    pub fn mouse(&mut self, m: MouseEvent) {
        if !matches!(m.kind, MouseEventKind::Down(MouseButton::Left)) {
            return;
        }
        if self.confirm_remove.is_some() || !self.normal_list() {
            return;
        }
        if self.add_hit.contains((m.column, m.row).into()) {
            self.add_profile();
            return;
        }
        let hit = self.account_hits.iter().position(|rect| {
            rect.width > 0
                && rect.height > 0
                && m.column >= rect.x
                && m.column < rect.x.saturating_add(rect.width)
                && m.row >= rect.y
                && m.row < rect.y.saturating_add(rect.height)
        });
        if let Some(i) = hit {
            let hit = self.account_hits[i];
            if hit.height == 3 && m.row == hit.y && m.column >= hit.x + 27 {
                self.request_remove(Account::ALL[i]);
            } else {
                self.select_account(Account::ALL[i]);
            }
        }
    }
    fn login_profile(&mut self, account: Account) {
        if self.removed[account.index()] {
            self.tell("U  повернути профіль");
            return;
        }
        if self.login_inflight {
            self.tell("Вхід Codex уже виконується…");
            return;
        }
        self.login_inflight = true;
        let send = self.send.clone();
        let login = self.login_fn;
        std::thread::spawn(move || {
            let result = login(account).map_err(|e| e.to_string());
            let _ = send.send(Update::Login(result));
        });
    }
    pub fn paste(&mut self, s: &str) {
        if self.nav.map {
            return;
        }
        if self.planner.active() {
            self.planner.paste(s)
        } else if self.mode == Mode::Search {
            self.filter.extend(
                s.chars()
                    .filter(|ch| !ch.is_control())
                    .take(128usize.saturating_sub(self.filter.chars().count())),
            );
            self.idx = 0;
            self.refilter()
        }
    }
    pub fn key(&mut self, k: KeyEvent) -> bool {
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == K::Char('c') {
            return true;
        }
        let code = if let K::Char(c) = k.code {
            K::Char(keymap(c))
        } else {
            k.code
        };
        if let Some(a) = self.confirm_remove.take() {
            if code == K::Enter
                && let Err(e) = self.remove_from_list(a)
            {
                self.tell(&e.to_string())
            }
            return false;
        }
        if self.normal_list() || self.mode == Mode::Quota {
            if code == K::Delete {
                self.request_remove(self.account);
                return false;
            }
            if code == K::Char('u') {
                self.restore_profile();
                return false;
            }
        }
        if let Some(quit) = self.orbit_key(k, code) {
            return quit;
        }
        if self.planner.active() {
            let current = self.selected().cloned();
            self.planner.key(k, &self.rows, current.as_ref());
            return false;
        }
        if self.mode == Mode::Search {
            match k.code {
                K::Esc => {
                    self.filter.clear();
                    self.mode = Mode::List;
                }
                K::Enter => self.mode = Mode::List,
                K::Backspace => {
                    self.filter.pop();
                    self.idx = 0
                }
                K::Char(c) if self.filter.chars().count() < 128 => {
                    self.filter.push(c);
                    self.idx = 0
                }
                _ => {}
            }
            self.refilter();
            return false;
        }
        if code == K::Esc {
            if self.mode == Mode::List {
                self.filter.clear();
                self.refilter()
            }
            self.mode = Mode::List;
            self.frozen = None;
            return false;
        }
        if code == K::Char('r') {
            self.refresh = Some(Instant::now());
            self.limits = Some(Instant::now());
            self.refresh_ready();
            self.tell("Оновлення…");
            return false;
        }
        if self.mode == Mode::Quota && code == K::Char('c') {
            self.toggle_account();
            return false;
        }
        if (self.normal_list() || self.mode == Mode::Quota) && matches!(code, K::Char('+' | '=')) {
            self.add_profile();
            return false;
        }
        if self.mode == Mode::Quota && code == K::Char('l') {
            self.login_profile(if self.account == Account::A {
                Account::B
            } else {
                self.account
            });
            return false;
        }
        if matches!(self.mode, Mode::Help | Mode::Quota) {
            self.mode = Mode::List;
            return false;
        }
        if self.mode == Mode::Menu {
            let action = match code {
                K::Up | K::Down => {
                    self.menu =
                        move_index(self.menu, if code == K::Up { -1 } else { 1 }, ACTIONS.len());
                    return false;
                }
                K::Char('n') => 1,
                K::Char('o') => 2,
                K::Char('p') => 3,
                K::Enter => self.menu,
                _ => ACTIONS.len(),
            };
            self.mode = Mode::List;
            match action {
                0 => {
                    if let Some(r) = self.frozen.take().or_else(|| self.selected().cloned()) {
                        let kind = r.kind.clone();
                        self.launch(kind, Some(r))
                    }
                }
                1 => self.launch("codex".into(), None),
                2 => self.launch("opencode".into(), None),
                3 => self.mode = Mode::Quota,
                _ => {}
            }
            return false;
        }
        match code {
            K::Char(ch @ ('i' | 'k')) => {
                let current = self.selected().cloned();
                self.planner.open(ch, current.as_ref());
            }
            K::Char('/') => self.mode = Mode::Search,
            K::Char('?') => self.mode = Mode::Help,
            K::Char('p') => self.mode = Mode::Quota,
            K::Enter => {
                if let Some(r) = self.selected().cloned() {
                    let kind = r.kind.clone();
                    self.launch(kind, Some(r))
                }
            }
            K::Char('n') => self.launch("codex".into(), None),
            K::Char('o') => self.launch("opencode".into(), None),
            K::Char('x') if self.normal_list() && !self.launching => {
                if let Some(row) = self.selected().cloned() {
                    let target = self.account;
                    if row.kind != "codex" || row.account == target {
                        self.tell("Вибери чат Codex і інший акаунт через C");
                        return false;
                    }
                    self.launching = true;
                    self.tell(&format!(
                        "Копіюю діалог {} → {}…",
                        row.account.label(),
                        target.label()
                    ));
                    let send = self.send.clone();
                    std::thread::spawn(move || {
                        let _ = send.send(Update::Transfer(
                            session::continue_on(&row, target).map_err(|e| e.to_string()),
                        ));
                    });
                }
            }
            K::Char('c') if self.normal_list() => self.toggle_account(),
            _ => {}
        }
        false
    }
    fn quota_lines(&self) -> Vec<String> {
        let mut v = vec![format!(
            "CODEX {} / {}   ·   ЛІМІТИ   ·   C  далі",
            self.pair()[0].label(),
            self.pair()[1].label()
        )];
        for account in self.pair() {
            if self.removed[account.index()] {
                continue;
            }
            if !self.account_ready(account) {
                v.push(format!("{}   ·   P → L  увійти", account.label()));
                continue;
            }
            let slot = self.quota_slot(account);
            if let Some(q) = &slot.value {
                v.push(format!(
                    "{}   ·   {}   {}",
                    account.label(),
                    quota_plan(q),
                    q["alias"].as_str().unwrap_or("")
                ));
                let mut shown = false;
                if let Some(windows) = q.get("windows").and_then(Value::as_array) {
                    for (i, win) in windows.iter().enumerate() {
                        shown = true;
                        let left = quota_left(win);
                        let value = left.map_or_else(|| "—".to_string(), |pc| format!("{pc:.0}%"));
                        v.push(format!(
                            "  {}   залишок {}   ·   скидання {}",
                            quota_label(win, i),
                            value,
                            quota_reset(win)
                        ));
                    }
                }
                if !shown {
                    v.push("  Немає даних".into());
                }
            } else {
                v.push(format!(
                    "{}   ·   {}",
                    account.label(),
                    quota_missing(account, slot)
                ));
            }
        }
        v.push(format!(
            "R   оновити    L   вхід Codex {}    +  додати    Esc  назад",
            if self.account == Account::A {
                "B"
            } else {
                self.account.label()
            }
        ));
        v
    }
    fn overlay(&self, f: &mut Frame<'_>) {
        let lines: Vec<String> = match self.mode {
            Mode::Menu => ACTIONS
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}  {}", if i == self.menu { "❯" } else { " " }, s))
                .collect(),
            Mode::Help => [
                "Пробіл / Ctrl+P  орбіта й карта     Esc  назад",
                "↑ ↓  PgUp PgDn  чати     Tab / ← →  джерело",
                "Home End  край     W  агенти     D  деталі     M  дії",
                "1–5  сторінки     J B T S  розділи",
                "A F G Z  сцени     J  планер   I  ідея   K  пам’ять",
                "B  DeepSeek     Enter  відкрити     N / O  новий чат",
                "/  пошук     P  ліміти     R  оновити     ?  довідка",
                "C  профіль    +  додати    P → L  увійти",
                "X  копія діалогу у вибраному профілі Codex",
                "[ ]  тема карти     !  профіль не підключено",
                "▶  працює     ◇  відкрито     Q  вихід",
            ]
            .map(String::from)
            .to_vec(),
            Mode::Quota => self.quota_lines(),
            _ => return,
        };
        let a = f.area();
        let w = 66.min(a.width);
        let h = lines.len() as u16 + 2;
        let x = (a.width - w) / 2;
        let y = (a.height - h) / 2;
        let area = Rect::new(x, y, w, h);
        f.render_widget(Clear, area);
        f.buffer_mut().set_style(area, Style::new().bg(FOCUS));
        for (i, s) in lines.iter().enumerate() {
            txt(
                f,
                x + 2,
                y + 1 + i as u16,
                w - 4,
                s,
                if s.starts_with('❯') || i == 0 && self.mode != Mode::Menu {
                    ROSE
                } else {
                    TEXT
                },
            )
        }
    }
    pub fn draw(&mut self, f: &mut Frame<'_>) {
        self.add_hit = Rect::default();
        self.account_hits = [Rect::default(); 8];
        let a = f.area();
        let (w, h) = (a.width, a.height);
        f.render_widget(Block::new().style(Style::new().bg(BASE).fg(TEXT)), a);
        if w < 72 || h < 14 {
            label(f, a, h / 2, "CCX  ·  72 × 14   Q вихід", ROSE);
            return;
        }
        self.nav.wide = w >= 136 && h >= 32;
        if self.nav.map || !self.planner.active() {
            self.orbit_draw(f);
        } else {
            self.planner.draw_orbit(f, self.clock, self.busy_count());
        }
        self.finish_orbit(f);
        if let Some(account) = self.confirm_remove {
            let area = Rect::new((w - 60) / 2, (h - 7) / 2, 60, 7);
            f.render_widget(Clear, area);
            f.buffer_mut().set_style(area, Style::new().bg(FOCUS));
            let alias = self
                .quota_slot(account)
                .value
                .as_ref()
                .and_then(|q| q["alias"].as_str())
                .unwrap_or("Codex");
            txt(
                f,
                area.x + 2,
                area.y + 1,
                56,
                &format!("Прибрати з CCX  ·  {}  {}", account.label(), alias),
                ROSE,
            );
            txt(
                f,
                area.x + 2,
                area.y + 3,
                56,
                "Вхід Codex та історія залишаться на ПК.",
                TEXT,
            );
            txt(
                f,
                area.x + 2,
                area.y + 5,
                56,
                "Enter  прибрати     Esc  скасувати",
                CYAN,
            );
        }
    }
}
impl App {
    pub fn delay(&self) -> Duration {
        Duration::from_millis(if self.nav.moving() {
            25
        } else if self.opt("paused") {
            225
        } else {
            48
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chat(kind: &str, id: &str, title: &str) -> Chat {
        Chat {
            id: id.into(),
            kind: kind.into(),
            title: title.into(),
            ..Default::default()
        }
    }
    use ratatui::{Terminal, backend::TestBackend};
    use std::sync::atomic::{AtomicUsize, Ordering};
    fn avail_a_only(account: Account) -> bool {
        account == Account::A
    }
    fn avail_both(_account: Account) -> bool {
        true
    }
    fn no_login(_: Account) -> anyhow::Result<()> {
        Ok(())
    }
    fn no_catalog() -> Vec<Chat> {
        Vec::new()
    }
    static LOGIN_CALLS: AtomicUsize = AtomicUsize::new(0);
    fn counting_login(_: Account) -> anyhow::Result<()> {
        LOGIN_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn safe(app: &mut App, b_ready: bool) {
        app.select_fn = |_| Ok(());
        app.open_fn = |_, _, _| Ok(());
        app.login_fn = no_login;
        app.available_fn = if b_ready { avail_both } else { avail_a_only };
        app.load_catalog = no_catalog;
        app.load_quota = |_| Ok(json!({}));
        app.ready = Account::ALL.map(|a| a == Account::A || (a == Account::B && b_ready));
        app.quotas = Default::default();
        app.nav.knobs = [3, 1, 3, 1, 1, 2, 3];
        app.quota_inflight = [false; 8];
        app.login_inflight = false;
    }
    fn fixture() -> (tempfile::TempDir, App) {
        let temp = tempfile::tempdir().unwrap();
        let vault = crate::vault::Vault::with_key(temp.path().join("test.sqlite"), [42; 32]);
        let planner = Planner::with_vault(vault);
        let mut app = App::with_state("--no-splash", planner, Settings::fixture());
        safe(&mut app, false);
        (temp, app)
    }
    fn render(app: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| app.draw(f)).unwrap();
        term.backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    }
    fn press(app: &mut App, code: K) {
        assert!(!app.key(KeyEvent::new(code, KeyModifiers::NONE)));
    }
    fn owned(account: Account, kind: &str, id: &str, title: &str) -> Chat {
        Chat {
            account,
            ..chat(kind, id, title)
        }
    }
    fn mouse_at(rect: Rect, kind: MouseEventKind) -> MouseEvent {
        MouseEvent {
            kind,
            column: rect.x + rect.width / 2,
            row: rect.y,
            modifiers: KeyModifiers::NONE,
        }
    }
    #[test]
    fn filter_across_fields() {
        let rows = [
            Chat {
                title: "Зоряне небо".into(),
                kind: "codex".into(),
                model: "model".into(),
                ..Default::default()
            },
            Chat {
                child: true,
                ..Default::default()
            },
        ];
        assert_eq!(visible(&rows, 1, "небо Model"), vec![0]);
        assert!(visible(&rows, 2, "").is_empty());
        assert_eq!(visible(&rows, 0, ""), vec![0]);
    }
    #[test]
    fn sources_and_visible_cover_dynamic_providers() {
        let rows = [
            chat("codex", "1", "one"),
            chat("opencode", "2", "two"),
            chat("gemini", "3", "three"),
            chat("claude", "4", "four"),
            chat("cursor", "5", "five"),
            chat("aider", "6", "six"),
            chat("Zed", "7", "seven"),
            Chat {
                kind: "childkind".into(),
                child: true,
                ..Default::default()
            },
            Chat {
                kind: "".into(),
                ..Default::default()
            },
        ];
        assert_eq!(
            sources(&rows),
            [
                "Усі", "codex", "opencode", "Zed", "aider", "claude", "cursor", "gemini"
            ]
            .map(String::from)
        );
        assert_eq!(visible(&rows, 0, ""), vec![0, 1, 2, 3, 4, 5, 6, 8]);
        assert_eq!(visible(&rows, 1, ""), vec![0]);
        assert_eq!(visible(&rows, 2, ""), vec![1]);
        assert_eq!(visible(&rows, 3, ""), vec![6]);
        assert_eq!(visible(&rows, 4, ""), vec![5]);
        assert_eq!(visible(&rows, 5, ""), vec![3]);
        assert_eq!(visible(&rows, 6, ""), vec![4]);
        assert_eq!(visible(&rows, 7, ""), vec![2]);
        assert!(visible(&rows, 8, "").is_empty());
        assert_eq!(visible(&rows, 3, "seven"), vec![6]);
        assert_eq!(visible(&rows, 4, "six"), vec![5]);
        assert_eq!(visible(&rows, 5, "four"), vec![3]);
        assert!(visible(&rows, 6, "four").is_empty());
    }
    #[test]
    fn catalog_preserves_source_selection_query_and_refresh() {
        let (_temp, mut app) = fixture();
        app.refresh = None;
        app.limits = None;
        let _ = app.send.send(Update::Catalog(vec![
            chat("claude", "c1", "keep claude"),
            chat("gemini", "g1", "keep gemini"),
            chat("aider", "a1", "keep aider"),
            chat("cursor", "u1", "keep cursor"),
            chat("codex", "x1", "keep codex"),
        ]));
        app.tick();
        assert!(app.refresh.is_some());
        app.refresh = None;
        app.limits = None;
        app.filter = "keep".into();
        app.tab = sources(&app.rows)
            .iter()
            .position(|s| s == "claude")
            .unwrap();
        app.refilter();
        app.idx = app
            .visible
            .iter()
            .position(|&i| app.rows[i].id == "c1")
            .unwrap();
        let _ = app.send.send(Update::Catalog(vec![
            chat("alpha", "p1", "keep alpha"),
            chat("claude", "c1", "keep claude"),
            chat("gemini", "g1", "keep gemini"),
            chat("aider", "a1", "keep aider"),
            chat("cursor", "u1", "keep cursor"),
            chat("codex", "x1", "keep codex"),
        ]));
        app.tick();
        assert_eq!(sources(&app.rows)[app.tab], "claude");
        assert_eq!(app.filter, "keep");
        assert_eq!(app.selected().map(|c| c.id.as_str()), Some("c1"));
        assert!(app.refresh.is_some());
        app.refresh = None;
        app.limits = None;
        let _ = app.send.send(Update::Catalog(vec![
            chat("alpha", "p1", "keep alpha"),
            chat("gemini", "g1", "keep gemini"),
        ]));
        app.tick();
        assert_eq!(app.tab, 0);
        assert_eq!(app.filter, "keep");
        assert!(app.refresh.is_some());
    }
    #[test]
    fn refresh_key_and_focus_reschedule() {
        let (_temp, mut app) = fixture();
        let old = Instant::now() - Duration::from_secs(10);
        app.refresh = Some(old);
        app.limits = Some(old);
        assert!(!app.key(KeyEvent::new(K::Char('r'), KeyModifiers::NONE)));
        assert!(app.refresh.unwrap() > old);
        assert!(app.limits.unwrap() > old);
        assert!(app.notice.is_some());
        app.refresh = Some(old);
        app.limits = Some(old);
        app.focus_gained();
        assert!(app.refresh.unwrap() > old);
        assert_eq!(app.limits, Some(old));
        app.refresh = None;
        app.focus_gained();
        assert!(app.refresh.is_none());
    }
    #[test]
    fn search_typing_does_not_trigger_shortcuts() {
        let (_temp, mut app) = fixture();
        app.refresh = None;
        app.mode = Mode::Search;
        for ch in ['r', 'p', '?', 'n', '/'] {
            assert!(!app.key(KeyEvent::new(K::Char(ch), KeyModifiers::NONE)));
        }
        assert_eq!(app.filter, "rp?n/");
        assert_eq!(app.mode, Mode::Search);
        assert!(app.refresh.is_none());
    }
    #[test]
    fn keys_and_wrap() {
        assert_eq!(keymap('и'), 'b');
        assert_eq!(keymap('і'), 's');
        assert_eq!(move_index(0, -1, 4), 3);
        assert_eq!(move_index(9, 10, 0), 0)
    }
    #[test]
    fn removal_is_explicit_and_can_be_cancelled() {
        let (_tmp, mut a) = fixture();
        safe(&mut a, true);
        a.key(KeyEvent::new(K::Delete, KeyModifiers::NONE));
        assert_eq!(a.confirm_remove, Some(Account::A));
        a.key(KeyEvent::new(K::Esc, KeyModifiers::NONE));
        assert!(a.confirm_remove.is_none());
        assert_eq!(a.account, Account::A);
        a.removed[1] = true;
        a.ready[1] = false;
        a.toggle_account();
        assert_eq!(a.account, Account::A);
        a.request_remove(Account::A);
        assert!(a.confirm_remove.is_none());
    }
    #[test]
    fn launch_routes_new_and_resume_to_the_right_account() {
        let (_temp, mut app) = fixture();
        safe(&mut app, true);
        app.refresh = None;
        app.limits = None;
        app.rows = vec![
            owned(Account::B, "codex", "b1", "B chat"),
            owned(Account::A, "codex", "a1", "A chat"),
            owned(Account::A, "opencode", "o1", "Open chat"),
        ];
        app.refilter();
        app.idx = 0;
        press(&mut app, K::Enter);
        let (kind, row, account) = app._last_launch.clone().unwrap();
        assert_eq!(
            (kind.as_str(), row.unwrap().id.as_str(), account),
            ("codex", "b1", Account::B)
        );
        app.launching = false;
        press(&mut app, K::Char('n'));
        let (kind, row, account) = app._last_launch.clone().unwrap();
        assert_eq!(
            (kind.as_str(), row.is_none(), account),
            ("codex", true, Account::A)
        );
        app.launching = false;
        press(&mut app, K::Char('c'));
        assert_eq!(app.account, Account::B);
        press(&mut app, K::Char('n'));
        let (kind, row, account) = app._last_launch.clone().unwrap();
        assert_eq!(
            (kind.as_str(), row.is_none(), account),
            ("codex", true, Account::B)
        );
        app.launching = false;
        press(&mut app, K::Char('o'));
        let (kind, _, account) = app._last_launch.clone().unwrap();
        assert_eq!((kind.as_str(), account), ("opencode", Account::A));
        app.launching = false;
        app.idx = 2;
        press(&mut app, K::Char('m'));
        assert_eq!(app.mode, Mode::Menu);
        app.menu = 0;
        press(&mut app, K::Enter);
        let (kind, row, account) = app._last_launch.clone().unwrap();
        assert_eq!(
            (kind.as_str(), row.unwrap().id.as_str(), account),
            ("opencode", "o1", Account::A)
        );
    }
    #[test]
    fn account_chips_select_with_mouse_and_hits_follow_draw() {
        let (_temp, mut app) = fixture();
        safe(&mut app, true);
        app.rows = vec![
            owned(Account::A, "codex", "a1", "A chat"),
            owned(Account::B, "codex", "b1", "B chat"),
        ];
        app.refilter();
        let out = render(&mut app, 72, 14);
        assert!(out.contains(" A ") && out.contains(" B "), "chips missing");
        let hits = app.account_hits;
        assert!(
            hits[0].width > 0 && hits[1].width > 0 && hits[0].x + hits[0].width <= hits[1].x,
            "chip hit rects invalid: {hits:?}"
        );
        app.mouse(mouse_at(hits[1], MouseEventKind::Down(MouseButton::Left)));
        assert_eq!(app.account, Account::B);
        app.mouse(mouse_at(hits[0], MouseEventKind::Down(MouseButton::Left)));
        assert_eq!(app.account, Account::A);
        for kind in [
            MouseEventKind::Up(MouseButton::Left),
            MouseEventKind::Drag(MouseButton::Left),
            MouseEventKind::ScrollDown,
            MouseEventKind::ScrollUp,
            MouseEventKind::Moved,
            MouseEventKind::Down(MouseButton::Right),
            MouseEventKind::Down(MouseButton::Middle),
        ] {
            app.mouse(mouse_at(hits[1], kind));
            assert_eq!(app.account, Account::A, "{kind:?} must not select B");
        }
        app.mode = Mode::Menu;
        render(&mut app, 89, 38);
        assert_eq!(app.account_hits, [Rect::default(); 8], "menu hits");
        app.mouse(mouse_at(hits[1], MouseEventKind::Down(MouseButton::Left)));
        assert_eq!(app.account, Account::A, "menu must ignore chip clicks");
        app.mode = Mode::List;
        app.nav.map = true;
        render(&mut app, 89, 38);
        assert_eq!(app.account_hits, [Rect::default(); 8], "map hits");
        app.nav.map = false;
        let out = render(&mut app, 60, 14);
        assert!(out.contains("CCX"), "undersized guard missing");
        assert_eq!(app.account_hits, [Rect::default(); 8], "small render hits");
        assert!(app.normal_list(), "list should still be active");
        app.mouse(mouse_at(hits[1], MouseEventKind::Down(MouseButton::Left)));
        assert_eq!(
            app.account,
            Account::A,
            "absent chips must not be clickable"
        );
    }
    #[test]
    fn quota_l_login_opens_once_and_only_shows_a_notice() {
        let (_temp, mut app) = fixture();
        safe(&mut app, false);
        LOGIN_CALLS.store(0, Ordering::SeqCst);
        app.login_fn = counting_login;
        app.refresh = None;
        app.limits = None;
        app.rows = vec![owned(Account::A, "codex", "a1", "A chat")];
        app.refilter();
        press(&mut app, K::Char('l'));
        assert_eq!(LOGIN_CALLS.load(Ordering::SeqCst), 0);
        assert!(!app.login_inflight);
        press(&mut app, K::Char('m'));
        press(&mut app, K::Char('l'));
        assert_eq!(LOGIN_CALLS.load(Ordering::SeqCst), 0);
        assert_eq!(app.mode, Mode::List);
        press(&mut app, K::Char('p'));
        assert_eq!(app.mode, Mode::Quota);
        press(&mut app, K::Char('l'));
        press(&mut app, K::Char('l'));
        assert!(app.login_inflight);
        assert!(app.notice.as_ref().unwrap().1.contains("уже"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.login_inflight && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            app.tick();
        }
        assert!(!app.login_inflight, "Update::Login was not consumed");
        assert_eq!(LOGIN_CALLS.load(Ordering::SeqCst), 1, "login_fn calls");
        let notice = app.notice.as_ref().unwrap().1.clone();
        assert!(notice.contains("Kitty"), "{notice}");
        assert!(notice.contains("браузер"), "{notice}");
        assert!(notice.contains('R'), "{notice}");
        assert!(!notice.contains("готов"), "{notice}");
        assert_eq!(app.account, Account::A, "login must not auto-select B");
        assert!(!app.ready[1], "login must not mark B ready");
        assert!(app.refresh.is_none(), "login must not trigger a refresh");
        assert!(app.limits.is_none(), "login must not trigger quota polls");
        assert_eq!(app.quota_inflight, [false; 8]);
        press(&mut app, K::Char('r'));
        assert!(app.refresh.is_some());
        assert!(app.limits.is_some());
        assert_eq!(app.account, Account::A);
        assert!(!app.ready[1]);
    }
    #[test]
    fn quota_overlay_shows_plan_remaining_reset_errors_and_login_hint() {
        let (_temp, mut app) = fixture();
        safe(&mut app, true);
        app.quotas[0].value = Some(json!({
            "plan": "Plus",
            "windows": [
                {"label": "5 год", "used": 18.0, "reset": "10:00"},
                {"label": "7 днів", "used": 36.0, "reset": "01.01"}
            ]
        }));
        app.quotas[0].loaded = true;
        app.quotas[1].loaded = true;
        app.quotas[1].error = Some("немає входу".into());
        let text = app.quota_lines().join("\n");
        for needle in [
            "A   ·   Plus",
            "5 год   залишок 82%   ·   скидання 10:00",
            "7 днів   залишок 64%   ·   скидання 01.01",
            "B   ·   Помилка: немає входу",
            "L   вхід Codex B",
        ] {
            assert!(text.contains(needle), "missing {needle:?} in {text}");
        }
        app.ready[1] = false;
        let hint = app.quota_lines().join("\n");
        assert!(hint.contains("B   ·   P → L  увійти"), "{hint}");
        assert!(!hint.contains("Помилка"), "{hint}");
        app.ready[1] = true;
        app.mode = Mode::Quota;
        for (w, h) in [(72u16, 14u16), (89, 38)] {
            let out = render(&mut app, w, h);
            for needle in ["Plus", "82%", "10:00", "Помилка", "вхід Codex B"] {
                assert!(out.contains(needle), "{needle:?} missing at {w}x{h}");
            }
        }
    }
    #[test]
    fn limits_hint_is_visible_at_72x14_with_hints_hidden() {
        let (_temp, mut app) = fixture();
        safe(&mut app, true);
        app.rows = vec![owned(Account::A, "codex", "a1", "A chat")];
        app.refilter();
        app.nav.map = false;
        app.notice = None;
        for hints in [0, 1] {
            app.nav.knobs[4] = hints;
            let out = render(&mut app, 72, 14);
            assert!(
                out.contains("P  ліміти"),
                "P limits hint clipped/overwritten with knob {hints}: {out}"
            );
        }
        app.notice = None;
        app.nav.knobs[4] = 1;
        let out = render(&mut app, 72, 14);
        assert!(out.contains("Пробіл") && out.contains("карта"), "{out}");
    }
}
