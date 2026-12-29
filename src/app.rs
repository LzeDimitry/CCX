use crate::{
    art::*,
    catalog::{self, Chat},
    names::SCENES,
    planner::Planner,
    session,
    settings::Settings,
};
use chrono::{Local, TimeZone};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
    widgets::{Block, Clear},
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    sync::mpsc::{self, Receiver, Sender},
    time::{Duration, Instant},
};
const KEYS: &str = "1234567890-=[]";
const TABS: [&str; 3] = ["Усі", "Codex", "OpenCode"];
const ACTIONS: [&str; 4] = [
    "Відкрити розмову",
    "Новий Codex",
    "Новий OpenCode",
    "Ліміти",
];
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    List,
    Search,
    Menu,
    Help,
    Quota,
    Gallery,
    Full,
}
enum Update {
    Catalog(Vec<Chat>, HashSet<(String, String)>),
    Quota(Option<Value>),
    Launch(Result<(), String>),
}

pub struct App {
    start: Instant,
    last: Instant,
    clock: f64,
    hit: f64,
    scene_start: f64,
    old_scene: Option<usize>,
    intro: usize,
    idle: bool,
    mode: Mode,
    tab: usize,
    idx: usize,
    menu: usize,
    gallery: usize,
    filter: String,
    rows: Vec<Chat>,
    opened: HashSet<(String, String)>,
    visible: Vec<usize>,
    frozen: Option<Chat>,
    prefs: Settings,
    planner: Planner,
    quota: Option<Value>,
    notice: Option<(Instant, String)>,
    send: Sender<Update>,
    recv: Receiver<Update>,
    refresh: Option<Instant>,
    limits: Option<Instant>,
    launching: bool,
    page: usize,
    fx: Option<(Instant, usize)>,
    cycle: usize,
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
fn visible(rows: &[Chat], tab: usize, filter: &str) -> Vec<usize> {
    let lower = filter.to_lowercase();
    rows.iter()
        .enumerate()
        .filter_map(|(i, c)| {
            if c.child || (tab == 1 && c.kind != "codex") || (tab == 2 && c.kind != "opencode") {
                return None;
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
        let (send, recv) = mpsc::channel();
        let mut prefs = Settings::new();
        let intro = if flag.is_empty() { prefs.startup() } else { 0 };
        if matches!(flag, "settings" | "--settings") {
            prefs.open()
        }
        let gallery = prefs.get()["scene"].as_u64().unwrap_or(0) as usize % 14;
        let now = Instant::now();
        Self {
            start: now,
            last: now,
            clock: 0.,
            hit: -10.,
            scene_start: -1.,
            old_scene: None,
            intro,
            idle: false,
            mode: if flag == "--scenes" {
                Mode::Gallery
            } else {
                Mode::List
            },
            tab: 2,
            idx: 0,
            menu: 0,
            gallery,
            filter: String::new(),
            rows: vec![],
            opened: HashSet::new(),
            visible: vec![],
            frozen: None,
            prefs,
            planner: Planner::new(),
            quota: None,
            notice: None,
            send,
            recv,
            refresh: Some(now),
            limits: Some(now),
            launching: false,
            page: 10,
            fx: None,
            cycle: 0,
        }
    }
    fn opt(&self, k: &str) -> bool {
        self.prefs.get()[k].as_bool().unwrap_or(true)
    }
    fn scene(&self) -> usize {
        self.prefs.get()["scene"].as_u64().unwrap_or(0) as usize % 14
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
                Update::Catalog(rows, opened) => {
                    let selected = self.selected().map(|r| (r.kind.clone(), r.id.clone()));
                    self.rows = rows;
                    self.opened = opened;
                    self.refilter();
                    if let Some((k, id)) = selected
                        && let Some(i) = self
                            .visible
                            .iter()
                            .position(|&i| self.rows[i].kind == k && self.rows[i].id == id)
                    {
                        self.idx = i
                    }
                    self.refresh = Some(now + Duration::from_secs(3));
                }
                Update::Quota(value) => {
                    self.quota = value;
                    self.limits = Some(now + Duration::from_secs(120))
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
        if self.refresh.is_some_and(|t| t <= now) {
            self.refresh = None;
            let send = self.send.clone();
            std::thread::spawn(move || {
                let rows = catalog::load();
                let opened = session::opened();
                let _ = send.send(Update::Catalog(rows, opened));
            });
        }
        if self.limits.is_some_and(|t| t <= now) {
            self.limits = None;
            let send = self.send.clone();
            std::thread::spawn(move || {
                let _ = send.send(Update::Quota(session::quota().ok()));
            });
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(t, _)| t.elapsed().as_secs() >= 5)
        {
            self.notice = None
        }
        if !self.opt("paused") {
            self.clock = self.start.elapsed().as_secs_f64()
        }
        if self.start.elapsed().as_secs_f64()
            >= self.prefs.get()["duration"].as_f64().unwrap_or(1.6)
        {
            self.intro = 0
        }
        self.idle = self.mode == Mode::List
            && !self.planner.active()
            && !self.prefs.active()
            && self.last.elapsed().as_secs() >= self.prefs.get()["delay"].as_u64().unwrap_or(60)
            && self.prefs.get()["idle"]
                .as_array()
                .is_some_and(|v| !v.is_empty());
    }
    pub fn focus_gained(&mut self) {
        self.last = Instant::now();
        self.animate("focus");
    }
    fn animate(&mut self, category: &str) {
        if self.opt("paused") {
            return;
        }
        let Some(ids) = self.prefs.get()[category]
            .as_array()
            .filter(|v| !v.is_empty())
        else {
            return;
        };
        let id = ids[self.cycle % ids.len()].as_u64().unwrap_or(0);
        self.cycle = self.cycle.wrapping_add(1);
        self.fx = Some((Instant::now(), id as usize));
    }
    fn launch(&mut self, kind: String, row: Option<Chat>) {
        if self.launching {
            return;
        }
        self.launching = true;
        self.animate("open");
        let send = self.send.clone();
        std::thread::spawn(move || {
            let result = session::open(&kind, row.as_ref()).map_err(|e| e.to_string());
            let _ = send.send(Update::Launch(result));
        });
    }
    fn choose_scene(&mut self, id: usize) {
        self.old_scene = Some(self.scene());
        self.scene_start = self.clock;
        self.gallery = id;
        self.prefs.set("scene", json!(id));
    }
    pub fn paste(&mut self, s: &str) {
        self.last = Instant::now();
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
        self.last = Instant::now();
        if k.modifiers.contains(KeyModifiers::CONTROL) && k.code == K::Char('c') {
            return true;
        }
        if self.planner.active() {
            let current = self.selected().cloned();
            self.planner.key(k, &self.rows, current.as_ref());
            return false;
        }
        if self.prefs.active() {
            self.prefs.key(k);
            return false;
        }
        let code = if let K::Char(c) = k.code {
            K::Char(keymap(c))
        } else {
            k.code
        };
        if self.idle || self.intro != 0 {
            self.idle = false;
            self.intro = 0;
            if !matches!(code, K::Char('b' | 'j' | 'i' | 'k' | 'q' | 't' | 'w' | 's')) {
                return false;
            }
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
                K::Up | K::Down => {
                    self.idx = move_index(
                        self.idx,
                        if code == K::Up { -1 } else { 1 },
                        self.visible.len(),
                    )
                }
                _ => {}
            }
            self.refilter();
            return false;
        }
        if code == K::Char('q') {
            return true;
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
            if self.refresh.is_some() {
                self.refresh = Some(Instant::now())
            }
            if self.limits.is_some() {
                self.limits = Some(Instant::now())
            }
            self.tell("Оновлення…");
            return false;
        }
        if matches!(self.mode, Mode::Help | Mode::Quota) {
            self.mode = Mode::List;
            return false;
        }
        if self.mode == Mode::Menu {
            let action = match code {
                K::Up | K::Down => {
                    self.menu = move_index(self.menu, if code == K::Up { -1 } else { 1 }, 4);
                    return false;
                }
                K::Char('n') => 1,
                K::Char('o' | 'd') => 2,
                K::Char('p') => 3,
                K::Enter => self.menu,
                _ => 4,
            };
            self.mode = Mode::List;
            match action {
                0 => {
                    if let Some(r) = self.frozen.take() {
                        self.launch(r.kind.clone(), Some(r))
                    }
                }
                1 => self.launch("codex".into(), None),
                2 => self.launch("opencode".into(), None),
                3 => self.mode = Mode::Quota,
                _ => {}
            }
            return false;
        }
        if let K::Char(c) = code
            && let Some(n) = KEYS.chars().position(|v| v == c)
        {
            self.choose_scene(n);
            if self.mode == Mode::Gallery {
                self.mode = Mode::List
            }
            return false;
        }
        if code == K::Char('t') {
            self.gallery = self.scene();
            self.mode = if self.mode == Mode::Gallery {
                Mode::List
            } else {
                Mode::Gallery
            };
            return false;
        }
        if self.mode == Mode::Gallery {
            match code {
                K::Up | K::Left | K::Down | K::Right | K::Tab => {
                    self.gallery = move_index(
                        self.gallery,
                        if matches!(code, K::Left | K::Up) {
                            -1
                        } else {
                            1
                        },
                        14,
                    )
                }
                K::Enter => {
                    self.choose_scene(self.gallery);
                    self.mode = Mode::List
                }
                _ => {}
            }
            return false;
        }
        match code {
            K::Char('f') => {
                self.mode = if self.mode == Mode::Full {
                    Mode::List
                } else {
                    Mode::Full
                }
            }
            K::Char('a') => self.choose_scene((self.scene() + 1) % 14),
            K::Char('g') => self.hit = self.clock,
            K::Char('z') => self.prefs.set("paused", json!(!self.opt("paused"))),
            K::Char('v') => self.prefs.set("split", json!(!self.opt("split"))),
            K::Char('s' | ',') => self.prefs.open(),
            K::Left | K::Right if self.mode == Mode::Full => self.choose_scene(move_index(
                self.scene(),
                if code == K::Left { -1 } else { 1 },
                14,
            )),
            K::Char(' ') if self.mode == Mode::Full => self.hit = self.clock,
            _ if self.mode == Mode::Full => {}
            K::Char(ch @ ('j' | 'i' | 'k' | 'b')) => {
                let current = self.selected().cloned();
                self.planner.open(ch, current.as_ref());
            }
            K::Char('/') => {
                self.mode = Mode::Search;
                self.animate("search")
            }
            K::Char('?') => self.mode = Mode::Help,
            K::Char('p') => {
                self.mode = Mode::Quota;
                self.animate("limits")
            }
            K::Up | K::Down | K::PageUp | K::PageDown => {
                let d = match code {
                    K::Up => -1,
                    K::Down => 1,
                    K::PageUp => -(self.page as isize),
                    _ => self.page as isize,
                };
                self.idx = move_index(self.idx, d, self.visible.len());
            }
            K::Home => self.idx = 0,
            K::End => self.idx = self.visible.len().saturating_sub(1),
            K::Tab | K::Right | K::Left | K::BackTab => {
                self.tab = move_index(
                    self.tab,
                    if matches!(code, K::Left | K::BackTab) {
                        -1
                    } else {
                        1
                    },
                    3,
                );
                self.idx = 0;
                self.refilter();
                self.animate("tabs")
            }
            K::Char('w') => {
                if let Some(r) = self.rows.iter().find(|r| r.busy && !r.child) {
                    let id = r.id.clone();
                    self.filter.clear();
                    self.tab = 0;
                    self.refilter();
                    self.idx = self
                        .visible
                        .iter()
                        .position(|&i| self.rows[i].id == id)
                        .unwrap_or(0)
                } else {
                    self.tell("Активних чатів немає")
                }
            }
            K::Char(' ') => {
                self.frozen = self.selected().cloned();
                self.menu = 0;
                self.mode = Mode::Menu;
                self.animate("menu")
            }
            K::Enter => {
                if let Some(r) = self.selected().cloned() {
                    self.launch(r.kind.clone(), Some(r))
                }
            }
            K::Char('n') => self.launch("codex".into(), None),
            K::Char('o' | 'd') => self.launch("opencode".into(), None),
            _ => {}
        }
        false
    }
    fn animate_scene(&self, f: &mut Frame<'_>, a: Rect, n: usize) {
        let elapsed = self.clock - self.scene_start;
        if let Some(old) = self.old_scene
            && elapsed < 0.45
            && !self.opt("paused")
            && self.mode != Mode::Gallery
        {
            scene(f, a, old, self.clock, &self.rows, self.selected(), -1.);
            let prev = f.buffer_mut().clone();
            f.render_widget(Block::new().style(Style::new().bg(BASE)), a);
            for y in a.y..a.bottom() {
                for x in a.x..a.right() {
                    f.buffer_mut()[(x, y)].set_char(' ');
                }
            }
            scene(
                f,
                a,
                n,
                self.clock,
                &self.rows,
                self.selected(),
                self.clock - self.hit,
            );
            let edge = ((1. - (1. - elapsed / 0.45).powi(2)) * (a.width + a.height) as f64) as u16;
            let buf = f.buffer_mut();
            for y in a.y..a.bottom() {
                for x in a.x..a.right() {
                    let z = x - a.x + y - a.y;
                    if z > edge {
                        buf[(x, y)] = prev[(x, y)].clone()
                    } else if z == edge {
                        buf[(x, y)].set_char('╱').set_fg(ROSE);
                    }
                }
            }
        } else {
            scene(
                f,
                a,
                n,
                self.clock,
                &self.rows,
                self.selected(),
                self.clock - self.hit,
            )
        }
    }
    fn dashboard(&self, f: &mut Frame<'_>, a: Rect) {
        let w = a.width;
        let wins = self.quota.as_ref().and_then(|v| v["windows"].as_array());
        txt(f, a.x, 0, 12, "CODEX", ROSE);
        txt(f, a.right() - 10, 0, 10, "ЗАЛИШОК", MUTED);
        for i in 0..2u16 {
            let x = a.x + i * (w / 2);
            let bar = Rect::new(x, 1, w / 2 - 1, 6);
            let win = wins.and_then(|v| v.get(i as usize));
            let left = win
                .and_then(|v| v["used"].as_f64())
                .map(|n| 100. - n.clamp(0., 100.));
            let color = if i == 0 { CYAN } else { ROSE };
            let radius = f64::from(bar.width.min(19)) / 2. - 1.;
            for n in 0..=32 {
                let phi = std::f64::consts::PI * n as f64 / 32.;
                let xx = bar.x + bar.width / 2;
                let xpos = (f64::from(xx) - radius * phi.cos()).round() as u16;
                let ypos = bar.y + 4 - (4. * phi.sin()).round() as u16;
                let lit = left.is_some_and(|pct| n as f64 <= pct * 0.32 && pct > 0.);
                f.buffer_mut()[(xpos, ypos)]
                    .set_char(if lit { '━' } else { '·' })
                    .set_fg(if lit { color } else { LOW });
            }
            label(
                f,
                bar,
                3,
                &left.map(|v| format!("{v:.0}%")).unwrap_or("—".into()),
                color,
            );
            label(
                f,
                bar,
                5,
                win.and_then(|w| w["label"].as_str()).unwrap_or(if i == 0 {
                    "5 год"
                } else {
                    "7 днів"
                }),
                MUTED,
            );
        }
        let mut y = 8;
        if self.opt("planner") && a.height >= 22 {
            let items = self.planner.data()["items"].as_array();
            txt(f, a.x, y, w, "J Планер   I Ідея   B AI   K Пам’ять", CYAN);
            y += 1;
            let begin = y;
            for r in items
                .into_iter()
                .flatten()
                .filter(|v| v["section"] == 0 && v["state"] != 2)
                .take(3)
            {
                txt(f, a.x, y, w, if r["state"] == 1 { "◐" } else { "□" }, ROSE);
                txt(f, a.x + 2, y, w - 2, r["text"].as_str().unwrap_or(""), TEXT);
                y += 1
            }
            if y == begin {
                txt(f, a.x, y, w, "  Записати ідею   I", MUTED);
                y += 1
            }
            y += 1;
        }
        let n = self.scene();
        txt(
            f,
            a.x,
            y,
            w,
            &format!(
                "{:02}   {}   {}",
                n + 1,
                SCENES[n],
                if self.opt("paused") { "Ⅱ" } else { "" }
            ),
            PURPLE,
        );
        self.animate_scene(
            f,
            Rect::new(a.x, y + 1, w, a.height.saturating_sub(y + 3)),
            n,
        );
        txt(
            f,
            a.x,
            a.bottom() - 1,
            w,
            "T сцени  A далі  F повна  Z пауза",
            MUTED,
        );
    }
    fn listing(&mut self, f: &mut Frame<'_>, a: Rect) {
        let (w, h) = (a.width, a.height);
        txt(f, 0, 0, w, "╱╱ ccx", ROSE);
        let mut offset = 8;
        for (i, tab) in TABS.iter().enumerate() {
            txt(
                f,
                offset,
                0,
                w - offset,
                tab,
                if self.tab == i { ROSE } else { MUTED },
            );
            offset += width(tab) + 2;
        }
        let busy = self.rows.iter().filter(|c| c.busy).count();
        if busy > 0 {
            txt(f, offset + 1, 0, w - offset - 1, &format!("▶ {busy}"), CYAN)
        }
        let model_w = if w >= 100 {
            25
        } else if w >= 78 {
            18
        } else {
            0
        };
        let title_x = if w >= 94 { 25 } else { 18 };
        let end = w - model_w;
        txt(f, 0, 1, w, &"─".repeat(w as usize), LOW);
        txt(f, 2, 2, 6, "ЧАС", MUTED);
        txt(f, 9, 2, title_x - 10, "ТЕКА", MUTED);
        txt(f, title_x, 2, 16, "РОЗМОВА", MUTED);
        txt(f, end, 2, model_w, "МОДЕЛЬ", MUTED);
        let top = 3;
        let footer = h - 4;
        self.page = (footer - top) as usize;
        let first = self
            .idx
            .saturating_sub(self.page / 2)
            .min(self.visible.len().saturating_sub(self.page));
        if self.visible.is_empty() {
            label(
                f,
                a,
                h / 2,
                if !self.filter.is_empty() {
                    "Збігів немає · Esc очистити"
                } else if self.refresh.is_none() {
                    "Читаю локальні чати…"
                } else {
                    "N  Новий Codex     O  Новий OpenCode"
                },
                CYAN,
            )
        }
        for (i, &r) in self.visible.iter().enumerate().skip(first).take(self.page) {
            let row = &self.rows[r];
            let y = top + (i - first) as u16;
            let sel = i == self.idx;
            if sel {
                f.buffer_mut()
                    .set_style(Rect::new(0, y, w, 1), Style::new().bg(FOCUS));
                txt(f, 0, y, 1, "❯", ROSE)
            }
            let opened = self.opened.contains(&(row.kind.clone(), row.id.clone()));
            if row.busy || opened {
                txt(f, 1, y, 1, if row.busy { "▶" } else { "◇" }, CYAN)
            }
            let stamp = Local
                .timestamp_opt(row.updated, 0)
                .single()
                .map(|d| {
                    d.format(if d.date_naive() == Local::now().date_naive() {
                        "%H:%M"
                    } else {
                        "%d.%m"
                    })
                    .to_string()
                })
                .unwrap_or_default();
            txt(f, 3, y, 5, &stamp, MUTED);
            let folder = std::path::Path::new(&row.detail)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("~");
            txt(
                f,
                9,
                y,
                title_x - 10,
                folder,
                if sel { CYAN } else { MUTED },
            );
            txt(
                f,
                title_x,
                y,
                end - title_x - 1,
                if row.title.trim().is_empty() {
                    "Без назви"
                } else {
                    &row.title
                },
                if sel { ROSE } else { TEXT },
            );
            txt(
                f,
                end,
                y,
                model_w,
                &row.model,
                if row.kind == "codex" { CYAN } else { PURPLE },
            );
        }
        txt(f, 0, footer, w, &"─".repeat(w as usize), LOW);
        if let Some(r) = self.selected() {
            txt(f, 1, footer + 1, w - 14, &r.title, ROSE);
            txt(
                f,
                w - 13,
                footer + 1,
                13,
                &format!("{} / {}", self.idx + 1, self.visible.len()),
                MUTED,
            );
            txt(
                f,
                1,
                footer + 2,
                w - 1,
                &format!(
                    "{}  ·  {}  ·  {}  ·  {}",
                    r.kind, r.model, r.extra, r.detail
                ),
                MUTED,
            );
        }
        if self.mode == Mode::Search || !self.filter.is_empty() {
            txt(
                f,
                0,
                h - 1,
                w,
                &format!(
                    "/ {}{}",
                    self.filter,
                    if self.mode == Mode::Search {
                        "▌"
                    } else {
                        "    Esc очистити"
                    }
                ),
                CYAN,
            )
        } else {
            txt(
                f,
                0,
                h - 1,
                w,
                "Enter чат  / пошук  Tab вкладки  J план  B AI  S ефекти  ? довідка  Q вихід",
                ROSE,
            )
        }
        if let Some((_, s)) = &self.notice {
            f.render_widget(Clear, Rect::new(0, h - 1, w, 1));
            txt(f, 0, h - 1, w, s, CYAN)
        }
    }
    fn overlay(&self, f: &mut Frame<'_>) {
        let lines: Vec<String> = match self.mode {
            Mode::Menu => ACTIONS
                .iter()
                .enumerate()
                .map(|(i, s)| format!("{}  {}", if i == self.menu { "❯" } else { " " }, s))
                .collect(),
            Mode::Help => [
                "CCX    ·    КЛАВІШІ",
                "↑ ↓   PgUp PgDn   навігація    Tab   джерело",
                "Enter   розмова     Пробіл   дії     /   пошук",
                "N   Codex    O   OpenCode    W   активна розмова",
                "P   ліміти     R   оновити     ▶   працює     ◇   відкрито",
                "J   планер    I   ідея    K   пам’ять    B   DeepSeek",
                "S   анімації   T   сцени    1…9 0 - = [ ]   вибір",
                "V   панель    F   повна сцена   A   далі   G   іскри",
                "Z   пауза     Esc   назад     Q   вихід",
            ]
            .map(String::from)
            .to_vec(),
            Mode::Quota => {
                let mut v = vec!["CODEX   ·   ЛІМІТИ".into()];
                if let Some(q) = &self.quota {
                    v.push(q["plan"].as_str().unwrap_or("").to_owned());
                    for win in q["windows"].as_array().into_iter().flatten() {
                        v.push(format!(
                            "{}    використано {}%   ·   скидання {}",
                            win["label"].as_str().unwrap_or(""),
                            win["used"],
                            win["reset"].as_str().unwrap_or("—")
                        ))
                    }
                } else {
                    v.push("Немає даних від Codex".into())
                }
                v.push("R   оновити      Esc   назад".into());
                v
            }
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
        let a = f.area();
        let (w, h) = (a.width, a.height);
        f.render_widget(Block::new().style(Style::new().bg(BASE).fg(TEXT)), a);
        if w < 72 || h < 14 {
            label(f, a, h / 2, "CCX  ·  72 × 14   Q вихід", ROSE);
            return;
        }
        let themed = self.opt("backdrop");
        if self.planner.active() {
            if themed {
                sky(f, a, self.clock)
            }
            self.planner.draw(f, self.clock);
            return;
        }
        if self.prefs.active() {
            self.prefs.draw(f, self.clock);
            return;
        }
        if self.intro > 0 {
            intro(
                f,
                a,
                self.intro,
                self.start.elapsed().as_secs_f64()
                    / self.prefs.get()["duration"].as_f64().unwrap_or(1.6),
                themed,
            );
            return;
        }
        if self.idle {
            let t = self.last.elapsed().as_secs_f64()
                - self.prefs.get()["delay"].as_f64().unwrap_or(60.);
            if let Some(ids) = self.prefs.get()["idle"]
                .as_array()
                .filter(|a| !a.is_empty())
            {
                effect(
                    f,
                    a,
                    ids[(t / 4.8) as usize % ids.len()].as_u64().unwrap_or(0) as usize,
                    t,
                    themed,
                );
                return;
            }
        }
        if themed {
            sky(f, a, self.clock)
        }
        if self.mode == Mode::Full {
            self.animate_scene(f, a, self.scene());
            return;
        }
        if self.mode == Mode::Gallery {
            for (i, name) in SCENES.iter().enumerate() {
                let x = if i < 7 { 1 } else { 26 };
                let y = 3 + i as u16 % 7;
                txt(
                    f,
                    x,
                    y,
                    24,
                    &format!(
                        "{} {} {}",
                        if i == self.gallery { "❯" } else { " " },
                        KEYS.as_bytes()[i] as char,
                        name
                    ),
                    if i == self.gallery { ROSE } else { MUTED },
                )
            }
            txt(
                f,
                1,
                0,
                w - 2,
                "╱╱ СЦЕНИ    ↑↓  вибір    Enter  зберегти    Esc  назад",
                CYAN,
            );
            self.animate_scene(f, Rect::new(49, 2, w - 50, h - 3), self.gallery);
            return;
        }
        let sidebar = if self.opt("split") && w >= 112 {
            (w / 3).clamp(36, 68)
        } else {
            0
        };
        self.listing(f, Rect::new(0, 0, w - sidebar, h));
        if sidebar > 0 {
            self.dashboard(f, Rect::new(w - sidebar + 2, 0, sidebar - 3, h))
        }
        self.overlay(f);
        if let Some((at, id)) = self.fx {
            let phase = at.elapsed().as_secs_f64() / 0.48;
            if phase < 1. {
                transition(f, w, id, phase);
            }
        }
    }
}
impl App {
    pub fn delay(&self) -> Duration {
        Duration::from_millis(
            if self.intro > 0
                || self.idle
                || self.prefs.active()
                || self
                    .fx
                    .as_ref()
                    .is_some_and(|(t, _)| t.elapsed().as_millis() < 480)
            {
                66
            } else if self.opt("paused") || !self.opt("split") && self.mode == Mode::List {
                225
            } else {
                100
            },
        )
    }
}
// Restrict action transitions to the divider so conversation titles stay readable.
fn transition(f: &mut Frame<'_>, w: u16, id: usize, t: f64) {
    let glyphs = [
        '◆', '∿', '◈', '⌖', '◉', '◫', '▐', '╱', '⌕', '◌', '┬', '┼', '✧', '▰', '⟩', '↗', '▥', '≈',
        '⇄', '◷', '◇', '▤', '╳', '↶',
    ];
    let glyph = glyphs[id.saturating_sub(9) % glyphs.len()];
    let ease = 1. - (1. - t).powi(3);
    let width = w as f64 - 1.;
    for x in 0..w {
        let u = x as f64 / width;
        let dist = match id {
            10 | 17 | 26 => (u * 3. - t * 2.).rem_euclid(1.) * width / 3.,
            11 | 16 | 22 | 29 => (u - (t * std::f64::consts::PI).sin()).abs() * width,
            12 | 18 | 21 | 25 | 31 => ((2. * u - 1.).abs() - (1. - ease)).abs() * width * 0.5,
            13 | 19 | 23 | 28 | 30 => ((2. * u - 1.).abs() - ease).abs() * width * 0.5,
            15 | 24 | 27 | 32 => (1. - u - ease).abs() * width,
            _ => (u - ease).abs() * width,
        };
        if dist < 6. {
            let color = if dist < 0.85 {
                ROSE
            } else if dist < 2. {
                CYAN
            } else {
                PURPLE
            };
            f.buffer_mut()[(x, 1)]
                .set_char(if dist < 0.85 { glyph } else { '─' })
                .set_fg(color);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn keys_and_wrap() {
        assert_eq!(keymap('и'), 'b');
        assert_eq!(keymap('і'), 's');
        assert_eq!(move_index(0, -1, 4), 3);
        assert_eq!(move_index(9, 10, 0), 0)
    }
}
