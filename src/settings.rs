use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph};
use serde_json::{Value, json};

use crate::names::{EFFECTS, SCENES};

const DURATIONS: [f64; 4] = [0.8, 1.6, 2.4, 4.8];
const DELAYS: [i64; 4] = [30, 60, 120, 300];
const RANGE_KEYS: [&str; 8] = [
    "start", "idle", "focus", "tabs", "search", "open", "menu", "limits",
];

const NAVY: Color = Color::Rgb(11, 14, 34);
const DEEP: Color = Color::Rgb(17, 20, 48);
const VIOLET: Color = Color::Rgb(177, 140, 255);
const PINK: Color = Color::Rgb(255, 105, 180);
const CYAN: Color = Color::Rgb(80, 210, 255);
const TEXT: Color = Color::Rgb(228, 232, 246);
const MUTED: Color = Color::Rgb(120, 126, 160);
const SELECT_BG: Color = Color::Rgb(52, 34, 92);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Item {
    Scene,
    Paused,
    Split,
    Planner,
    Backdrop,
    Start,
    Idle,
    Delay,
    Focus,
    Tabs,
    Search,
    Open,
    Menu,
    Limits,
    Duration,
}

const VIEW_ITEMS: &[Item] = &[Item::Scene, Item::Paused];
const LAYOUT_ITEMS: &[Item] = &[Item::Split, Item::Planner, Item::Backdrop];
const START_ITEMS: &[Item] = &[Item::Start];
const IDLE_ITEMS: &[Item] = &[Item::Idle, Item::Delay];
const EFFECT_ITEMS: &[Item] = &[
    Item::Focus,
    Item::Tabs,
    Item::Search,
    Item::Open,
    Item::Menu,
    Item::Limits,
];
const TIME_ITEMS: &[Item] = &[Item::Duration];

const SECTIONS: &[(&str, &[Item])] = &[
    ("Вигляд", VIEW_ITEMS),
    ("Макет", LAYOUT_ITEMS),
    ("Старт", START_ITEMS),
    ("Очікування", IDLE_ITEMS),
    ("Ефекти", EFFECT_ITEMS),
    ("Тривалість", TIME_ITEMS),
];

impl Item {
    fn key(self) -> &'static str {
        match self {
            Item::Scene => "scene",
            Item::Paused => "paused",
            Item::Split => "split",
            Item::Planner => "planner",
            Item::Backdrop => "backdrop",
            Item::Start => "start",
            Item::Idle => "idle",
            Item::Delay => "delay",
            Item::Focus => "focus",
            Item::Tabs => "tabs",
            Item::Search => "search",
            Item::Open => "open",
            Item::Menu => "menu",
            Item::Limits => "limits",
            Item::Duration => "duration",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Item::Scene => "Сцена",
            Item::Paused => "Пауза",
            Item::Split => "Розділений екран",
            Item::Planner => "Планувальник",
            Item::Backdrop => "Тематичне тло",
            Item::Start => "Стартові ефекти",
            Item::Idle => "Ефекти очікування",
            Item::Delay => "Затримка очікування",
            Item::Focus => "Фокус",
            Item::Tabs => "Вкладки",
            Item::Search => "Пошук",
            Item::Open => "Відкриття",
            Item::Menu => "Меню дій",
            Item::Limits => "Ліміти",
            Item::Duration => "Тривалість",
        }
    }

    fn range(self) -> Option<(usize, usize)> {
        match self {
            Item::Start | Item::Idle => Some((1, EFFECTS.len())),
            Item::Focus => Some((9, 14)),
            Item::Tabs => Some((14, 17)),
            Item::Search => Some((17, 19)),
            Item::Open | Item::Menu => Some((19, 25)),
            Item::Limits => Some((25, 33)),
            _ => None,
        }
    }
}

struct EditState {
    cursor: usize,
}

struct Panel {
    draft: Value,
    section: usize,
    row: usize,
    preview: bool,
    editing: Option<EditState>,
}

pub struct Settings {
    data: Value,
    panel: Option<Panel>,
}

impl Default for Settings {
    fn default() -> Self {
        Self::new()
    }
}

impl Settings {
    pub fn new() -> Self {
        Self {
            data: load(),
            panel: None,
        }
    }

    pub fn get(&self) -> &Value {
        &self.data
    }

