use super::*;
use crate::art::{BASE, CYAN, LOW, MUTED as SUB, PURPLE, ROSE};
use crate::space::{DIM, INK, Pad, ease, len, mix, window};

fn safe_line(p: &mut Pad<'_>, x: u16, y: u16, width: u16, c: Color) {
    if y >= p.h || x >= p.w {
        return;
    }
    let width = width.min(p.w.saturating_sub(x));
    if width > 0 {
        p.line(x, y, width, c);
    }
}

fn safe_highlight(p: &mut Pad<'_>, x: u16, y: u16, width: u16, c: Color) {
    if y >= p.h || x >= p.w {
        return;
    }
    let width = width.min(p.w.saturating_sub(x));
    if width > 0 {
        p.highlight(x, y, width, c);
    }
}

fn draw_key_row(p: &mut Pad<'_>, mut x: u16, y: u16, width: u16, keys: &[(&str, &str)]) {
    if y >= p.h || width == 0 {
        return;
    }
    let end = x.saturating_add(width).min(p.w);
    for (key, label) in keys {
        let kw = len(key);
        let lw = len(label);
        let need = kw.saturating_add(if lw > 0 { lw + 1 } else { 0 });
        if x.saturating_add(need) > end {
            break;
        }
        p.bold(x, y, key, ROSE);
        x = x.saturating_add(kw);
        if lw > 0 {
            x = x.saturating_add(1);
            p.text(x, y, label, SUB);
            x = x.saturating_add(lw);
        }
        x = x.saturating_add(2);
    }
}

fn draw_group_tabs(
    p: &mut Pad<'_>,
    groups: &[Vec<Value>],
    active: usize,
    y: u16,
    x: u16,
    width: u16,
) {
    if y >= p.h || width == 0 {
        return;
    }
    let end = x.saturating_add(width).min(p.w);
    let mut cx = x;
    for (n, group) in groups.iter().enumerate().take(5) {
        let seg = format!(" {}  {} ", SECTIONS[n], group.len());
        let sw = len(&seg);
        if cx.saturating_add(sw) > end {
            break;
        }
        if n == active {
            p.write(cx, y, sw, &seg, Style::new().fg(BASE).bg(ROSE));
        } else {
            p.write(cx, y, sw, &seg, Style::new().fg(PURPLE));
        }
        cx = cx.saturating_add(sw);
    }
}

