//! Keyboard navigation, layout and real catalog selection for Orbita.
mod chats;
mod themes;

use super::*;
#[cfg(test)]
use crate::accounts::Account;
use crate::space::{INK, Pad, SCENES as NEW, ease, mix, scene_id};
use std::f64::consts::TAU;
const PAGES: [&str; 5] = ["Розмови", "Планер", "Асистент", "Сцени", "Пульт"];
const LENGTH: [usize; 7] = [6, 4, 4, 2, 2, 3, 6];
type MapReturn = (usize, Option<(Instant, f64, f64)>);
#[derive(Default, Clone, Copy, PartialEq, Debug)]
enum View {
    #[default]
    Chats,
    Agents,
    Details,
    Gallery,
    Deck,
}
#[derive(Default)]
pub(super) struct Nav {
    pub map: bool,
    pub wide: bool,
    pub dest: usize,
    pub knobs: [usize; 7],
    pub stamp: Option<Instant>,
    view: View,
    knob: usize,
    cur: usize,
    full: bool,
    tween: Option<(Instant, f64, f64)>,
    map_return: Option<MapReturn>,
    agent_sel: Option<(Account, String, String)>,
}
impl Nav {
    pub fn new(flag: &str) -> Self {
        let mut knobs = crate::settings::orbit_load();
        for (v, n) in knobs.iter_mut().zip(LENGTH) {
            *v = (*v).min(n - 1);
        }
        let view = match flag {
            "--scenes" => View::Gallery,
            "--settings" => View::Deck,
            _ => View::Chats,
        };
        Self {
            map: flag.is_empty() || flag == "--orbit",
            knobs,
            cur: knobs[0].min(NEW.len() - 1),
            view,
            ..Default::default()
        }
    }
    pub fn speed(&self) -> f64 {
        (self.knobs[1] + 1) as f64 * 0.5
    }
    fn tween(&self, base: usize) -> f64 {
        self.position_at(base, Instant::now())
    }
    fn position_at(&self, base: usize, now: Instant) -> f64 {
        let Some((at, from, to)) = self.tween else {
            return base as f64;
        };
        let duration = [0., 0.22, 0.42][self.knobs[5]];
        let elapsed = now.saturating_duration_since(at).as_secs_f64();
        if elapsed >= duration {
            return to;
        }
        from + (to - from) * ease(elapsed / duration)
    }
    fn rotate(&mut self, delta: isize, now: Instant) {
        // Only the page index wraps. The planet and its rings keep rotating
        // through positions ... -1, 0, 1 ... 4, 5, 6, even after settling.
        let from = self.position_at(self.dest, now);
        let target = self.tween.map_or(self.dest as f64, |(_, _, to)| to);
        self.dest = move_index(self.dest, delta, PAGES.len());
        self.tween = Some((now, from, target + delta as f64));
    }
    pub fn moving(&self) -> bool {
        self.tween
            .is_some_and(|(at, _, _)| at.elapsed().as_millis() < 420)
    }
}
fn direction(k: K) -> isize {
    match k {
        K::Left | K::Up | K::BackTab => -1,
        K::Right | K::Down | K::Tab => 1,
        _ => 0,
    }
}
fn page_key(k: K) -> Option<usize> {
    match k {
        K::Char(c @ '1'..='5') => Some(c as usize - '1' as usize),
        K::Char('j' | 'J') => Some(1),
        K::Char('b' | 'B') => Some(2),
        K::Char('t' | 'T') => Some(3),
        K::Char('s' | 'S') => Some(4),
        _ => None,
    }
}
fn stamp(row: &Chat) -> String {
    Local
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
        .unwrap_or_else(|| "—".into())
}
fn folder(row: &Chat) -> &str {
    std::path::Path::new(&row.detail)
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or("~")
}
fn name(row: &Chat) -> &str {
    if row.title.trim().is_empty() {
        "Без назви"
    } else {
        &row.title
    }
}
fn provider_name(kind: &str) -> String {
    let kind = kind.trim();
    if kind.is_empty() {
        return "Інший".into();
    }
    match kind.to_ascii_lowercase().as_str() {
        "codex" => "Codex".into(),
        "opencode" => "OpenCode".into(),
        "gemini" => "Gemini".into(),
        "claude" => "Claude".into(),
        "zcode" => "ZCode".into(),
        _ => {
            let mut out = String::new();
            let mut upper = true;
            for c in kind.chars() {
                if c.is_alphanumeric() {
                    if upper {
                        out.extend(c.to_uppercase());
                        upper = false;
                    } else {
                        out.extend(c.to_lowercase());
                    }
                } else {
                    if !out.is_empty() && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    upper = true;
                }
            }
            let out = out.trim().to_string();
            if out.is_empty() {
                "Інший".into()
            } else {
                out
            }
        }
    }
}
fn tab_label(raw: &str) -> String {
    if raw == "Усі" {
        "Усі".into()
    } else {
        provider_name(raw)
    }
}
fn provider_color(kind: &str) -> Color {
    if kind.eq_ignore_ascii_case("codex") {
        CYAN
    } else if kind.eq_ignore_ascii_case("opencode") || kind.eq_ignore_ascii_case("claude") {
        ROSE
    } else {
        PURPLE
    }
}
fn account_icon(account: Account) -> &'static str {
    ["★", "▲", "◆", "●", "✚", "■", "☾", "✿"][account.index()]
}
fn title(row: &Chat) -> String {
    if row.kind.eq_ignore_ascii_case("codex") {
        format!("{} Codex", account_icon(row.account))
    } else {
        provider_name(&row.kind)
    }
}
fn row_color(row: &Chat) -> Color {
    if row.kind.eq_ignore_ascii_case("codex") {
        account_color(row.account)
    } else {
        provider_color(&row.kind)
    }
}
fn indicator(row: &Chat) -> (&'static str, Color) {
    if row.busy {
        ("▶", CYAN)
    } else if row.opened {
        ("◇", PURPLE)
    } else {
        ("·", MUTED)
    }
}
fn status(row: &Chat) -> (&'static str, Color) {
    if row.busy {
        ("▶  Працює", CYAN)
    } else if row.opened {
        ("◇  Відкрито", PURPLE)
    } else {
        ("·  Збережено", MUTED)
    }
}
fn source_tabs(rows: &[Chat]) -> Vec<String> {
    super::sources(rows)
}
fn paint(p: &mut Pad<'_>, x: u16, y: u16, max: u16, text: &str, style: Style, filter: &str) {
    if max == 0 || x >= p.w || y >= p.h {
        return;
    }
    let max = max.min(p.w - x);
    p.write(x, y, max, text, style);
    if filter.is_empty() {
        return;
    }
    let hay = text.to_lowercase();
    for term in filter.split_whitespace() {
        let lower = term.to_lowercase();
        if lower.is_empty() {
            continue;
        }
        let Some(k) = hay.find(&lower) else { continue };
        let (Some(pre), Some(hit)) = (text.get(..k), text.get(k..k + lower.len())) else {
            continue;
        };
        let at = width(pre);
        if at < max {
            p.write(x + at, y, max - at, hit, Style::new().fg(BASE).bg(ROSE));
        }
    }
}
impl App {
    pub(super) fn busy_count(&self) -> usize {
        self.rows.iter().filter(|r| !r.child && r.busy).count()
    }
    fn active_visible(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.visible
            .iter()
            .enumerate()
            .filter_map(move |(pos, &raw)| {
                let row = self.rows.get(raw)?;
                (row.busy && !row.child).then_some((pos, raw))
            })
    }
    fn first_active(&self) -> Option<usize> {
        self.active_visible().next().map(|(pos, _)| pos)
    }
    fn remember_agent(&mut self) {
        let current = self
            .active_visible()
            .find(|&(pos, _)| pos == self.idx)
            .map(|(_, raw)| raw);
        let same = match (&self.nav.agent_sel, current) {
            (Some((account, kind, id)), Some(raw)) => {
                let row = &self.rows[raw];
                *account == row.account && *kind == row.kind && *id == row.id
            }
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.nav.agent_sel = current.map(|raw| {
                let row = &self.rows[raw];
                (row.account, row.kind.clone(), row.id.clone())
            });
        }
    }
    fn map_destination(&self) -> usize {
        if self.planner.active() {
            self.planner.destination()
        } else {
            match self.nav.view {
                View::Gallery => 3,
                View::Deck => 4,
                _ => 0,
            }
        }
    }
    fn open_map(&mut self) {
        if self.nav.map {
            return;
        }
        self.nav.map_return = Some((self.nav.dest, self.nav.tween));
        self.nav.dest = self.map_destination();
        self.nav.map = true;
        self.nav.tween = None;
    }
    fn cancel_map(&mut self) {
        if let Some((dest, tween)) = self.nav.map_return.take() {
            self.nav.dest = dest;
            self.nav.tween = tween;
        }
        self.nav.map = false;
    }
    fn go(&mut self, dest: usize) {
        let from_map = self.nav.map_return.take();
        self.nav.map = false;
        let same = if self.planner.active() {
            dest != 0 && self.planner.destination() == dest
        } else {
            matches!((self.nav.view, dest), (View::Gallery, 3) | (View::Deck, 4))
        };
        if same {
            if let Some((_, tween)) = from_map {
                self.nav.tween = tween;
            }
            return;
        }
        self.nav.dest = dest;
        self.nav.tween = None;
        self.nav.full = false;
        self.nav.view = View::Chats;
        self.mode = Mode::List;
        self.frozen = None;
        self.planner.leave_view();
        match dest {
            1 | 2 => {
                let chat = self.selected().cloned();
                self.planner
                    .open(if dest == 1 { 'j' } else { 'b' }, chat.as_ref());
            }
            3 => {
                self.nav.view = View::Gallery;
                self.nav.cur = self.nav.knobs[0].min(NEW.len() - 1);
            }
            4 => self.nav.view = View::Deck,
            _ => {}
        }
    }
    fn store_knobs(&mut self) {
        if crate::settings::orbit_save(&self.nav.knobs).is_err() {
            self.tell("Не вдалося зберегти налаштування Орбіти")
        }
    }
    fn switch_tab(&mut self, target: usize) {
        let tabs = source_tabs(&self.rows);
        if tabs.is_empty() {
            return;
        }
        let target = target.min(tabs.len() - 1);
        if target == self.tab {
            return;
        }
        let old_idx = self.idx;
        let picked = self.visible.get(old_idx).map(|&r| {
            let row = &self.rows[r];
            (row.account, row.kind.clone(), row.id.clone())
        });
        self.tab = target;
        self.refilter();
        if let Some((account, kind, id)) = picked
            && let Some(pos) = self.visible.iter().position(|&r| {
                let row = &self.rows[r];
                row.account == account && row.kind == kind && row.id == id
            })
        {
            self.idx = pos;
            return;
        }
        self.idx = if self.visible.is_empty() {
            0
        } else {
            old_idx.min(self.visible.len() - 1)
        };
    }
    fn cycle_tab(&mut self, step: isize) {
        let n = source_tabs(&self.rows).len();
        if n == 0 {
            return;
        }
        let cur = self.tab.min(n - 1);
        let next = move_index(cur, step, n);
        self.switch_tab(next);
    }
    fn select_visible(&mut self, k: K) {
        let len = self.visible.len();
        if len == 0 {
            self.idx = 0;
            return;
        }
        let j = self.idx.min(len - 1);
        let page = self.page.max(1);
        let n = match k {
            K::Home => 0,
            K::End => len - 1,
            K::PageUp => j.saturating_sub(page),
            K::PageDown => (j + page).min(len - 1),
            _ => move_index(j, direction(k), len),
        };
        self.idx = n;
    }
    pub(super) fn normal_list(&self) -> bool {
        self.mode == Mode::List
            && self.nav.view == View::Chats
            && !self.nav.map
            && !self.nav.full
            && !self.planner.active()
    }
    fn select_active(&mut self, k: K) {
        let mut total = 0usize;
        let mut at = None;
        for (pos, _) in self.active_visible() {
            if pos == self.idx && at.is_none() {
                at = Some(total);
            }
            total += 1;
        }
        if total == 0 {
            self.idx = 0;
            self.nav.agent_sel = None;
            return;
        }
        let j = at.unwrap_or(0);
        let page = self.page.max(1);
        let n = match k {
            K::Home => 0,
            K::End => total - 1,
            K::PageUp => j.saturating_sub(page),
            K::PageDown => (j + page).min(total - 1),
            _ => move_index(j, direction(k), total),
        };
        let next = self.active_visible().nth(n).map(|(pos, _)| pos);
        if let Some(pos) = next {
            self.idx = pos;
        }
        self.remember_agent();
    }
    pub(super) fn orbit_key(&mut self, k: KeyEvent, code: K) -> Option<bool> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let delta = direction(code);
        let open = ctrl && code == K::Char('p');
        let space = code == K::Char(' ');
        if self.nav.map {
            if matches!(code, K::Char('q' | 'Q')) {
                return Some(true);
            }
            if open || code == K::Esc {
                self.cancel_map();
                return Some(false);
            }
            if space || code == K::Enter {
                self.go(self.nav.dest);
                return Some(false);
            }
            if code == K::Char('[') || code == K::Char(']') {
                let step = if code == K::Char('[') { -1 } else { 1 };
                self.nav.knobs[6] = move_index(self.nav.knobs[6], step, NEW.len());
                self.store_knobs();
                return Some(false);
            }
            if delta != 0 {
                self.nav.rotate(delta, Instant::now());
            } else if let Some(i) = page_key(code) {
                self.go(i);
            } else if matches!(
                code,
                K::Char('r' | 'R' | 'n' | 'o' | 'i' | 'k' | '?' | 'w' | 'p' | '/')
            ) {
                self.go(0);
                return self.orbit_key(k, code);
            }
            return Some(false);
        }
        if open {
            self.open_map();
            return Some(false);
        }
        if self.planner.active() {
            if space && self.planner.can_navigate(false) {
                self.open_map();
                return Some(false);
            }
            return None;
        }
        if self.mode == Mode::Search {
            if matches!(code, K::Left | K::Right | K::Tab | K::BackTab) {
                self.cycle_tab(direction(code));
                return Some(false);
            }
            return None;
        }
        if space
            && matches!(
                self.mode,
                Mode::List | Mode::Help | Mode::Menu | Mode::Quota
            )
        {
            self.open_map();
            return Some(false);
        }
        if self.mode != Mode::List {
            return None;
        }
        if code == K::Char('q') {
            return Some(true);
        }
        if code == K::Char('z') {
            self.prefs.set("paused", json!(!self.opt("paused")));
            return Some(false);
        }
        if code == K::Char('g') {
            self.hit = self.clock;
            return Some(false);
        }
        if code == K::Char('f') || self.nav.full {
            if matches!(code, K::Char('f') | K::Esc) {
                self.nav.full = !self.nav.full
            } else if delta != 0 {
                if self.nav.view == View::Gallery {
                    self.nav.cur = move_index(self.nav.cur, delta, NEW.len())
                } else {
                    self.nav.knobs[0] = move_index(self.nav.knobs[0], delta, NEW.len());
                    self.store_knobs()
                }
            } else if code == K::Enter {
                self.nav.full = false;
                if self.nav.view == View::Gallery {
                    self.nav.knobs[0] = self.nav.cur.min(NEW.len() - 1);
                    self.store_knobs();
                    self.go(0)
                }
            }
            return Some(false);
        }
        if let Some(i) = page_key(code) {
            self.go(i);
            return Some(false);
        }
        if code == K::Esc && self.nav.view != View::Chats {
            if self.nav.view == View::Agents {
                self.nav.agent_sel = None;
            }
            self.nav.view = View::Chats;
            self.nav.tween = None;
            return Some(false);
        }
        if self.nav.view == View::Gallery {
            if delta != 0 {
                let old = self.nav.cur;
                let from = self.nav.tween(old);
                self.nav.cur = move_index(old, delta, NEW.len());
                self.nav.tween = Some((Instant::now(), from, self.nav.cur as f64))
            } else if code == K::Enter {
                self.nav.knobs[0] = self.nav.cur.min(NEW.len() - 1);
                self.store_knobs();
                self.go(0)
            }
            return Some(false);
        }
        if self.nav.view == View::Deck {
            if matches!(code, K::Left | K::Right | K::Tab | K::BackTab) {
                self.nav.knob = move_index(self.nav.knob, delta, LENGTH.len())
            }
            if matches!(code, K::Up | K::Down) {
                let i = self.nav.knob;
                self.nav.knobs[i] = move_index(self.nav.knobs[i], -delta, LENGTH[i]);
                self.store_knobs();
            }
            return Some(false);
        }
        if self.nav.view == View::Agents
            && matches!(code, K::Enter | K::Char('d' | 'm'))
            && self.selected().is_none_or(|r| !r.busy)
        {
            return Some(false);
        }
        if code == K::Char('d') {
            if self.selected().is_some() {
                self.nav.view = if self.nav.view == View::Details {
                    View::Chats
                } else {
                    View::Details
                }
            }
            return Some(false);
        }
        if code == K::Char('w') {
            if self.nav.view == View::Agents {
                self.nav.agent_sel = None;
                self.nav.view = View::Chats
            } else {
                self.filter.clear();
                self.tab = 0;
                self.refilter();
                self.nav.view = View::Agents;
                self.idx = self.first_active().unwrap_or(0);
                self.remember_agent();
            }
            return Some(false);
        }
        if code == K::Char('m') {
            self.frozen = self.selected().cloned();
            self.menu = 0;
            self.mode = Mode::Menu;
            return Some(false);
        }
        if code == K::Char('a') {
            self.nav.knobs[0] = move_index(self.nav.knobs[0], 1, NEW.len());
            self.store_knobs();
            return Some(false);
        }
        if code == K::Char('/') {
            self.nav.view = View::Chats
        }
        let vertical = matches!(
            code,
            K::Up | K::Down | K::Home | K::End | K::PageUp | K::PageDown
        );
        let horizontal = matches!(code, K::Left | K::Right | K::Tab | K::BackTab);
        match self.nav.view {
            View::Chats => {
                if vertical {
                    self.select_visible(code);
                    return Some(false);
                }
                if horizontal {
                    self.cycle_tab(direction(code));
                    return Some(false);
                }
            }
            View::Agents => {
                if vertical || horizontal {
                    self.select_active(code);
                    return Some(false);
                }
            }
            View::Details => {
                if vertical {
                    self.select_visible(code);
                    return Some(false);
                }
            }
            View::Gallery | View::Deck => {}
        }
        None
    }
}
const ICONS: [[&str; 8]; 5] = [
    [
        "1111111100",
        "1000000100",
        "1011100111",
        "1000000101",
        "1111111101",
        "0011000001",
        "0010111111",
        "0000000010",
    ],
    [
        "0100000010",
        "1111111111",
        "1000000001",
        "1111111111",
        "1000000101",
        "1001001001",
        "1000110001",
        "1111111111",
    ],
    [
        "0000110000",
        "0010110100",
        "0110110110",
        "1110110111",
        "1110110111",
        "0110110110",
        "0010110100",
        "0000110000",
    ],
    [
        "1111111111",
        "1000000101",
        "1000100001",
        "1001110001",
        "1011011011",
        "1110001111",
        "1100000111",
        "1111111111",
    ],
    [
        "0011000000",
        "1111111111",
        "0011000000",
        "0000000110",
        "1111111111",
        "0000000110",
        "0110000000",
        "1111111111",
    ],
];
impl App {
    fn draw_map(&self, p: &mut Pad<'_>) {
        let t = self.clock;
        let pos = self.nav.tween(self.nav.dest);
        if self.nav.knobs[6] != 3 {
            themes::draw(self, p, self.nav.knobs[6], pos);
            return;
        }
        let (w, h) = (p.w, p.h);
        let busy = self.busy_count();
        p.head("О Р Б І Т А", t, busy);
        if w < 84 || h < 29 {
            p.art(Rect::new(w / 2, 3, w / 2, h - 6), t, 3, pos * 0.55);
            for (j, n) in PAGES.iter().enumerate() {
                let y = 3 + j as u16 * ((h - 7) / 4);
                if j == self.nav.dest {
                    p.highlight(1, y, w / 2 - 2, ROSE);
                }
                p.text(
                    4,
                    y,
                    &format!("{}   {n}", j + 1),
                    if j == self.nav.dest { INK } else { MUTED },
                )
            }
            p.foot(
                &[
                    ("↑ ↓", "розділ"),
                    ("Space · Enter", "відкрити"),
                    ("[ ]", "карта"),
                    ("Esc", "назад"),
                    ("Q", "вихід"),
                ],
                false,
            );
            return;
        }
        p.art(Rect::new(0, 3, w, h - 9), t, 3, pos * 0.55);
        let (cx, cy) = (w as f64 * 0.5, (h as f64 - 3.) * 0.5);
        let (rx, ry) = (w as f64 * 0.37, (h as f64 - 13.) * 0.5);
        for (b, c) in [
            (0., Color::Rgb(75, 39, 109)),
            (0.85, Color::Rgb(40, 20, 62)),
        ] {
            p.path(750, c, |f| {
                (
                    cx + (rx + 4. * b) * (TAU * f).sin(),
                    cy + (ry + b) * (TAU * f).cos(),
                )
            })
        }
        for k in 0..5 {
            p.path(60, if k % 2 == 0 { CYAN } else { PURPLE }, |f| {
                let a = k as f64 * TAU / 5. + t * 0.32 + 0.22 * f;
                (cx + rx * a.sin(), cy + ry * a.cos())
            })
        }
        let page_pos = pos.rem_euclid(PAGES.len() as f64);
        let mut spots = [(0u16, 0u16); PAGES.len()];
        for i in 0..PAGES.len() {
            let a = (i as f64 - page_pos) * TAU / PAGES.len() as f64;
            let x = (cx + rx * a.sin()).floor() as u16;
            let y = (cy + ry * a.cos()).floor() as u16;
            spots[i] = (x, y);
            let hot = self.nav.dest == i;
            let top = y.saturating_sub(3);
            p.clear(Rect::new(
                x.saturating_sub(10),
                top,
                21,
                7u16.min(h.saturating_sub(top)),
            ));
            p.glyph(x.saturating_sub(5), top, &ICONS[i], hot);
        }
        for (i, &(x, y)) in spots.iter().enumerate() {
            let hot = self.nav.dest == i;
            let label = format!("  {}   {}  ", ["R", "J", "B", "T", "S"][i], PAGES[i]);
            let label_y = y.saturating_add(2).min(h.saturating_sub(5));
            if hot {
                let summary = match i {
                    0 => format!(
                        "Чатів {}  ·  Активних {busy}",
                        self.rows.iter().filter(|r| !r.child).count()
                    ),
                    1 => format!("На сьогодні  {}", self.planner.pending_today()),
                    2 => "3 режими".into(),
                    3 => format!("{} сцен  ·  галерея", NEW.len()),
                    _ => format!("{} регуляторів", LENGTH.len()),
                };
                p.tag(x, label_y, &label, ROSE);
                let summary_y = label_y.saturating_add(1).min(h.saturating_sub(5));
                p.mid(x, summary_y, &summary, CYAN);
                if x >= 13 {
                    p.text(x - 13, label_y, "›", ROSE);
                }
                let right = x.saturating_add(13);
                if right < w {
                    p.text(right, label_y, "‹", ROSE);
                }
            } else {
                p.mid(x, label_y, &label, TEXT)
            }
        }
        p.foot(
            &[
                ("← →", "обернути"),
                ("Enter", "відкрити"),
                ("1–5", "перейти"),
                ("[ ]", "карта"),
                ("Esc", "назад"),
                ("Q", "вихід"),
            ],
            false,
        )
    }
    fn draw_gallery(&self, p: &mut Pad<'_>) {
        let (w, h) = (p.w, p.h);
        p.head("Сцени", self.clock, self.busy_count());
        if w < 126 || h < 25 {
            p.art(
                Rect::new(1, 3, w - 2, h - 9),
                self.clock,
                scene_id(self.nav.cur),
                0.,
            );
            p.mid(w / 2, h - 5, NEW[self.nav.cur], INK);
        } else {
            let pos = self.nav.tween(self.nav.cur);
            let total = w - 4;
            let base = total / 7;
            let grow = total - base * 6;
            let mut x = 2;
            for (i, label) in NEW.iter().enumerate() {
                let hot = i == self.nav.cur;
                let factor = (1. - (i as f64 - pos).abs()).max(0.);
                let end = if i + 1 == NEW.len() {
                    w - 2
                } else {
                    (x + base + (grow as f64 * factor).round() as u16).min(w - 2)
                };
                let span = end.saturating_sub(x + 2);
                p.clip(
                    x + 1,
                    5,
                    span,
                    &format!("0{}   {label}", i + 1),
                    if hot { INK } else { MUTED },
                );
                let area = Rect::new(x, 7, span, h - 17);
                p.art(area, self.clock, scene_id(i), 0.);
                if !hot {
                    for pt in area.positions() {
                        let cell = &mut p.b[pt];
                        cell.fg = mix(BASE, cell.fg, 0.58 + 0.42 * factor)
                    }
                }
                p.line(x, h - 9, span, if hot { ROSE } else { LOW });
                if self.nav.knobs[0] == i {
                    p.clip(x + 1, h - 7, span, "◆  На головній", CYAN)
                } else if hot {
                    p.clip(x + 1, h - 7, span, "Enter  обрати", ROSE)
                }
                x = end;
            }
        }
        p.foot(
            &[
                ("← →", "сцена"),
                ("Enter", "обрати"),
                ("F", "повна"),
                ("Z", "пауза"),
                ("Esc", "назад"),
            ],
            true,
        )
    }
    fn draw_deck(&self, p: &mut Pad<'_>) {
        let (w, h) = (p.w, p.h);
        let items: [(&str, &[&str]); 7] = [
            ("Сцена", &NEW[..]),
            ("Темп", &["½×", "1×", "1½×", "2×"]),
            ("Світло", &["25%", "50%", "75%", "100%"]),
            ("Акцент", &["Ціан", "Рожевий"]),
            ("Підказки", &["Сховати", "Показати"]),
            ("Рух меню", &["Миттєво", "Швидко", "Плавно"]),
            ("Карта", &NEW[..]),
        ];
        p.head("Пульт", self.clock, self.busy_count());
        let compact = w < 130 || h < 31;
        for (j, (title, options)) in items.iter().enumerate() {
            let hot = self.nav.knob == j;
            let n = self.nav.knobs[j];
            if compact {
                let y = j as u16 + 4;
                if hot {
                    p.highlight(1, y, w / 2 - 2, ROSE)
                }
                p.text(3, y, title, MUTED);
                p.right(w / 2 - 3, y, options[n], if hot { INK } else { PURPLE });
            } else {
                let x = 2 + ((w as usize - 4) * (2 * j + 1) / 14) as u16;
                p.dial(
                    x,
                    h - 14,
                    4.4_f64.min(w as f64 / 42.),
                    n,
                    options.len(),
                    hot,
                );
                p.mid(x, h - 14, options[n], if hot { INK } else { TEXT });
                if hot {
                    p.tag(x, h - 8, &format!("  {title}  "), ROSE);
                    p.mid(x, h - 6, "↑   ↓", CYAN)
                } else {
                    p.mid(x, h - 8, title, PURPLE)
                }
            }
        }
        p.foot(
            &[("← →", "регулятор"), ("↑ ↓", "змінити"), ("Esc", "назад")],
            true,
        )
    }
    fn limits(&self, p: &mut Pad<'_>, x: u16, y: u16, w: u16) {
        let half = (w / 2).max(1);
        let span = half.saturating_sub(4).max(1);
        for (i, account) in self.pair().into_iter().enumerate() {
            if self.removed[account.index()] {
                continue;
            }
            let ax = x + i as u16 * half;
            let slot = self.quota_slot(account);
            let c = account_color(account);
            let plan = slot.value.as_ref().map_or("—", quota_plan);
            let alias = slot
                .value
                .as_ref()
                .and_then(|q| q["alias"].as_str())
                .unwrap_or("");
            p.clip(
                ax,
                y,
                span,
                &format!("{}  ·  {}  {}", account.label(), plan, alias),
                c,
            );
            if !self.account_ready(account) {
                p.clip(ax, y + 2, span, "P → L  увійти", MUTED);
                continue;
            }
            let Some(q) = slot.value.as_ref() else {
                p.clip(ax, y + 2, span, &quota_missing(account, slot), MUTED);
                continue;
            };
            let windows = q
                .get("windows")
                .and_then(|v| v.as_array())
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            if windows.is_empty() {
                p.clip(ax, y + 2, span, "Немає даних", MUTED);
                continue;
            }
            for (j, win) in windows.iter().take(3).enumerate() {
                let row = y + 2 + j as u16 * 2;
                let left = quota_left(win);
                let value = left.map_or_else(|| "—".to_string(), |pc| format!("{pc:.0}%"));
                let value_text = format!("залишок {value}");
                let value_w = width(&value_text).min(span);
                p.clip(
                    ax,
                    row,
                    span.saturating_sub(value_w).saturating_sub(1),
                    quota_label(win, j),
                    c,
                );
                p.clip(ax + span - value_w, row, value_w, &value_text, INK);
                let reset = format!("скидання {}", quota_reset(win));
                let reset_w = width(&reset).min(span.saturating_sub(2).max(1));
                let bar_w = span.saturating_sub(reset_w).saturating_sub(1).max(1);
                p.bar(ax, row + 1, bar_w, left.unwrap_or_default(), c);
                p.clip(ax + span - reset_w, row + 1, reset_w, &reset, TEXT);
            }
        }
    }
}
impl App {
    fn draw_agents(&self, p: &mut Pad<'_>) {
        let (w, h) = (p.w, p.h);
        let mut total = 0usize;
        let mut at = None;
        for (pos, _) in self.active_visible() {
            if pos == self.idx && at.is_none() {
                at = Some(total);
            }
            total += 1;
        }
        p.head("Активні агенти", self.clock, total);
        let n = if w >= 128 && total > 1 { 2 } else { 1 };
        let pos = at.unwrap_or(0);
        if total == 0 {
            p.art(
                Rect::new(1, 3, w.saturating_sub(2), h.saturating_sub(10)),
                self.clock,
                3,
                0.,
            );
            p.mid(w / 2, h.saturating_sub(6), "Немає активних чатів", MUTED);
        }
        let start = pos / n * n;
        for (j, (visible_pos, raw)) in self.active_visible().skip(start).take(n).enumerate() {
            let row = &self.rows[raw];
            let x = 2 + j as u16 * (w / n as u16);
            let span = (w / n as u16).saturating_sub(5);
            let c = row_color(row);
            let selected = visible_pos == self.idx;
            if selected {
                p.highlight(x, 4, span, ROSE);
                p.bold(
                    x + 2,
                    4,
                    &format!("◆ {:02}/{:02}   {}", start + j + 1, total, title(row)),
                    INK,
                );
            } else {
                p.bold(
                    x,
                    4,
                    &format!("{:02}/{:02}   {}", start + j + 1, total, title(row)),
                    c,
                );
            }
            p.right(x + span, 4, "▶  працює", CYAN);
            let ah = (h - 18).max(4);
            p.art(
                Rect::new(x, 6, span, ah),
                self.clock + 2. * j as f64,
                5,
                j as f64 * 2.,
            );
            p.clip(x + 2, h - 11, span.saturating_sub(4), name(row), INK);
            p.clip(
                x + 2,
                h - 9,
                span.saturating_sub(4),
                &format!("{}   /   {}", row.model, row.detail),
                MUTED,
            );
            p.text(
                x + 2,
                h - 6,
                &format!("Оновлено   {}", stamp(row)),
                if selected { ROSE } else { c },
            );
            if selected {
                p.line(x, h - 5, span, ROSE)
            }
        }
        p.foot(
            &[
                ("← → · Tab", "агент"),
                ("Enter", "відкрити"),
                ("W · Esc", "усі чати"),
            ],
            true,
        )
    }
    fn show_art(&self, f: &mut Frame<'_>, a: Rect, scene: usize) {
        let mut p = Pad::new(f.buffer_mut());
        let turn = if scene == 1 {
            0.0
        } else {
            self.idx as f64 * 0.24
        };
        p.art(a, self.clock, scene_id(scene), turn);
        let elapsed = self.clock - self.hit;
        if (0.0..0.95).contains(&elapsed) && !self.opt("paused") {
            let r = 1. - (1. - elapsed).powi(3);
            for i in 0..52 {
                let angle = TAU * i as f64 / 52.;
                let size = 0.25 + 0.43 * (angle * 3. + elapsed).cos().abs();
                let c = mix(BASE, if i % 2 == 0 { CYAN } else { ROSE }, 1. - elapsed);
                p.path(8, c, |v| {
                    let d = size * r * (1. - 0.22 * v * (1. - elapsed));
                    (
                        a.x as f64 + a.width as f64 * (0.5 + d * angle.cos()),
                        a.y as f64 + a.height as f64 * (0.5 + d * angle.sin()),
                    )
                });
            }
        }
    }
    pub(super) fn orbit_draw(&mut self, f: &mut Frame<'_>) -> bool {
        let a = f.area();
        let (w, h) = (a.width, a.height);
        let sc = self.nav.knobs[0];
        if self.nav.map {
            self.draw_map(&mut Pad::new(f.buffer_mut()));
            return true;
        }
        if self.nav.full {
            self.show_art(
                f,
                a,
                if self.nav.view == View::Gallery {
                    self.nav.cur
                } else {
                    sc
                },
            );
            return true;
        }
        if self.mode == Mode::Quota && h >= 24 {
            let mut p = Pad::new(f.buffer_mut());
            p.head(
                &format!(
                    "Ліміти Codex {} / {}",
                    self.pair()[0].label(),
                    self.pair()[1].label()
                ),
                self.clock,
                self.busy_count(),
            );
            p.art(
                Rect::new(5, 3, w.saturating_sub(10), h.saturating_sub(18)),
                self.clock,
                5,
                0.,
            );
            self.limits(&mut p, 6, h - 13, w.saturating_sub(10));
            p.foot(
                &[
                    ("R", "оновити"),
                    (
                        "L",
                        if self.account.index() < 2 {
                            "вхід Codex B"
                        } else {
                            "увійти"
                        },
                    ),
                    ("+", "додати"),
                    ("C", "далі"),
                    ("Esc", "повернутися"),
                ],
                true,
            );
            return true;
        }
        match self.nav.view {
            View::Deck => {
                self.draw_deck(&mut Pad::new(f.buffer_mut()));
                let art_scene = if self.nav.knob == 6 {
                    self.nav.knobs[6]
                } else {
                    sc
                };
                self.show_art(
                    f,
                    if w < 130 || h < 31 {
                        Rect::new(w / 2, 3, w / 2, h - 6)
                    } else {
                        Rect::new(2, 3, w - 4, h - 24)
                    },
                    art_scene,
                )
            }
            View::Gallery => self.draw_gallery(&mut Pad::new(f.buffer_mut())),
            View::Agents | View::Details if h < 23 => {
                let mut p = Pad::new(f.buffer_mut());
                let agents = self.nav.view == View::Agents;
                p.head(
                    if agents {
                        "Активні агенти"
                    } else {
                        "Деталі розмови"
                    },
                    self.clock,
                    self.busy_count(),
                );
                if let Some(r) = self.selected().filter(|r| !agents || r.busy) {
                    p.bold(3, 3, &title(r), row_color(r));
                    p.text(17, 3, status(r).0, status(r).1);
                    p.right(w - 3, 3, &stamp(r), PURPLE);
                    p.clip(3, 5, w - 6, name(r), INK);
                    p.clip(3, 7, w - 6, &r.detail, MUTED);
                    p.clip(3, 9, w - 6, &r.model, PURPLE);
                } else {
                    p.mid(w / 2, h / 2, "Немає розмов", MUTED)
                }
                p.foot(
                    if agents {
                        &[
                            ("← → · Tab", "агент"),
                            ("Enter", "відкрити"),
                            ("W · Esc", "усі чати"),
                        ][..]
                    } else {
                        &[("↑ ↓", "вибір"), ("Enter", "чат"), ("Esc", "назад")][..]
                    },
                    true,
                )
            }
            View::Agents => self.draw_agents(&mut Pad::new(f.buffer_mut())),
            View::Details => {
                let mut p = Pad::new(f.buffer_mut());
                p.head("Деталі розмови", self.clock, self.busy_count());
                if let Some(r) = self.selected() {
                    let max = w / 2 - 4;
                    p.bold(3, 4, &title(r), row_color(r));
                    for (i, s) in textwrap::wrap(name(r), max as usize)
                        .iter()
                        .take(3)
                        .enumerate()
                    {
                        p.clip(3, 6 + i as u16, max, s, INK)
                    }
                    for (i, (label, val)) in [
                        ("Стан", status(r).0),
                        ("Модель", r.model.as_str()),
                        ("Тека", r.detail.as_str()),
                        ("Оновлено", &stamp(r)),
                        ("Додатково", r.extra.as_str()),
                    ]
                    .iter()
                    .enumerate()
                    {
                        let y = 10 + i as u16 * 2;
                        p.text(3, y, label, MUTED);
                        p.clip(15, y, max - 12, val, TEXT);
                    }
                }
                p.foot(
                    &[
                        ("Enter", "відкрити"),
                        ("↑ ↓", "інший чат"),
                        ("Esc", "назад"),
                    ],
                    true,
                );
                self.show_art(f, Rect::new(w / 2, 3, w / 2, h - 7), sc)
            }
            View::Chats => {
                let side = w >= 104 && h >= 18;
                let mut pad = Pad::new(f.buffer_mut());
                if side {
                    pad.w -= 31;
                }
                let main = pad.w;
                self.draw_chats(&mut pad);
                let art = chats::chat_art(main, h);
                if !art.is_empty() {
                    self.show_art(f, art, sc);
                }
                if side {
                    // Shift the completed table and artwork as one cell grid.
                    for row in f.buffer_mut().content.chunks_exact_mut(w as usize) {
                        row.rotate_right(31);
                    }
                    let mut panel = Pad::new(f.buffer_mut());
                    panel.w = 31;
                    self.draw_accounts(&mut panel, 0);
                }
            }
        }
        self.overlay(f);
        true
    }
    pub(super) fn finish_orbit(&self, f: &mut Frame<'_>) {
        let a = f.area();
        if self.nav.knobs[4] == 0
            && !self.nav.map
            && self.nav.view != View::Deck
            && !self.nav.full
            && !self.planner.active()
            && self.mode == Mode::List
        {
            let mut p = Pad::new(f.buffer_mut());
            let msg = "Пробіл   /   Орбіта";
            if self.nav.view == View::Chats {
                let start = (a.width / 2).saturating_sub(width(msg) / 2);
                let end = start
                    .saturating_add(width(msg))
                    .saturating_add(2)
                    .min(a.width);
                p.clear(Rect::new(
                    start.saturating_sub(1),
                    a.height - 1,
                    end.saturating_sub(start.saturating_sub(1)),
                    1,
                ));
            } else {
                p.clear(Rect::new(0, a.height - 1, a.width, 1));
            }
            p.mid(a.width / 2, a.height - 1, msg, PURPLE)
        }
        if let Some((_, s)) = &self.notice {
            let mut p = Pad::new(f.buffer_mut());
            p.clear(Rect::new(0, a.height - 1, a.width, 1));
            p.text(2, a.height - 1, s, CYAN)
        }
        if self.nav.knobs[2] != 3 || self.nav.knobs[3] == 0 {
            let accent = |c| {
                if self.nav.knobs[3] == 0 {
                    match c {
                        CYAN => ROSE,
                        ROSE => CYAN,
                        _ => c,
                    }
                } else {
                    c
                }
            };
            for cell in &mut f.buffer_mut().content {
                cell.fg = accent(cell.fg);
                cell.bg = accent(cell.bg);
                if self.nav.knobs[2] != 3
                    && cell
                        .symbol()
                        .starts_with(|c: char| matches!(c, '\u{2800}'..='\u{28ff}' | ' '))
                {
                    let v = (self.nav.knobs[2] + 1) as f64 * 0.25;
                    cell.fg = mix(BASE, cell.fg, v);
                    cell.bg = mix(BASE, cell.bg, v);
                }
            }
        }
    }
    pub(super) fn reconcile(&mut self) {
        if self.nav.view != View::Agents {
            return;
        }
        let found = self.nav.agent_sel.as_ref().and_then(|(account, kind, id)| {
            self.active_visible()
                .find(|&(_, raw)| {
                    let row = &self.rows[raw];
                    row.account == *account && row.kind == *kind && row.id == *id
                })
                .map(|(pos, _)| pos)
        });
        if let Some(pos) = found {
            self.idx = pos;
            return;
        }
        if self.nav.agent_sel.is_none() && self.active_visible().any(|(pos, _)| pos == self.idx) {
            self.remember_agent();
            return;
        }
        self.idx = self.first_active().unwrap_or(0);
        self.remember_agent();
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault::Vault;
    use ratatui::{Terminal, backend::TestBackend};

    fn only_a(account: Account) -> bool {
        account == Account::A
    }
    fn every_account(_account: Account) -> bool {
        true
    }
    fn no_catalog() -> Vec<Chat> {
        Vec::new()
    }
    fn safe_app(a: &mut App, b_ready: bool) {
        a.select_fn = |_| Ok(());
        a.open_fn = |_, _, _| Ok(());
        a.login_fn = |_| Ok(());
        a.available_fn = if b_ready { every_account } else { only_a };
        a.load_catalog = no_catalog;
        a.load_quota = |_| Ok(json!({}));
        a.ready = Account::ALL.map(|a| a == Account::A || (a == Account::B && b_ready));
        a.quotas = Default::default();
    }

    fn fixture() -> (tempfile::TempDir, App) {
        let temp = tempfile::tempdir().unwrap();
        let vault = Vault::with_key(temp.path().join("test.sqlite"), [42; 32]);
        let tasks:Vec<_> = ["Сценарій світанку","Відтінки неба","Рух хмар","Відблиски","Вечірній режим","Анімація","Кольори"].iter().enumerate().map(|(i,s)| json!({"id":i.to_string(),"section":i.saturating_sub(2),"text":s,"state":if i==5 {2}else{0},"at":1700000000+i*3600})).collect();
        vault
            .change(|v| *v = json!({"items":tasks,"history":[]}))
            .unwrap();
        let mut a = App::with_state("", Planner::with_vault(vault), Settings::fixture());
        safe_app(&mut a, false);
        a.nav.knobs = [3, 1, 3, 1, 1, 2, 3];
        a.nav.cur = 3;
        a.clock = 1.8;
        a.rows = [
            "Нічне небо",
            "Карта сузір’їв",
            "Ескіз сцени",
            "Туманність",
            "Рух камери",
            "Нова палітра",
        ]
        .iter()
        .enumerate()
        .map(|(i, s)| Chat {
            id: i.to_string(),
            title: s.to_string(),
            kind: if i % 2 == 0 { "codex" } else { "opencode" }.into(),
            detail: "~/Projects/stars".into(),
            model: "test".into(),
            busy: i == 0 || i == 3,
            updated: 1700000000,
            ..Default::default()
        })
        .collect();
        a.refilter();
        (temp, a)
    }
    fn press(a: &mut App, k: K) {
        assert!(!a.key(KeyEvent::new(k, KeyModifiers::NONE)));
    }
    fn render_row(a: &mut App, w: u16, h: u16, y: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        (0..w).map(|x| buf[(x, y)].symbol()).collect()
    }
    fn frame(a: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let cells = &term.backend().buffer().content;

        cells.iter().map(|c| c.symbol()).collect()
    }
    #[test]
    fn planet_keeps_its_angle_after_crossing_the_last_page() {
        let (_tmp, mut a) = fixture();
        for (start, key, end, angle) in [(4, K::Right, 0, 5.), (0, K::Left, 4, -1.)] {
            a.nav.dest = start;
            a.nav.tween = None;
            press(&mut a, key);
            assert_eq!(a.nav.dest, end);
            let (at, from, to) = a.nav.tween.unwrap();
            assert_eq!((from, to), (start as f64, angle));
            a.nav.tween = Some((at - Duration::from_secs(1), from, to));
            assert_eq!(a.nav.tween(end), angle);
            press(&mut a, key);
            assert_eq!(a.nav.tween.unwrap().1, angle);
        }
    }

    #[test]
    fn repeated_steps_keep_direction_and_retarget_from_the_current_frame() {
        for (setting, ms) in [(0, 0), (1, 220), (2, 420)] {
            for delta in [-1, 1] {
                let mut nav = Nav::default();
                nav.knobs[5] = setting;
                let mut now = Instant::now();
                for i in 1..=12 {
                    let before = nav.position_at(nav.dest, now);
                    nav.rotate(delta, now);
                    let target = (delta * i) as f64;
                    assert_eq!(nav.dest, (delta * i).rem_euclid(5) as usize);
                    if ms != 0 {
                        assert_eq!(nav.position_at(nav.dest, now), before);
                        let mid = nav.position_at(nav.dest, now + Duration::from_millis(ms / 2));
                        assert!((mid - (before + target) * 0.5).abs() < 1e-9);
                        let last = nav.position_at(nav.dest, now + Duration::from_millis(ms - 1));
                        assert!((target - last).abs() < 0.001);
                    }
                    assert_eq!(
                        nav.position_at(nav.dest, now + Duration::from_millis(ms)),
                        target
                    );
                    now += Duration::from_millis(93);
                }
                let before = nav.position_at(nav.dest, now);
                nav.rotate(-delta, now);
                assert_eq!(nav.tween.unwrap().1, before);
                assert_eq!(
                    nav.position_at(nav.dest, now + Duration::from_secs(1)),
                    (delta * 11) as f64
                );
            }
        }
    }

    fn provider_rows() -> Vec<Chat> {
        let providers = ["codex", "opencode", "gemini", "claude", "cursor", "aider"];
        (0..18)
            .map(|i| Chat {
                id: i.to_string(),
                title: format!("Розмова {i}"),
                kind: providers[i % providers.len()].into(),
                detail: format!("~/Projects/proj{i}"),
                model: format!("model-{i}"),
                busy: i % 4 == 0,
                opened: i % 3 == 0,
                updated: 1700000000,
                ..Default::default()
            })
            .collect()
    }
    fn list_fixture() -> (tempfile::TempDir, App) {
        let (temp, mut a) = fixture();
        a.rows = provider_rows();
        a.nav.map = false;
        a.nav.dest = 0;
        a.nav.tween = None;
        a.nav.map_return = None;
        a.nav.view = View::Chats;
        a.nav.full = false;
        a.nav.knob = 0;
        a.mode = Mode::List;
        a.tab = 0;
        a.idx = 0;
        a.page = 4;
        a.menu = 0;
        a.frozen = None;
        a.filter.clear();
        a.refilter();
        (temp, a)
    }
    fn type_str(a: &mut App, s: &str) {
        for c in s.chars() {
            press(a, K::Char(c));
        }
    }
    fn ctrl_p(a: &mut App) {
        assert!(!a.key(KeyEvent::new(K::Char('p'), KeyModifiers::CONTROL)));
    }
    fn art_cells(a: &mut App, w: u16, h: u16, area: Rect) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let mut out = String::new();
        for y in area.y..area.y + area.height {
            for x in area.x..area.x + area.width {
                out.push_str(buf[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }
    fn deck_art_cells(knob: usize, sc: usize, map_scene: usize) -> String {
        let (_tmp, mut a) = list_fixture();
        a.nav.view = View::Deck;
        a.nav.dest = 4;
        a.nav.map = false;
        a.nav.knob = knob;
        a.nav.knobs[0] = sc;
        a.nav.knobs[6] = map_scene;
        art_cells(&mut a, 185, 38, Rect::new(2, 3, 181, 14))
    }

    #[test]
    fn map_routes_and_agents_keep_catalog_indices() {
        let (_tmp, mut a) = list_fixture();
        a.nav.map = true;
        assert!(frame(&mut a, 185, 38).contains("О Р Б І Т А"));
        press(&mut a, K::Left);
        assert_eq!(a.nav.dest, 4);
        press(&mut a, K::Right);
        assert_eq!(a.nav.dest, 0);
        press(&mut a, K::Enter);
        assert!(!a.nav.map);
        assert_eq!(a.nav.view, View::Chats);
        assert_eq!(a.mode, Mode::List);
        press(&mut a, K::Down);
        assert_eq!(a.idx, 1);
        press(&mut a, K::Char('m'));
        assert_eq!(a.frozen.as_ref().unwrap().id, "1");
        press(&mut a, K::Esc);
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!(a.idx, 0);
        press(&mut a, K::Down);
        assert_eq!(a.idx, 4);
        a.rows[4].busy = false;
        a.reconcile();
        assert_eq!(a.idx, 0);
        for row in &mut a.rows {
            row.busy = false;
        }
        a.reconcile();
        assert_eq!(a.idx, 0);
        press(&mut a, K::Char('m'));
        assert_eq!(a.mode, Mode::List);
    }
    #[test]
    fn text_input_keeps_spaces_and_planner_updates_only_test_vault() {
        let (_tmp, mut a) = fixture();
        press(&mut a, K::Char('1'));
        for c in "/Нічне небо".chars() {
            press(&mut a, K::Char(c))
        }
        assert_eq!(a.filter, "Нічне небо");
        assert_eq!(a.visible, vec![0]);
        press(&mut a, K::Esc);
        press(&mut a, K::Char('2'));
        frame(&mut a, 185, 38);
        assert_eq!(a.planner.pending_today(), 3);
        press(&mut a, K::Enter);
        assert_eq!(a.planner.pending_today(), 2);
        press(&mut a, K::Char('n'));
        for c in "Тиха ніч".chars() {
            press(&mut a, K::Char(c))
        }
        assert!(frame(&mut a, 185, 38).contains("Тиха ніч"));
        press(&mut a, K::Esc);
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        press(&mut a, K::Char('3'));
        for c in "Дві зорі".chars() {
            press(&mut a, K::Char(c))
        }
        assert!(frame(&mut a, 185, 38).contains("Дві зорі"));
        a.key(KeyEvent::new(K::Char('p'), KeyModifiers::CONTROL));
        assert!(a.nav.map);
        press(&mut a, K::Esc);
        assert!(frame(&mut a, 185, 38).contains("Дві зорі"));
    }
    #[test]
    fn provider_chips_render_and_cycle_through_dynamic_tabs() {
        let (_tmp, mut a) = list_fixture();
        let tabs = source_tabs(&a.rows);
        assert_eq!(tabs.len(), 7);
        assert_eq!(tabs[0], "Усі");
        for label in ["Codex", "OpenCode", "Gemini", "Claude", "Cursor", "Aider"] {
            assert!(
                tabs.iter().any(|t| tab_label(t) == label),
                "{label} missing"
            );
        }
        for (w, h) in [(72u16, 14u16), (89, 38), (185, 38)] {
            let out = frame(&mut a, w, h);
            assert!(out.contains("Розмови"), "header missing at {w}x{h}");
            assert!(out.contains("Розмова 0"), "row missing at {w}x{h}");
            for label in [
                "Усі", "Codex", "OpenCode", "Gemini", "Claude", "Cursor", "Aider",
            ] {
                assert!(out.contains(label), "chip {label} missing at {w}x{h}");
            }
        }
        a.filter = "Розмова".into();
        a.refilter();
        a.idx = 6;
        press(&mut a, K::Right);
        assert_eq!(a.tab, 1);
        assert_eq!(a.selected().unwrap().id.as_str(), "6");
        press(&mut a, K::Right);
        assert_eq!(a.tab, 2);
        press(&mut a, K::Left);
        assert_eq!(a.tab, 1);
        assert_eq!(a.filter, "Розмова");
        press(&mut a, K::Tab);
        assert_eq!(a.tab, 2);
        press(&mut a, K::BackTab);
        assert_eq!(a.tab, 1);
        a.tab = 0;
        a.refilter();
        press(&mut a, K::Left);
        assert_eq!(a.tab, tabs.len() - 1);
        press(&mut a, K::Right);
        assert_eq!(a.tab, 0);
    }

    #[test]
    fn list_selection_sources_enter_and_views() {
        let (_tmp, mut a) = list_fixture();
        press(&mut a, K::Down);
        assert_eq!(a.idx, 1);
        press(&mut a, K::Up);
        assert_eq!(a.idx, 0);
        press(&mut a, K::End);
        assert_eq!(a.idx, 17);
        press(&mut a, K::Home);
        assert_eq!(a.idx, 0);
        press(&mut a, K::PageDown);
        assert_eq!(a.idx, 4);
        press(&mut a, K::PageUp);
        assert_eq!(a.idx, 0);
        a.filter = "Розмова".into();
        a.refilter();
        a.idx = 6;
        assert_eq!(a.selected().unwrap().id.as_str(), "6");
        press(&mut a, K::Right);
        assert_eq!(a.tab, 1);
        assert_eq!(a.filter, "Розмова");
        assert_eq!(a.selected().unwrap().id.as_str(), "6");
        press(&mut a, K::Left);
        assert_eq!(a.tab, 0);
        press(&mut a, K::Tab);
        assert_eq!(a.tab, 1);
        press(&mut a, K::BackTab);
        assert_eq!(a.tab, 0);
        assert_eq!(a.filter, "Розмова");
        a.launching = true;
        let (mode, view, idx) = (a.mode, a.nav.view, a.idx);
        press(&mut a, K::Enter);
        assert_eq!((a.mode, a.nav.view, a.idx), (mode, view, idx));
        assert!(a.launching);
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!(a.filter, "");
        assert_eq!(a.tab, 0);
        assert_eq!(a.idx, 0);
        press(&mut a, K::Down);
        assert_eq!(a.idx, 4);
        press(&mut a, K::Up);
        assert_eq!(a.idx, 0);
        press(&mut a, K::End);
        assert_eq!(a.idx, 16);
        press(&mut a, K::Home);
        assert_eq!(a.idx, 0);
        press(&mut a, K::PageDown);
        assert_eq!(a.idx, 16);
        press(&mut a, K::PageUp);
        assert_eq!(a.idx, 0);
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Chats);
        press(&mut a, K::Char('d'));
        assert_eq!(a.nav.view, View::Details);
        press(&mut a, K::Down);
        assert_eq!(a.idx, 1);
        press(&mut a, K::End);
        assert_eq!(a.idx, 17);
        press(&mut a, K::Home);
        assert_eq!(a.idx, 0);
        press(&mut a, K::PageDown);
        assert_eq!(a.idx, 4);
        press(&mut a, K::PageUp);
        assert_eq!(a.idx, 0);
    }

    #[test]
    fn search_text_editing_map_and_source_cycle() {
        let (_tmp, mut a) = list_fixture();
        a.mode = Mode::Search;
        a.filter = "Розмова".into();
        a.tab = 1;
        a.refilter();
        a.idx = 1;
        a.nav.dest = 4;
        ctrl_p(&mut a);
        assert!(a.nav.map);
        press(&mut a, K::Esc);
        assert!(!a.nav.map);
        assert_eq!(a.mode, Mode::Search);
        assert_eq!(a.filter, "Розмова");
        assert_eq!(a.tab, 1);
        assert_eq!(a.idx, 1);
        assert_eq!(a.nav.dest, 4);
        press(&mut a, K::Char(' '));
        assert!(!a.nav.map);
        assert_eq!(a.mode, Mode::Search);
        assert_eq!(a.filter, "Розмова ");
        a.filter = "Розмова".into();
        a.tab = 0;
        a.refilter();
        a.idx = 6;
        press(&mut a, K::Right);
        assert_eq!(a.tab, 1);
        assert_eq!(a.mode, Mode::Search);
        assert_eq!(a.filter, "Розмова");
        assert_eq!(a.selected().unwrap().id.as_str(), "6");
        press(&mut a, K::Left);
        assert_eq!(a.tab, 0);
        press(&mut a, K::Tab);
        assert_eq!(a.tab, 1);
        press(&mut a, K::BackTab);
        assert_eq!(a.tab, 0);
        assert_eq!(a.filter, "Розмова");
        assert_eq!(a.mode, Mode::Search);
    }

    #[test]
    fn planner_and_assistant_keep_text_across_map_and_same_destination() {
        for (page, typed) in [(K::Char('2'), "Тиха ніч"), (K::Char('3'), "Дві зорі")]
        {
            let (_tmp, mut a) = list_fixture();
            press(&mut a, page);
            assert!(a.planner.active());
            if page == K::Char('2') {
                press(&mut a, K::Char('n'));
            }
            type_str(&mut a, typed);
            assert!(frame(&mut a, 185, 38).contains(typed));
            assert!(!a.nav.map);
            ctrl_p(&mut a);
            assert!(a.nav.map);
            assert_eq!(a.nav.dest, a.planner.destination());
            press(&mut a, K::Esc);
            assert!(!a.nav.map);
            assert!(a.planner.active());
            assert!(frame(&mut a, 185, 38).contains(typed));
            ctrl_p(&mut a);
            assert!(a.nav.map);
            assert_eq!(a.nav.dest, a.planner.destination());
            press(&mut a, K::Enter);
            assert!(!a.nav.map);
            assert!(a.planner.active());
            assert!(frame(&mut a, 185, 38).contains(typed));
        }
    }

    #[test]
    fn space_outside_text_opens_map_at_current_section() {
        let (_tmp, mut a) = list_fixture();
        press(&mut a, K::Char('4'));
        assert_eq!(a.nav.view, View::Gallery);
        assert_eq!(a.nav.dest, 3);
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        assert_eq!(a.nav.dest, 3);
        press(&mut a, K::Esc);
        assert!(!a.nav.map);
        assert_eq!(a.nav.view, View::Gallery);

        let (_tmp, mut a) = list_fixture();
        press(&mut a, K::Char('5'));
        assert_eq!(a.nav.view, View::Deck);
        assert_eq!(a.nav.dest, 4);
        a.nav.knob = 2;
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        assert_eq!(a.nav.dest, 4);
        press(&mut a, K::Esc);
        assert!(!a.nav.map);
        assert_eq!(a.nav.view, View::Deck);
        assert_eq!(a.nav.knob, 2);

        let (_tmp, mut a) = list_fixture();
        press(&mut a, K::Char('2'));
        assert!(a.planner.active());
        let dest = a.planner.destination();
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        assert_eq!(a.nav.dest, dest);
        press(&mut a, K::Esc);
        assert!(!a.nav.map);
        assert!(a.planner.active());
        assert_eq!(a.nav.dest, dest);
    }

    #[test]
    fn map_explicit_keys_work_over_modal() {
        let (_tmp, mut a) = list_fixture();
        a.mode = Mode::Help;
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        press(&mut a, K::Char('/'));
        assert!(!a.nav.map);
        assert_eq!(a.mode, Mode::Search);
        assert_eq!(a.nav.view, View::Chats);

        let (_tmp, mut a) = list_fixture();
        let old = Instant::now() - Duration::from_secs(10);
        a.refresh = Some(old);
        a.limits = Some(old);
        a.notice = None;
        a.mode = Mode::Help;
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        press(&mut a, K::Char('R'));
        assert!(!a.nav.map);
        assert_eq!(a.mode, Mode::List);
        assert!(a.refresh.unwrap() > old);
        assert!(a.limits.unwrap() > old);
        assert!(a.notice.is_some());

        let (_tmp, mut a) = list_fixture();
        a.nav.dest = 3;
        a.mode = Mode::Help;
        press(&mut a, K::Char(' '));
        assert!(a.nav.map);
        press(&mut a, K::Char('1'));
        assert!(!a.nav.map);
        assert_eq!(a.mode, Mode::List);
        assert_eq!(a.nav.dest, 0);
        assert_eq!(a.nav.view, View::Chats);
    }

    #[test]
    fn map_cancel_preserves_modal_tab_selection_and_filter() {
        for mode in [Mode::Help, Mode::Menu, Mode::Search] {
            let (_tmp, mut a) = list_fixture();
            a.filter = "Розмова".into();
            a.tab = 4;
            a.refilter();
            a.idx = 1;
            let visible = a.visible.clone();
            a.mode = mode;
            if mode == Mode::Search {
                ctrl_p(&mut a);
            } else {
                press(&mut a, K::Char(' '));
            }
            assert!(a.nav.map, "{mode:?}");
            press(&mut a, K::Esc);
            assert!(!a.nav.map, "{mode:?}");
            assert_eq!(a.mode, mode);
            assert_eq!(a.tab, 4);
            assert_eq!(a.idx, 1);
            assert_eq!(a.filter, "Розмова");
            assert_eq!(a.visible, visible);
        }
    }

    #[test]
    fn planet_carousel_uses_84x29_and_compact_below() {
        let (_tmp, mut a) = fixture();
        a.nav.map = true;
        a.nav.dest = 0;
        a.nav.tween = None;
        a.nav.knobs[6] = 3;
        for (w, h) in [(84u16, 29u16), (89, 38)] {
            let out = frame(&mut a, w, h);
            for page in PAGES {
                assert!(out.contains(page), "{page} missing at {w}x{h}");
            }
            assert!(out.contains("Чатів"), "planet summary missing at {w}x{h}");
        }
        for (w, h) in [(83u16, 29u16), (84, 28)] {
            let out = frame(&mut a, w, h);
            for (i, page) in PAGES.iter().enumerate() {
                assert!(
                    out.contains(&format!("{}   {page}", i + 1)),
                    "compact label {} missing at {w}x{h}",
                    i + 1
                );
            }
            assert!(
                !out.contains("Чатів"),
                "planet summary should be compact at {w}x{h}"
            );
        }
    }

    #[test]
    fn map_theme_shows_pages_and_eclipse_heading_at_each_destination() {
        let (_tmp, mut a) = fixture();
        a.nav.map = true;
        a.nav.tween = None;
        a.nav.knobs[6] = 1;
        for (w, h) in [(72u16, 14u16), (89, 38), (185, 38)] {
            for dest in 0..PAGES.len() {
                a.nav.dest = dest;
                let out = frame(&mut a, w, h);
                for page in PAGES {
                    assert!(
                        out.contains(page),
                        "{page} missing at {w}x{h} destination {dest}"
                    );
                }
                assert!(
                    out.contains("Затемнення"),
                    "heading missing at {w}x{h} destination {dest}"
                );
            }
        }
    }

    #[test]
    fn deck_preview_uses_map_scene_when_seventh_knob_is_focused() {
        let preview_from_map = deck_art_cells(6, 0, 4);
        let same_scene = deck_art_cells(0, 4, 4);
        let other_scene = deck_art_cells(0, 0, 4);
        assert!(!preview_from_map.trim().is_empty());
        assert_eq!(preview_from_map, same_scene);
        assert_ne!(preview_from_map, other_scene);
    }

    #[test]
    fn screens_render_across_layout_boundaries() {
        let (_tmp, mut a) = fixture();
        for (w, h) in [
            (72, 14),
            (82, 23),
            (108, 29),
            (112, 25),
            (135, 31),
            (136, 32),
            (185, 38),
            (220, 50),
        ] {
            a.nav.map = true;
            frame(&mut a, w, h);
            for i in 0..5 {
                a.go(i);
                assert!(!frame(&mut a, w, h).trim().is_empty());
            }
            a.go(0);
            for view in [View::Details, View::Agents, View::Chats] {
                a.nav.view = view;
                frame(&mut a, w, h);
            }
            for mode in [
                Mode::Quota,
                Mode::Help,
                Mode::Menu,
                Mode::Search,
                Mode::List,
            ] {
                a.mode = mode;
                frame(&mut a, w, h);
            }
        }
    }

    #[test]
    fn normal_list_gates_profile_toggle_and_keeps_other_modes() {
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        assert!(a.normal_list());
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::B);
        press(&mut a, K::Char('C'));
        assert_eq!(a.account, Account::A);
        for mode in [Mode::Search, Mode::Menu, Mode::Help, Mode::Quota] {
            let (_tmp, mut a) = list_fixture();
            safe_app(&mut a, true);
            a.mode = mode;
            press(&mut a, K::Char('c'));
            assert_eq!(
                a.account,
                if mode == Mode::Quota {
                    Account::B
                } else {
                    Account::A
                },
                "{mode:?}"
            );
            if mode == Mode::Search {
                assert_eq!(a.filter, "c");
            }
        }
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        a.nav.map = true;
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::A, "map");
        assert!(a.nav.map);
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        press(&mut a, K::Char('4'));
        assert_eq!(a.nav.view, View::Gallery);
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::A, "gallery");
        press(&mut a, K::Esc);
        press(&mut a, K::Char('5'));
        assert_eq!(a.nav.view, View::Deck);
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::A, "deck");
        press(&mut a, K::Esc);
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::A, "agents");
        press(&mut a, K::Char('d'));
        assert_eq!(a.nav.view, View::Details);
        press(&mut a, K::Char('c'));
        assert_eq!(a.account, Account::A, "details");
    }

    #[test]
    fn tab_switch_preserves_owner_kind_and_id_and_titles_show_owner() {
        let (_tmp, mut a) = list_fixture();
        a.rows = vec![
            Chat {
                id: "same".into(),
                kind: "codex".into(),
                account: Account::A,
                title: "A".into(),
                ..Default::default()
            },
            Chat {
                id: "same".into(),
                kind: "codex".into(),
                account: Account::B,
                title: "B".into(),
                ..Default::default()
            },
            Chat {
                id: "oc".into(),
                kind: "opencode".into(),
                title: "OC".into(),
                ..Default::default()
            },
        ];
        a.tab = 0;
        a.refilter();
        a.idx = 1;
        assert_eq!(a.selected().unwrap().account, Account::B);
        press(&mut a, K::Right);
        assert_eq!(a.tab, 1);
        let sel = a.selected().unwrap();
        assert_eq!(
            (sel.account, sel.kind.as_str(), sel.id.as_str()),
            (Account::B, "codex", "same")
        );
        press(&mut a, K::Left);
        assert_eq!(a.selected().unwrap().account, Account::B);
        assert_eq!(title(&a.rows[0]), "★ Codex");
        assert_eq!(title(&a.rows[1]), "▲ Codex");
        assert_eq!(title(&a.rows[2]), "OpenCode");
    }

    #[test]
    fn profile_icons_fit_one_cell_and_are_distinct() {
        for a in Account::ALL {
            assert_eq!(width(account_icon(a)), 1);
            for b in &Account::ALL[..a.index()] {
                assert_ne!(account_icon(a), account_icon(*b));
                assert_ne!(account_color(a), account_color(*b));
            }
        }
    }

    #[test]
    fn quota_view_shows_separate_a_and_b_limits_and_login_hint() {
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        a.quotas[0].value = Some(json!({"plan": "Plus", "windows": [
            {"label": "5 год", "used": 18.0, "reset": "10:00"},
            {"label": "7 днів", "used": 36.0, "reset": "01.01"}
        ]}));
        a.quotas[0].loaded = true;
        a.quotas[1].loaded = true;
        a.mode = Mode::Quota;
        for (w, h) in [(72u16, 24u16), (89, 38)] {
            let out = frame(&mut a, w, h);
            assert!(out.contains("Ліміти Codex A / B"), "{w}x{h}");
            assert!(out.contains("A  ·  Plus"), "{w}x{h}");
            assert!(out.contains("B  ·  —"), "{w}x{h}");
            assert!(out.contains("залишок 82%"), "{w}x{h}");
            assert!(out.contains("скидання 10:00"), "{w}x{h}");
            assert!(out.contains("вхід Codex B"), "{w}x{h}");
        }
        a.quotas[1].error = Some("немає входу".into());
        let out = frame(&mut a, 89, 38);
        assert!(out.contains("Помилка: немає входу"));
    }

    #[test]
    fn hidden_modes_leave_no_clickable_profile_hits() {
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        for (w, h) in [(72u16, 14u16), (89, 38)] {
            a.mode = Mode::List;
            a.nav.view = View::Chats;
            a.nav.map = false;
            a.nav.full = false;
            frame(&mut a, w, h);
            assert!(
                a.account_hits[0].width > 0 && a.account_hits[1].width > 0,
                "normal list hits missing at {w}x{h}"
            );
            for mode in [Mode::Menu, Mode::Search, Mode::Quota, Mode::Help] {
                a.mode = mode;
                frame(&mut a, w, h);
                assert_eq!(a.account_hits, [Rect::default(); 8], "{mode:?} at {w}x{h}");
            }
            a.mode = Mode::List;
            a.nav.map = true;
            frame(&mut a, w, h);
            assert_eq!(a.account_hits, [Rect::default(); 8], "map at {w}x{h}");
            a.nav.map = false;
            a.nav.full = true;
            frame(&mut a, w, h);
            assert_eq!(a.account_hits, [Rect::default(); 8], "full at {w}x{h}");
            a.nav.full = false;
            press(&mut a, K::Char('2'));
            assert!(a.planner.active(), "planner did not open at {w}x{h}");
            frame(&mut a, w, h);
            assert_eq!(a.account_hits, [Rect::default(); 8], "planner at {w}x{h}");
            a.go(0);
            assert!(!a.planner.active());
        }
    }

    #[test]
    fn narrow_quota_layouts_keep_plan_remaining_and_reset_readable() {
        let (_tmp, mut a) = list_fixture();
        safe_app(&mut a, true);
        a.quotas[0].value = Some(json!({"plan": "Plus Pro", "windows": [
            {"label": "5 год", "used": 18.0, "reset": "01.01.2027 10:00"},
            {"label": "7 днів", "used": 36.0, "reset": "02.02.2027 11:00"}
        ]}));
        a.quotas[0].loaded = true;
        a.quotas[1].value = Some(json!({"plan": "Team", "windows": [
            {"label": "5 год", "used": 10.0, "reset": "03.03.2027 12:00"}
        ]}));
        a.quotas[1].loaded = true;
        a.mode = Mode::Quota;
        let out = frame(&mut a, 72, 14);
        for needle in [
            "CODEX A / B",
            "A   ·   Plus Pro",
            "залишок 82%",
            "скидання 01.01.2027 10:00",
            "B   ·   Team",
            "залишок 90%",
            "скидання 03.03.2027 12:00",
        ] {
            assert!(out.contains(needle), "overlay missing {needle:?} at 72x14");
        }
        let out = frame(&mut a, 72, 24);
        for needle in [
            "A  ·  Plus Pro",
            "залишок 82%",
            "скидання 01.01.2027 10:00",
            "B  ·  Team",
            "залишок 90%",
            "скидання 03.03.2027 12:00",
        ] {
            assert!(
                out.contains(needle),
                "wide limits missing {needle:?} at 72x24"
            );
        }
        let reset = "скидання 01.01.2027 10:00";
        let rw = unicode_width::UnicodeWidthStr::width(reset) as u16;
        let row = render_row(&mut a, 72, 24, 14);
        let cells: Vec<char> = row.chars().collect();
        let reset_start = 6 + 27 - rw;
        for x in 6..reset_start - 1 {
            assert_eq!(cells[x as usize], '━', "bar broken at {x}");
        }
        assert_eq!(cells[(reset_start - 1) as usize], ' ', "bar overlaps reset");
        let tail: String = cells[reset_start as usize..(reset_start + rw) as usize]
            .iter()
            .collect();
        assert_eq!(tail, reset);
    }

    #[test]
    fn agents_navigation_cycles_active_only_across_providers() {
        let (_tmp, mut a) = list_fixture();
        a.filter = "Розмова".into();
        a.tab = 3;
        a.refilter();
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!(a.filter, "");
        assert_eq!(a.tab, 0);
        assert_eq!(a.idx, 0);
        let visible = a.visible.clone();
        let steps = [
            (K::Right, 4),
            (K::Down, 8),
            (K::Tab, 12),
            (K::Left, 8),
            (K::Up, 4),
            (K::BackTab, 0),
            (K::Left, 16),
            (K::Home, 0),
            (K::End, 16),
            (K::PageDown, 16),
            (K::PageUp, 0),
        ];
        for (key, idx) in steps {
            press(&mut a, key);
            assert_eq!(a.idx, idx, "{key:?}");
            assert_eq!(a.tab, 0, "{key:?}");
            assert_eq!(a.filter, "", "{key:?}");
            assert_eq!(a.visible, visible, "{key:?}");
            assert!(a.selected().is_some_and(|r| r.busy), "{key:?}");
        }
        press(&mut a, K::Left);
        assert_eq!(a.idx, 16);
        press(&mut a, K::Right);
        assert_eq!(a.idx, 0);
    }

    #[test]
    fn agents_only_visits_busy_codex_chats_in_mixed_catalog() {
        let (_tmp, mut a) = list_fixture();
        for (i, row) in a.rows.iter_mut().enumerate() {
            row.busy = i % 6 == 0;
        }
        a.refilter();
        press(&mut a, K::Char('w'));
        assert_eq!(a.idx, 0);
        for (key, idx) in [
            (K::Right, 6),
            (K::Tab, 12),
            (K::Right, 0),
            (K::Left, 12),
            (K::BackTab, 6),
            (K::Up, 0),
            (K::Down, 6),
        ] {
            press(&mut a, key);
            assert_eq!(a.idx, idx, "{key:?}");
            let row = a.selected().unwrap();
            assert!(row.busy && row.kind == "codex", "{key:?}");
            assert_eq!(a.tab, 0, "{key:?}");
            assert_eq!(a.filter, "", "{key:?}");
        }
    }

    #[test]
    fn agents_empty_and_single_active_never_launch_other_rows() {
        let (_tmp, mut a) = list_fixture();
        for row in &mut a.rows {
            row.busy = false;
        }
        a.filter = "Розмова".into();
        a.tab = 2;
        a.refilter();
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!((a.filter.as_str(), a.tab, a.idx), ("", 0, 0));
        assert!(a.selected().is_some_and(|r| !r.busy));
        a._last_launch = None;
        a.frozen = None;
        for key in [K::Enter, K::Char('d'), K::Char('m')] {
            press(&mut a, key);
            assert_eq!(a.nav.view, View::Agents, "{key:?}");
            assert_eq!(a.mode, Mode::List, "{key:?}");
            assert!(a.frozen.is_none(), "{key:?}");
            assert!(a._last_launch.is_none(), "{key:?}");
            assert!(!a.launching, "{key:?}");
        }
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Chats);
        a.rows[7].busy = true;
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!(a.idx, 7);
        for key in [
            K::Up,
            K::Down,
            K::Left,
            K::Right,
            K::Tab,
            K::BackTab,
            K::Home,
            K::End,
            K::PageUp,
            K::PageDown,
        ] {
            press(&mut a, key);
            assert_eq!(a.idx, 7, "{key:?}");
            assert_eq!(a.tab, 0, "{key:?}");
            assert_eq!(a.filter, "", "{key:?}");
        }
        a._last_launch = None;
        a.launching = false;
        press(&mut a, K::Enter);
        assert!(
            a._last_launch
                .as_ref()
                .is_some_and(|(_, row, _)| { row.as_ref().is_some_and(|r| r.id == "7") })
        );
        a.launching = false;
        a.rows[7].busy = false;
        a.reconcile();
        assert_eq!(a.idx, 0);
        assert!(a.selected().is_some_and(|r| !r.busy));
        a._last_launch = None;
        for key in [K::Enter, K::Char('d'), K::Char('m')] {
            press(&mut a, key);
            assert_eq!(a.nav.view, View::Agents, "{key:?}");
            assert_eq!(a.mode, Mode::List, "{key:?}");
            assert!(a.frozen.is_none(), "{key:?}");
            assert!(a._last_launch.is_none(), "{key:?}");
        }
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Chats);
    }

    #[test]
    fn agents_reconcile_preserves_account_kind_id_across_refresh_and_status_changes() {
        let (_tmp, mut a) = list_fixture();
        let chat = |account, kind: &str, id: &str, title: &str, busy: bool| Chat {
            id: id.into(),
            title: title.into(),
            kind: kind.into(),
            account,
            busy,
            ..Default::default()
        };
        a.rows = vec![
            chat(Account::A, "codex", "same", "A same", true),
            chat(Account::B, "codex", "same", "B same", true),
            chat(Account::A, "codex", "other", "A other", true),
        ];
        a.tab = 0;
        a.filter.clear();
        a.refilter();
        press(&mut a, K::Char('w'));
        assert_eq!(a.idx, 0);
        press(&mut a, K::Down);
        assert_eq!(a.idx, 1);
        assert_eq!(a.selected().unwrap().account, Account::B);
        a.rows.swap(0, 1);
        a.refilter();
        a.reconcile();
        assert_eq!(a.idx, 0);
        assert_eq!(
            (
                a.selected().unwrap().account,
                a.selected().unwrap().kind.as_str(),
                a.selected().unwrap().id.as_str()
            ),
            (Account::B, "codex", "same")
        );
        a.refresh = None;
        a.limits = None;
        a.send
            .send(Update::Catalog(vec![
                chat(Account::A, "codex", "other", "A other", true),
                chat(Account::A, "codex", "same", "A same", true),
                chat(Account::B, "codex", "same", "B same", true),
            ]))
            .unwrap();
        a.tick();
        assert_eq!(a.nav.view, View::Agents);
        let row = a.selected().unwrap();
        assert_eq!(
            (row.account, row.kind.as_str(), row.id.as_str(), row.busy),
            (Account::B, "codex", "same", true)
        );
        a.send
            .send(Update::Catalog(vec![
                chat(Account::B, "codex", "same", "B same", false),
                chat(Account::A, "codex", "other", "A other", true),
                chat(Account::A, "codex", "same", "A same", true),
            ]))
            .unwrap();
        a.tick();
        let row = a.selected().unwrap();
        assert!(row.busy);
        assert_eq!(
            (row.account, row.kind.as_str(), row.id.as_str()),
            (Account::A, "codex", "other")
        );
        a.send
            .send(Update::Catalog(vec![
                chat(Account::B, "codex", "same", "B same", false),
                chat(Account::A, "codex", "other", "A other", false),
                chat(Account::A, "codex", "same", "A same", false),
            ]))
            .unwrap();
        a.tick();
        assert_eq!(a.idx, 0);
        assert!(a.selected().is_some_and(|r| !r.busy));
        a._last_launch = None;
        a.launching = false;
        press(&mut a, K::Enter);
        assert!(a._last_launch.is_none());
    }

    #[test]
    fn agents_view_shows_ordinal_total_selection_and_wave_art() {
        let (_tmp, mut a) = list_fixture();
        press(&mut a, K::Char('w'));
        let out = frame(&mut a, 185, 38);
        assert!(out.contains("◆ 01/05"));
        assert!(out.contains("← → · Tab"));
        assert!(out.contains("W · Esc"));
        assert!(out.contains("усі чати"));
        press(&mut a, K::Down);
        let out = frame(&mut a, 185, 38);
        assert!(out.contains("◆ 02/05"));
        let before = art_cells(&mut a, 185, 38, Rect::new(2, 6, 30, 8));
        a.clock += 0.7;
        let after = art_cells(&mut a, 185, 38, Rect::new(2, 6, 30, 8));
        assert_ne!(before, after);
        let compact = frame(&mut a, 185, 20);
        assert!(compact.contains("← → · Tab"));
        assert!(compact.contains("W · Esc"));
    }

    #[test]
    fn agents_use_visible_positions_with_hidden_busy_children() {
        let (_tmp, mut a) = list_fixture();
        let chat =
            |id: &str, title: &str, kind: &str, account: Account, busy: bool, child: bool| Chat {
                id: id.into(),
                title: title.into(),
                kind: kind.into(),
                account,
                busy,
                child,
                ..Default::default()
            };
        a.rows = vec![
            chat("child-first", "Дитина 1", "codex", Account::A, true, true),
            chat("p0", "Батько A Codex", "codex", Account::A, true, false),
            chat("child-mid", "Дитина 2", "opencode", Account::B, true, true),
            chat(
                "p1",
                "Батько B OpenCode",
                "opencode",
                Account::B,
                true,
                false,
            ),
            chat("idle", "Спокійний", "codex", Account::A, false, false),
            chat("p2", "Батько A Claude", "claude", Account::A, true, false),
        ];
        a.filter.clear();
        a.tab = 0;
        a.idx = 0;
        a.refilter();
        assert_eq!(a.visible, vec![1, 3, 4, 5]);
        press(&mut a, K::Char('w'));
        assert_eq!(a.nav.view, View::Agents);
        assert_eq!(a.idx, 0);
        assert_eq!(
            a.active_visible().collect::<Vec<_>>(),
            vec![(0, 1), (1, 3), (3, 5)]
        );
        let row = a.selected().unwrap();
        assert_eq!(
            (row.id.as_str(), row.title.as_str(), row.busy, row.child),
            ("p0", "Батько A Codex", true, false)
        );

        for (key, idx, id, title, ordinal) in [
            (K::Right, 1, "p1", "Батько B OpenCode", 2),
            (K::Down, 3, "p2", "Батько A Claude", 3),
            (K::Tab, 0, "p0", "Батько A Codex", 1),
            (K::Left, 3, "p2", "Батько A Claude", 3),
            (K::BackTab, 1, "p1", "Батько B OpenCode", 2),
            (K::Up, 0, "p0", "Батько A Codex", 1),
            (K::Right, 1, "p1", "Батько B OpenCode", 2),
        ] {
            press(&mut a, key);
            assert_eq!(a.idx, idx, "{key:?}");
            let row = a.selected().unwrap();
            assert_eq!(row.id.as_str(), id, "{key:?}");
            assert_eq!(row.title.as_str(), title, "{key:?}");
            assert!(row.busy && !row.child, "{key:?}");
            assert_eq!(
                row.id.as_str(),
                a.rows[a.visible[a.idx]].id.as_str(),
                "{key:?}"
            );
            let out = frame(&mut a, 185, 38);
            assert!(out.contains(&format!("◆ {:02}/03", ordinal)), "{key:?}");
            assert!(out.contains(title), "{key:?}");
        }

        press(&mut a, K::End);
        assert_eq!(a.idx, 3);
        assert_eq!(a.selected().unwrap().id.as_str(), "p2");

        a.rows = vec![
            chat("child-first", "Дитина 1", "codex", Account::A, true, true),
            chat(
                "p1",
                "Батько B OpenCode",
                "opencode",
                Account::B,
                true,
                false,
            ),
            chat("p2", "Батько A Claude", "claude", Account::A, true, false),
            chat("child-mid", "Дитина 2", "opencode", Account::B, true, true),
            chat("idle", "Спокійний", "codex", Account::A, false, false),
            chat("p0", "Батько A Codex", "codex", Account::A, true, false),
        ];
        a.refilter();
        assert_eq!(a.visible, vec![1, 2, 4, 5]);
        a.reconcile();
        assert_eq!(a.idx, 1);
        let row = a.selected().unwrap();
        assert_eq!((row.id.as_str(), row.busy, row.child), ("p2", true, false));

        a.rows[2].busy = false;
        a.refilter();
        a.reconcile();
        assert_eq!(a.idx, 0);
        assert_eq!(a.selected().unwrap().id.as_str(), "p1");
        assert!(a.selected().is_some_and(|r| r.busy && !r.child));

        press(&mut a, K::Down);
        assert_eq!(a.idx, 3);
        assert_eq!(a.selected().unwrap().id.as_str(), "p0");
        a.nav.agent_sel = None;
        a.reconcile();
        assert_eq!(a.idx, 3);
        assert_eq!(a.selected().unwrap().id.as_str(), "p0");

        a._last_launch = None;
        a.launching = false;
        press(&mut a, K::Enter);
        assert!(a._last_launch.as_ref().is_some_and(|(_, row, _)| {
            row.as_ref()
                .is_some_and(|r| r.id == "p0" && !r.child && r.busy)
        }));

        a.launching = false;
        for row in &mut a.rows {
            if !row.child {
                row.busy = false;
            }
        }
        a.refilter();
        a.reconcile();
        assert_eq!(a.idx, 0);
        assert!(a.selected().is_some_and(|r| !r.busy));
        a._last_launch = None;
        for key in [K::Enter, K::Char('d'), K::Char('m')] {
            press(&mut a, key);
            assert_eq!(a.nav.view, View::Agents, "{key:?}");
            assert_eq!(a.mode, Mode::List, "{key:?}");
            assert!(a.frozen.is_none(), "{key:?}");
            assert!(a._last_launch.is_none(), "{key:?}");
            assert!(!a.launching, "{key:?}");
        }
    }
}