    pub fn set(&mut self, key: &str, v: Value) {
        if self.data.as_object().is_none() {
            self.data = defaults();
        }
        if apply_one(&mut self.data, key, v.clone()) {
            let _ = atomic_write(&config_path(), &self.data);
            if let Some(panel) = self.panel.as_mut() {
                let _ = apply_one(&mut panel.draft, key, v);
            }
        }
    }

    pub fn startup(&self) -> usize {
        let ids: Vec<i64> = self
            .data
            .get("start")
            .and_then(Value::as_array)
            .map(|items| items.iter().filter_map(as_int).collect())
            .unwrap_or_default();
        let Some(&first) = ids.first() else {
            return 0;
        };
        if ids.len() < 2 {
            return usize::try_from(first).unwrap_or(0);
        }
        let playlist: Vec<Value> = ids.iter().map(|id| json!(id)).collect();
        let path = state_path();
        let mut index = 0usize;
        if let Some(state) = fs::read_to_string(&path)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            && state.get("playlist") == Some(&Value::Array(playlist.clone()))
            && let Some(next) = state.get("next").and_then(as_int)
            && next >= 0
            && (next as usize) < ids.len()
        {
            index = next as usize;
        }
        let next = (index + 1) % ids.len();
        let state = json!({ "playlist": playlist, "next": next });
        let _ = atomic_write(&path, &state);
        usize::try_from(ids[index]).unwrap_or(0)
    }

    pub fn open(&mut self) {
        if self.data.as_object().is_none() {
            self.data = defaults();
        }
        self.panel = Some(Panel {
            draft: self.data.clone(),
            section: 0,
            row: 0,
            preview: true,
            editing: None,
        });
    }

    pub fn active(&self) -> bool {
        self.panel.is_some()
    }

    pub fn key(&mut self, k: KeyEvent) {
        if self.panel.is_none() {
            return;
        }
        let mut action: Option<bool> = None;
        {
            let panel = self.panel.as_mut().unwrap();
            if panel.editing.is_some() {
                match k.code {
                    KeyCode::Esc => action = Some(false),
                    KeyCode::Char('s')
                    | KeyCode::Char('S')
                    | KeyCode::Char('і')
                    | KeyCode::Char('І') => action = Some(true),
                    KeyCode::Char('p') | KeyCode::Char('P') => panel.preview = !panel.preview,
                    KeyCode::Left => panel.editing = None,
                    KeyCode::Up => {
                        let item = current_item(panel);
                        if let Some((lo, hi)) = item.range() {
                            let len = hi - lo;
                            if len > 0 {
                                let edit = panel.editing.as_mut().unwrap();
                                edit.cursor = if edit.cursor == 0 {
                                    len - 1
                                } else {
                                    edit.cursor - 1
                                };
                            }
                        }
                    }
                    KeyCode::Down => {
                        let item = current_item(panel);
                        if let Some((lo, hi)) = item.range() {
                            let len = hi - lo;
                            if len > 0 {
                                let edit = panel.editing.as_mut().unwrap();
                                edit.cursor = (edit.cursor + 1) % len;
                            }
                        }
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => {
                        let item = current_item(panel);
                        if let Some((lo, hi)) = item.range() {
                            let len = hi - lo;
                            if len > 0 {
                                let cursor = panel.editing.as_ref().unwrap().cursor % len;
                                toggle_list(&mut panel.draft, item.key(), lo + cursor);
                            }
                        }
                    }
                    KeyCode::Char('c') | KeyCode::Char('C') => {
                        let item = current_item(panel);
                        if item.range().is_some()
                            && let Some(object) = panel.draft.as_object_mut()
                        {
                            object.insert(item.key().to_string(), json!([]));
                        }
                    }
                    _ => {}
                }
            } else {
                match k.code {
                    KeyCode::Esc => action = Some(false),
                    KeyCode::Char('s')
                    | KeyCode::Char('S')
                    | KeyCode::Char('і')
                    | KeyCode::Char('І') => action = Some(true),
                    KeyCode::Char('p') | KeyCode::Char('P') => panel.preview = !panel.preview,
                    KeyCode::Up | KeyCode::Char('k') | KeyCode::Char('K') => {
                        let len = section_items(panel.section).len();
                        if len > 0 {
                            panel.row = if panel.row == 0 {
                                len - 1
                            } else {
                                panel.row - 1
                            };
                        }
                    }
                    KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('J') => {
                        let len = section_items(panel.section).len();
                        if len > 0 {
                            panel.row = (panel.row + 1) % len;
                        }
                    }
                    KeyCode::Left | KeyCode::Char('h') | KeyCode::BackTab | KeyCode::PageUp => {
                        let count = SECTIONS.len();
                        panel.section = if panel.section == 0 {
                            count - 1
                        } else {
                            panel.section - 1
                        };
                        panel.row = 0;
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Tab | KeyCode::PageDown => {
                        panel.section = (panel.section + 1) % SECTIONS.len();
                        panel.row = 0;
                    }
                    KeyCode::Enter | KeyCode::Char(' ') => activate(panel),
                    _ => {}
                }
            }
        }
        if let Some(save) = action {
            if save
                && let Some(panel) = self.panel.as_ref()
                && let Some(valid) = sanitize(&panel.draft)
            {
                self.data = valid;
                let _ = atomic_write(&config_path(), &self.data);
            }
            self.panel = None;
        }
    }

    pub fn draw(&self, f: &mut Frame<'_>, t: f64) {
        let Some(panel) = self.panel.as_ref() else {
            return;
        };
        let area = f.area();
        if area.width == 0 || area.height == 0 {
            return;
        }
        f.render_widget(
            Block::default().style(Style::default().bg(NAVY).fg(TEXT)),
            area,
        );
        if area.width < 72 || area.height < 18 {
            draw_compact(f, panel);
        } else {
            draw_wide(f, panel, t);
        }
    }
}

fn defaults() -> Value {
    json!({
        "scene": 0,
        "paused": false,
        "split": true,
        "planner": true,
        "backdrop": true,
        "start": [1, 2],
        "idle": [],
        "focus": [9],
        "tabs": [15],
        "search": [17],
        "open": [],
        "menu": [],
        "limits": [],
        "duration": 1.6,
        "delay": 60
    })
}

fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|n| i64::try_from(n).ok())),
        _ => None,
    }
}