impl Planner {
    pub(crate) fn leave_view(&mut self) {
        if self.mode.is_some() {
            self.close()
        }
    }
    pub(crate) fn destination(&self) -> usize {
        if self.mode == Some(Mode::Chat) { 2 } else { 1 }
    }
    pub(crate) fn can_navigate(&self, ctrl: bool) -> bool {
        self.confirm.is_none() && self.form.is_none() && (ctrl || self.mode == Some(Mode::Plan))
    }
    pub(crate) fn pending_today(&self) -> usize {
        self.items()
            .iter()
            .filter(|i| item_effective_section(i) == 0)
            .count()
    }
    pub(crate) fn draw_orbit(&mut self, f: &mut Frame<'_>, t: f64, busy: usize) {
        let area = f.area();
        let mut p = Pad::new(f.buffer_mut());
        p.clear(area);
        let chat = self.mode == Some(Mode::Chat);
        if p.w < 2 || p.h < 2 {
            return;
        }
        p.head(
            if chat {
                "Асистент"
            } else {
                "Планер"
            },
            t,
            busy,
        );
        if p.w < 88 && p.h > 2 {
            let info = if chat {
                format!("Асистент · {}", Local::now().format("%d.%m.%Y"))
            } else {
                format!("Горизонт 7 дн · {}", Local::now().format("%d.%m.%Y"))
            };
            p.clip(20, 2, p.w.saturating_sub(22), &info, SUB);
        }
        if chat {
            self.draw_orbit_chat(&mut p, t, area);
            return;
        }

        let row = self.current();
        let groups: Vec<Vec<Value>> = (0..5).map(|n| self.section(n)).collect();
        let today = &groups[0];
        let current = if self.page == 0 { self.index } else { 0 };
        let cap = if p.w < 84 { 2 } else { 3 };
        let slots = today.len().clamp(1, cap) as u16;
        let first = window(current, today.len(), slots as usize);
        let slot_w = (p.w.saturating_sub(4) / slots.max(1)).max(1);
        let focus = if self.page == 0 && !today.is_empty() {
            2. * (current.saturating_sub(first) as f64 + 0.5) / slots as f64 - 1.
        } else {
            0.
        };
        if self.sun_target != focus {
            self.sun_start = self.sun_target;
            self.sun_target = focus;
            self.sun_time = t;
        }
        let at = if t == self.sun_time && self.last_frame == t {
            1.
        } else {
            ease((t - self.sun_time) / 0.48)
        };
        self.last_frame = t;
        let turn = self.sun_start + (focus - self.sun_start) * at;

        let compact = p.w < 84 || p.h < 22;
        let medium = !compact && p.w < 140;
        if compact {
            self.draw_plan_compact(&mut p, &groups, &row, first, slot_w, slots);
        } else if medium {
            self.draw_plan_medium(&mut p, t, &groups, &row, first, slot_w, slots, turn);
        } else {
            self.draw_plan_wide(&mut p, t, &groups, &row, first, slot_w, slots, turn);
        }

        if self.form.is_some() {
            self.draw_form(&mut *p.b, area);
            return;
        }
        if let Some(Confirm::Delete(id)) = &self.confirm {
            let text = self
                .items()
                .iter()
                .find(|r| item_id(r) == id.as_str())
                .map(item_text)
                .unwrap_or("");
            let msg = format!("Видалити  ·  {text}");
            let prompt_y = p.h.saturating_sub(2);
            let keys_y = p.h.saturating_sub(1);
            if prompt_y < p.h {
                p.clip(3, prompt_y, p.w.saturating_sub(6), &msg, ROSE);
            }
            if keys_y < p.h {
                p.bold(3, keys_y, "Y  видалити    Esc  скасувати", INK);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_today_slots(
        &self,
        p: &mut Pad<'_>,
        today: &[Value],
        first: usize,
        slot_w: u16,
        slots: u16,
        x0: u16,
        y_label: u16,
        y_text: u16,
        y_status: u16,
    ) {
        if today.is_empty() {
            return;
        }
        for (j, r) in today.iter().skip(first).take(slots as usize).enumerate() {
            let idx = first + j;
            let selected = self.page == 0 && idx == self.index;
            let x = x0
                .saturating_add((j as u16).saturating_mul(slot_w))
                .saturating_add(slot_w / 2);
            let c = if selected { ROSE } else { PURPLE };
            // Planner 'at' is the update time, not a scheduled deadline.
            let label = format!(
                " {} ↻{} ",
                if item_priority(r) { "!" } else { "·" },
                fmt_ts(item_at(r), "%H:%M")
            );
            if selected {
                let lw = slot_w.saturating_sub(4).clamp(1, 27);
                safe_line(p, x.saturating_sub(lw / 2), y_label, lw, c);
                p.tag(x, y_label, &label, c);
            } else {
                p.mid(x, y_label, &label, c);
            }
            let text = fit(item_text(r), slot_w.saturating_sub(4) as i32);
            p.mid(x, y_text, &text, if selected { ROSE } else { TEXT });
            let state = item_state(r).clamp(0, 2) as usize;
            let status = format!(
                "{}  {}",
                SYMBOL.get(state).copied().unwrap_or("·"),
                STATUS.get(state).copied().unwrap_or("")
            );
            p.mid(x, y_status, &status, if selected { INK } else { SUB });
        }
    }

    fn draw_plan_detail(&self, p: &mut Pad<'_>, groups: &[Vec<Value>], row: &Option<Value>) {
        let w = p.w;
        let h = p.h;
        let detail_y = h.saturating_sub(7);
        if detail_y >= h {
            return;
        }
        if let Some(r) = row {
            let stamp = format!("↻ {}", fmt_ts(item_at(r), "%d.%m  %H:%M"));
            p.clip(3, detail_y, 16, &stamp, ROSE);
            if w > 20 {
                p.clip(19, detail_y, w.saturating_sub(24), item_text(r), INK);
            }
            if let Some(title) = link_title(r)
                && detail_y.saturating_add(1) < h
            {
                p.clip(
                    3,
                    detail_y.saturating_add(1),
                    w.saturating_sub(9),
                    &format!("↗  {title}"),
                    CYAN,
                );
            }
        }
        let hint_y = detail_y.saturating_add(2);
        if hint_y < h {
            if !self.error.is_empty() {
                p.clip(3, hint_y, w.saturating_sub(24), &self.error, ROSE);
            } else if !self.notice.is_empty() {
                p.clip(3, hint_y, w.saturating_sub(24), &self.notice, CYAN);
            } else {
                p.clip(
                    3,
                    hint_y,
                    w.saturating_sub(24),
                    "Час на шкалі — останнє оновлення справи",
                    SUB,
                );
            }
        }
        if let Some(group) = groups.get(self.page)
            && !group.is_empty()
            && hint_y < h
        {
            p.right(
                w.saturating_sub(3),
                hint_y,
                &format!("{} / {}", self.index + 1, group.len()),
                PURPLE,
            );
        }
    }

    fn draw_plan_compact(
        &mut self,
        p: &mut Pad<'_>,
        groups: &[Vec<Value>],
        row: &Option<Value>,
        first: usize,
        slot_w: u16,
        slots: u16,
    ) {
        let w = p.w;
        let h = p.h;
        let today = &groups[0];
        let date = Local::now().format("%d.%m").to_string();
        let done = groups[3]
            .iter()
            .filter(|r| {
                local_datetime(item_at(r))
                    .is_some_and(|a| a.date_naive() == Local::now().date_naive())
            })
            .count();
        let header_y = 4u16;
        if header_y < h {
            safe_line(p, 2, header_y, w.saturating_sub(4), LOW);
            let title = format!(
                " Сьогодні {}  ·  Горизонт 7 дн  ·  {}  ·  Готово {} ",
                today.len(),
                date,
                done
            );
            p.write(
                3,
                header_y,
                w.saturating_sub(6),
                &fit(&title, w.saturating_sub(8) as i32),
                Style::new().fg(INK).bg(BASE),
            );
        }
        let y_line = 5u16;
        let y_label = 5u16;
        let y_text = 6u16;
        let y_status = 7u16;
        if y_line < h {
            safe_line(p, 3, y_line, w.saturating_sub(6), LOW);
        }
        self.draw_today_slots(p, today, first, slot_w, slots, 2, y_label, y_text, y_status);
        if today.is_empty() && y_text < h {
            p.mid(
                w / 2,
                y_text,
                "День вільний  ·  N додати справу",
                if self.page == 0 { ROSE } else { SUB },
            );
        }
        let tabs_y = 8u16;
        if tabs_y < h {
            draw_group_tabs(p, groups, self.page, tabs_y, 2, w.saturating_sub(4));
        }
        let list_y = 9u16;
        let detail_y = 10u16;
        if self.page == 0 {
            if list_y < h
                && let Some(r) = row
            {
                let text = format!("▸ {}", item_text(r));
                p.clip(
                    3,
                    list_y,
                    w.saturating_sub(6),
                    &fit(&text, w.saturating_sub(8) as i32),
                    INK,
                );
            }
            if detail_y < h
                && let Some(r) = row
            {
                let state = item_state(r).clamp(0, 2) as usize;
                let mut info = format!(
                    "Оновлено {} · {} · {}",
                    fmt_ts(item_at(r), "%d.%m %H:%M"),
                    STATUS.get(state).copied().unwrap_or(""),
                    if item_priority(r) {
                        "пріоритет"
                    } else {
                        "звичайна"
                    }
                );
                if let Some(title) = link_title(r) {
                    info.push_str(&format!(" · ↗ {title}"));
                }
                p.clip(
                    3,
                    detail_y,
                    w.saturating_sub(6),
                    &fit(&info, w.saturating_sub(8) as i32),
                    SUB,
                );
            }
        } else {
            let group = &groups[self.page.min(4)];
            if list_y < h {
                if group.is_empty() {
                    p.text(3, list_y, "—", DIM);
                } else {
                    let visible = 2usize;
                    let start = window(self.index, group.len(), visible);
                    for (j, r) in group.iter().skip(start).take(visible).enumerate() {
                        let y = list_y.saturating_add(j as u16);
                        if y >= h || y > detail_y {
                            break;
                        }
                        let picked = start + j == self.index;
                        if picked {
                            safe_highlight(p, 2, y, w.saturating_sub(4), ROSE);
                        }
                        let sym = if self.page == 3 {
                            "✓"
                        } else if item_priority(r) {
                            "!"
                        } else {
                            "·"
                        };
                        p.text(
                            3,
                            y,
                            sym,
                            if self.page == 3 {
                                CYAN
                            } else if picked {
                                ROSE
                            } else {
                                SUB
                            },
                        );
                        p.clip(
                            5,
                            y,
                            w.saturating_sub(8),
                            item_text(r),
                            if picked { INK } else { TEXT },
                        );
                    }
                }
            }
        }
        let hint_y = h.saturating_sub(3);
        if hint_y < h {
            if !self.error.is_empty() {
                p.clip(3, hint_y, w.saturating_sub(6), &self.error, ROSE);
            } else if !self.notice.is_empty() {
                p.clip(3, hint_y, w.saturating_sub(6), &self.notice, CYAN);
            } else if self.page != 0 {
                if let Some(r) = row {
                    let state = item_state(r).clamp(0, 2) as usize;
                    let mut info = format!(
                        "Оновлено {} · {}",
                        fmt_ts(item_at(r), "%d.%m %H:%M"),
                        STATUS.get(state).copied().unwrap_or("")
                    );
                    if let Some(title) = link_title(r) {
                        info.push_str(&format!(" · ↗ {title}"));
                    }
                    p.clip(
                        3,
                        hint_y,
                        w.saturating_sub(6),
                        &fit(&info, w.saturating_sub(8) as i32),
                        SUB,
                    );
                } else {
                    p.clip(
                        3,
                        hint_y,
                        w.saturating_sub(6),
                        "Час на шкалі — останнє оновлення справи",
                        SUB,
                    );
                }
            } else {
                p.clip(
                    3,
                    hint_y,
                    w.saturating_sub(6),
                    "Час на шкалі — останнє оновлення справи",
                    SUB,
                );
            }
        }
        let k1 = h.saturating_sub(2);
        let k2 = h.saturating_sub(1);
        let enter = match self.page {
            0 => "дія",
            3 => "вернути",
            _ => "змінити",
        };
        let arrow = if self.page == 0 {
            "задачі"
        } else {
            "розділ"
        };
        if k1 < h {
            draw_key_row(
                p,
                2,
                k1,
                w.saturating_sub(4),
                &[
                    ("Tab", "розділ"),
                    ("↑↓", "запис"),
                    ("←→", arrow),
                    ("Enter", enter),
                    ("B", "асистент"),
                ],
            );
        }
        if k2 < h {
            draw_key_row(
                p,
                2,
                k2,
                w.saturating_sub(4),
                &[
                    ("N", "додати"),
                    ("E", "змінити"),
                    ("P", "пріор."),
                    ("X", "стан"),
                    ("M", "перен."),
                    ("D", "вид."),
                    ("Esc", "назад"),
                ],
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_plan_medium(
        &mut self,
        p: &mut Pad<'_>,
        t: f64,
        groups: &[Vec<Value>],
        row: &Option<Value>,
        first: usize,
        slot_w: u16,
        slots: u16,
        turn: f64,
    ) {
        let w = p.w;
        let h = p.h;
        let today = &groups[0];
        draw_group_tabs(p, groups, self.page, 4, 2, w.saturating_sub(4));
        if h > 5 {
            safe_line(p, 2, 5, w.saturating_sub(4), LOW);
            let date = Local::now().format("%d.%m.%Y").to_string();
            let title = format!(" Сьогодні · {date} · Горизонт 7 дн ");
            p.write(
                3,
                5,
                w.saturating_sub(6),
                &title,
                Style::new().fg(INK).bg(BASE),
            );
            let done = groups[3]
                .iter()
                .filter(|r| {
                    local_datetime(item_at(r))
                        .is_some_and(|a| a.date_naive() == Local::now().date_naive())
                })
                .count();
            let msg = format!(" Готово сьогодні {} ", done);
            let mx = w.saturating_sub(4).saturating_sub(len(&msg));
            if mx >= 3 {
                p.write(mx, 5, len(&msg), &msg, Style::new().fg(CYAN).bg(BASE));
            }
        }
        if h > 10 {
            p.art(Rect::new(2, 6, w.saturating_sub(4), 4), t, 6, turn);
        }
        let y_line = 10u16;
        let y_label = 11u16;
        let y_text = 12u16;
        let y_status = 13u16;
        if y_line < h {
            safe_line(p, 3, y_line, w.saturating_sub(6), LOW);
            let span = w.saturating_sub(7) / 12;
            for i in 0..=12 {
                let x = 3u16.saturating_add(span.saturating_mul(i));
                if x < w {
                    p.text(x, y_line, "┼", DIM);
                }
            }
        }
        self.draw_today_slots(p, today, first, slot_w, slots, 2, y_label, y_text, y_status);
        if today.is_empty() && y_text < h {
            p.mid(
                w / 2,
                y_text,
                "День вільний    ·    N  додати справу",
                if self.page == 0 { ROSE } else { SUB },
            );
        }

        let shelf_top = 15u16;
        let detail_y = h.saturating_sub(7);
        let grid_bottom = detail_y.saturating_sub(1);
        if grid_bottom > shelf_top && shelf_top < h {
            let avail = grid_bottom.saturating_sub(shelf_top);
            let row_h = (avail.saturating_sub(1) / 2).max(3);
            let gap = 2u16;
            let col_w = w.saturating_sub(4).saturating_sub(gap) / 2;
            if col_w > 4 {
                for n in 1..5 {
                    let idx = n - 1;
                    let col = (idx % 2) as u16;
                    let rw = (idx / 2) as u16;
                    let x = 2u16.saturating_add(col.saturating_mul(col_w.saturating_add(gap)));
                    let y = shelf_top.saturating_add(rw.saturating_mul(row_h.saturating_add(1)));
                    if y >= h {
                        continue;
                    }
                    let group = &groups[n];
                    let active = self.page == n;
                    let label = format!(" {}   {} ", SECTIONS[n], group.len());
                    if active {
                        p.write(x, y, col_w, &label, Style::new().fg(BASE).bg(ROSE));
                    } else {
                        p.write(x, y, col_w, &label, Style::new().fg(PURPLE));
                    }
                    safe_line(
                        p,
                        x,
                        y.saturating_add(1),
                        col_w,
                        if active { ROSE } else { LOW },
                    );
                    let visible = row_h.saturating_sub(2).max(1) as usize;
                    let start = if active {
                        window(self.index, group.len(), visible)
                    } else {
                        0
                    };
                    if group.is_empty() && y.saturating_add(2) < h {
                        p.text(x.saturating_add(1), y.saturating_add(2), "—", DIM);
                    }
                    for (j, r) in group.iter().skip(start).take(visible).enumerate() {
                        let iy = y.saturating_add(2).saturating_add(j as u16);
                        if iy >= h || iy >= detail_y {
                            break;
                        }
                        let picked = active && start + j == self.index;
                        if picked {
                            safe_highlight(p, x, iy, col_w, ROSE);
                        }
                        let sym = if n == 3 {
                            "✓"
                        } else if item_priority(r) {
                            "!"
                        } else {
                            "·"
                        };
                        p.text(
                            x.saturating_add(1),
                            iy,
                            sym,
                            if n == 3 {
                                CYAN
                            } else if picked {
                                ROSE
                            } else {
                                SUB
                            },
                        );
                        p.clip(
                            x.saturating_add(4),
                            iy,
                            col_w.saturating_sub(5),
                            item_text(r),
                            if picked { INK } else { TEXT },
                        );
                    }
                }
            }
        }
        self.draw_plan_detail(p, groups, row);
        let enter = match self.page {
            0 => "завершити",
            3 => "повернути",
            _ => "змінити",
        };
        if h >= 3 && w >= 4 {
            p.foot(
                &[
                    ("Tab", "розділ"),
                    ("↑↓", "запис"),
                    (
                        "←→",
                        if self.page == 0 {
                            "задача"
                        } else {
                            "розділ"
                        },
                    ),
                    ("Enter", enter),
                    ("N", "додати"),
                    ("E", "змінити"),
                    ("X", "стан"),
                    ("M", "перенести"),
                    ("D", "видалити"),
                    ("Esc", "назад"),
                ],
                true,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_plan_wide(
        &mut self,
        p: &mut Pad<'_>,
        t: f64,
        groups: &[Vec<Value>],
        row: &Option<Value>,
        first: usize,
        slot_w: u16,
        slots: u16,
        turn: f64,
    ) {
        let w = p.w;
        let h = p.h;
        let today = &groups[0];
        let sky_h = h.saturating_sub(27).clamp(6, 15);
        if h > 4 {
            p.art(
                Rect::new(2, 4, w.saturating_sub(4), sky_h.min(h.saturating_sub(4))),
                t,
                6,
                turn,
            );
        }
        if h > 5 {
            let date = Local::now().format("%d.%m").to_string();
            let header = format!(" Сьогодні   ·   {date}   ·   Горизонт 7 дн ");
            p.write(
                4,
                5,
                w.saturating_sub(8).min(64),
                &header,
                Style::new().fg(INK).bg(BASE),
            );
            let done = groups[3]
                .iter()
                .filter(|r| {
                    local_datetime(item_at(r))
                        .is_some_and(|a| a.date_naive() == Local::now().date_naive())
                })
                .count();
            let msg = format!(" Завершено сьогодні   {done} ");
            let mx = w.saturating_sub(4).saturating_sub(len(&msg));
            if mx >= 4 {
                p.write(mx, 5, len(&msg), &msg, Style::new().fg(CYAN).bg(BASE));
            }
        }
        let y = sky_h.saturating_add(5);
        if y < h {
            safe_line(p, 3, y, w.saturating_sub(6), LOW);
            let span = w.saturating_sub(7) / 12;
            for i in 0..=12 {
                let x = 3u16.saturating_add(span.saturating_mul(i));
                if x < w {
                    p.text(x, y, "┼", DIM);
                }
            }
        }
        let y_text = y.saturating_add(2);
        let y_status = y.saturating_add(3);
        self.draw_today_slots(p, today, first, slot_w, slots, 2, y, y_text, y_status);
        if today.is_empty() && y_text < h {
            p.mid(
                w / 2,
                y_text,
                "День вільний    ·    N  додати справу",
                if self.page == 0 { ROSE } else { SUB },
            );
        }

        let sy = y.saturating_add(6);
        let detail_y = h.saturating_sub(7);
        let col_w = (w.saturating_sub(4) / 4).max(1);
        if sy < h && detail_y > sy.saturating_add(2) {
            let visible = detail_y.saturating_sub(sy.saturating_add(2)).max(1) as usize;
            for n in 1..5 {
                let x = 2u16.saturating_add(((n - 1) as u16).saturating_mul(col_w));
                let group = &groups[n];
                let active = self.page == n;
                let label = format!(" {}   {} ", SECTIONS[n], group.len());
                if active {
                    p.write(x, sy, col_w, &label, Style::new().fg(BASE).bg(ROSE));
                } else {
                    p.write(x, sy, col_w, &label, Style::new().fg(PURPLE));
                }
                safe_line(
                    p,
                    x,
                    sy.saturating_add(1),
                    col_w.saturating_sub(2),
                    if active { ROSE } else { LOW },
                );
                let start = if active {
                    window(self.index, group.len(), visible)
                } else {
                    0
                };
                if group.is_empty() && sy.saturating_add(2) < h {
                    p.text(x.saturating_add(1), sy.saturating_add(2), "—", DIM);
                }
                for (j, r) in group.iter().skip(start).take(visible).enumerate() {
                    let iy = sy.saturating_add(2).saturating_add(j as u16);
                    if iy >= h || iy >= detail_y {
                        break;
                    }
                    let picked = active && start + j == self.index;
                    if picked {
                        safe_highlight(p, x, iy, col_w, ROSE);
                    }
                    let sym = if n == 3 {
                        "✓"
                    } else if item_priority(r) {
                        "!"
                    } else {
                        "·"
                    };
                    p.text(
                        x.saturating_add(1),
                        iy,
                        sym,
                        if n == 3 {
                            CYAN
                        } else if picked {
                            ROSE
                        } else {
                            SUB
                        },
                    );
                    p.clip(
                        x.saturating_add(4),
                        iy,
                        col_w.saturating_sub(9),
                        item_text(r),
                        if picked { INK } else { TEXT },
                    );
                }
            }
        }
        self.draw_plan_detail(p, groups, row);
        let enter = match self.page {
            0 => "завершити",
            3 => "повернути",
            _ => "змінити",
        };
        if h >= 3 && w >= 4 {
            p.foot(
                &[
                    ("Tab", "розділ"),
                    ("↑↓", "запис"),
                    (
                        "←→",
                        if self.page == 0 {
                            "задача"
                        } else {
                            "розділ"
                        },
                    ),
                    ("Enter", enter),
                    ("N", "додати"),
                    ("E", "змінити"),
                    ("X", "стан"),
                    ("M", "перенести"),
                    ("D", "видалити"),
                    ("Esc", "назад"),
                ],
                true,
            );
        }
    }

    fn chat_lines(
        &self,
        measure: usize,
        t: f64,
    ) -> (Vec<(String, LineStyle)>, Option<usize>, bool) {
        let mut lines: Vec<(String, LineStyle)> = Vec::new();
        let mut answer_start: Option<usize> = None;
        for item in self.history() {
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
        (lines, answer_start, has_waiting)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_chat_history(
        &mut self,
        p: &mut Pad<'_>,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        t: f64,
        center: bool,
    ) -> (usize, usize) {
        if width == 0 || height == 0 || x >= p.w || y >= p.h {
            return (0, 0);
        }
        let measure = (width as usize).clamp(1, 88);
        let (lines, answer_start, has_waiting) = self.chat_lines(measure, t);
        let total = lines.len();
        let visible = height as usize;
        if self.jump_answer && !self.history().is_empty() && !has_waiting {
            if let Some(start) = answer_start {
                let target = total as i64 - visible as i64 - start as i64;
                self.scroll = target.max(0) as usize;
            }
            self.jump_answer = false;
        }
        let limit = total.saturating_sub(visible);
        if self.scroll > limit {
            self.scroll = limit;
        }
        let first = limit.saturating_sub(self.scroll);
        let offset = if center && total < visible {
            (visible - total) / 2
        } else {
            0
        };
        for j in 0..visible {
            let Some((text, style)) = lines.get(first + j) else {
                break;
            };
            let row_y = y.saturating_add(j as u16).saturating_add(offset as u16);
            if row_y >= p.h || row_y >= y.saturating_add(height) {
                break;
            }
            if *style == LineStyle::Label {
                if let Some((name, _)) = text.split_once(" · ") {
                    p.write(x, row_y, width, text, Style::new().fg(TEXT));
                    p.write(
                        x,
                        row_y,
                        width.min(len(name)),
                        name,
                        Style::new().fg(label_color(name)),
                    );
                } else {
                    p.write(x, row_y, width, text, Style::new().fg(TEXT));
                }
            } else {
                let shown = fit(text, width as i32);
                p.write(x, row_y, width, &shown, line_style(*style));
            }
        }
        (first, total)
    }

    fn draw_chat_empty(
        &self,
        p: &mut Pad<'_>,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
        compact: bool,
    ) {
        if width < 2 || height == 0 || x >= p.w || y >= p.h {
            return;
        }
        let mut rows: Vec<(String, Color)> = Vec::new();
        let limit = if compact || height < 10 { 2 } else { 5 };
        for line in self.snapshot().lines().take(limit) {
            rows.push((fit(line, width.saturating_sub(1) as i32), TEXT));
        }
        if !rows.is_empty() {
            rows.push((String::new(), TEXT));
        }
        let greeting = if self.context == Context::Agent {
            "Хто зараз працює? Що робили вчора?"
        } else {
            "З чого продовжити?"
        };
        rows.push((fit(greeting, width.saturating_sub(1) as i32), INK));
        if compact {
            let hint = if self.context == Context::Agent {
                "Enter запит або огляд дня"
            } else {
                "Enter надіслати повідомлення"
            };
            rows.push((fit(hint, width.saturating_sub(1) as i32), PURPLE));
        } else {
            let steps = [
                (
                    if self.context == Context::Agent {
                        "Enter   Запит або огляд дня"
                    } else {
                        "Enter   Надіслати повідомлення"
                    },
                    PURPLE,
                ),
                ("Tab     Вибрати контекст", ROSE),
                ("«На чому зупинились?» — про вибраний чат.", SUB),
            ];
            for (text, c) in steps {
                rows.push((fit(text, width.saturating_sub(1) as i32), c));
            }
        }
        for (j, (text, c)) in rows.into_iter().take(height as usize).enumerate() {
            let row_y = y.saturating_add(j as u16);
            if row_y >= p.h {
                break;
            }
            p.clip(x, row_y, width, &text, c);
        }
    }

    fn draw_orbit_chat(&mut self, p: &mut Pad<'_>, t: f64, area: Rect) {
        let w = p.w;
        let h = p.h;
        if w < 84 || h < 20 {
            self.draw_chat_compact(p, t, area);
            return;
        }
        let wide = w >= 140;
        let split = (if wide {
            ((w as u32 * 47 / 100) as u16)
                .max(62)
                .min(w.saturating_sub(20))
        } else {
            (w / 3).clamp(30, 44).min(w.saturating_sub(20))
        })
        .max(1);
        self.context_art(p, t, split);
        let x = split;
        let width = w.saturating_sub(split).saturating_sub(2);
        let hist_y = 4u16;
        let hist_h = h.saturating_sub(8);
        let notice_y = h.saturating_sub(4);
        let label_y = h.saturating_sub(3);
        let field_y = h.saturating_sub(2);
        let keys_y = h.saturating_sub(1);
        if width > 0 && hist_h > 0 {
            let (first, total) = self.draw_chat_history(p, x, hist_y, width, hist_h, t, true);
            if total == 0 {
                self.draw_chat_empty(p, x, hist_y, width, hist_h, false);
            }
            if total > hist_h as usize && width >= 16 && h > 3 {
                let last = (first + hist_h as usize).min(total);
                let counter = format!("{}–{} / {}", first + 1, last, total);
                let cx = x.saturating_add(width).saturating_sub(len(&counter));
                p.text(cx, 3, &counter, SUB);
            }
        }
        if width > 0 {
            if !self.error.is_empty() {
                if notice_y < h {
                    p.clip(x, notice_y, width, &self.error, ROSE);
                }
            } else if !self.notice.is_empty() && notice_y < h {
                p.clip(x, notice_y, width, &self.notice, CYAN);
            }
        }
        if matches!(self.confirm, Some(Confirm::History)) {
            if label_y < h {
                p.clip(x, label_y, width, "Стерти локальну історію асистента?", INK);
            }
            if keys_y < h {
                draw_key_row(
                    p,
                    x,
                    keys_y,
                    width,
                    &[("Y", "стерти"), ("Esc", "скасувати")],
                );
            }
            return;
        }
        if self.waiting.is_some() {
            let spin =
                SPINNER[((t * 10.0).floor() as i64).rem_euclid(SPINNER.len() as i64) as usize];
            if label_y < h && width > 0 {
                p.write(
                    x,
                    label_y,
                    width,
                    &format!("{spin}  Асистент відповідає…"),
                    Style::new().fg(ROSE),
                );
            }
            if keys_y < h {
                draw_key_row(
                    p,
                    x,
                    keys_y,
                    width,
                    &[("Ctrl+X", "зупинити"), ("Esc", "до чатів")],
                );
            }
            return;
        }
        let label = match self.context {
            Context::Reports => "Tab   Звіти   ·   Локально".to_owned(),
            Context::MessageOnly => format!("Tab   {}", MESSAGE_MODE),
            Context::Agent => format!("Tab   {}  ·  Пошук на ПК  ·  Маскування", AGENT_MODE),
        };
        if label_y < h && width > 0 {
            p.write(
                x,
                label_y,
                width,
                &fit(&label, width as i32),
                Style::new().fg(PURPLE),
            );
        }
        let hint = match self.context {
            Context::Reports => "Покажи останні 20 чатів",
            Context::MessageOnly => "Твоє повідомлення",
            Context::Agent => "Твоє питання або Enter для зведення",
        };
        if field_y < h && width > 0 {
            draw_field(
                &mut *p.b,
                area,
                (x as i32, field_y as i32, width as i32),
                &self.question,
                self.cursor,
                hint,
            );
        }
        if keys_y < h && width > 0 {
            draw_key_row(
                p,
                x,
                keys_y,
                width,
                &[
                    ("Enter", "надіслати"),
                    ("Tab", "режим"),
                    ("Ctrl+K", "очистити"),
                    ("Esc", "назад"),
                    ("↑↓", "історія"),
                ],
            );
        }
    }

    fn draw_chat_compact(&mut self, p: &mut Pad<'_>, t: f64, area: Rect) {
        let w = p.w;
        let h = p.h;
        if h <= 4 {
            return;
        }
        let online = self.context != Context::Reports;
        let source = self.context != Context::MessageOnly;
        let items = [
            ("Запит", true),
            ("Розмови", source),
            ("Планер", source),
            ("Історія", self.context == Context::Agent),
        ];
        let strip_y = 4u16;
        let limit = if w > 30 {
            w.saturating_sub(20)
        } else {
            w.saturating_sub(2)
        };
        let mut cx = 2u16;
        for (label, on) in items {
            let c = if !on {
                DIM
            } else if online {
                CYAN
            } else {
                ROSE
            };
            if cx.saturating_add(1) >= limit {
                break;
            }
            p.text(cx, strip_y, if on { "●" } else { "○" }, c);
            cx = cx.saturating_add(1);
            let lw = len(label);
            if cx.saturating_add(lw) <= limit {
                p.text(cx, strip_y, label, if on { INK } else { SUB });
                cx = cx.saturating_add(lw);
            }
            if cx.saturating_add(2) < limit {
                cx = cx.saturating_add(2);
            } else {
                break;
            }
        }
        let mode = match self.context {
            Context::Agent => "Агент",
            Context::MessageOnly => "Лише",
            Context::Reports => "Звіти",
        };
        if cx.saturating_add(len(mode) + 2) <= limit {
            p.text(cx, strip_y, "·", SUB);
            cx = cx.saturating_add(2);
            p.text(cx, strip_y, mode, ROSE);
        }
        if w > 30 && strip_y < h {
            let aw = 18u16.min(w.saturating_sub(22));
            if aw > 0 {
                let ax = w.saturating_sub(aw + 2);
                p.art(
                    Rect::new(ax, strip_y, aw, 1),
                    t,
                    if online { 2 } else { 4 },
                    0.,
                );
            }
        }

        let keys_y = h.saturating_sub(1);
        let field_y = h.saturating_sub(2);
        let prompt_y = h.saturating_sub(3);
        let status_y = h.saturating_sub(4);
        let hist_top = 5u16;
        let hist_h = status_y.saturating_sub(hist_top);
        let mut shown_first = 0usize;
        let mut shown_total = 0usize;
        if hist_h > 0 && w > 4 {
            let (first, total) =
                self.draw_chat_history(p, 2, hist_top, w.saturating_sub(4), hist_h, t, false);
            shown_first = first;
            shown_total = total;
            if total == 0 {
                self.draw_chat_empty(p, 2, hist_top, w.saturating_sub(4), hist_h, true);
            }
        }
        let counter = if shown_total > hist_h as usize && w >= 18 && status_y < h {
            let last = (shown_first + hist_h as usize).min(shown_total);
            Some(format!("{}-{}/{}", shown_first + 1, last, shown_total))
        } else {
            None
        };
        let reserve = counter.as_ref().map_or(0, |text| len(text) + 2);
        let status_width = w.saturating_sub(4).saturating_sub(reserve);
        if status_y < h && status_width > 0 {
            if !self.error.is_empty() {
                p.clip(2, status_y, status_width, &self.error, ROSE);
            } else if !self.notice.is_empty() {
                p.clip(2, status_y, status_width, &self.notice, CYAN);
            } else {
                let label = match self.context {
                    Context::Reports => "Звіти · Локально".to_string(),
                    Context::MessageOnly => MESSAGE_MODE.to_string(),
                    Context::Agent => format!("{} · Пошук на ПК · Маскування", AGENT_MODE),
                };
                let label = format!("Режим: {label}");
                p.clip(
                    2,
                    status_y,
                    status_width,
                    &fit(&label, status_width as i32),
                    PURPLE,
                );
            }
        }
        if let Some(text) = counter
            && status_y < h
        {
            let cx = w.saturating_sub(2).saturating_sub(len(&text));
            if cx > 2 {
                p.text(cx, status_y, &text, DIM);
            }
        }
        if matches!(self.confirm, Some(Confirm::History)) {
            if prompt_y < h {
                p.clip(
                    2,
                    prompt_y,
                    w.saturating_sub(4),
                    "Стерти локальну історію асистента?",
                    INK,
                );
            }
            if keys_y < h {
                draw_key_row(
                    p,
                    2,
                    keys_y,
                    w.saturating_sub(4),
                    &[("Y", "стерти"), ("Esc", "скасувати")],
                );
            }
            return;
        }
        if self.waiting.is_some() {
            let spin =
                SPINNER[((t * 10.0).floor() as i64).rem_euclid(SPINNER.len() as i64) as usize];
            if prompt_y < h {
                p.clip(
                    2,
                    prompt_y,
                    w.saturating_sub(4),
                    &format!("{spin}  DeepSeek відповідає…"),
                    ROSE,
                );
            }
            if keys_y < h {
                draw_key_row(
                    p,
                    2,
                    keys_y,
                    w.saturating_sub(4),
                    &[("Ctrl+X", "зупинити"), ("Esc", "до чатів")],
                );
            }
            return;
        }
        if field_y < h && w > 4 {
            let hint = match self.context {
                Context::Reports => "Покажи останні 20 чатів",
                Context::MessageOnly => "Твоє повідомлення",
                Context::Agent => "Твоє питання або Enter для зведення",
            };
            draw_field(
                &mut *p.b,
                area,
                (2, field_y as i32, w.saturating_sub(4) as i32),
                &self.question,
                self.cursor,
                hint,
            );
        }
        if keys_y < h {
            draw_key_row(
                p,
                2,
                keys_y,
                w.saturating_sub(4),
                &[
                    ("Enter", "надіслати"),
                    ("Tab", "режим"),
                    ("Ctrl+K", "очистити"),
                    ("Esc", "назад"),
                    ("↑↓", "історія"),
                ],
            );
        }
    }

    pub(super) fn context_art(&self, p: &mut Pad<'_>, t: f64, x: u16) {
        let h = p.h;
        let online = self.context != Context::Reports;
        let source = self.context != Context::MessageOnly;
        let left = x / 2;
        if h > 18 && x > left.saturating_add(2) {
            let art_y = 6u16;
            let art_h = h.saturating_sub(16).min(h.saturating_sub(art_y));
            let art_w = x.saturating_sub(left).saturating_sub(3);
            if art_h > 0 && art_w > 0 {
                p.art(
                    Rect::new(left, art_y, art_w, art_h),
                    t,
                    if online { 2 } else { 4 },
                    0.,
                );
            }
        }
        if h > 5 {
            p.bold(3, 5, "ДЖЕРЕЛА", PURPLE);
        }
        let items = [
            ("Запит", true),
            ("Розмови", source),
            ("Планер", source),
            ("Історія", self.context == Context::Agent),
        ];
        let step = h.saturating_sub(20) / 3;
        for (i, (text, on)) in items.into_iter().enumerate() {
            let y = 8u16.saturating_add((i as u16).saturating_mul(step.max(1)));
            if y >= h.saturating_sub(1) {
                continue;
            }
            let c = if !on {
                DIM
            } else if online {
                CYAN
            } else {
                ROSE
            };
            p.text(3, y, if on { "●" } else { "○" }, c);
            p.text(6, y, text, if on { INK } else { SUB });
            let wall = (left as f64 - 10.0).max(2.0);
            let wy = h as f64 / 2.0 - 2.0;
            let wire = |u: f64| {
                (
                    18.0 + u * wall,
                    y as f64 + 0.5 + (wy - (y as f64 + 0.5)) * ease(u),
                )
            };
            if on {
                p.path(135, mix(c, PURPLE, 0.38), wire);
                let start = (t * 0.43 + i as f64 * 0.23).fract() * 0.88;
                p.path(16, INK, |a| wire(start + a * 0.11));
            } else {
                p.path(40, LOW, |u| wire(u * 0.23));
                p.path(40, LOW, |u| wire(0.75 + u * 0.25));
                let (a, b) = wire(0.35);
                if a >= 0.0 && b >= 0.0 && a < x as f64 && b < h as f64 {
                    p.text(a as u16, b as u16, "×", PURPLE);
                }
            }
        }
        let panel_w = x.saturating_sub(4).max(1);
        let (mode, info) = match self.context {
            Context::Agent => ("Асистент", "Запит із контекстом   /   DeepSeek"),
            Context::MessageOnly => ("Лише повідомлення", "Тільки текст запиту   /   DeepSeek"),
            Context::Reports => ("Локальний звіт", "Усі дані залишаються на пристрої"),
        };
        if h > 8 {
            p.write(
                3,
                h.saturating_sub(8),
                panel_w,
                &format!("◀   {mode}   ▶"),
                Style::new().fg(ROSE),
            );
        }
        if h > 6 {
            p.clip(
                3,
                h.saturating_sub(6),
                panel_w,
                &fit(info, panel_w as i32),
                SUB,
            );
        }
        if h > 2 {
            p.clip(
                3,
                h.saturating_sub(2),
                panel_w,
                &fit("Ctrl+P   Орбіта    ·    Tab   режим", panel_w as i32),
                PURPLE,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::{Confirm, Context, Mode, Planner, SECTIONS};
    use crate::vault::Vault;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use serde_json::{Value, json};

    const SIZES: [(u16, u16); 3] = [(72, 14), (89, 38), (185, 38)];

    fn planner_with(data: Value) -> (tempfile::TempDir, Planner) {
        let dir = tempfile::tempdir().expect("tempdir");
        // Vault::with_key takes the vault path and a fixed 32-byte encryption key;
        // use a deterministic key so each isolated temp vault is self-contained.
        let vault = Vault::with_key(dir.path().join("planner.json"), [7u8; 32]);
        vault
            .change(|stored| {
                *stored = data;
            })
            .expect("seed vault");
        let planner = Planner::with_vault(vault);
        (dir, planner)
    }

    fn press(planner: &mut Planner, code: KeyCode) {
        planner.key(KeyEvent::new(code, KeyModifiers::NONE), &[], None);
    }

    fn press_ctrl(planner: &mut Planner, ch: char) {
        planner.key(
            KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL),
            &[],
            None,
        );
    }

    fn type_text(planner: &mut Planner, text: &str) {
        for ch in text.chars() {
            press(planner, KeyCode::Char(ch));
        }
    }

    fn render(planner: &mut Planner, width: u16, height: u16) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal");
        terminal
            .draw(|frame| {
                planner.draw_orbit(frame, 1.0, 3);
            })
            .expect("draw orbit");
        let buffer = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            for x in 0..width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn now_epoch() -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs_f64())
            .unwrap_or(0.0)
    }

    fn populated_data() -> Value {
        let now = now_epoch();
        let mut items: Vec<Value> = Vec::new();
        let today = [
            "Alpha today",
            "Bravo task",
            "Charlie task",
            "Delta task",
            "Echo task",
            "Foxtrot task",
            "Golf task",
        ];
        for (i, text) in today.iter().enumerate() {
            items.push(json!({
                "id": format!("today-{i}"),
                "text": text,
                "state": if i == 5 { 1 } else { 0 },
                "priority": i == 1,
                "section": 0,
                "at": now - i as f64 * 60.0,
                "link": Value::Null,
            }));
        }
        for (i, text) in ["Idea one", "Idea two"].iter().enumerate() {
            items.push(json!({
                "id": format!("idea-{i}"),
                "text": text,
                "state": 0,
                "priority": false,
                "section": 1,
                "at": now - 200.0 - i as f64 * 100.0,
                "link": if i == 1 {
                    json!({"title": "Пов’язаний чат", "id": "chat-1", "kind": "chat"})
                } else {
                    Value::Null
                },
            }));
        }
        for (i, text) in ["Later one", "Later two"].iter().enumerate() {
            items.push(json!({
                "id": format!("later-{i}"),
                "text": text,
                "state": 0,
                "priority": false,
                "section": 2,
                "at": now - 500.0 - i as f64 * 100.0,
                "link": Value::Null,
            }));
        }
        items.push(json!({
            "id": "done-today-1",
            "text": "Done today one",
            "state": 2,
            "priority": false,
            "section": 0,
            "at": now,
            "link": Value::Null,
        }));
        items.push(json!({
            "id": "done-today-2",
            "text": "Done today two",
            "state": 2,
            "priority": false,
            "section": 0,
            "at": now - 10.0,
            "link": Value::Null,
        }));
        items.push(json!({
            "id": "done-old",
            "text": "Done old",
            "state": 2,
            "priority": false,
            "section": 0,
            "at": now - 86_400.0 * 3.0,
            "link": Value::Null,
        }));
        items.push(json!({
            "id": "memory-1",
            "text": "Memory note",
            "state": 0,
            "priority": false,
            "section": 4,
            "at": now - 900.0,
            "link": Value::Null,
        }));
        json!({"items": items, "history": []})
    }

    fn assistant_data() -> Value {
        json!({
            "items": [],
            "history": [{
                "at": now_epoch(),
                "q": "Hello assistant",
                "a": "Answer text for you",
                "local": false,
                "catalog": false,
                "source": "DeepSeek",
            }]
        })
    }

    #[test]
    fn renders_planner_at_target_sizes_with_populated_data() {
        let first_items = [
            (0usize, "Bravo task"),
            (1, "Idea one"),
            (2, "Later one"),
            (3, "Done today one"),
            (4, "Memory note"),
        ];
        for (w, h) in SIZES {
            let (_dir, mut planner) = planner_with(populated_data());
            planner.open('j', None);
            for _ in 0..4 {
                press(&mut planner, KeyCode::Down);
            }
            assert_eq!(planner.index, 4);
            let out = render(&mut planner, w, h);
            assert!(out.contains("Планер"), "missing header at {w}x{h}");
            assert!(
                out.contains("У роботі  3"),
                "missing active count at {w}x{h}"
            );
            assert!(
                out.contains("Delta task"),
                "missing windowed today item at {w}x{h}"
            );
            for section in SECTIONS {
                assert!(
                    out.contains(section),
                    "missing section {section} at {w}x{h}"
                );
            }
            assert!(out.contains("Горизонт 7 дн"), "missing horizon at {w}x{h}");

            for (page, text) in first_items {
                planner.page = page;
                planner.index = 0;
                let out = render(&mut planner, w, h);
                assert!(
                    out.contains(text),
                    "missing item {text} on page {page} at {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn renders_assistant_at_target_sizes_with_history() {
        for (w, h) in SIZES {
            let (_dir, mut planner) = planner_with(assistant_data());
            planner.open('b', None);
            let out = render(&mut planner, w, h);
            assert!(out.contains("Асистент"), "missing header at {w}x{h}");
            assert!(
                out.contains("У роботі  3"),
                "missing active count at {w}x{h}"
            );
            assert!(
                out.contains("Hello assistant"),
                "missing question at {w}x{h}"
            );
            assert!(
                out.contains("Answer text for you"),
                "missing answer at {w}x{h}"
            );
            assert!(out.contains("DEEPSEEK"), "missing answer header at {w}x{h}");
        }
    }

    #[test]
    fn planner_and_assistant_state_preserved_across_target_resizes() {
        let (_dir, mut planner) = planner_with(populated_data());
        planner.open('j', None);
        planner.page = 2;
        planner.index = 1;

        for (w, h) in [(72, 14), (185, 38), (89, 38), (72, 14)] {
            let out = render(&mut planner, w, h);
            assert!(out.contains("Планер"), "missing planner header at {w}x{h}");
            assert!(out.contains("Later two"), "selected item lost at {w}x{h}");
            assert_eq!(planner.mode, Some(Mode::Plan));
            assert_eq!((planner.page, planner.index), (2, 1));
            assert_eq!(planner.section(2).len(), 2);
        }

        planner.open('b', None);
        type_text(&mut planner, "keep this space");
        for (w, h) in [(72, 14), (185, 38), (89, 38), (72, 14)] {
            let out = render(&mut planner, w, h);
            assert!(
                out.contains("Асистент"),
                "missing assistant header at {w}x{h}"
            );
            assert!(out.contains("keep this space"), "input lost at {w}x{h}");
            assert_eq!(planner.question, "keep this space");
            assert_eq!(planner.mode, Some(Mode::Chat));
        }
    }

    #[test]
    fn navigation_keys_cycle_groups_and_wrap_across_target_sizes() {
        for (w, h) in SIZES {
            let (_dir, mut planner) = planner_with(populated_data());
            planner.open('j', None);
            assert_eq!(planner.page, 0);

            for expected in [1usize, 2, 3, 4, 0] {
                press(&mut planner, KeyCode::Tab);
                assert_eq!(planner.page, expected, "Tab cycle at {w}x{h}");
                assert_eq!(planner.index, 0);
                let _ = render(&mut planner, w, h);
            }

            let today_len = planner.section(0).len();
            assert_eq!(today_len, 7);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Down);
            assert_eq!(planner.index, 1);
            press(&mut planner, KeyCode::Up);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Up);
            assert_eq!(planner.index, today_len - 1);
            press(&mut planner, KeyCode::Down);
            assert_eq!(planner.index, 0);

            press(&mut planner, KeyCode::Left);
            assert_eq!(planner.page, 0);
            assert_eq!(planner.index, today_len - 1);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 0);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 0);
            assert_eq!(planner.index, 1);

            press(&mut planner, KeyCode::Tab);
            assert_eq!(planner.page, 1);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Left);
            assert_eq!(planner.page, 0);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Right);
            assert_eq!(
                planner.page, 0,
                "Right on Today rotates today's tasks at {w}x{h}"
            );
            assert_eq!(planner.index, 1);
            press(&mut planner, KeyCode::Tab);
            assert_eq!(planner.page, 1);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 2);
            assert_eq!(planner.index, 0);

            let later_len = planner.section(2).len();
            assert_eq!(later_len, 2);
            press(&mut planner, KeyCode::Down);
            assert_eq!(planner.index, 1);
            press(&mut planner, KeyCode::Down);
            assert_eq!(planner.index, 0);
            press(&mut planner, KeyCode::Up);
            assert_eq!(planner.index, later_len - 1);

            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 3);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 4);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 0);
            for _ in 0..4 {
                press(&mut planner, KeyCode::Tab);
            }
            assert_eq!(planner.page, 4);
            press(&mut planner, KeyCode::Left);
            assert_eq!(planner.page, 3);
            press(&mut planner, KeyCode::Right);
            assert_eq!(planner.page, 4);
        }
    }

    #[test]
    fn form_input_inserts_literal_spaces_and_saves_through_vault() {
        let base = json!({
            "items": [{
                "id": "t1",
                "text": "Alpha",
                "state": 0,
                "priority": false,
                "section": 0,
                "at": 1.0,
                "link": Value::Null,
            }],
            "history": []
        });
        let (_dir, mut planner) = planner_with(base);
        planner.open('j', None);

        press(&mut planner, KeyCode::Char('n'));
        assert!(planner.form.is_some());
        type_text(&mut planner, "Buy milk");
        assert_eq!(planner.buffer, "Buy milk");
        assert_eq!(planner.pos, 8);
        assert_eq!(planner.items().len(), 1);
        assert_eq!(item_state(&planner.items()[0]), 0);

        for (w, h) in SIZES {
            let out = render(&mut planner, w, h);
            assert!(out.contains("Додати"), "missing add form at {w}x{h}");
            assert!(
                out.contains("Buy milk"),
                "missing typed form text at {w}x{h}"
            );
        }

        press(&mut planner, KeyCode::Enter);
        assert!(planner.form.is_none());
        let data = planner.data().clone();
        let items = data["items"].as_array().expect("items");
        assert_eq!(items.len(), 2);
        let added = items
            .iter()
            .find(|item| item_text(item) == "Buy milk")
            .expect("added item");
        assert_eq!(item_state(added), 0);
        assert_eq!(item_section(added), 0);
        let original = items
            .iter()
            .find(|item| item_id(item) == "t1")
            .expect("original item");
        assert_eq!(item_text(original), "Alpha");
        assert_eq!(item_state(original), 0);
        let from_vault = planner.vault.read().expect("vault read");
        assert!(
            from_vault["items"]
                .as_array()
                .expect("vault items")
                .iter()
                .any(|item| item_text(item) == "Buy milk")
        );

        planner.page = 0;
        let idx = planner
            .section(0)
            .iter()
            .position(|item| item_id(item) == "t1")
            .expect("t1 position");
        planner.index = idx;
        press(&mut planner, KeyCode::Char('e'));
        assert!(planner.form.is_some());
        assert_eq!(planner.buffer, "Alpha");
        type_text(&mut planner, " two words");
        assert_eq!(planner.buffer, "Alpha two words");

        let out = render(&mut planner, 72, 14);
        assert!(out.contains("Змінити"));
        assert!(out.contains("Alpha two words"));

        press(&mut planner, KeyCode::Enter);
        assert!(planner.form.is_none());
        let data = planner.data().clone();
        let edited = data["items"]
            .as_array()
            .expect("items")
            .iter()
            .find(|item| item_id(item) == "t1")
            .expect("edited item");
        assert_eq!(item_text(edited), "Alpha two words");
        assert_eq!(item_state(edited), 0);
        let from_vault = planner.vault.read().expect("vault read");
        let stored = from_vault["items"]
            .as_array()
            .expect("vault items")
            .iter()
            .find(|item| item_id(item) == "t1")
            .expect("stored item");
        assert_eq!(item_text(stored), "Alpha two words");
    }

    #[test]
    fn assistant_input_keeps_spaces_and_tab_cycles_context() {
        let (_dir, mut planner) = planner_with(assistant_data());
        planner.open('b', None);
        assert_eq!(planner.mode, Some(Mode::Chat));
        assert_eq!(planner.context, Context::Agent);

        type_text(&mut planner, "ask  now");
        assert_eq!(planner.question, "ask  now");
        assert_eq!(planner.cursor, 8);
        assert!(planner.waiting.is_none());
        let history_before = planner.history().len();

        for (w, h) in SIZES {
            let out = render(&mut planner, w, h);
            assert!(out.contains("Асистент"), "missing header at {w}x{h}");
            assert!(out.contains("ask  now"), "missing spaced input at {w}x{h}");
            assert_eq!(planner.question, "ask  now");
        }

        press(&mut planner, KeyCode::Tab);
        assert_eq!(planner.context, Context::MessageOnly);
        assert_eq!(planner.question, "ask  now");
        press(&mut planner, KeyCode::Tab);
        assert_eq!(planner.context, Context::Reports);
        assert_eq!(planner.question, "ask  now");
        press(&mut planner, KeyCode::Tab);
        assert_eq!(planner.context, Context::Agent);
        assert_eq!(planner.question, "ask  now");
        assert!(planner.waiting.is_none());
        assert_eq!(planner.history().len(), history_before);

        type_text(&mut planner, " still");
        assert_eq!(planner.question, "ask  now still");
        assert_eq!(planner.history().len(), history_before);

        press(&mut planner, KeyCode::Left);
        assert_eq!(planner.cursor, planner.question.chars().count() - 1);
        press(&mut planner, KeyCode::Home);
        assert_eq!(planner.cursor, 0);
        type_text(&mut planner, "  ");
        assert_eq!(planner.question, "  ask  now still");
        assert_eq!(planner.context, Context::Agent);
        assert!(planner.waiting.is_none());
    }

    #[test]
    fn interface_controls_behave_sensibly() {
        let (_dir, mut planner) = planner_with(populated_data());
        assert!(!planner.active());
        assert_eq!(planner.destination(), 1);
        assert!(!planner.can_navigate(false));
        assert!(planner.can_navigate(true));
        assert_eq!(planner.pending_today(), 7);
        planner.leave_view();
        assert!(!planner.active());

        planner.open('j', None);
        assert!(planner.active());
        assert_eq!(planner.destination(), 1);
        assert!(planner.can_navigate(false));
        assert!(planner.can_navigate(true));

        press(&mut planner, KeyCode::Char('n'));
        assert!(planner.form.is_some());
        assert!(!planner.can_navigate(false));
        assert!(!planner.can_navigate(true));
        planner.leave_view();
        assert!(!planner.active());
        assert!(planner.form.is_none());
        assert!(planner.buffer.is_empty());

        planner.open('b', None);
        assert!(planner.active());
        assert_eq!(planner.destination(), 2);
        assert!(!planner.can_navigate(false));
        assert!(planner.can_navigate(true));
        planner.leave_view();
        assert!(!planner.active());

        planner.open('i', None);
        assert!(planner.active());
        assert!(planner.form.is_some());
        assert_eq!(planner.destination(), 1);
        assert!(!planner.can_navigate(false));
        assert!(!planner.can_navigate(true));
        planner.leave_view();
        assert!(!planner.active());
        assert!(planner.form.is_none());

        planner.open('j', None);
        planner.page = 0;
        planner.index = 0;
        press(&mut planner, KeyCode::Char('d'));
        assert!(matches!(planner.confirm.as_ref(), Some(Confirm::Delete(_))));
        assert!(!planner.can_navigate(false));
        assert!(!planner.can_navigate(true));
        press(&mut planner, KeyCode::Esc);
        assert!(planner.confirm.is_none());
        assert!(planner.active());

        press(&mut planner, KeyCode::Enter);
        assert_eq!(planner.pending_today(), 6);
        planner.leave_view();
        assert!(!planner.active());
    }

    #[test]
    fn form_and_confirm_overlays_draw_at_target_sizes() {
        let (_dir, mut planner) = planner_with(populated_data());
        planner.open('j', None);
        for (w, h) in SIZES {
            press(&mut planner, KeyCode::Char('n'));
            assert!(planner.form.is_some());
            let out = render(&mut planner, w, h);
            assert!(out.contains("Додати"), "missing form overlay at {w}x{h}");
            press(&mut planner, KeyCode::Esc);
            assert!(planner.form.is_none());

            planner.page = 0;
            planner.index = 0;
            press(&mut planner, KeyCode::Char('d'));
            assert!(matches!(planner.confirm.as_ref(), Some(Confirm::Delete(_))));
            let out = render(&mut planner, w, h);
            assert!(
                out.contains("Видалити"),
                "missing delete confirm at {w}x{h}"
            );
            press(&mut planner, KeyCode::Esc);
            assert!(planner.confirm.is_none());
            assert_eq!(planner.mode, Some(Mode::Plan));
        }

        planner.open('b', None);
        for (w, h) in SIZES {
            press_ctrl(&mut planner, 'k');
            assert!(matches!(planner.confirm.as_ref(), Some(Confirm::History)));
            let out = render(&mut planner, w, h);
            assert!(out.contains("Стерти"), "missing history confirm at {w}x{h}");
            press(&mut planner, KeyCode::Esc);
            assert!(planner.confirm.is_none());
            assert_eq!(planner.mode, Some(Mode::Chat));
        }
    }
}
