//! In-terminal planner: today list, ideas, later, done, memory and the assistant chat.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Local, NaiveDate, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use serde_json::{Value, json};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
use uuid::Uuid;

use crate::assistant;
use crate::catalog::Chat;
use crate::vault::Vault;

const SUMMARY: &str = "Що в роботі, що зроблено і який наступний крок?";
const SECTIONS: [&str; 5] = ["Сьогодні", "Ідеї", "Пізніше", "Готово", "Пам’ять"];
const STATUS: [&str; 3] = ["Заплановано", "У роботі", "Виконано"];
const SYMBOL: [&str; 3] = ["□", "◐", "✓"];
const AGENT_MODE: &str = "Асистент";
const MESSAGE_MODE: &str = "Лише повідомлення";
const READ_ERROR: &str = "Сховище недоступне. Перевір системну в’язку ключів.";
const SAVE_ERROR: &str = "Не збережено. Перевір в’язку ключів і доступ до диска.";
const AGENT_ERROR: &str = "Помилка обробки запиту CCX. Спробуй ще раз.";
const CHAT_ERROR: &str = "DeepSeek недоступний. Спробуй ще раз.";
const SPINNER: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const LABELS: [&str; 17] = [
    "Відповіли",
    "Дороблено",
    "Помилка",
    "Перервано",
    "Працюють",
    "Зміна",
    "Зараз",
    "Активний чат",
    "Активні чати",
    "У роботі",
    "Готово",
    "Готово сьогодні",
    "У плані",
    "План",
    "Нотатка",
    "Далі",
    "Наступний крок",
];

// Palette: violet and pink on a deep navy background.
const BG: Color = Color::Rgb(10, 13, 34);
const BG_HEADER: Color = Color::Rgb(17, 21, 54);
const BG_FIELD: Color = Color::Rgb(27, 25, 66);
const BG_SELECT: Color = Color::Rgb(50, 40, 96);
const VIOLET: Color = Color::Rgb(167, 139, 250);
const PINK: Color = Color::Rgb(244, 114, 182);
const TEXT: Color = Color::Rgb(232, 230, 247);
const MUTED: Color = Color::Rgb(148, 143, 178);
const DONE: Color = Color::Rgb(134, 239, 172);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Plan,
    Quick,
    Chat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Context {
    Agent,
    MessageOnly,
    Reports,
}

#[derive(Clone, Debug)]
struct Link {
    title: String,
    id: String,
    kind: String,
}

#[derive(Clone, Debug)]
struct Form {
    target: usize,
    ident: Option<String>,
    link: Option<Link>,
}