fn keys_range(key: &str) -> Option<(i64, i64)> {
    match key {
        "start" | "idle" => Some((1, EFFECTS.len() as i64)),
        "focus" => Some((9, 14)),
        "tabs" => Some((14, 17)),
        "search" => Some((17, 19)),
        "open" | "menu" => Some((19, 25)),
        "limits" => Some((25, 33)),
        _ => None,
    }
}

fn sanitize(data: &Value) -> Option<Value> {
    let object = data.as_object()?;
    let mut out = serde_json::Map::new();
    for &key in &RANGE_KEYS {
        let (lo, hi) = keys_range(key)?;
        let items = object.get(key)?.as_array()?;
        let mut ids: Vec<i64> = Vec::new();
        for item in items {
            if let Some(id) = as_int(item)
                && id >= lo
                && id < hi
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        out.insert(key.to_string(), json!(ids));
    }
    let duration = object.get("duration")?.as_f64()?;
    if !DURATIONS.iter().any(|d| (*d - duration).abs() < 1e-9) {
        return None;
    }
    out.insert("duration".to_string(), json!(duration));
    let delay = as_int(object.get("delay")?)?;
    if !DELAYS.contains(&delay) {
        return None;
    }
    out.insert("delay".to_string(), json!(delay));
    for (key, fallback) in [
        ("paused", false),
        ("split", true),
        ("planner", true),
        ("backdrop", true),
    ] {
        let value = object.get(key).and_then(Value::as_bool).unwrap_or(fallback);
        out.insert(key.to_string(), json!(value));
    }
    let scene = match object.get("scene").and_then(as_int) {
        Some(value) if value >= 0 && (value as usize) < SCENES.len() => value,
        _ => 0,
    };
    out.insert("scene".to_string(), json!(scene));
    Some(Value::Object(out))
}

fn apply_one(data: &mut Value, key: &str, value: Value) -> bool {
    if let Some((lo, hi)) = keys_range(key) {
        let Some(items) = value.as_array() else {
            return false;
        };
        let mut ids: Vec<i64> = Vec::new();
        for item in items {
            if let Some(id) = as_int(item)
                && id >= lo
                && id < hi
                && !ids.contains(&id)
            {
                ids.push(id);
            }
        }
        let Some(object) = data.as_object_mut() else {
            return false;
        };
        object.insert(key.to_string(), json!(ids));
        return true;
    }
    let accepted = match key {
        "duration" => value
            .as_f64()
            .filter(|d| DURATIONS.iter().any(|x| (*x - *d).abs() < 1e-9))
            .map(|d| json!(d)),
        "delay" => as_int(&value)
            .filter(|d| DELAYS.contains(d))
            .map(|d| json!(d)),
        "paused" | "split" | "planner" | "backdrop" => value.as_bool().map(|b| json!(b)),
        "scene" => as_int(&value)
            .filter(|s| *s >= 0 && (*s as usize) < SCENES.len())
            .map(|s| json!(s)),
        _ => None,
    };
    let Some(new_value) = accepted else {
        return false;
    };
    let Some(object) = data.as_object_mut() else {
        return false;
    };
    object.insert(key.to_string(), new_value);
    true
}

fn load() -> Value {
    let path = config_path();
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| sanitize(&value))
        .unwrap_or_else(defaults)
}

fn base_dir(env: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(env) {
        Some(value) if !value.is_empty() => PathBuf::from(value),
        _ => crate::home().join(fallback),
    }
}

fn config_path() -> PathBuf {
    base_dir("XDG_CONFIG_HOME", ".config")
        .join("ccx")
        .join("motion.json")
}

fn state_path() -> PathBuf {
    base_dir("XDG_STATE_HOME", ".local/state")
        .join("ccx")
        .join("next.json")
}

fn atomic_write(path: &Path, data: &Value) -> io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|part| part.to_str())
        .unwrap_or("settings");
    let tmp = parent.join(format!(".{}.{}.tmp", name, uuid::Uuid::new_v4()));
    let result = (|| -> io::Result<()> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        let bytes = serde_json::to_vec(data).map_err(io::Error::other)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn section_items(section: usize) -> &'static [Item] {
    SECTIONS.get(section).map(|entry| entry.1).unwrap_or(&[])
}

fn current_item(panel: &Panel) -> Item {
    section_items(panel.section)
        .get(panel.row)
        .copied()
        .unwrap_or(Item::Scene)
}

fn list_ids(data: &Value, key: &str) -> Vec<usize> {
    data.get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| as_int(item).and_then(|id| usize::try_from(id).ok()))
                .collect()
        })
        .unwrap_or_default()
}

fn toggle_list(data: &mut Value, key: &str, id: usize) {
    let mut ids = list_ids(data, key);
    if let Some(position) = ids.iter().position(|item| *item == id) {
        ids.remove(position);
    } else {
        ids.push(id);
    }
    if let Some(object) = data.as_object_mut() {
        object.insert(key.to_string(), json!(ids));
    }
}

fn activate(panel: &mut Panel) {
    let item = current_item(panel);
    if let Some((lo, hi)) = item.range() {
        let len = hi - lo;
        if len > 0 {
            let ids = list_ids(&panel.draft, item.key());
            let cursor = ids
                .iter()
                .find(|id| **id >= lo && **id < hi)
                .map(|id| id - lo)
                .unwrap_or(0)
                .min(len - 1);
            panel.editing = Some(EditState { cursor });
        }
        return;
    }
    match item {
        Item::Scene => {
            let current = panel
                .draft
                .get("scene")
                .and_then(as_int)
                .unwrap_or(0)
                .max(0) as usize;
            let next = (current + 1) % SCENES.len();
            if let Some(object) = panel.draft.as_object_mut() {
                object.insert("scene".to_string(), json!(next));
            }
        }
        Item::Paused | Item::Split | Item::Planner | Item::Backdrop => {
            let fallback = !matches!(item, Item::Paused);
            let current = panel
                .draft
                .get(item.key())
                .and_then(Value::as_bool)
                .unwrap_or(fallback);
            if let Some(object) = panel.draft.as_object_mut() {
                object.insert(item.key().to_string(), json!(!current));
            }
        }
        Item::Duration => {
            let current = panel
                .draft
                .get("duration")
                .and_then(Value::as_f64)
                .unwrap_or(DURATIONS[0]);
            let index = DURATIONS
                .iter()
                .position(|value| (*value - current).abs() < 1e-9)
                .unwrap_or(0);
            let next = DURATIONS[(index + 1) % DURATIONS.len()];
            if let Some(object) = panel.draft.as_object_mut() {
                object.insert("duration".to_string(), json!(next));
            }
        }
        Item::Delay => {
            let current = panel
                .draft
                .get("delay")
                .and_then(as_int)
                .unwrap_or(DELAYS[0]);
            let index = DELAYS
                .iter()
                .position(|value| *value == current)
                .unwrap_or(0);
            let next = DELAYS[(index + 1) % DELAYS.len()];
            if let Some(object) = panel.draft.as_object_mut() {
                object.insert("delay".to_string(), json!(next));
            }
        }
        _ => {}
    }
}