#[derive(Clone, Debug)]
enum Confirm {
    History,
    Delete(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Text(char),
    Esc,
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    PgUp,
    PgDn,
    Home,
    End,
    CtrlK,
    CtrlX,
    Other,
}

impl Key {
    fn name(self) -> String {
        match self {
            Key::Text(c) => keyname(c),
            Key::Esc => "ESC".to_string(),
            Key::Enter => "ENTER".to_string(),
            Key::Tab => "TAB".to_string(),
            Key::Backspace => "BACKSPACE".to_string(),
            Key::Delete => "DELETE".to_string(),
            Key::Left => "LEFT".to_string(),
            Key::Right => "RIGHT".to_string(),
            Key::Up => "UP".to_string(),
            Key::Down => "DOWN".to_string(),
            Key::PgUp => "PGUP".to_string(),
            Key::PgDn => "PGDN".to_string(),
            Key::Home => "HOME".to_string(),
            Key::End => "END".to_string(),
            Key::CtrlK => "CTRL_K".to_string(),
            Key::CtrlX => "CTRL_X".to_string(),
            Key::Other => "OTHER".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineStyle {
    Pink,
    Fore,
    Muted,
    Accent,
    Text,
    Label,
}

struct Pending {
    question: String,
    agent: bool,
    progress: Arc<Mutex<String>>,
    cancel: Arc<AtomicBool>,
    replies: Receiver<anyhow::Result<Value>>,
    handle: Option<JoinHandle<()>>,
}

/// State and rendering for the planner and assistant screens.
pub struct Planner {
    vault: Vault,
    stamp: Option<SystemTime>,
    data: Value,
    error: String,
    notice: String,
    mode: Option<Mode>,
    page: usize,
    index: usize,
    form: Option<Form>,
    confirm: Option<Confirm>,
    buffer: String,
    question: String,
    pos: usize,
    cursor: usize,
    context: Context,
    scroll: usize,
    waiting: Option<Pending>,
    jump_answer: bool,
    _next: f64,
    chats: Vec<Chat>,
}

impl Default for Planner {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Planner {
    fn drop(&mut self) {
        if let Some(pending) = self.waiting.take() {
            pending.cancel.store(true, Ordering::SeqCst);
        }
    }
}

impl Planner {
    pub fn new() -> Self {
        let mut planner = Self {
            vault: Vault::new(),
            stamp: None,
            data: json!({"items": [], "history": []}),
            error: String::new(),
            notice: String::new(),
            mode: None,
            page: 0,
            index: 0,
            form: None,
            confirm: None,
            buffer: String::new(),
            question: String::new(),
            pos: 0,
            cursor: 0,
            context: Context::Agent,
            scroll: 0,
            waiting: None,
            jump_answer: false,
            _next: 0.0,
            chats: Vec::new(),
        };
        planner.refresh();
        planner
    }

    pub fn open(&mut self, k: char, selected: Option<&Chat>) {
        let name = keyname(k);
        let mode = match name.as_str() {
            "j" => Mode::Plan,
            "i" | "k" => Mode::Quick,
            "b" => Mode::Chat,
            _ => return,
        };
        self.refresh();
        self.notice.clear();
        self.scroll = 0;
        self.form = None;
        self.confirm = None;
        self.mode = Some(mode);
        match name.as_str() {
            "i" => self.begin(1, None, selected),
            "k" => self.begin(4, None, selected),
            "b" => {
                self.context = Context::Agent;
                self.chats.clear();
            }
            _ => {}
        }
    }

    pub fn active(&self) -> bool {
        self.mode.is_some()
    }

    pub fn data(&self) -> &Value {
        &self.data
    }

    pub fn key(&mut self, k: KeyEvent, rows: &[Chat], selected: Option<&Chat>) {
        if matches!(k.kind, KeyEventKind::Release) {
            return;
        }
        let key = decode_key(&k);
        let name = key.name();
        if self.mode == Some(Mode::Chat) && self.chats.is_empty() && !rows.is_empty() {
            self.chats = rows.to_vec();
        }
        if let Some(confirm) = self.confirm.take() {
            if name == "y" {
                match confirm {
                    Confirm::History => {
                        self.save(|data| {
                            if !data.is_object() {
                                *data = json!({"items": [], "history": []});
                            }
                            if let Some(object) = data.as_object_mut() {
                                object.insert("history".to_string(), Value::Array(Vec::new()));
                            }
                        });
                        self.scroll = 0;
                        self.context = Context::Agent;
                    }
                    Confirm::Delete(id) => {
                        if let Some(row) = self
                            .items()
                            .iter()
                            .find(|row| item_id(row) == id.as_str())
                            .cloned()
                        {
                            self.change_item(&row, "delete");
                        }
                    }
                }
            }
            return;
        }
        if self.mode.is_none() {
            return;
        }
        let scroll_key = matches!(key, Key::Up | Key::Down | Key::PgUp | Key::PgDn);
        if self.mode != Some(Mode::Chat) || !scroll_key {
            self.notice.clear();
        }
        if self.form.is_some() {
            self.form_key(key);
            return;
        }
        if self.mode == Some(Mode::Chat) {
            self.chat_key(key, rows, selected);
            return;
        }

        let row = self.current();
        match name.as_str() {
            "ESC" | "q" | "j" => self.close(),
            "b" => {
                self.chats = rows.to_vec();
                self.open('b', selected);
            }
            "TAB" | "LEFT" | "RIGHT" => {
                self.page = if name == "LEFT" {
                    (self.page + SECTIONS.len() - 1) % SECTIONS.len()
                } else {
                    (self.page + 1) % SECTIONS.len()
                };
                self.index = 0;
            }
            "UP" | "DOWN" => {
                let len = self.section(self.page).len();
                let n = len.max(1);
                self.index = if name == "UP" {
                    (self.index + n - 1) % n
                } else {
                    (self.index + 1) % n
                };
            }
            "+" | "n" | "i" | "k" => {
                let target = match name.as_str() {
                    "i" => 1,
                    "k" => 4,
                    _ => {
                        if self.page != 3 {
                            self.page
                        } else {
                            0
                        }
                    }
                };
                self.begin(target, None, selected);
            }
            _ => {
                if let Some(row) = row {
                    match name.as_str() {
                        "ENTER" | "e" => {
                            let target = item_section(&row);
                            self.begin(target, Some(&row), selected);
                        }
                        "p" => self.change_item(&row, "p"),
                        " " | "m" if self.page != 4 => self.change_item(&row, &name),
                        "d" => {
                            self.confirm = Some(Confirm::Delete(item_id(&row).to_string()));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    pub fn paste(&mut self, s: &str) {
        if self.confirm.is_some() {
            return;
        }
        if self.form.is_some() {
            insert_sanitized(&mut self.buffer, &mut self.pos, s);
            return;
        }
        if self.mode == Some(Mode::Chat) && self.waiting.is_none() {
            insert_sanitized(&mut self.question, &mut self.cursor, s);
        }
    }

    pub fn tick(&mut self) {
        let now = now_epoch();
        if now >= self._next {
            self._next = now + 1.5;
            self.refresh();
        }

        enum Poll {
            Empty,
            Done(anyhow::Result<Value>),
            Lost,
        }

        let poll = match self.waiting.as_ref() {
            Some(pending) => match pending.replies.try_recv() {
                Ok(result) => Poll::Done(result),
                Err(TryRecvError::Empty) => Poll::Empty,
                Err(TryRecvError::Disconnected) => Poll::Lost,
            },
            None => return,
        };
        if matches!(&poll, Poll::Empty) {
            return;
        }
        let Some(mut pending) = self.waiting.take() else {
            return;
        };
        if let Some(handle) = pending.handle.take() {
            let _ = handle.join();
        }
        match poll {
            Poll::Done(Ok(entry)) => self.complete(pending, entry),
            Poll::Done(Err(err)) => {
                let message = if pending.cancel.load(Ordering::SeqCst) {
                    "Зупинено".to_string()
                } else {
                    let text = err.to_string();
                    if text.trim().is_empty() {
                        if pending.agent {
                            AGENT_ERROR.to_string()
                        } else {
                            CHAT_ERROR.to_string()
                        }
                    } else {
                        text
                    }
                };
                self.notice = message;
            }
            Poll::Lost => {
                self.notice = if pending.cancel.load(Ordering::SeqCst) {
                    "Зупинено".to_string()
                } else if pending.agent {
                    AGENT_ERROR.to_string()
                } else {
                    CHAT_ERROR.to_string()
                };
            }
            Poll::Empty => {}
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, t: f64) {
        let area = f.area();
        if area.width == 0 || area.height == 0 {
            return;
        }
        let buf = f.buffer_mut();
        let left = area.left() as i32;
        let top = area.top() as i32;
        let width = area.width as i32;
        let height = area.height as i32;
        clear_rect(
            buf,
            area,
            left,
            top,
            width,
            height,
            Style::default().fg(TEXT).bg(BG),
        );
        match self.mode {
            Some(Mode::Chat) => self.draw_chat(buf, area, t),
            Some(Mode::Plan) | Some(Mode::Quick) => self.draw_plan(buf, area),
            None => {}
        }
    }

    fn refresh(&mut self) {
        let stamp = self.vault.path().metadata().and_then(|m| m.modified()).ok();
        if stamp == self.stamp && self.error.is_empty() {
            return;
        }
        match self.vault.read() {
            Ok(data) => {
                self.stamp = stamp;
                self.data = data;
                self.error.clear();
            }
            Err(_) => {
                self.error = READ_ERROR.to_string();
            }
        }
    }

    fn save<F: FnOnce(&mut Value)>(&mut self, edit: F) -> bool {
        match self.vault.change(edit) {
            Ok(data) => {
                self.data = data;
                self.error.clear();
                true
            }
            Err(_) => {
                self.error = SAVE_ERROR.to_string();
                false
            }
        }
    }

    fn close(&mut self) {
        self.mode = None;
        self.form = None;
        self.confirm = None;
        self.buffer.clear();
        self.notice.clear();
        self.context = Context::Agent;
        self.scroll = 0;
    }

    fn items(&self) -> &[Value] {
        self.data
            .get("items")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn history(&self) -> &[Value] {
        self.data
            .get("history")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    fn section(&self, n: usize) -> Vec<Value> {
        let mut rows: Vec<Value> = self
            .items()
            .iter()
            .filter(|row| item_effective_section(row) == n)
            .cloned()
            .collect();
        rows.sort_by(|a, b| {
            let pa = if n != 3 {
                i64::from(item_priority(a))
            } else {
                0
            };
            let pb = if n != 3 {
                i64::from(item_priority(b))
            } else {
                0
            };
            pb.cmp(&pa)
                .then_with(|| item_state(b).cmp(&item_state(a)))
                .then_with(|| item_at(b).total_cmp(&item_at(a)))
        });
        rows
    }

    fn today(&self) -> (Vec<Value>, Vec<Value>) {
        let today = Local::now().date_naive();
        let rows = self.section(0);
        let done = self
            .section(3)
            .into_iter()
            .filter(|row| {
                local_datetime(item_at(row))
                    .map(|moment| moment.date_naive() == today)
                    .unwrap_or(false)
            })
            .collect();
        (rows, done)
    }

    fn current(&mut self) -> Option<Value> {
        let rows = self.section(self.page);
        if rows.is_empty() {
            self.index = 0;
            return None;
        }
        if self.index >= rows.len() {
            self.index = rows.len() - 1;
        }
        rows.get(self.index).cloned()
    }

    fn begin(&mut self, target: usize, row: Option<&Value>, selected: Option<&Chat>) {
        let ident = row.map(|row| item_id(row).to_string());
        let mut link = None;
        if ident.is_none()
            && target == 4
            && let Some(chat) = selected
        {
            link = Some(Link {
                title: chat.title.clone(),
                id: chat.id.clone(),
                kind: chat.kind.clone(),
            });
        }
        self.form = Some(Form {
            target,
            ident,
            link,
        });
        self.buffer = row
            .map(|row| item_text(row).to_string())
            .unwrap_or_default();
        self.pos = self.buffer.chars().count();
    }

    fn change_item(&mut self, row: &Value, action: &str) {
        let id = item_id(row).to_string();
        let action = action.to_string();
        let id_for_save = id.clone();
        let saved = self.save(move |data| {
            if !data.is_object() {
                *data = json!({"items": [], "history": []});
            }
            let Some(object) = data.as_object_mut() else {
                return;
            };
            let items = object
                .entry("items".to_string())
                .or_insert_with(|| Value::Array(Vec::new()));
            if !items.is_array() {
                *items = Value::Array(Vec::new());
            }
            let Some(items) = items.as_array_mut() else {
                return;
            };
            let act = action.as_str();
            if act == "delete" {
                if let Some(index) = items
                    .iter()
                    .position(|item| item_id(item) == id_for_save.as_str())
                {
                    items.remove(index);
                }
                return;
            }
            let Some(item) = items
                .iter_mut()
                .find(|item| item_id(item) == id_for_save.as_str())
            else {
                return;
            };
            match act {
                "p" => {
                    let priority = item_priority(item);
                    set_field(item, "priority", Value::Bool(!priority));
                }
                "m" => {
                    let section = item_section(item);
                    set_field(item, "section", json!(((section + 1) % 3)));
                    set_field(item, "state", json!(0));
                    set_field(item, "at", json!(now_epoch()));
                }
                " " => {
                    if item_section(item) != 0 {
                        set_field(item, "section", json!(0));
                    } else {
                        let state = item_state(item);
                        set_field(item, "state", json!((state + 1).rem_euclid(3)));
                    }
                    set_field(item, "at", json!(now_epoch()));
                }
                _ => {}
            }
        });
        if !saved {
            return;
        }
        if let Some(item) = self
            .items()
            .iter()
            .find(|item| item_id(item) == id.as_str())
            .cloned()
        {
            let target = if item_state(&item) == 2 {
                3
            } else {
                item_section(&item)
            };
            if target != self.page {
                self.notice = format!(
                    "Переміщено  ·  {}",
                    SECTIONS.get(target).copied().unwrap_or("")
                );
            } else {
                let rows = self.section(target);
                if let Some(position) = rows.iter().position(|row| item_id(row) == id.as_str()) {
                    self.index = position;
                }
            }
        }
        let _ = self.current();
    }

    fn form_key(&mut self, key: Key) {
        let Some(form) = self.form.clone() else {
            return;
        };
        match key {
            Key::Esc => {
                self.form = None;
                if self.mode == Some(Mode::Quick) {
                    self.close();
                }
            }
            Key::Enter => {
                let text = self.buffer.trim().to_string();
                if text.is_empty() {
                    return;
                }
                let ident = form.ident.clone();
                if let Some(id) = ident.as_deref()
                    && !self.items().iter().any(|item| item_id(item) == id)
                {
                    self.error = SAVE_ERROR.to_string();
                    return;
                }
                let uid = ident
                    .clone()
                    .unwrap_or_else(|| Uuid::new_v4().simple().to_string());
                let target = form.target;
                let link = form.link.clone();
                let uid_for_save = uid.clone();
                let text_for_save = text;
                let ident_for_save = ident.clone();
                let saved = self.save(move |data| {
                    if !data.is_object() {
                        *data = json!({"items": [], "history": []});
                    }
                    let Some(object) = data.as_object_mut() else {
                        return;
                    };
                    let items = object
                        .entry("items".to_string())
                        .or_insert_with(|| Value::Array(Vec::new()));
                    if !items.is_array() {
                        *items = Value::Array(Vec::new());
                    }
                    let Some(items) = items.as_array_mut() else {
                        return;
                    };
                    if let Some(id) = ident_for_save {
                        if let Some(item) =
                            items.iter_mut().find(|item| item_id(item) == id.as_str())
                        {
                            set_field(item, "text", Value::String(text_for_save));
                        }
                        return;
                    }
                    let link_value = match &link {
                        Some(link) => json!({
                            "title": link.title,
                            "id": link.id,
                            "kind": link.kind,
                        }),
                        None => Value::Null,
                    };
                    items.push(json!({
                        "id": uid_for_save,
                        "text": text_for_save,
                        "state": 0,
                        "priority": false,
                        "section": target,
                        "at": now_epoch(),
                        "link": link_value,
                    }));
                });
                if !saved {
                    return;
                }
                self.form = None;
                if self.mode == Some(Mode::Quick) {
                    let notice = format!(
                        "Збережено  ·  {}",
                        SECTIONS.get(target).copied().unwrap_or("")
                    );
                    self.close();
                    self.notice = notice;
                } else {
                    if ident.is_none() {
                        self.page = target.min(SECTIONS.len().saturating_sub(1));
                    }
                    let rows = self.section(self.page);
                    self.index = rows
                        .iter()
                        .position(|row| item_id(row) == uid.as_str())
                        .unwrap_or(0);
                    let _ = self.current();
                }
            }
            _ => edit_field(&mut self.buffer, &mut self.pos, key),
        }
    }

    fn chat_key(&mut self, key: Key, rows: &[Chat], selected: Option<&Chat>) {
        match key {
            Key::Up => {
                self.scroll = self.scroll.saturating_sub(1);
                return;
            }
            Key::Down => {
                self.scroll = self.scroll.saturating_add(1);
                return;
            }
            Key::PgUp => {
                self.scroll = self.scroll.saturating_sub(8);
                return;
            }
            Key::PgDn => {
                self.scroll = self.scroll.saturating_add(8);
                return;
            }
            Key::Esc => {
                self.close();
                return;
            }
            _ => {}
        }
        if self.waiting.is_some() {
            if key == Key::CtrlX {
                if let Some(pending) = self.waiting.take() {
                    pending.cancel.store(true, Ordering::SeqCst);
                }
                self.notice = "Зупинено".to_string();
            }
            return;
        }
        match key {
            Key::CtrlK => self.confirm = Some(Confirm::History),
            Key::Tab => {
                self.context = match self.context {
                    Context::Agent => Context::MessageOnly,
                    Context::MessageOnly => Context::Reports,
                    Context::Reports => Context::Agent,
                };
            }
            Key::Enter => self.send(rows, selected),
            _ => edit_field(&mut self.question, &mut self.cursor, key),
        }
    }

    fn send(&mut self, rows: &[Chat], selected: Option<&Chat>) {
        if self.waiting.is_some() {
            return;
        }
        let question = match (self.question.trim(), self.context) {
            ("", Context::Agent) => SUMMARY.into(),
            ("", _) => return,
            (text, _) => text.to_string(),
        };
        let message_only = self.context == Context::MessageOnly;
        let reports = self.context == Context::Reports;
        let agent = self.context == Context::Agent;
        let rows_for_thread = if message_only { vec![] } else { rows.to_vec() };
        let selected_for_thread = if agent { selected.cloned() } else { None };
        let vault_for_thread = if message_only {
            Value::Null
        } else {
            self.data.clone()
        };
        let question_for_thread = question.clone();
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(String::new()));
        let cancel_for_thread = cancel.clone();
        let progress_for_thread = progress.clone();
        let (sender, receiver) = mpsc::channel::<anyhow::Result<Value>>();
        let spawned = thread::Builder::new()
            .name("ccx-assistant".to_string())
            .spawn(move || {
                let progress_cb = |text: String| {
                    if let Ok(mut current) = progress_for_thread.lock() {
                        *current = text;
                    }
                };
                let result = if reports {
                    crate::reports::respond(
                        &question_for_thread,
                        &rows_for_thread,
                        &vault_for_thread,
                        &cancel_for_thread,
                    )
                } else {
                    assistant::ask(
                        &question_for_thread,
                        &rows_for_thread,
                        selected_for_thread.as_ref(),
                        &vault_for_thread,
                        message_only,
                        &progress_cb,
                        &cancel_for_thread,
                    )
                };
                let _ = sender.send(result);
            });
        match spawned {
            Ok(handle) => {
                self.waiting = Some(Pending {
                    question,
                    agent,
                    progress,
                    cancel,
                    replies: receiver,
                    handle: Some(handle),
                });
                self.scroll = 0;
            }
            Err(error) => {
                self.notice = format!("Помилка запуску асистента: {error}");
            }
        }
    }

    fn complete(&mut self, pending: Pending, entry: Value) {
        let agent = pending.agent;
        let entry_for_save = entry.clone();
        let saved = self.save(move |data| append_history(data, entry_for_save));
        if !saved {
            append_history(&mut self.data, entry);
        }
        self.question.clear();
        self.cursor = 0;
        self.jump_answer = agent;
        self.scroll = 0;
        self.notice.clear();
    }

    fn snapshot(&self) -> String {
        let (today, done) = self.today();
        let active: Vec<String> = self
            .chats
            .iter()
            .filter(|chat| chat.busy)
            .map(|chat| chat.title.clone())
            .collect();
        let mut working: Vec<String> = today
            .iter()
            .filter(|row| item_state(row) != 0)
            .map(|row| item_text(row).to_string())
            .collect();
        let finished: Vec<String> = done.iter().map(|row| item_text(row).to_string()).collect();
        let mut later: Vec<String> = today
            .iter()
            .filter(|row| item_state(row) == 0)
            .map(|row| item_text(row).to_string())
            .collect();
        later.extend(self.section(2).iter().map(|row| item_text(row).to_string()));
        let groups = [
            ("Зараз", active),
            ("У роботі", std::mem::take(&mut working)),
            ("Готово сьогодні", finished),
            ("У плані", later),
        ];
        let mut lines = Vec::new();
        for (title, values) in groups {
            if values.is_empty() {
                continue;
            }
            let rest = if values.len() > 1 {
                format!("  +{}", values.len() - 1)
            } else {
                String::new()
            };
            lines.push(format!("{} · {}{}", title, values[0], rest));
        }
        if lines.is_empty() {
            "Поки немає активних чатів і справ.".to_string()
        } else {
            lines.join("\n")
        }
    }

    fn draw_plan(&mut self, buf: &mut Buffer, area: Rect) {
        let w = area.width as i32;
        let h = area.height as i32;
        let left = area.left() as i32;
        let top = area.top() as i32;
        let _ = self.current();
        let rows = self.section(self.page);
        let row = rows.get(self.index).cloned();

        // Heading
        clear_rect(
            buf,
            area,
            left,
            top,
            w,
            1,
            Style::default().fg(TEXT).bg(BG_HEADER),
        );
        cell_put(buf, area, left + 1, top, "╱╱ ccx", bold(PINK));
        cell_put(buf, area, left + 10, top, "ПЛАНЕР", bold(TEXT));
        let info = format!("Локально   ·   {}", Local::now().format("%d.%m"));
        let info_width = display_width(&info) as i32;
        cell_put(buf, area, left + w - info_width - 2, top, &info, fg(VIOLET));
        if h >= 2 {
            let line = "─".repeat((w - 2).max(0) as usize);
            cell_put(buf, area, left + 1, top + 1, &line, fg(VIOLET));
        }

        // Tabs
        if h >= 3 {
            let mut x = left + 2;
            for (i, label) in SECTIONS.iter().enumerate() {
                let text = format!("{} {}", label, self.section(i).len());
                let active = self.page == i;
                cell_put(
                    buf,
                    area,
                    x,
                    top + 2,
                    &text,
                    if active { bold(PINK) } else { fg(MUTED) },
                );
                if active && h >= 4 {
                    let bar = "━".repeat(display_width(&text));
                    cell_put(buf, area, x, top + 3, &bar, fg(PINK));
                }
                x += display_width(&text) as i32 + if w >= 86 { 4 } else { 2 };
            }
        }

        let total = (h - 8).max(0) as usize;
        if rows.is_empty() && total > 0 {
            let (title, tip) = match self.page {
                0 => ("День вільний", "N   Додати першу справу"),
                1 => ("Тут збиратимуться ідеї", "I   Записати ідею"),
                2 => ("Відкладених справ немає", "N   Записати на потім"),
                3 => (
                    "Тут будуть завершені справи",
                    "Space   Змінити стан у «Сьогодні»",
                ),
                _ => (
                    "На чому зупинились?",
                    "K   Прив’язати нотатку до вибраного чату",
                ),
            };
            let y = top + 4 + (total / 3) as i32;
            cell_put(buf, area, left + 3, y, title, bold(TEXT));
            cell_put(buf, area, left + 3, y + 1, tip, fg(VIOLET));
        }

        let width = if w >= 100 {
            ((w as f64) * 0.57).round() as i32
        } else {
            w
        };
        let first = if rows.len() > total && total > 0 {
            let lower = self.index as i32 - (total as i32) / 2;
            lower.max(0).min((rows.len() - total) as i32) as usize
        } else {
            0
        };
        let show = total.min(rows.len().saturating_sub(first));
        for j in 0..show {
            let y = top + 4 + j as i32;
            let index = first + j;
            let active = index == self.index;
            if active {
                clear_rect(
                    buf,
                    area,
                    left + 1,
                    y,
                    (width - 2).max(0),
                    1,
                    Style::default().fg(TEXT).bg(BG_SELECT),
                );
                cell_put(buf, area, left + 1, y, "❯", bold(PINK));
            }
            let item = &rows[index];
            let state = item_state(item);
            let symbol = match self.page {
                1 => "◇",
                4 => "↳",
                _ => SYMBOL[state.clamp(0, 2) as usize],
            };
            cell_put(buf, area, left + 3, y, symbol, fg(state_color(state)));
            if item_priority(item) {
                cell_put(buf, area, left + 5, y, "◆", bold(PINK));
            }
            let text = fit(item_text(item), width - 16);
            cell_put(
                buf,
                area,
                left + 7,
                y,
                &text,
                if active {
                    bold(TEXT)
                } else {
                    fg(state_color(state))
                },
            );
            let date = fmt_ts(item_at(item), "%d.%m");
            cell_put(buf, area, left + width - 7, y, &date, fg(MUTED));
        }

        // Detail pane
        if width < w {
            let x = left + width + 3;
            let side = w - width - 5;
            if side > 0 {
                let body = row
                    .as_ref()
                    .map(|item| wrap(item_text(item), side.max(1) as usize))
                    .unwrap_or_default();
                let link = row.as_ref().and_then(link_title);
                let detail = if row.is_some() {
                    (body.len() as i32 + 2 + i32::from(link.is_some()))
                        .min((total as i32 / 2).max(3))
                } else {
                    0
                };
                let art = (total as i32 - detail).max(0);
                if let Some(item) = row.as_ref() {
                    let y = top + 4 + art;
                    let state = item_state(item);
                    let status = if self.page == 0 || self.page == 3 {
                        STATUS
                            .get(state.clamp(0, 2) as usize)
                            .copied()
                            .unwrap_or("")
                    } else {
                        SECTIONS.get(self.page).copied().unwrap_or("")
                    };
                    cell_put(buf, area, x, y, status, bold(VIOLET));
                    let stamp = fmt_ts(item_at(item), "%d.%m  %H:%M");
                    cell_put(buf, area, left + w - 14, y, &stamp, fg(MUTED));
                    let lines = (detail - 1 - i32::from(link.is_some())).max(0) as usize;
                    for (j, line) in body.iter().take(lines).enumerate() {
                        cell_put(buf, area, x, y + 1 + j as i32, line, fg(TEXT));
                    }
                    if let Some(title) = link {
                        let text = fit(&format!("↳ {}", title), side);
                        cell_put(buf, area, x, top + h - 5, &text, fg(VIOLET));
                    }
                }
            }
        }

        // Info line and footer
        let info = if !self.error.is_empty() {
            self.error.clone()
        } else if !self.notice.is_empty() {
            self.notice.clone()
        } else if let Some(title) = row.as_ref().and_then(link_title) {
            format!("↳  {}", title)
        } else {
            match self.page {
                0 => "□  План   →   ◐  У роботі   →   ✓  Готово".to_string(),
                1 => "Space  →  Сьогодні".to_string(),
                2 => "Space  →  Сьогодні".to_string(),
                3 => "Space  →  Повернути на сьогодні".to_string(),
                _ => "K   Нотатка до вибраного чату".to_string(),
            }
        };
        cell_put(
            buf,
            area,
            left + 2,
            top + h - 4,
            &fit(&info, (w - 18).max(0)),
            if !self.error.is_empty() {
                fg(PINK)
            } else {
                fg(VIOLET)
            },
        );
        if !rows.is_empty() {
            let counter = format!("{:5} / {}", self.index + 1, rows.len());
            cell_put(buf, area, left + w - 14, top + h - 4, &counter, fg(MUTED));
        }
        if h >= 3 {
            let line = "─".repeat((w - 2).max(0) as usize);
            cell_put(buf, area, left + 1, top + h - 3, &line, fg(VIOLET));
        }

        if self.form.is_some() {
            self.draw_form(buf, area);
            return;
        }
        if let Some(Confirm::Delete(id)) = &self.confirm {
            let text = self
                .items()
                .iter()
                .find(|item| item_id(item) == id.as_str())
                .map(item_text)
                .unwrap_or("");
            let prompt = format!("Видалити  ·  {}", text);
            cell_put(
                buf,
                area,
                left + 2,
                top + h - 2,
                &fit(&prompt, (w - 4).max(0)),
                bold(TEXT),
            );
            draw_keys(buf, area, left + 2, top + h - 1, "Y видалити|Esc скасувати");
            return;
        }
        let mut first_keys = "N додати|E змінити|P пріоритет|D видалити".to_string();
        if self.page != 4 {
            first_keys.push_str("|Space стан|M перенести");
        }
        draw_keys(buf, area, left + 2, top + h - 2, &first_keys);
        draw_keys(
            buf,
            area,
            left + 2,
            top + h - 1,
            "←→ вкладки|↑↓ вибір|I ідея|K пам’ять|B асистент|Esc назад",
        );
    }

    fn draw_form(&mut self, buf: &mut Buffer, area: Rect) {
        let Some(form) = self.form.clone() else {
            return;
        };
        let w = area.width as i32;
        let h = area.height as i32;
        let left = area.left() as i32;
        let top = area.top() as i32;
        let y0 = top + h - 3;
        clear_rect(buf, area, left, y0, w, 3, Style::default().fg(TEXT).bg(BG));
        let mut label = format!(
            "{}   /   {}",
            if form.ident.is_some() {
                "Змінити"
            } else {
                "Додати"
            },
            SECTIONS.get(form.target).copied().unwrap_or("")
        );
        if let Some(link) = &form.link {
            label.push_str(&format!("   ↳   {}", link.title));
        }
        cell_put(
            buf,
            area,
            left + 2,
            y0,
            &fit(&label, (w - 4).max(0)),
            bold(VIOLET),
        );
        let hint = if form.target == 4 {
            "На чому зупинились?"
        } else {
            "Напиши тут…"
        };
        draw_field(buf, area, (left, y0 + 1, w), &self.buffer, self.pos, hint);
        if !self.error.is_empty() {
            cell_put(
                buf,
                area,
                left + 2,
                y0 + 2,
                &fit(&self.error, (w - 4).max(0)),
                fg(PINK),
            );
        } else {
            draw_keys(buf, area, left + 2, y0 + 2, "Enter зберегти|Esc назад");
            if w >= 10 {
                let counter = format!("{:3}/500", self.buffer.chars().count());
                cell_put(buf, area, left + w - 10, y0 + 2, &counter, fg(MUTED));
            }
        }
    }

    fn draw_chat(&mut self, buf: &mut Buffer, area: Rect, t: f64) {
        let w = area.width as i32;
        let h = area.height as i32;
        let left = area.left() as i32;
        let top = area.top() as i32;

        clear_rect(
            buf,
            area,
            left,
            top,
            w,
            1,
            Style::default().fg(TEXT).bg(BG_HEADER),
        );
        cell_put(buf, area, left + 1, top, "╱╱ ccx", bold(PINK));
        cell_put(buf, area, left + 10, top, "АСИСТЕНТ", bold(TEXT));
        let info = "DeepSeek V4.1 Flash   ·   OpenCode Go";
        let info_width = display_width(info) as i32;
        cell_put(buf, area, left + w - info_width - 2, top, info, fg(VIOLET));
        if h >= 2 {
            let line = "─".repeat((w - 2).max(0) as usize);
            cell_put(buf, area, left + 1, top + 1, &line, fg(VIOLET));
        }

        let mut relative_x = 2;
        if w >= 104 && h >= 19 {
            relative_x = ((w as f64) * 0.35).round() as i32 + 2;
            let separator = left + relative_x - 2;
            for y in top + 3..top + h - 1 {
                cell_put(buf, area, separator, y, "│", fg(VIOLET));
            }
            self.draw_digest(buf, area, separator);
        }
        let x = left + relative_x;
        let width = w - relative_x - 2;
        if width <= 0 {
            return;
        }
        let measure = width.clamp(1, 58) as usize;

        let history = self.history().to_vec();
        let mut lines: Vec<(String, LineStyle)> = Vec::new();
        let mut answer_start: Option<usize> = None;
        for item in &history {
            let at = item.get("at").map(value_f64).unwrap_or(0.0);
            let question = item.get("q").and_then(Value::as_str).unwrap_or("");
            let answer = item.get("a").and_then(Value::as_str).unwrap_or("");
            let local = item.get("local").and_then(Value::as_bool).unwrap_or(false);
            let catalog = item
                .get("catalog")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let source = item.get("source").and_then(Value::as_str).unwrap_or("");
            lines.push((
                format!("ТИ    {}", fmt_ts(at, "%d.%m   %H:%M")),
                LineStyle::Pink,
            ));
            lines.extend(
                wrap(question, measure)
                    .into_iter()
                    .map(|line| (line, LineStyle::Fore)),
            );
            lines.push((String::new(), LineStyle::Muted));
            let mut header = if local {
                "CCX   +   DEEPSEEK".to_string()
            } else {
                "DEEPSEEK".to_string()
            };
            if catalog {
                header = "CCX".to_string();
            }
            if !source.is_empty() && source != "Каталог CCX" {
                header.push_str("   ·   ");
                header.push_str(source);
            }
            let astart = lines.len();
            lines.push((header, LineStyle::Accent));
            lines.extend(answer_rows(answer, local, measure));
            lines.push((String::new(), LineStyle::Muted));
            answer_start = Some(astart);
        }

        let waiting_lines: Option<Vec<(String, LineStyle)>> =
            self.waiting.as_ref().map(|pending| {
                let mut out = Vec::new();
                for line in wrap(&format!("❯  {}", pending.question), measure) {
                    out.push((line, LineStyle::Fore));
                }
                let progress = pending
                    .progress
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                let text = if progress.is_empty() {
                    "DeepSeek відповідає…".to_string()
                } else {
                    progress
                };
                let index = ((t * 10.0).floor() as i64).rem_euclid(SPINNER.len() as i64) as usize;
                out.push((format!("{}  {}", SPINNER[index], text), LineStyle::Accent));
                out
            });
        let has_waiting = waiting_lines.is_some();
        if let Some(extra) = waiting_lines {
            lines.extend(extra);
        }

        if lines.is_empty() && !has_waiting {
            let mut y = top + 3 + ((h - 14).max(0) / 3);
            if x == left + 2 && h >= 18 {
                for (n, entry) in self.snapshot().lines().enumerate() {
                    cell_put(
                        buf,
                        area,
                        x,
                        top + 3 + n as i32,
                        &fit(entry, measure as i32),
                        fg(TEXT),
                    );
                }
                y = top + 8;
            }
            cell_put(buf, area, x, y, "З чого продовжити?", bold(TEXT));
            cell_put(
                buf,
                area,
                x,
                y + 2,
                "Enter   Надіслати повідомлення",
                fg(VIOLET),
            );
            cell_put(buf, area, x, y + 3, "Tab     Вибрати контекст", fg(PINK));
            cell_put(
                buf,
                area,
                x,
                y + 4,
                &fit("«На чому зупинились?» — про вибраний чат.", measure as i32),
                fg(MUTED),
            );
        }

        let visible = (h - 7).max(0) as usize;
        if self.jump_answer && !history.is_empty() && !has_waiting {
            if let Some(start) = answer_start {
                let target = lines.len() as i64 - (h as i64 - 7) - start as i64;
                self.scroll = target.max(0) as usize;
            }
            self.jump_answer = false;
        }
        let limit = lines.len().saturating_sub(visible);
        if self.scroll > limit {
            self.scroll = limit;
        }
        let first = limit - self.scroll;
        for j in 0..visible {
            let Some((text, style)) = lines.get(first + j) else {
                break;
            };
            let y = top + 3 + j as i32;
            if *style == LineStyle::Label {
                if let Some((name, _)) = text.split_once(" · ") {
                    cell_put(buf, area, x, y, text, fg(TEXT));
                    cell_put(buf, area, x, y, name, bold(label_color(name)));
                } else {
                    cell_put(buf, area, x, y, text, fg(TEXT));
                }
            } else {
                let shown = fit(text, width);
                cell_put(buf, area, x, y, &shown, line_style(*style));
            }
        }
        if limit > 0 && visible > 0 && width >= 16 {
            let last = first + visible.min(lines.len() - first);
            let counter = format!("{}–{} / {}", first + 1, last, lines.len());
            cell_put(buf, area, x + width - 16, top + 2, &counter, fg(MUTED));
        }

        if matches!(self.confirm, Some(Confirm::History)) {
            cell_put(
                buf,
                area,
                x,
                top + h - 3,
                "Стерти локальну історію асистента?",
                bold(TEXT),
            );
            draw_keys(buf, area, x, top + h - 1, "Y стерти|Esc скасувати");
            return;
        }
        if !self.error.is_empty() || !self.notice.is_empty() {
            let message = if !self.error.is_empty() {
                &self.error
            } else {
                &self.notice
            };
            cell_put(buf, area, x, top + h - 4, &fit(message, width), fg(PINK));
        }
        if has_waiting {
            draw_keys(buf, area, x, top + h - 1, "Ctrl+X зупинити|Esc до чатів");
            return;
        }
        let label = match self.context {
            Context::Reports => "Tab   Звіти   ·   Локально".to_owned(),
            Context::MessageOnly => format!("Tab   {}", MESSAGE_MODE),
            Context::Agent => format!("Tab   {}  ·  Пошук на ПК  ·  Маскування", AGENT_MODE),
        };
        cell_put(buf, area, x, top + h - 3, &fit(&label, width), bold(VIOLET));
        let hint = match self.context {
            Context::Reports => "Покажи останні 20 чатів",
            Context::MessageOnly => "Твоє повідомлення",
            Context::Agent => "Твоє питання або Enter для зведення",
        };
        draw_field(
            buf,
            area,
            (x, top + h - 2, width),
            &self.question,
            self.cursor,
            hint,
        );
        draw_keys(
            buf,
            area,
            x,
            top + h - 1,
            "Enter надіслати|Esc назад|↑↓ історія|Ctrl+K очистити",
        );
    }

    fn draw_digest(&self, buf: &mut Buffer, area: Rect, separator: i32) {
        let left = area.left() as i32;
        let top = area.top() as i32;
        let h = area.height as i32;
        let width = separator - left;
        let (today, done) = self.today();
        let today_date = Local::now().date_naive();
        let active: Vec<String> = self
            .chats
            .iter()
            .filter(|chat| chat.busy)
            .map(|chat| chat.title.clone())
            .collect();
        let recent: Vec<String> = self
            .chats
            .iter()
            .filter(|chat| {
                !chat.busy
                    && day_difference(today_date, chat.updated)
                        .map(|days| days == 0 || days == 1)
                        .unwrap_or(false)
            })
            .map(|chat| chat.title.clone())
            .collect();
        let mut working = active;
        working.extend(
            today
                .iter()
                .filter(|row| item_state(row) != 0)
                .map(|row| item_text(row).to_string()),
        );
        let finished: Vec<String> = done.iter().map(|row| item_text(row).to_string()).collect();
        let mut later: Vec<String> = today
            .iter()
            .filter(|row| item_state(row) == 0)
            .map(|row| item_text(row).to_string())
            .collect();
        later.extend(self.section(2).iter().map(|row| item_text(row).to_string()));
        let memory: Vec<String> = self
            .section(4)
            .iter()
            .map(|row| item_text(row).to_string())
            .collect();
        let groups = [
            ("У РОБОТІ", "▶", working),
            ("ОНОВЛЕНО ЗА ДВА ДНІ", "·", recent),
            ("ГОТОВО СЬОГОДНІ", "✓", finished),
            ("ДАЛІ", "□", later),
            ("ПАМ’ЯТЬ", "↳", memory),
        ];
        let per_group = (((h - 3) / 5) - 2).clamp(1, 5) as usize;
        let mut y = top + 3;
        for (label, symbol, values) in groups {
            if y >= top + h - 3 {
                break;
            }
            let values = if values.is_empty() {
                vec!["—".to_string()]
            } else {
                values
            };
            cell_put(buf, area, left + 2, y, label, bold(VIOLET));
            let count = if values.len() == 1 && values[0] == "—" {
                0
            } else {
                values.len()
            };
            cell_put(
                buf,
                area,
                left + width - 5,
                y,
                &count.to_string(),
                fg(MUTED),
            );
            y += 1;
            for value in values.iter().take(per_group) {
                let empty = value == "—";
                cell_put(
                    buf,
                    area,
                    left + 2,
                    y,
                    symbol,
                    if empty { fg(MUTED) } else { bold(PINK) },
                );
                cell_put(
                    buf,
                    area,
                    left + 5,
                    y,
                    &fit(value, (width - 7).max(0)),
                    fg(TEXT),
                );
                y += 1;
            }
            y += 1;
        }
        cell_put(
            buf,
            area,
            left + 2,
            top + h - 1,
            "Лише на цьому пристрої",
            fg(MUTED),
        );
    }
}

fn decode_key(k: &KeyEvent) -> Key {
    match k.code {
        KeyCode::Esc => Key::Esc,
        KeyCode::Enter => Key::Enter,
        KeyCode::Tab | KeyCode::BackTab => Key::Tab,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Delete => Key::Delete,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::PageUp => Key::PgUp,
        KeyCode::PageDown => Key::PgDn,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::Char(c) => {
            if k.modifiers.contains(KeyModifiers::CONTROL) {
                match c.to_ascii_lowercase() {
                    'k' => Key::CtrlK,
                    'x' => Key::CtrlX,
                    _ => Key::Other,
                }
            } else if k.modifiers.contains(KeyModifiers::ALT) {
                Key::Other
            } else if c == ' ' || !c.is_control() {
                Key::Text(c)
            } else {
                Key::Other
            }
        }
        _ => Key::Other,
    }
}

fn keyname(c: char) -> String {
    let lower: String = c.to_lowercase().collect();
    let mut chars = lower.chars();
    if let (Some(ch), None) = (chars.next(), chars.next()) {
        let mapped = match ch {
            'о' => 'j',
            'ш' => 'i',
            'и' => 'b',
            'л' => 'k',
            'т' => 'n',
            'у' => 'e',
            'ь' => 'm',
            'з' => 'p',
            'в' => 'd',
            'н' => 'y',
            'г' => 'u',
            'й' => 'q',
            other => other,
        };
        mapped.to_string()
    } else {
        lower
    }
}

fn now_epoch() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

fn byte_index(value: &str, char_index: usize) -> usize {
    value
        .char_indices()
        .nth(char_index)
        .map(|(index, _)| index)
        .unwrap_or(value.len())
}

fn clean_input(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch == '\n' || ch == '\r' || ch == '\t' {
            out.push(' ');
        } else if ch.is_control()
            || matches!(
                ch,
                '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{200E}' | '\u{200F}' | '\u{FEFF}'
            )
        {
            continue;
        } else {
            out.push(ch);
        }
    }
    out
}

fn insert_sanitized(value: &mut String, position: &mut usize, raw: &str) {
    let cleaned = clean_input(raw);
    let length = value.chars().count();
    if *position > length {
        *position = length;
    }
    let room = 500usize.saturating_sub(length);
    let text: String = cleaned.chars().take(room).collect();
    if text.is_empty() {
        return;
    }
    let byte = byte_index(value, *position);
    value.insert_str(byte, &text);
    *position += text.chars().count();
}

fn edit_field(value: &mut String, position: &mut usize, key: Key) {
    let length = value.chars().count();
    if *position > length {
        *position = length;
    }
    match key {
        Key::Left => {
            *position = position.saturating_sub(1);
        }
        Key::Right => {
            *position = (*position + 1).min(length);
        }
        Key::Home => {
            *position = 0;
        }
        Key::End => {
            *position = length;
        }
        Key::Backspace => {
            if *position > 0 {
                let start = byte_index(value, *position - 1);
                let end = byte_index(value, *position);
                value.replace_range(start..end, "");
                *position -= 1;
            }
        }
        Key::Delete => {
            if *position < length {
                let start = byte_index(value, *position);
                let end = byte_index(value, *position + 1);
                value.replace_range(start..end, "");
            }
        }
        Key::Text(c) => insert_sanitized(value, position, &c.to_string()),
        _ => {}
    }
}

fn item_id(item: &Value) -> &str {
    item.get("id").and_then(Value::as_str).unwrap_or("")
}

fn item_text(item: &Value) -> &str {
    item.get("text").and_then(Value::as_str).unwrap_or("")
}

fn item_state(item: &Value) -> i64 {
    item.get("state").and_then(Value::as_i64).unwrap_or(0)
}

fn item_section(item: &Value) -> usize {
    item.get("section")
        .and_then(Value::as_i64)
        .map(|value| value.max(0) as usize)
        .unwrap_or(0)
}

fn item_priority(item: &Value) -> bool {
    item.get("priority")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn value_f64(value: &Value) -> f64 {
    value
        .as_f64()
        .or_else(|| value.as_i64().map(|number| number as f64))
        .or_else(|| value.as_u64().map(|number| number as f64))
        .unwrap_or(0.0)
}

fn item_at(item: &Value) -> f64 {
    item.get("at").map(value_f64).unwrap_or(0.0)
}

fn item_effective_section(item: &Value) -> usize {
    if item_state(item) == 2 {
        3
    } else {
        item_section(item)
    }
}

fn set_field(item: &mut Value, key: &str, value: Value) {
    if let Some(object) = item.as_object_mut() {
        object.insert(key.to_string(), value);
    }
}

fn link_title(item: &Value) -> Option<&str> {
    item.get("link")
        .and_then(|link| link.get("title"))
        .and_then(Value::as_str)
}

fn local_datetime(timestamp: f64) -> Option<DateTime<Local>> {
    if !timestamp.is_finite() {
        return None;
    }
    let floor = timestamp.floor();
    let mut seconds = floor as i64;
    let mut nanos = ((timestamp - floor) * 1_000_000_000.0).round() as u32;
    if nanos >= 1_000_000_000 {
        seconds += 1;
        nanos = 0;
    }
    DateTime::<Utc>::from_timestamp(seconds, nanos).map(|moment| moment.with_timezone(&Local))
}

fn fmt_ts(timestamp: f64, format: &str) -> String {
    local_datetime(timestamp)
        .map(|moment| moment.format(format).to_string())
        .unwrap_or_default()
}

fn day_difference(today: NaiveDate, timestamp: i64) -> Option<i64> {
    DateTime::<Utc>::from_timestamp(timestamp, 0)
        .map(|moment| moment.with_timezone(&Local).date_naive())
        .map(|day| today.signed_duration_since(day).num_days())
}

fn append_history(data: &mut Value, entry: Value) {
    if !data.is_object() {
        *data = json!({"items": [], "history": []});
    }
    let Some(object) = data.as_object_mut() else {
        return;
    };
    let history = object
        .entry("history".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    if !history.is_array() {
        *history = Value::Array(Vec::new());
    }
    let Some(history) = history.as_array_mut() else {
        return;
    };
    if let Some(last) = history.last_mut()
        && let Some(view) = last.get_mut("view").and_then(Value::as_object_mut)
    {
        view.remove("order");
    }
    history.push(entry);
    let length = history.len();
    if length > 40 {
        history.drain(0..length - 40);
    }
}

fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn fit(text: &str, width: i32) -> String {
    if width <= 0 {
        return String::new();
    }
    let max = width as usize;
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    if max == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let size = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + size > max - 1 {
            break;
        }
        out.push(ch);
        used += size;
    }
    out.push('…');
    out
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return vec![String::new()];
    }
    let mut rows = Vec::new();
    for line in text.split('\n') {
        let mut part = String::new();
        let mut used = 0usize;
        for ch in line.chars() {
            let size = UnicodeWidthChar::width(ch).unwrap_or(0);
            if used + size > width {
                let cut = part.rfind(' ').map(|index| index + 1).unwrap_or(part.len());
                let rest = part[cut..].to_string();
                rows.push(part[..cut].to_string());
                part = rest;
                used = UnicodeWidthStr::width(part.as_str());
            }
            part.push(ch);
            used += size;
        }
        rows.push(part);
    }
    rows
}

fn label_split(line: &str) -> Option<(&'static str, &str)> {
    for name in LABELS {
        if let Some(rest) = line.strip_prefix(name) {
            let rest = rest.trim_start_matches(char::is_whitespace);
            let mut chars = rest.chars();
            let Some(first) = chars.next() else {
                continue;
            };
            if !matches!(first, '·' | ':' | '—') {
                continue;
            }
            let after = &rest[first.len_utf8()..];
            if !after.starts_with(char::is_whitespace) {
                continue;
            }
            return Some((name, after.trim_start_matches(char::is_whitespace)));
        }
    }
    None
}

fn label_color(name: &str) -> Color {
    match name {
        "Помилка" | "Далі" | "Наступний крок" => PINK,
        "Відповіли"
        | "Дороблено"
        | "Працюють"
        | "Зміна"
        | "Зараз"
        | "Активний чат"
        | "Активні чати"
        | "Готово"
        | "Готово сьогодні" => VIOLET,
        "Перервано" | "У роботі" | "У плані" | "План" | "Нотатка" => {
            PINK
        }
        _ => VIOLET,
    }
}

fn answer_rows(answer: &str, local: bool, width: usize) -> Vec<(String, LineStyle)> {
    let mut answer = answer.to_string();
    if local && let Some((summary, tip)) = answer.split_once("\n\nDeepSeek  ·  ") {
        let adjusted = if label_split(tip).is_some() {
            tip.to_string()
        } else {
            format!("Далі · {}", tip)
        };
        answer = format!("{}\n\n{}", summary, adjusted);
    }
    let mut rows: Vec<(String, LineStyle)> = Vec::new();
    let mut separate = false;
    let mut code = false;
    for line in answer.lines() {
        if line.trim().is_empty() {
            separate = true;
            continue;
        }
        let tag = if code { None } else { label_split(line) };
        if !rows.is_empty() && (separate || tag.is_some() || (!code && local)) {
            rows.push((String::new(), LineStyle::Muted));
        }
        separate = false;
        if let Some((name, value)) = tag {
            let indent = name.chars().count() + 3;
            let body = wrap(value, width.saturating_sub(indent));
            let first = body.first().cloned().unwrap_or_default();
            rows.push((format!("{} · {}", name, first), LineStyle::Label));
            for part in body.iter().skip(1) {
                rows.push((format!("{}{}", " ".repeat(indent), part), LineStyle::Text));
            }
        } else {
            for part in wrap(line, width) {
                rows.push((part, LineStyle::Text));
            }
        }
        if line.trim_start().starts_with("```") {
            code = !code;
        }
    }
    rows
}

fn line_style(style: LineStyle) -> Style {
    match style {
        LineStyle::Pink => bold(PINK),
        LineStyle::Fore => fg(TEXT),
        LineStyle::Muted => fg(MUTED),
        LineStyle::Accent => bold(VIOLET),
        LineStyle::Text | LineStyle::Label => fg(TEXT),
    }
}

fn fg(color: Color) -> Style {
    Style::default().fg(color)
}

fn bold(color: Color) -> Style {
    Style::default().fg(color).add_modifier(Modifier::BOLD)
}

fn state_color(state: i64) -> Color {
    match state {
        0 => VIOLET,
        1 => PINK,
        2 => DONE,
        _ => TEXT,
    }
}

fn clear_rect(buf: &mut Buffer, area: Rect, x: i32, y: i32, width: i32, height: i32, style: Style) {
    let left = area.left() as i32;
    let top = area.top() as i32;
    let right = area.right() as i32;
    let bottom = area.bottom() as i32;
    for row in y..y.saturating_add(height.max(0)) {
        if row < top || row >= bottom {
            continue;
        }
        for column in x..x.saturating_add(width.max(0)) {
            if column < left || column >= right {
                continue;
            }
            let cell = &mut buf[(column as u16, row as u16)];
            cell.set_symbol(" ");
            cell.set_style(style);
        }
    }
}

fn cell_put(buf: &mut Buffer, area: Rect, x: i32, y: i32, text: &str, style: Style) {
    let left = area.left() as i32;
    let top = area.top() as i32;
    let right = area.right() as i32;
    let bottom = area.bottom() as i32;
    if y < top || y >= bottom {
        return;
    }
    let mut column = x;
    for ch in text.chars() {
        let width = UnicodeWidthChar::width(ch).unwrap_or(0) as i32;
        if width == 0 {
            continue;
        }
        if column < left {
            column += width;
            continue;
        }
        if column + width > right {
            break;
        }
        let cell = &mut buf[(column as u16, y as u16)];
        cell.set_char(ch);
        cell.set_style(style);
        for offset in 1..width {
            if column + offset < right {
                let next = &mut buf[((column + offset) as u16, y as u16)];
                next.set_symbol(" ");
                next.set_style(style);
            }
        }
        column += width;
    }
}

fn draw_keys(buf: &mut Buffer, area: Rect, x: i32, y: i32, text: &str) {
    let right = area.right() as i32;
    let mut column = x;
    for entry in text.split('|') {
        let (key, description) = match entry.split_once(' ') {
            Some((key, description)) => (key, description),
            None => (entry, ""),
        };
        let entry_width = display_width(entry) as i32;
        if column + entry_width > right {
            break;
        }
        cell_put(buf, area, column, y, key, bold(PINK));
        if !description.is_empty() {
            cell_put(
                buf,
                area,
                column + display_width(key) as i32 + 1,
                y,
                description,
                fg(VIOLET),
            );
        }
        column += entry_width + 2;
    }
}

fn draw_field(
    buf: &mut Buffer,
    area: Rect,
    (x, y, width): (i32, i32, i32),
    value: &str,
    cursor: usize,
    hint: &str,
) {
    if width <= 0 {
        return;
    }
    clear_rect(
        buf,
        area,
        x,
        y,
        width,
        1,
        Style::default().fg(TEXT).bg(BG_FIELD),
    );
    if width > 1 {
        cell_put(buf, area, x + 1, y, "❯", bold(PINK));
    }
    if value.is_empty() {
        if width > 6 {
            cell_put(buf, area, x + 5, y, &fit(hint, width - 6), fg(MUTED));
        }
        if width > 3 {
            cell_put(buf, area, x + 3, y, "▏", fg(TEXT));
        }
        return;
    }
    let chars: Vec<char> = value.chars().collect();
    let cursor = cursor.min(chars.len());
    let before: String = chars[..cursor].iter().collect();
    let after: String = chars[cursor..].iter().collect();
    let max_used = (width - 6).max(0) as usize;
    let mut start = 0usize;
    let mut used = UnicodeWidthStr::width(before.as_str());
    while used > max_used && start < cursor {
        let size = UnicodeWidthChar::width(chars[start]).unwrap_or(0);
        used = used.saturating_sub(size);
        start += 1;
    }
    if start > 0 {
        cell_put(buf, area, x + 1, y, "‹", fg(MUTED));
    }
    let visible_before: String = chars[start..cursor].iter().collect();
    let cursor_text = format!("{}▏", visible_before);
    cell_put(buf, area, x + 3, y, &cursor_text, fg(TEXT));
    let after_x = x + 4 + used as i32;
    let fit_width = width - used as i32 - 5;
    cell_put(buf, area, after_x, y, &fit(&after, fit_width), fg(TEXT));
}