fn selected_style() -> Style {
    Style::default()
        .fg(Color::Rgb(255, 240, 255))
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

fn styled_line(text: impl Into<String>, style: Style) -> Line<'static> {
    Line::from(Span::styled(text.into(), style))
}

fn bool_text(value: bool) -> &'static str {
    if value {
        "увімкнено"
    } else {
        "вимкнено"
    }
}

fn list_value(data: &Value, key: &str) -> String {
    let ids = list_ids(data, key);
    if ids.is_empty() {
        return "порожньо".to_string();
    }
    ids.iter()
        .map(|id| format!("{:02} {}", id, EFFECTS.get(*id).copied().unwrap_or("—")))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn item_value(item: Item, data: &Value) -> String {
    match item {
        Item::Scene => {
            let index = data.get("scene").and_then(as_int).unwrap_or(0).max(0) as usize;
            let name = SCENES.get(index).copied().unwrap_or("—");
            format!("{:02} · {}", index + 1, name)
        }
        Item::Paused | Item::Split | Item::Planner | Item::Backdrop => {
            let fallback = !matches!(item, Item::Paused);
            bool_text(
                data.get(item.key())
                    .and_then(Value::as_bool)
                    .unwrap_or(fallback),
            )
            .to_string()
        }
        Item::Delay => {
            let delay = data.get("delay").and_then(as_int).unwrap_or(60);
            format!("{} с", delay)
        }
        Item::Duration => {
            let duration = data.get("duration").and_then(Value::as_f64).unwrap_or(1.6);
            format!("{:.1} с", duration)
        }
        _ => list_value(data, item.key()),
    }
}

fn preview_id(panel: &Panel, t: f64) -> usize {
    let item = current_item(panel);
    if let Some((lo, hi)) = item.range() {
        let len = hi - lo;
        if len > 0
            && let Some(edit) = panel.editing.as_ref()
        {
            return lo + edit.cursor % len;
        }
        let ids = list_ids(&panel.draft, item.key());
        if ids.is_empty() {
            return 0;
        }
        if matches!(item, Item::Start | Item::Idle) {
            let step = (t.max(0.0) / 2.4).floor() as usize;
            return ids[step % ids.len()];
        }
        return ids[0];
    }
    panel
        .draft
        .get("scene")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize
}

fn normal_lines(panel: &Panel) -> (Vec<Line<'static>>, usize) {
    let items = section_items(panel.section);
    let mut lines = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let selected = index == panel.row;
        let prefix = if selected { "▸ " } else { "  " };
        let title = format!("{}{}", prefix, item.title());
        let value = item_value(*item, &panel.draft);
        let (title_style, value_style) = if selected {
            (selected_style(), selected_style())
        } else {
            (Style::default().fg(PINK), Style::default().fg(CYAN))
        };
        lines.push(Line::from(vec![
            Span::styled(title, title_style),
            Span::styled("  ", Style::default().fg(TEXT)),
            Span::styled(value, value_style),
        ]));
    }
    let selected = if items.is_empty() {
        0
    } else {
        panel.row.min(items.len() - 1)
    };
    (lines, selected)
}

fn editor_lines(panel: &Panel) -> (Vec<Line<'static>>, usize) {
    let item = current_item(panel);
    let Some((lo, hi)) = item.range() else {
        return (Vec::new(), 0);
    };
    let len = hi - lo;
    if len == 0 {
        return (Vec::new(), 0);
    }
    let cursor = panel
        .editing
        .as_ref()
        .map(|edit| edit.cursor.min(len - 1))
        .unwrap_or(0);
    let ids = list_ids(&panel.draft, item.key());
    let mut lines = Vec::with_capacity(len);
    for offset in 0..len {
        let id = lo + offset;
        let checked = ids.contains(&id);
        let selected = offset == cursor;
        let text = format!(
            "{}{}{:02} · {}",
            if selected { "▸ " } else { "  " },
            if checked { "◆ " } else { "◇ " },
            id,
            EFFECTS.get(id).copied().unwrap_or("—")
        );
        let style = if selected {
            selected_style()
        } else if checked {
            Style::default().fg(PINK)
        } else {
            Style::default().fg(MUTED)
        };
        lines.push(styled_line(text, style));
    }
    (lines, cursor)
}

fn compact_lines(panel: &Panel) -> (Vec<Line<'static>>, usize) {
    if panel.editing.is_some() {
        let item = current_item(panel);
        let section_name = SECTIONS
            .get(panel.section)
            .map(|entry| entry.0)
            .unwrap_or("");
        let mut lines = vec![styled_line(
            format!("─ {} · {} ─", section_name, item.title()),
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )];
        let (editor, selected) = editor_lines(panel);
        lines.extend(editor);
        return (lines, selected + 1);
    }
    let mut lines = Vec::new();
    let mut selected_line = 0usize;
    for (section, (name, _)) in SECTIONS.iter().enumerate() {
        lines.push(styled_line(
            format!("─ {} ─", name),
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        ));
        for (row, item) in section_items(section).iter().enumerate() {
            let selected = section == panel.section && row == panel.row;
            if selected {
                selected_line = lines.len();
            }
            let text = if selected {
                format!("▸ {}: {}", item.title(), item_value(*item, &panel.draft))
            } else {
                format!("  {}: {}", item.title(), item_value(*item, &panel.draft))
            };
            let style = if selected {
                selected_style()
            } else {
                Style::default().fg(TEXT)
            };
            lines.push(styled_line(text, style));
        }
    }
    (lines, selected_line)
}

fn draw_compact(f: &mut Frame, panel: &Panel) {
    let area = f.area();
    f.render_widget(
        Block::default().style(Style::default().bg(NAVY).fg(TEXT)),
        area,
    );
    let title = if area.width >= 34 {
        format!(
            "✦ Налаштування · перегляд: {}",
            if panel.preview {
                "увімкнено"
            } else {
                "вимкнено"
            }
        )
    } else {
        "✦ Налаштування".to_string()
    };
    let header = Rect::new(area.x, area.y, area.width, 1);
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title,
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )))
        .style(Style::default().bg(NAVY)),
        header,
    );
    if area.height <= 1 {
        return;
    }
    let footer = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    let hint = if area.width >= 34 {
        "S зберегти · Esc скасувати"
    } else {
        "S · Esc"
    };
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(hint, Style::default().fg(CYAN))))
            .style(Style::default().bg(NAVY)),
        footer,
    );
    if area.height <= 2 {
        return;
    }
    let list_area = Rect::new(area.x, area.y + 1, area.width, area.height - 2);
    let (lines, selected) = compact_lines(panel);
    let view_height = list_area.height as usize;
    let scroll = selected.saturating_sub(view_height.saturating_sub(1));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .style(Style::default().bg(NAVY).fg(TEXT))
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        list_area,
    );
}

fn draw_sidebar(f: &mut Frame, panel: &Panel, area: Rect) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(CYAN))
        .style(Style::default().bg(DEEP))
        .title(Line::from(Span::styled(
            " Розділи ",
            Style::default().fg(CYAN).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(area);
    f.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let mut lines = Vec::with_capacity(SECTIONS.len());
    for (index, (name, _)) in SECTIONS.iter().enumerate() {
        let selected = index == panel.section;
        let text = if selected {
            format!("▸ {}", name)
        } else {
            format!("  {}", name)
        };
        let style = if selected {
            selected_style()
        } else {
            Style::default().fg(TEXT)
        };
        lines.push(styled_line(text, style));
    }
    f.render_widget(
        Paragraph::new(Text::from(lines)).style(Style::default().bg(DEEP)),
        inner,
    );
}

fn draw_content(f: &mut Frame, panel: &Panel, content: Rect, t: f64) {
    let show_preview = panel.preview && content.height >= 12 && content.width >= 24;
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(50), Constraint::Min(4)])
        .split(content);
    let (preview_area, rows_area) = if show_preview {
        (Some(chunks[0]), chunks[1])
    } else {
        (None, content)
    };
    if let Some(area) = preview_area
        && area.width > 0
        && area.height > 0
    {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(Style::default().fg(PINK))
            .style(Style::default().bg(NAVY))
            .title(Line::from(Span::styled(
                " Перегляд · P ",
                Style::default().fg(PINK).add_modifier(Modifier::BOLD),
            )));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width > 0 && inner.height > 0 {
            let themed = panel
                .draft
                .get("backdrop")
                .and_then(Value::as_bool)
                .unwrap_or(true);
            let id = preview_id(panel, t);
            crate::art::effect(f, inner, id, t, themed);
        }
    }
    if rows_area.width == 0 || rows_area.height == 0 {
        return;
    }
    let editing = panel.editing.is_some();
    let section_name = SECTIONS
        .get(panel.section)
        .map(|entry| entry.0)
        .unwrap_or("");
    let title = if editing {
        format!(" {} · вибір ефектів ", section_name)
    } else {
        format!(" {} ", section_name)
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(VIOLET))
        .style(Style::default().bg(DEEP))
        .title(Line::from(Span::styled(
            title,
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )));
    let inner = block.inner(rows_area);
    f.render_widget(block, rows_area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (lines, selected) = if editing {
        editor_lines(panel)
    } else {
        normal_lines(panel)
    };
    let view_height = inner.height as usize;
    let scroll = selected.saturating_sub(view_height.saturating_sub(1));
    f.render_widget(
        Paragraph::new(Text::from(lines))
            .style(Style::default().bg(DEEP).fg(TEXT))
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn draw_wide(f: &mut Frame, panel: &Panel, t: f64) {
    let area = f.area();
    let outer = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(VIOLET))
        .style(Style::default().bg(NAVY).fg(TEXT));
    let inner = outer.inner(area);
    f.render_widget(outer, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(inner);
    let section_name = SECTIONS
        .get(panel.section)
        .map(|entry| entry.0)
        .unwrap_or("");
    let title = format!(
        "✦ НАЛАШТУВАННЯ  ·  {}  ·  перегляд: {}",
        section_name,
        if panel.preview {
            "увімкнено"
        } else {
            "вимкнено"
        }
    );
    f.render_widget(
        Paragraph::new(Line::from(Span::styled(
            title,
            Style::default().fg(PINK).add_modifier(Modifier::BOLD),
        )))
        .style(Style::default().bg(NAVY)),
        layout[0],
    );
    let body = layout[1];
    if body.width > 0 && body.height > 0 {
        let sidebar_width = (body.width / 4)
            .clamp(20, 32)
            .min(body.width.saturating_sub(12));
        let columns = Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Length(sidebar_width), Constraint::Min(1)])
            .split(body);
        if columns[0].width > 0 && columns[0].height > 0 {
            draw_sidebar(f, panel, columns[0]);
        }
        if columns[1].width > 0 && columns[1].height > 0 {
            draw_content(f, panel, columns[1], t);
        }
    }
    let left = if panel.editing.is_some() {
        "↑↓ ефект · Enter/Space додати · C очистити · ← назад"
    } else {
        "↑↓ вибір · ←→ розділ · Enter змінити · P перегляд"
    };
    let right = "  S зберегти · Esc скасувати";
    let footer = Line::from(vec![
        Span::styled(left, Style::default().fg(MUTED)),
        Span::styled(right, Style::default().fg(CYAN)),
    ]);
    f.render_widget(
        Paragraph::new(footer).style(Style::default().bg(NAVY)),
        layout[2],
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn filter_unsupported_effects_and_invalid_input() {
        let mut data = defaults();
        assert_eq!(sanitize(&data), Some(data.clone()));
        data["start"] = json!([40, 40, 0, null, -2, 41, 1, "2"]);
        data["scene"] = json!(-1);
        let clean = sanitize(&data).unwrap();
        assert_eq!(clean["scene"], 0);
        assert_eq!(clean["start"], json!([40, 1]));
        data["delay"] = json!(0);
        assert!(sanitize(&data).is_none());
    }
    #[test]
    fn atomic_settings_replacement_is_private() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("ccx/motion.json");
        let mut data = defaults();
        atomic_write(&path, &data).unwrap();
        data["paused"] = json!(true);
        atomic_write(&path, &data).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&fs::read(&path).unwrap()).unwrap(),
            data
        );
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
