//! Single-table Chats screen for Orbita.
use super::*;
use crate::accounts::Account;
use crate::app::{
    App, Mode, QuotaSlot, account_color, account_index, quota_label, quota_left, width,
};
use crate::art::{BASE, CYAN, LOW, MUTED, PURPLE, ROSE, TEXT};
use crate::space::{DIM, INK, Pad, SCENES as NEW, mix, window};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;

const STRIP_X: u16 = 2;
#[cfg(test)]
const ACCOUNT_STRIP: u16 = 8;

#[derive(Debug, Clone, Copy)]
struct ChatLayout {
    art: Rect,
    strip_y: u16,
    chips_y: u16,
    head_y: u16,
    rows_y: u16,
    rows_h: u16,
    summary_y: Option<u16>,
}

fn chat_layout(w: u16, h: u16) -> ChatLayout {
    if h < 20 {
        let strip_y = 2u16;
        let art_w = ((w.saturating_mul(2) / 5).max(12)).min(w);
        let art_h = 2u16.min(h.saturating_sub(strip_y));
        let art = if art_w == 0 || art_h == 0 {
            Rect::new(0, 0, 0, 0)
        } else {
            Rect::new(w.saturating_sub(art_w), strip_y, art_w, art_h)
        };
        let chips_y = 4u16;
        let head_y = 5u16;
        let rows_y = 6u16;
        let footer = h.saturating_sub(3);
        let rows_h = footer.saturating_sub(rows_y);
        ChatLayout {
            art,
            strip_y,
            chips_y,
            head_y,
            rows_y,
            rows_h,
            summary_y: None,
        }
    } else {
        let art_h = if h >= 30 { 9u16 } else { 7u16 };
        let ah = art_h.min(h.saturating_sub(3));
        let aw = w.saturating_sub(4);
        let art = if aw == 0 || ah == 0 {
            Rect::new(0, 0, 0, 0)
        } else {
            Rect::new(2, 3, aw, ah)
        };
        let chips_y = 3u16.saturating_add(ah);
        let head_y = chips_y.saturating_add(1);
        let rows_y = head_y.saturating_add(1);
        let footer = h.saturating_sub(3);
        let summary = h.saturating_sub(4);
        let has_summary = summary >= rows_y && summary <= footer;
        let end = if has_summary { summary } else { footer };
        let rows_h = end.saturating_sub(rows_y);
        ChatLayout {
            art,
            strip_y: 2,
            chips_y,
            head_y,
            rows_y,
            rows_h,
            summary_y: has_summary.then_some(summary),
        }
    }
}

pub(super) fn chat_art(w: u16, h: u16) -> Rect {
    chat_layout(w, h).art
}

fn tail_fit(s: &str, max: u16) -> &str {
    let mut out = s;
    while !out.is_empty() && width(out) > max {
        let mut chars = out.chars();
        chars.next();
        out = chars.as_str();
    }
    out
}

fn quota_text(account: Account, slot: &QuotaSlot) -> String {
    let prefix = format!("Codex {}", account.label());
    let mut parts: Vec<String> = Vec::new();
    if let Some(windows) = slot
        .value
        .as_ref()
        .and_then(|q| q.get("windows"))
        .and_then(|v| v.as_array())
    {
        for (i, window) in windows.iter().enumerate() {
            let label = quota_label(window, i);
            let left = quota_left(window);
            let value = left.map_or_else(|| "—".to_string(), |pc| format!("{pc:.0}%"));
            parts.push(format!("{label} {value}"));
        }
    }
    if parts.is_empty() {
        if slot.error.is_some() {
            format!("{prefix} — помилка")
        } else if slot.loaded {
            format!("{prefix} —")
        } else {
            format!("Ліміти {prefix} —")
        }
    } else {
        format!("{prefix} {}", parts.join(" · "))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChipWindow {
    start: usize,
    end: usize,
    left: usize,
    right: usize,
}

fn digits(mut n: usize) -> u16 {
    let mut d = 1u16;
    while n >= 10 {
        n /= 10;
        d = d.saturating_add(1);
    }
    d
}

fn hidden_width(sum: usize) -> u16 {
    1u16.saturating_add(digits(sum))
}

fn chip_window(widths: &[u16], counts: &[usize], selected: usize, avail: u16) -> ChipWindow {
    let n = widths.len();
    if n == 0 {
        return ChipWindow {
            start: 0,
            end: 0,
            left: 0,
            right: 0,
        };
    }
    let count = |i: usize| counts.get(i).copied().unwrap_or(0);
    let mut prefix_w = Vec::with_capacity(n + 1);
    let mut prefix_c = Vec::with_capacity(n + 1);
    prefix_w.push(0usize);
    prefix_c.push(0usize);
    for i in 0..n {
        prefix_w.push(prefix_w[i].saturating_add(widths[i] as usize));
        prefix_c.push(prefix_c[i].saturating_add(count(i)));
    }
    let total_w = prefix_w[n];
    let total_c = prefix_c[n];
    let sel = selected.min(n - 1);
    if total_w <= avail as usize {
        return ChipWindow {
            start: 0,
            end: n,
            left: 0,
            right: 0,
        };
    }
    let mut best: Option<ChipWindow> = None;
    let mut best_vis = 0usize;
    let mut best_hidden = usize::MAX;
    for start in 0..=sel {
        for end in (sel + 1)..=n {
            let content = prefix_w[end].saturating_sub(prefix_w[start]);
            let left_sum = prefix_c[start];
            let right_sum = total_c.saturating_sub(prefix_c[end]);
            let left_cost = if start > 0 {
                hidden_width(left_sum) as usize + 1
            } else {
                0
            };
            let right_cost = if end < n {
                hidden_width(right_sum) as usize + 1
            } else {
                0
            };
            let used = content.saturating_add(left_cost).saturating_add(right_cost);
            if used <= avail as usize {
                let vis = end - start;
                let hidden = left_sum.saturating_add(right_sum);
                if vis > best_vis || (vis == best_vis && hidden < best_hidden) {
                    best_vis = vis;
                    best_hidden = hidden;
                    best = Some(ChipWindow {
                        start,
                        end,
                        left: left_sum,
                        right: right_sum,
                    });
                }
            }
        }
    }
    best.unwrap_or_else(|| ChipWindow {
        start: sel,
        end: sel + 1,
        left: prefix_c[sel],
        right: total_c.saturating_sub(prefix_c[sel + 1]),
    })
}

const SIDEBAR_W: u16 = 31;

fn sidebar_clip(p: &Pad<'_>, x: u16) -> Rect {
    let w = SIDEBAR_W.min(p.w.saturating_sub(x));
    Rect::new(x, 0, w, p.h).intersection(p.b.area)
}

fn inside(clip: Rect, x: u16, y: u16) -> bool {
    x >= clip.x
        && x < clip.x.saturating_add(clip.width)
        && y >= clip.y
        && y < clip.y.saturating_add(clip.height)
}

fn clear_clip(p: &mut Pad<'_>, clip: Rect) {
    for y in clip.y..clip.y.saturating_add(clip.height) {
        for x in clip.x..clip.x.saturating_add(clip.width) {
            if let Some(cell) = p.b.cell_mut((x, y)) {
                cell.reset();
                cell.set_bg(BASE);
            }
        }
    }
}

fn shade(p: &mut Pad<'_>, clip: Rect, x: u16, y: u16, bg: Color) {
    if !inside(clip, x, y) {
        return;
    }
    if let Some(cell) = p.b.cell_mut((x, y)) {
        cell.set_bg(bg);
    }
}

fn cell_set(p: &mut Pad<'_>, clip: Rect, x: u16, y: u16, ch: char, fg: Color, bold: bool) {
    if !inside(clip, x, y) {
        return;
    }
    if let Some(cell) = p.b.cell_mut((x, y)) {
        let mut style = Style::new().fg(fg);
        if bold {
            style = style.add_modifier(Modifier::BOLD);
        }
        cell.set_char(ch);
        cell.set_style(style);
    }
}

#[allow(clippy::too_many_arguments)]
fn put(
    p: &mut Pad<'_>,
    clip: Rect,
    x: u16,
    y: u16,
    max: u16,
    s: &str,
    fg: Color,
    bold: bool,
) -> u16 {
    if max == 0 || y < clip.y || y >= clip.y.saturating_add(clip.height) {
        return 0;
    }
    let clip_right = clip.x.saturating_add(clip.width);
    let mut col = 0u16;
    for raw in s.chars() {
        let ch = if raw.is_control() { ' ' } else { raw };
        let cw = ch.width().unwrap_or(0) as u16;
        if cw == 0 {
            continue;
        }
        if col.saturating_add(cw) > max {
            break;
        }
        let cx = x.saturating_add(col);
        if cx >= clip.x && cx.saturating_add(cw) <= clip_right {
            cell_set(p, clip, cx, y, ch, fg, bold);
        }
        col = col.saturating_add(cw);
    }
    col
}

fn right_put(p: &mut Pad<'_>, clip: Rect, right_excl: u16, y: u16, s: &str, fg: Color, bold: bool) {
    let w = width(s);
    let x = right_excl.saturating_sub(w);
    put(p, clip, x, y, w, s, fg, bold);
}

const ART_W: u16 = 27;
const ART_H: u16 = 17;
const RIDGE_COLS: usize = 27;
const DESIGN_COL_SPAN: f64 = 26.0;
const DESIGN_SKY_SPAN: f64 = 9.0;
const DESIGN_SKY: f64 = 10.0;

#[rustfmt::skip]
static FAR_RIDGE: [f64; RIDGE_COLS] = [
    5.0, 4.2, 5.4, 4.6, 5.8, 4.0, 4.8, 3.1, 2.2, 1.4, 0.8, 0.4, 0.0, 0.0, 0.0, 0.5, 1.0, 1.7, 2.5,
    3.4, 4.9, 3.8, 5.2, 4.3, 5.7, 4.6, 5.1,
];

#[rustfmt::skip]
static MID_RIDGE: [f64; RIDGE_COLS] = [
    3.4, 4.6, 3.0, 4.2, 3.5, 4.9, 3.3, 2.5, 1.6, 0.8, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.8, 1.7, 2.6,
    3.4, 4.8, 3.6, 4.4, 3.0, 4.7, 3.6, 3.2,
];

#[rustfmt::skip]
static NEAR_RIDGE: [f64; RIDGE_COLS] = [
    2.4, 1.8, 3.0, 2.2, 1.4, 2.8, 1.8, 0.9, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.9,
    1.8, 2.9, 2.0, 3.1, 2.0, 2.8, 1.9, 2.5,
];

#[rustfmt::skip]
const ICON_SLOTS: [(u16, u16); 8] = [
    (2, 1),
    (7, 0),
    (20, 0),
    (25, 1),
    (4, 3),
    (23, 3),
    (9, 2),
    (17, 2),
];

#[rustfmt::skip]
const STARS: [(u16, u16, bool); 13] = [
    (0, 0, false),
    (5, 0, false),
    (11, 0, true),
    (26, 0, false),
    (4, 1, false),
    (18, 1, false),
    (7, 2, false),
    (15, 2, false),
    (22, 2, true),
    (19, 3, false),
    (26, 3, false),
    (1, 4, false),
    (25, 4, false),
];

#[derive(Debug, Clone, Copy)]
struct SynthLayout {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    horizon: i32,
    cx: f64,
    sun_cy: f64,
    sun_ry: f64,
    sun_rx: f64,
}

#[derive(Debug, Clone, Copy)]
struct Ridge {
    profile: &'static [f64; RIDGE_COLS],
    top_glyph: char,
    base_glyph: char,
    top: Color,
    base: Color,
}

fn synth_layout(region: Rect) -> Option<SynthLayout> {
    if region.width < 16 || region.height < 4 {
        return None;
    }
    let w = i32::from(region.width.min(ART_W));
    let h = i32::from(region.height.min(ART_H));
    let x = i32::from(region.x);
    let y = i32::from(region.y) + i32::from(region.height) - h;
    let horizon = ((f64::from(h) * 0.59).floor() as i32).clamp(1, h - 2);
    let sky_h = f64::from(horizon);
    let sun_ry = (sky_h * 0.36).clamp(1.0, (sky_h - 0.6).max(0.6));
    let limit = ((f64::from(w) - 3.0).max(1.0) * 0.5).max(1.0);
    let sun_rx = (sun_ry * 2.45).min(limit);
    let cx = f64::from(x) + (f64::from(w) - 1.0) * 0.5;
    let sun_cy = f64::from(y + horizon) - 0.4 - sun_ry;
    Some(SynthLayout {
        x,
        y,
        w,
        h,
        horizon,
        cx,
        sun_cy,
        sun_ry,
        sun_rx,
    })
}

fn scale_col(col: u16, w: u16) -> u16 {
    if w <= 1 {
        return 0;
    }
    ((f64::from(col) * f64::from(w - 1)) / DESIGN_COL_SPAN).round() as u16
}

fn scale_sky_row(row: u16, horizon: i32) -> i32 {
    let span = f64::from((horizon - 1).max(1));
    let mapped = (f64::from(row) * span / DESIGN_SKY_SPAN).round() as i32;
    mapped.clamp(0, horizon - 1)
}

fn sky_bg(t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let violet = mix(BASE, PURPLE, 0.05 + 0.45 * t);
    mix(violet, ROSE, 0.26 * t * t)
}

fn lake_bg(t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    let dark = mix(BASE, PURPLE, 0.20 - 0.13 * t);
    mix(dark, CYAN, 0.05 * (1.0 - t))
}

fn sun_color(t: f64) -> Color {
    let t = t.clamp(0.0, 1.0);
    if t < 0.5 {
        mix(mix(ROSE, TEXT, 0.62), ROSE, t * 2.0)
    } else {
        mix(ROSE, mix(ROSE, PURPLE, 0.58), (t - 0.5) * 2.0)
    }
}

fn paint_backdrop(p: &mut Pad<'_>, region: Rect, lay: &SynthLayout) {
    let sky_span = f64::from((lay.horizon - 1).max(1));
    let lake_rows = lay.h - lay.horizon - 1;
    let lake_span = f64::from((lake_rows - 1).max(1));
    for ly in 0..lay.h {
        let bg = if ly < lay.horizon {
            sky_bg(f64::from(ly) / sky_span)
        } else if ly == lay.horizon {
            mix(mix(BASE, PURPLE, 0.24), CYAN, 0.14)
        } else {
            lake_bg(f64::from(ly - lay.horizon - 1) / lake_span)
        };
        for lx in 0..lay.w {
            shade(p, region, (lay.x + lx) as u16, (lay.y + ly) as u16, bg);
        }
    }
}

fn paint_stars(p: &mut Pad<'_>, region: Rect, lay: &SynthLayout) {
    let w = lay.w as u16;
    for &(col, row, bright) in &STARS {
        let ax = lay.x + i32::from(scale_col(col, w));
        let ay = lay.y + scale_sky_row(row, lay.horizon);
        let (ch, fg) = if bright {
            ('✦', mix(TEXT, ROSE, 0.38))
        } else {
            ('·', mix(PURPLE, TEXT, 0.45))
        };
        cell_set(p, region, ax as u16, ay as u16, ch, fg, bright);
    }
}

fn paint_sun(p: &mut Pad<'_>, region: Rect, lay: &SynthLayout, blocked: &mut Vec<(u16, u16)>) {
    let mut rows: Vec<(i32, Vec<i32>)> = Vec::new();
    for ly in 0..lay.horizon {
        let dy = f64::from(lay.y + ly) - lay.sun_cy;
        if dy.abs() > lay.sun_ry {
            continue;
        }
        let q = 1.0 - (dy / lay.sun_ry).powi(2);
        let half = lay.sun_rx * q.max(0.0).sqrt();
        let mut cols = Vec::new();
        for lx in 0..lay.w {
            let dx = f64::from(lay.x + lx) - lay.cx;
            if dx.abs() <= half + 1e-9 {
                cols.push(lay.x + lx);
            }
        }
        if !cols.is_empty() {
            rows.push((lay.y + ly, cols));
        }
    }
    let n = rows.len();
    if n == 0 {
        return;
    }
    let solid = (n / 2).max(1);
    let sky_span = f64::from((lay.horizon - 1).max(1));
    for (i, (ay, cols)) in rows.iter().enumerate() {
        let t = if n > 1 {
            i as f64 / (n - 1) as f64
        } else {
            0.5
        };
        let fg = sun_color(t);
        let striped = n > 1 && i >= solid;
        let glyph = if striped { '▀' } else { '█' };
        let gap = mix(sky_bg(f64::from(*ay - lay.y) / sky_span), BASE, 0.55);
        for &ax in cols {
            let ax = ax as u16;
            let ay = *ay as u16;
            shade(p, region, ax, ay, gap);
            cell_set(p, region, ax, ay, glyph, fg, false);
            blocked.push((ax, ay));
        }
    }
}

fn ridge_at(profile: &[f64; RIDGE_COLS], x: u16, w: u16) -> f64 {
    if w <= 1 {
        return profile[0];
    }
    let u = (f64::from(x) * DESIGN_COL_SPAN / f64::from(w - 1)).clamp(0.0, DESIGN_COL_SPAN);
    let i = (u.floor() as usize).min(RIDGE_COLS - 1);
    let next = (i + 1).min(RIDGE_COLS - 1);
    let f = u - i as f64;
    profile[i] + (profile[next] - profile[i]) * f
}

fn ridge_cell(ridge: &Ridge, depth: f64) -> (char, Color) {
    let glyph = if depth < 0.34 {
        ridge.top_glyph
    } else {
        ridge.base_glyph
    };
    (glyph, mix(ridge.top, ridge.base, depth.clamp(0.0, 1.0)))
}

fn paint_ridge(
    p: &mut Pad<'_>,
    region: Rect,
    lay: &SynthLayout,
    ridge: &Ridge,
    blocked: &mut Vec<(u16, u16)>,
) {
    let vscale = f64::from(lay.horizon) / DESIGN_SKY;
    let base = lay.horizon - 1;
    let w = lay.w as u16;
    for lx in 0..lay.w {
        let elev = ridge_at(ridge.profile, lx as u16, w) * vscale;
        let rows = elev.round() as i32;
        if rows <= 0 {
            continue;
        }
        let top = (lay.horizon - rows).max(0);
        if top > base {
            continue;
        }
        let span = f64::from((base - top).max(1));
        for ly in top..=base {
            let depth = f64::from(ly - top) / span;
            let (ch, fg) = ridge_cell(ridge, depth);
            let ax = (lay.x + lx) as u16;
            let ay = (lay.y + ly) as u16;
            cell_set(p, region, ax, ay, ch, fg, false);
            blocked.push((ax, ay));
        }
    }
}

fn paint_horizon(p: &mut Pad<'_>, region: Rect, lay: &SynthLayout) {
    let ay = (lay.y + lay.horizon) as u16;
    let half = f64::from(lay.w) * 0.5;
    for lx in 0..lay.w {
        let ax = lay.x + lx;
        let spread = ((f64::from(ax) - lay.cx).abs() / half).clamp(0.0, 1.0);
        let fg = if spread < 0.55 {
            mix(CYAN, TEXT, 0.42 * (1.0 - spread / 0.55))
        } else {
            mix(CYAN, PURPLE, 0.78 * (spread - 0.55) / 0.45)
        };
        cell_set(p, region, ax as u16, ay, '━', fg, spread < 0.55);
    }
}

fn paint_lake(p: &mut Pad<'_>, region: Rect, lay: &SynthLayout, clock: f64) {
    let lake_rows = lay.h - lay.horizon - 1;
    if lake_rows <= 0 {
        return;
    }
    let center = lay.cx.round() as i32;
    for d in 0..lake_rows {
        let ay = (lay.y + lay.horizon + 1 + d) as u16;
        let frac = f64::from(d + 1) / f64::from(lake_rows);
        let half = (lay.sun_rx * (1.0 - 0.74 * frac)).round() as i32;
        let phase = clock * 0.75 + f64::from(d) * 1.15;
        for dx in -half..=half {
            let ax = center + dx;
            if ax < lay.x || ax >= lay.x + lay.w {
                continue;
            }
            let edge = if half > 0 {
                f64::from(dx.abs()) / f64::from(half)
            } else {
                0.0
            };
            let lum = (f64::from(dx) * 0.95 + phase).sin();
            let cutoff = -0.42 + 0.62 * edge * edge;
            if dx != 0 && lum <= cutoff {
                continue;
            }
            let core = 1.0 - edge;
            let hue = (f64::from(dx) * 0.55 - clock * 0.9 + f64::from(d) * 1.35).sin();
            let pink = core * 1.25 + 0.30 * hue > 0.55;
            let glyph = if (pink && core > 0.55) || lum > 0.5 {
                '━'
            } else {
                '─'
            };
            let fg = if pink {
                mix(ROSE, TEXT, 0.18 + 0.32 * core)
            } else {
                mix(CYAN, TEXT, 0.05 + 0.20 * core)
            };
            cell_set(p, region, ax as u16, ay, glyph, fg, pink && core > 0.6);
        }
    }
}

fn place_clear(
    occupied: &mut Vec<(u16, u16)>,
    avoid: &[(u16, u16)],
    clip: Rect,
    fx: f64,
    fy: f64,
) -> Option<(u16, u16)> {
    if clip.width == 0 || clip.height == 0 {
        return None;
    }
    let min_x = i32::from(clip.x);
    let max_x = i32::from(clip.x.saturating_add(clip.width).saturating_sub(1));
    let min_y = i32::from(clip.y);
    let max_y = i32::from(clip.y.saturating_add(clip.height).saturating_sub(1));
    let sx = (fx.round() as i32).clamp(min_x, max_x);
    let sy = (fy.round() as i32).clamp(min_y, max_y);
    let max_r = (max_x - min_x).max(max_y - min_y);
    for r in 0..=max_r {
        for dy in -r..=r {
            for dx in -r..=r {
                if dx.abs() != r && dy.abs() != r {
                    continue;
                }
                let cx = sx + dx;
                let cy = sy + dy;
                if cx < min_x || cx > max_x || cy < min_y || cy > max_y {
                    continue;
                }
                let pos = (cx as u16, cy as u16);
                if !occupied.contains(&pos) && !avoid.contains(&pos) {
                    occupied.push(pos);
                    return Some(pos);
                }
            }
        }
    }
    None
}

fn profile_busy(rows: &[Chat], account: Account) -> usize {
    rows.iter()
        .filter(|r| {
            !r.child && r.busy && r.kind.eq_ignore_ascii_case("codex") && r.account == account
        })
        .count()
}

fn paint_icons(
    p: &mut Pad<'_>,
    region: Rect,
    lay: &SynthLayout,
    blocked: &[(u16, u16)],
    connected: &[Account],
) {
    let w = lay.w as u16;
    let mut occupied = Vec::new();
    let core_x = lay.x + i32::from(scale_col(13, w));
    let core_y = lay.y + scale_sky_row(1, lay.horizon);
    let mut spot = place_clear(
        &mut occupied,
        blocked,
        region,
        f64::from(core_x),
        f64::from(core_y),
    );
    if spot.is_none() {
        spot = place_clear(
            &mut occupied,
            &[],
            region,
            f64::from(core_x),
            f64::from(core_y),
        );
    }
    if let Some((mx, my)) = spot {
        cell_set(p, region, mx, my, '◉', mix(CYAN, TEXT, 0.45), true);
    }
    for &a in connected {
        let (col, row) = ICON_SLOTS[a.index() % ICON_SLOTS.len()];
        let px = lay.x + i32::from(scale_col(col, w));
        let py = lay.y + scale_sky_row(row, lay.horizon);
        let mut spot = place_clear(&mut occupied, blocked, region, f64::from(px), f64::from(py));
        if spot.is_none() {
            spot = place_clear(&mut occupied, &[], region, f64::from(px), f64::from(py));
        }
        if let Some((mx, my)) = spot {
            let icon = account_icon(a).chars().next().unwrap_or(' ');
            cell_set(p, region, mx, my, icon, account_color(a), true);
        }
    }
}

fn draw_constellation(p: &mut Pad<'_>, clock: f64, region: Rect, connected: &[Account]) {
    let Some(lay) = synth_layout(region) else {
        return;
    };
    paint_backdrop(p, region, &lay);
    paint_stars(p, region, &lay);
    let mut blocked = Vec::new();
    paint_sun(p, region, &lay, &mut blocked);
    let far = Ridge {
        profile: &FAR_RIDGE,
        top_glyph: '░',
        base_glyph: '▒',
        top: mix(PURPLE, ROSE, 0.48),
        base: mix(mix(PURPLE, ROSE, 0.20), BASE, 0.22),
    };
    let mid = Ridge {
        profile: &MID_RIDGE,
        top_glyph: '▒',
        base_glyph: '▓',
        top: mix(mix(PURPLE, BASE, 0.12), ROSE, 0.06),
        base: mix(PURPLE, BASE, 0.48),
    };
    let near = Ridge {
        profile: &NEAR_RIDGE,
        top_glyph: '▓',
        base_glyph: '█',
        top: mix(mix(PURPLE, BASE, 0.48), BASE, 0.25),
        base: mix(PURPLE, BASE, 0.78),
    };
    paint_ridge(p, region, &lay, &far, &mut blocked);
    paint_ridge(p, region, &lay, &mid, &mut blocked);
    paint_ridge(p, region, &lay, &near, &mut blocked);
    paint_horizon(p, region, &lay);
    paint_lake(p, region, &lay, clock);
    paint_icons(p, region, &lay, &blocked, connected);
}

impl App {
    pub(super) fn draw_accounts(&mut self, p: &mut Pad<'_>, x: u16) {
        self.add_hit = Rect::default();
        let clip = sidebar_clip(p, x);
        if clip.is_empty() {
            return;
        }
        clear_clip(p, clip);
        let left = x + 4;
        let right = x + 30;
        let cap = usize::from(p.h.saturating_sub(6) / 4);
        let profiles: Vec<_> = self.profiles().collect();
        let pos = profiles
            .iter()
            .position(|a| *a == self.account)
            .unwrap_or(0);
        let start = window(pos, profiles.len(), cap);
        let visible: Vec<Account> = profiles.iter().skip(start).take(cap).copied().collect();
        let count = visible.len();

        put(p, clip, left, 1, 7, "╱ CODEX", INK, true);
        right_put(p, clip, right, 1, "ЗАЛИШОК", MUTED, false);

        if count > 0 {
            let first_y = 3u16;
            let last_y = first_y + 4 * (count as u16 - 1);
            for row in first_y..=last_y {
                let t = if last_y > first_y {
                    (row - first_y) as f64 / (last_y - first_y) as f64
                } else {
                    0.0
                };
                let flow = if t < 0.5 {
                    mix(CYAN, PURPLE, t * 2.0)
                } else {
                    mix(PURPLE, ROSE, (t - 0.5) * 2.0)
                };
                let slot = if (row - first_y).is_multiple_of(4) {
                    Some(((row - first_y) / 4) as usize)
                } else {
                    None
                };
                let active_row = slot.and_then(|n| visible.get(n)).copied() == Some(self.account);
                let rail_color = if active_row {
                    mix(flow, account_color(self.account), 0.70)
                } else {
                    flow
                };
                put(p, clip, x + 2, row, 1, "│", rail_color, active_row);
                if let Some(n) = slot {
                    let a = visible[n];
                    let glyph = if count == 1 {
                        "─"
                    } else if n == 0 {
                        "┌"
                    } else if n + 1 == count {
                        "└"
                    } else {
                        "├"
                    };
                    let accent = account_color(a);
                    let color = if a == self.account {
                        mix(accent, INK, 0.30)
                    } else {
                        mix(flow, accent, 0.35)
                    };
                    put(p, clip, x + 3, row, 1, glyph, color, a == self.account);
                }
            }
        }

        for (n, &a) in visible.iter().enumerate() {
            let y = 3 + 4 * n as u16;
            let i = a.index();
            let q = self.quotas[i].value.as_ref();
            let active = a == self.account;
            let accent = account_color(a);
            let name = q
                .and_then(|v| v.get("alias"))
                .and_then(|v| v.as_str())
                .unwrap_or("Codex");
            if active {
                for row in 0..3u16 {
                    let ty = row as f64 / 2.0;
                    for col in 0..27u16 {
                        let tx = col as f64 / 26.0;
                        let bg = mix(
                            mix(BASE, PURPLE, 0.22),
                            accent,
                            0.06 + 0.10 * (1.0 - tx) + 0.08 * (1.0 - ty),
                        );
                        shade(p, clip, x + 4 + col, y + row, bg);
                    }
                }
            }
            put(
                p,
                clip,
                left,
                y,
                3,
                &format!("{} {}", account_icon(a), a.label()),
                accent,
                true,
            );
            put(
                p,
                clip,
                x + 9,
                y,
                18,
                name,
                if active { INK } else { TEXT },
                false,
            );
            if self.ready[i] {
                put(p, clip, x + 28, y, 1, "×", mix(MUTED, ROSE, 0.35), false);
            }
            if self.normal_list() {
                self.account_hits[i] = Rect::new(x, y, 30, 3);
            }
            let Some(data) = q.filter(|q| q["windows"].as_array().is_some_and(|w| !w.is_empty()))
            else {
                let msg = if !self.ready[i] {
                    "P → L  увійти"
                } else if self.quota_inflight[i] {
                    "оновлення…"
                } else {
                    "—   R оновити"
                };
                put(p, clip, x + 6, y + 1, 24, msg, MUTED, false);
                continue;
            };
            for (j, v) in data["windows"]
                .as_array()
                .into_iter()
                .flatten()
                .take(2)
                .enumerate()
            {
                let row = y + 1 + j as u16;
                put(p, clip, x + 6, row, 6, quota_label(v, j), MUTED, false);
                let pc = quota_left(v);
                let warn = pc.is_some_and(|p| p <= 10.0);
                let text_color = if warn {
                    ROSE
                } else if j == 0 {
                    mix(CYAN, PURPLE, 0.25)
                } else {
                    mix(ROSE, PURPLE, 0.25)
                };
                let track = mix(LOW, DIM, 0.30);
                let fill_color = |col: u16| -> Color {
                    if warn {
                        ROSE
                    } else if j == 0 {
                        mix(CYAN, PURPLE, col as f64 / 11.0 * 0.9)
                    } else {
                        mix(ROSE, PURPLE, col as f64 / 11.0 * 0.8)
                    }
                };
                let total = 12u32 * 8;
                let eighths = pc.map_or(0, |left| {
                    ((left.clamp(0.0, 100.0) / 100.0) * total as f64).round() as u32
                });
                let eighths = eighths.min(total);
                let full = (eighths / 8) as u16;
                let part = (eighths % 8) as usize;
                for col in 0..12u16 {
                    let (ch, color) = if col < full {
                        ('━', fill_color(col))
                    } else if col == full && part > 0 {
                        (if part <= 4 { '╸' } else { '━' }, fill_color(col))
                    } else {
                        ('─', track)
                    };
                    cell_set(p, clip, x + 13 + col, row, ch, color, false);
                }
                if let Some(pc) = pc {
                    right_put(p, clip, right, row, &format!("{pc:.0}%"), text_color, false);
                } else {
                    right_put(p, clip, right, row, "—", MUTED, false);
                }
            }
        }

        let footer_y = p.h.saturating_sub(3);
        let summary_y = footer_y.saturating_sub(1);
        let card_bottom = if count == 0 { 3 } else { 4 * count as u16 + 2 };
        let connected: Vec<Account> = Account::ALL
            .into_iter()
            .filter(|&a| !self.removed[a.index()] && self.ready[a.index()])
            .collect();
        let connected_count = connected.len();

        if summary_y >= card_bottom && summary_y < p.h {
            let busy = profile_busy(&self.rows, self.account);
            let accent = account_color(self.account);
            let left_text = format!(
                "{} {} · {} у роботі",
                account_icon(self.account),
                self.account.label(),
                busy
            );
            let right_text = format!("{}/{}", connected_count, Account::ALL.len());
            let rw = width(&right_text);
            let rx = right.saturating_sub(rw);
            let lmax = rx.saturating_sub(1).saturating_sub(left);
            put(p, clip, left, summary_y, lmax, &left_text, accent, true);
            put(
                p,
                clip,
                rx,
                summary_y,
                rw,
                &right_text,
                if connected_count == Account::ALL.len() {
                    CYAN
                } else {
                    MUTED
                },
                true,
            );
        }

        if summary_y > card_bottom && summary_y < p.h {
            let region_x = x + 4;
            let clip_right = clip.x.saturating_add(clip.width);
            let region_w = clip_right.saturating_sub(region_x).min(27);
            let region = Rect::new(
                region_x,
                card_bottom,
                region_w,
                summary_y.saturating_sub(card_bottom),
            )
            .intersection(clip);
            if region.height >= 4 && region.width >= 16 {
                draw_constellation(p, self.clock, region, &connected);
            }
        }

        if self.ready.contains(&false) || self.removed.contains(&true) {
            for col in 0..27u16 {
                let t = col as f64 / 26.0;
                let bg = mix(mix(BASE, PURPLE, 0.18), ROSE, 0.10 + 0.05 * (1.0 - t));
                shade(p, clip, x + 4 + col, footer_y, bg);
            }
            put(p, clip, x + 6, footer_y, 1, "+", ROSE, true);
            put(p, clip, x + 8, footer_y, 16, "Додати акаунт", INK, true);
            put(p, clip, x + 28, footer_y, 1, "›", ROSE, false);
            if self.normal_list() {
                self.add_hit = Rect::new(x, footer_y, 30, 1);
            }
        }

        let hint_y = footer_y.saturating_add(2);
        put(p, clip, x + 4, hint_y, 3, "Del", ROSE, true);
        put(p, clip, x + 7, hint_y, 12, "  прибрати  ", MUTED, false);
        put(p, clip, x + 19, hint_y, 1, "U", ROSE, true);
        put(p, clip, x + 20, hint_y, 10, " повернути", MUTED, false);
    }
    pub(super) fn draw_chats(&mut self, p: &mut Pad<'_>) {
        let (w, h) = (p.w, p.h);
        let layout = chat_layout(w, h);
        self.account_hits = [Rect::default(); 8];
        let clickable = self.normal_list();
        p.head("Розмови", self.clock, self.busy_count());
        let quota = if !self.account_ready(self.account) {
            format!("Codex {} · P → L увійти", self.account.label())
        } else {
            quota_text(self.account, self.quota_slot(self.account))
        };

        let active: Vec<String> = self
            .rows
            .iter()
            .filter(|r| !r.child && r.busy)
            .map(|r| name(r).to_string())
            .collect();
        let agents = if active.is_empty() {
            "агенти · немає активних".to_string()
        } else {
            format!("агенти ▶ {}", active.join(" · "))
        };
        let agent_color = if active.is_empty() { MUTED } else { CYAN };
        let searching = self.mode == Mode::Search;
        let show_query = searching || !self.filter.is_empty();
        let right_label = if show_query {
            if searching {
                format!("/ {}▌", self.filter)
            } else {
                format!("/ {}", self.filter)
            }
        } else {
            format!(
                "сцена · {}",
                NEW.get(self.nav.knobs[0]).copied().unwrap_or("—")
            )
        };
        let strip_y = layout.strip_y;
        let strip_end = w.saturating_sub(2);
        let region_end = if h < 20 {
            layout.art.x.saturating_sub(2).min(strip_end)
        } else {
            strip_end
        };
        let mut ax = STRIP_X.min(region_end);
        let mut strip_x = STRIP_X;
        if p.w == p.b.area.width {
            for account in Account::ALL {
                if self.removed[account.index()]
                    || account.index() >= 2
                        && !self.account_ready(account)
                        && account != self.account
                {
                    continue;
                }
                let label = format!(" {} ", account_icon(account));
                let lw = width(&label);
                let dw = lw.min(region_end.saturating_sub(ax));
                if dw > 0 {
                    let color = account_color(account);
                    let style = if self.account == account {
                        Style::new()
                            .fg(BASE)
                            .bg(color)
                            .add_modifier(ratatui::style::Modifier::BOLD)
                    } else {
                        Style::new().fg(color)
                    };
                    p.write(ax, strip_y, dw, &label, style);
                    if clickable {
                        self.account_hits[account_index(account)] = Rect::new(ax, strip_y, dw, 1);
                    }
                }
                ax = ax.saturating_add(lw).saturating_add(1).min(region_end);
            }

            strip_x = ax;
            if !self.removed[1] && !self.ready[1] && ax > STRIP_X && ax < region_end {
                p.text(9, strip_y, "!", ROSE);
                strip_x += 1;
            }
        }
        if h < 20 {
            let max = region_end.saturating_sub(strip_x);
            if max > 0 {
                if show_query {
                    let shown = tail_fit(&right_label, max);
                    let qw = width(shown);
                    let qx = region_end.saturating_sub(qw);
                    let left_room = qx.saturating_sub(strip_x).saturating_sub(2);
                    if left_room >= 8 {
                        p.clip(strip_x, strip_y, left_room, &agents, agent_color);
                    }
                    if qw > 0 {
                        p.clip(qx, strip_y, qw, shown, ROSE);
                    }
                } else {
                    p.clip(strip_x, strip_y, max, &agents, agent_color);
                }
            }
        } else {
            let avail = strip_end.saturating_sub(strip_x);
            if avail > 0 {
                let max_right = avail.saturating_sub(20).max(12).min(avail);
                let shown = tail_fit(&right_label, max_right);
                let rw = width(shown);
                let rx = strip_end.saturating_sub(rw);
                let agents_w = rx.saturating_sub(strip_x).saturating_sub(2);
                if agents_w > 0 {
                    p.clip(strip_x, strip_y, agents_w, &agents, agent_color);
                }
                if rw > 0 {
                    p.clip(
                        rx,
                        strip_y,
                        rw.min(strip_end.saturating_sub(rx)),
                        shown,
                        if show_query { ROSE } else { PURPLE },
                    );
                }
            }
        }

        if h < 20 {
            let max_q = region_end.saturating_sub(2);
            if max_q > 0 {
                p.clip(2, 3, max_q, &quota, CYAN);
            }
        }

        let names = source_tabs(&self.rows);
        let counts: Vec<usize> = (0..names.len())
            .map(|i| super::super::visible(&self.rows, i, &self.filter).len())
            .collect();
        let labels: Vec<String> = names
            .iter()
            .enumerate()
            .map(|(i, raw)| {
                format!(
                    " {} {} ",
                    tab_label(raw),
                    counts.get(i).copied().unwrap_or(0)
                )
            })
            .collect();
        let widths: Vec<u16> = labels.iter().map(|s| width(s).max(1)).collect();
        let chip_y = layout.chips_y;
        let chip_end = w.saturating_sub(2);
        let chip_avail = chip_end.saturating_sub(2);
        if !labels.is_empty() {
            let selected = self.tab.min(labels.len() - 1);
            let win = chip_window(&widths, &counts, selected, chip_avail);
            let mut x = 2u16.min(chip_end);
            if win.start > 0 {
                let ind = format!("‹{}", win.left);
                let iw = width(&ind);
                let room = chip_end.saturating_sub(x);
                let dw = iw.min(room);
                if dw > 0 {
                    p.write(x, chip_y, dw, &ind, Style::new().fg(MUTED));
                }
                x = x.saturating_add(iw).saturating_add(1).min(chip_end);
            }
            let right = (win.end < labels.len()).then(|| format!("{}›", win.right));
            let right_w = right.as_ref().map_or(0, |s| width(s));
            let right_x = chip_end.saturating_sub(right_w);
            let chip_limit = if right_w > 0 && right_x > x {
                right_x.saturating_sub(1)
            } else {
                chip_end
            };
            let mut cx = x;
            for i in win.start..win.end {
                if cx >= chip_limit {
                    break;
                }
                let Some(label) = labels.get(i) else { break };
                let Some(&lw) = widths.get(i) else { break };
                let room = chip_limit.saturating_sub(cx);
                let dw = lw.min(room);
                if dw > 0 {
                    let raw = names.get(i).map(String::as_str).unwrap_or("");
                    let color = if raw == "Усі" {
                        ROSE
                    } else {
                        provider_color(raw)
                    };
                    if i == selected {
                        p.write(
                            cx,
                            chip_y,
                            dw,
                            label,
                            Style::new()
                                .fg(BASE)
                                .bg(color)
                                .add_modifier(ratatui::style::Modifier::BOLD),
                        );
                    } else {
                        p.write(cx, chip_y, dw, label, Style::new().fg(color));
                    }
                }
                cx = cx.saturating_add(lw);
            }
            if let Some(ind) = right.as_ref()
                && right_w > 0
                && right_x >= x
                && right_x < chip_end
            {
                let dw = right_w.min(chip_end.saturating_sub(right_x));
                p.write(right_x, chip_y, dw, ind, Style::new().fg(MUTED));
            }
        }

        self.page = layout.rows_h as usize;
        let len = self.visible.len();
        let cap = layout.rows_h as usize;
        let rows_y = layout.rows_y;
        let wide = w >= 120;
        let show_details = w >= 84;
        let end = w.saturating_sub(1);
        let status_w: u16 = if wide { 13 } else { 2 };
        let time_x = 2u16.saturating_add(status_w);
        let title_x = time_x.saturating_add(6);
        let span = end.saturating_sub(2);
        let max_prov = self
            .visible
            .iter()
            .filter_map(|&i| self.rows.get(i))
            .map(|r| width(&title(r)))
            .max()
            .unwrap_or(8);
        let prov_cap = 14u16.min((span / 4).max(1));
        let prov_w = max_prov.clamp(7.min(prov_cap), prov_cap);
        let prov_x = end.saturating_sub(prov_w);
        let model_w = if show_details {
            18u16.min(span / 4).max(1)
        } else {
            0
        };
        let model_x = if show_details {
            prov_x.saturating_sub(model_w.saturating_add(1))
        } else {
            prov_x
        };
        let folder_w = if show_details {
            14u16.min(span / 4).max(1)
        } else {
            0
        };
        let folder_x = if show_details {
            model_x.saturating_sub(folder_w.saturating_add(1))
        } else {
            model_x
        };
        let title_end = if show_details {
            folder_x.saturating_sub(1)
        } else {
            prov_x.saturating_sub(1)
        };
        let title_w = title_end.saturating_sub(title_x);

        let head_y = layout.head_y;
        if head_y < h.saturating_sub(3) {
            if wide {
                p.clip(2, head_y, status_w, "СТАН", MUTED);
            } else {
                p.clip(2, head_y, 1, "·", MUTED);
            }
            p.clip(time_x, head_y, 5, "ЧАС", MUTED);
            if title_w > 0 {
                p.clip(title_x, head_y, title_w, "РОЗМОВА", MUTED);
            }
            if show_details {
                if folder_w > 0 {
                    p.clip(folder_x, head_y, folder_w, "ТЕКА", MUTED);
                }
                if model_w > 0 {
                    p.clip(model_x, head_y, model_w, "МОДЕЛЬ", MUTED);
                }
            }
            if prov_w > 0 {
                p.clip(prov_x, head_y, prov_w, "ДЖЕРЕЛО", MUTED);
            }
        }

        if len == 0 || cap == 0 {
            if len == 0 && cap > 0 {
                let msg = if self.rows.is_empty() {
                    "Чатів немає · N — новий Codex · O — OpenCode"
                } else if !self.filter.is_empty() {
                    "Нічого не знайдено · Esc очистити пошук"
                } else {
                    "У цьому джерелі немає розмов"
                };
                let y = rows_y.saturating_add((cap / 2) as u16);
                if y < h.saturating_sub(3) {
                    p.mid(w / 2, y, msg, MUTED);
                }
            }
        } else {
            let sel = self.idx.min(len - 1);
            let start = window(sel, len, cap);
            for offset in 0..cap {
                let pos = start.saturating_add(offset);
                let Some(&vis_idx) = self.visible.get(pos) else {
                    break;
                };
                let Some(row) = self.rows.get(vis_idx) else {
                    continue;
                };
                let y = rows_y.saturating_add(offset as u16);
                if y >= h.saturating_sub(3) {
                    break;
                }
                if layout.summary_y.is_some_and(|sy| y >= sy) {
                    break;
                }
                let picked = pos == sel;
                let accent = if row.busy { CYAN } else { row_color(row) };
                if picked {
                    p.highlight(1, y, w.saturating_sub(2), accent);
                }
                if wide {
                    let (st, sc) = status(row);
                    p.clip(2, y, status_w, st, sc);
                } else {
                    let (sym, sc) = indicator(row);
                    p.clip(2, y, 1, sym, sc);
                }
                let ts = stamp(row);
                p.clip(time_x, y, 5, &ts, if picked { TEXT } else { MUTED });
                let tstyle = if picked {
                    Style::new()
                        .fg(INK)
                        .add_modifier(ratatui::style::Modifier::BOLD)
                } else {
                    Style::new().fg(TEXT)
                };
                if title_w > 0 {
                    paint(p, title_x, y, title_w, name(row), tstyle, &self.filter);
                }
                if show_details && folder_w > 0 {
                    paint(
                        p,
                        folder_x,
                        y,
                        folder_w,
                        folder(row),
                        Style::new().fg(if picked { accent } else { MUTED }),
                        &self.filter,
                    );
                }
                let marked_model =
                    show_details && model_w > 0 && row.kind.eq_ignore_ascii_case("codex");
                if show_details && model_w > 0 {
                    let (model, color) = if marked_model {
                        (
                            format!("{} {}", account_icon(row.account), row.model),
                            row_color(row),
                        )
                    } else {
                        (row.model.clone(), if picked { TEXT } else { PURPLE })
                    };
                    paint(
                        p,
                        model_x,
                        y,
                        model_w,
                        &model,
                        Style::new().fg(color),
                        &self.filter,
                    );
                }
                if prov_w > 0 {
                    let prov = if marked_model {
                        "Codex".to_owned()
                    } else {
                        title(row)
                    };
                    paint(
                        p,
                        prov_x,
                        y,
                        prov_w,
                        &prov,
                        Style::new().fg(row_color(row)),
                        &self.filter,
                    );
                }
            }
        }

        if let Some(sy) = layout.summary_y
            && sy < h.saturating_sub(3)
        {
            let dx = 17u16;
            if len > 0 {
                let sel = self.idx.min(len - 1);
                if let Some(row) = self.visible.get(sel).and_then(|&i| self.rows.get(i)) {
                    let (st, sc) = status(row);
                    let max_left = end.saturating_sub(2);
                    p.clip(2, sy, 14u16.min(max_left), st, sc);
                    let pos = format!("{:02}/{:02}", sel.saturating_add(1), len);
                    let pw = width(&pos);
                    let px = end.saturating_sub(pw);
                    let limit = px.saturating_sub(2);
                    let region = limit.saturating_sub(dx);
                    if region > 0 {
                        let qw = width(&quota).min(region);
                        p.clip(dx, sy, qw, &quota, CYAN);
                        let detail_x = dx.saturating_add(qw).saturating_add(2);
                        let dw = limit.saturating_sub(detail_x);
                        if dw > 0 {
                            let detail = format!("{}  ·  {}", folder(row), row.model);
                            p.clip(detail_x, sy, dw, &detail, MUTED);
                        }
                    }
                    if px >= 2 && pw > 0 && px.saturating_add(pw) <= end {
                        p.clip(px, sy, pw, &pos, if row.busy { CYAN } else { ROSE });
                    }
                }
            } else {
                let max = end.saturating_sub(2).saturating_sub(2);
                if max > 0 {
                    p.clip(2, sy, max, &quota, CYAN);
                }
            }
        }

        if h >= 4 {
            let show_hints = self.nav.knobs[4] != 0;
            let mut keys: Vec<(&str, &str)> = Vec::with_capacity(8);
            keys.push(("P", "ліміти"));
            if show_hints {
                keys.push(("Пробіл", "карта"));
                keys.extend([
                    ("←→ Tab", "джерело"),
                    ("Enter", "чат"),
                    ("X", "копія в профіль"),
                    ("W", "агенти"),
                    ("/", "пошук"),
                    ("M", "дії"),
                    ("?", "довідка"),
                ]);
            }
            p.foot(&keys, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planner::Planner;
    use crate::vault::Vault;
    use ratatui::{Terminal, backend::TestBackend};
    use serde_json::json;

    fn no_catalog() -> Vec<Chat> {
        Vec::new()
    }

    fn fixture() -> (tempfile::TempDir, App) {
        let temp = tempfile::tempdir().unwrap();
        let vault = Vault::with_key(temp.path().join("test.sqlite"), [42; 32]);
        let mut a = App::with_state("", Planner::with_vault(vault), Settings::fixture());
        a.select_fn = |_| Ok(());
        a.open_fn = |_, _, _| Ok(());
        a.login_fn = |_| Ok(());
        a.available_fn = |account| account == Account::A;
        a.load_catalog = no_catalog;
        a.load_quota = |_| Ok(json!({}));
        a.ready = Account::ALL.map(|a| a == Account::A);
        a.quotas = Default::default();
        a.nav.map = false;
        let providers = [
            "codex", "opencode", "gemini", "claude", "cursor", "aider", "zed", "windsurf",
        ];
        a.rows = (0..24)
            .map(|i| Chat {
                id: i.to_string(),
                title: format!("Розмова {i}"),
                kind: providers[i % providers.len()].into(),
                detail: format!("~/Projects/proj{i}"),
                model: format!("model-{i}"),
                busy: i % 5 == 0,
                opened: i % 3 == 0,
                updated: 1700000000,
                ..Default::default()
            })
            .collect();
        a.refilter();
        (temp, a)
    }

    fn render(a: &mut App, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let mut p = Pad::new(f.buffer_mut());
            a.draw_chats(&mut p);
        })
        .unwrap();
        term.backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    fn assert_art_clear(a: &mut App, w: u16, h: u16) {
        let art = chat_art(w, h);
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let mut p = Pad::new(f.buffer_mut());
            a.draw_chats(&mut p);
        })
        .unwrap();
        let buf = term.backend().buffer();
        for y in art.y..art.y.saturating_add(art.height) {
            for x in art.x..art.x.saturating_add(art.width) {
                assert_eq!(
                    buf[(x, y)].symbol(),
                    " ",
                    "draw_chats wrote inside chat_art at {x},{y} on {w}x{h}"
                );
            }
        }
    }

    #[test]
    fn layout_art_and_rows_stay_separate() {
        for (w, h) in [
            (72u16, 14u16),
            (72, 20),
            (89, 38),
            (120, 20),
            (185, 38),
            (200, 14),
        ] {
            let l = chat_layout(w, h);
            assert_eq!(chat_art(w, h), l.art);
            assert!(!l.art.is_empty(), "{w}x{h} art empty");
            assert!(
                l.art.x.saturating_add(l.art.width) <= w,
                "{w}x{h} art out of width"
            );
            assert!(
                l.art.y.saturating_add(l.art.height) <= h,
                "{w}x{h} art out of height"
            );
            assert!(
                l.chips_y >= l.art.y + l.art.height,
                "{w}x{h} chips overlap art"
            );
            assert!(l.head_y > l.chips_y);
            assert!(l.rows_y > l.head_y);
            let footer = h - 3;
            assert!(l.rows_y + l.rows_h <= footer, "{w}x{h} rows overlap footer");
            assert!(l.rows_h > 0, "{w}x{h} no body rows");
            if let Some(sy) = l.summary_y {
                assert_eq!(sy, h - 4);
                assert!(l.rows_y + l.rows_h <= sy, "{w}x{h} rows overlap summary");
                assert!(sy < footer);
            }
            assert!(l.head_y < footer);
        }
        for (w, h) in [(72u16, 14u16), (89, 38), (185, 38)] {
            assert!(!chat_art(w, h).is_empty(), "{w}x{h}");
        }
    }

    #[test]
    fn chip_window_keeps_selection_visible_and_reserves_space() {
        let widths = [10u16; 5];
        let counts = [4usize, 3, 2, 5, 1];
        assert_eq!(
            chip_window(&[], &[], 0, 50),
            ChipWindow {
                start: 0,
                end: 0,
                left: 0,
                right: 0
            }
        );
        let all = chip_window(&[8, 8, 8], &[2, 1, 3], 1, 100);
        assert_eq!(
            all,
            ChipWindow {
                start: 0,
                end: 3,
                left: 0,
                right: 0
            }
        );
        let first = chip_window(&widths, &counts, 0, 30);
        assert_eq!(
            first,
            ChipWindow {
                start: 0,
                end: 2,
                left: 0,
                right: 8
            }
        );
        let last = chip_window(&widths, &counts, 4, 30);
        assert_eq!(
            last,
            ChipWindow {
                start: 3,
                end: 5,
                left: 9,
                right: 0
            }
        );
        for sel in 0..widths.len() {
            for avail in [0u16, 5, 14, 23, 30, 45, 100] {
                let win = chip_window(&widths, &counts, sel, avail);
                assert!(win.start <= sel && sel < win.end, "sel {sel} avail {avail}");
                let expected_left: usize = counts[..win.start].iter().sum();
                let expected_right: usize = counts[win.end..].iter().sum();
                assert_eq!(win.left, expected_left);
                assert_eq!(win.right, expected_right);
                if avail >= 30 {
                    let content: usize =
                        widths[win.start..win.end].iter().map(|&v| v as usize).sum();
                    let lc = if win.start > 0 {
                        hidden_width(win.left) as usize + 1
                    } else {
                        0
                    };
                    let rc = if win.end < widths.len() {
                        hidden_width(win.right) as usize + 1
                    } else {
                        0
                    };
                    assert!(
                        content + lc + rc <= avail as usize,
                        "sel {sel} avail {avail}"
                    );
                }
            }
        }
    }

    #[test]
    fn narrow_header_gap_and_space_hint_follow_hint_setting() {
        let (_tmp, mut a) = fixture();
        a.nav.knobs[4] = 1;
        let out = render(&mut a, 89, 38);
        assert!(!out.contains("СТЧАС"), "narrow status header runs into ЧАС");
        assert!(out.contains("Пробіл"), "space hint missing at 89x38");
        assert!(out.contains("карта"), "space hint label missing at 89x38");
        let out = render(&mut a, 72, 14);
        assert!(out.contains("Пробіл"), "space hint missing at 72x14");
        assert!(out.contains("карта"), "space hint label missing at 72x14");

        a.nav.knobs[4] = 0;
        let out = render(&mut a, 89, 38);
        assert!(
            !out.contains("Пробіл"),
            "space hint shown while hints hidden"
        );
    }

    #[test]
    fn chats_render_across_required_layouts_with_many_providers() {
        let (_tmp, mut a) = fixture();
        assert!(source_tabs(&a.rows).len() >= 5);
        for (w, h) in [(72u16, 14u16), (89, 38), (185, 38)] {
            let out = render(&mut a, w, h);
            assert!(!out.trim().is_empty());
            assert!(out.contains("Розмови"), "header missing at {w}x{h}");
            assert!(out.contains("Усі"), "chips missing at {w}x{h}");
            assert!(out.contains("Codex"), "source chip missing at {w}x{h}");
            assert!(out.contains("Розмова 0"), "selected row missing at {w}x{h}");
            assert!(!chat_art(w, h).is_empty());
            assert_eq!(a.page, chat_layout(w, h).rows_h as usize);
            if w == 72 {
                assert!(!out.contains("proj0"), "compact should hide folder");
            } else {
                assert!(out.contains("proj0"), "folder missing at {w}x{h}");
                assert!(out.contains("model-0"), "model missing at {w}x{h}");
            }
            assert_art_clear(&mut a, w, h);
        }
    }

    fn row(a: &mut App, w: u16, h: u16, y: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let mut p = Pad::new(f.buffer_mut());
            a.draw_chats(&mut p);
        })
        .unwrap();
        let buf = term.backend().buffer();
        (0..w).map(|x| buf[(x, y)].symbol()).collect()
    }

    #[test]
    fn sidebar_profiles_render_and_select() {
        let (_t, mut a) = fixture();
        a.ready = [true; 8];
        a.quotas[2].value = Some(json!({"alias":"nova","windows":[{"used":50},{"used":100}]}));
        a.account = Account::C;
        let mut term = Terminal::new(TestBackend::new(144, 40)).unwrap();
        term.draw(|f| a.draw(f)).unwrap();
        let buf = term.backend().buffer();
        let contents: String = buf.content.iter().map(|c| c.symbol()).collect();
        assert!(
            contents.contains("nova")
                && contents.contains("━━━━━━──────")
                && contents.contains("50%")
        );
        assert!(!contents.contains('░') && !contents.contains('▰'));
        let hit = a.account_hits[7];
        assert!(hit.x == 0 && hit.height == 3);
        a.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x,
            row: hit.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(a.account, Account::H);
        a.toggle_account();
        assert_eq!(a.account, Account::A);
    }
    #[test]
    fn quota_readout_is_visible_on_chats_and_keyed_by_account() {
        let (_tmp, mut a) = fixture();
        let empty = QuotaSlot::default();
        assert_eq!(quota_text(Account::A, &empty), "Ліміти Codex A —");
        let full = QuotaSlot {
            value: Some(json!({"windows": [{"used": 50.0}, {"used": 25.0}]})),
            error: None,
            loaded: true,
        };
        assert_eq!(
            quota_text(Account::B, &full),
            "Codex B 5 год 50% · 7 днів 75%"
        );
        let broken = QuotaSlot {
            value: None,
            error: Some("x".into()),
            loaded: true,
        };
        assert_eq!(quota_text(Account::B, &broken), "Codex B — помилка");
        a.quotas[0].value = Some(json!({
            "windows": [
                {"label": "5 год", "used": 18.0},
                {"label": "7 днів", "used": 36.0}
            ]
        }));
        a.quotas[0].loaded = true;
        a.quotas[1].value = Some(json!({"windows": [{"label": "5 год", "used": 10.0}]}));
        a.quotas[1].loaded = true;
        a.ready[1] = true;
        let text_a = "Codex A 5 год 82% · 7 днів 64%";
        let text_b = "Codex B 5 год 90%";
        assert_eq!(quota_text(Account::A, a.quota_slot(Account::A)), text_a);
        assert_eq!(quota_text(Account::B, a.quota_slot(Account::B)), text_b);
        a.account = Account::A;
        for (w, h) in [(72u16, 14u16), (89, 38)] {
            let out = render(&mut a, w, h);
            assert!(out.contains(text_a), "A quota missing at {w}x{h}");
            assert_art_clear(&mut a, w, h);
        }
        a.account = Account::B;
        for (w, h) in [(72u16, 14u16), (89, 38)] {
            let out = render(&mut a, w, h);
            assert!(out.contains(text_b), "B quota missing at {w}x{h}");
            assert!(!out.contains(text_a), "A quota shown while B is selected");
            assert_art_clear(&mut a, w, h);
        }
    }

    #[test]
    fn account_chips_have_clipped_hits_and_offset_the_agent_strip() {
        let (_tmp, mut a) = fixture();
        a.quotas[0].value = Some(json!({"windows": [{"label": "5 год", "used": 18.0}]}));
        a.quotas[0].loaded = true;
        for (w, h) in [(72u16, 14u16), (89, 38), (185, 38)] {
            a.account = Account::A;
            let strip = row(&mut a, w, h, chat_layout(w, h).strip_y);
            assert!(
                strip.contains(" ★ "),
                "A chip missing at {w}x{h}: {strip:?}"
            );
            assert!(
                strip.contains(" ▲ "),
                "B chip missing at {w}x{h}: {strip:?}"
            );
            let hits = a.account_hits;
            assert!(hits[2..].iter().all(|r| r.is_empty()));
            for (i, hit) in hits[..2].iter().enumerate() {
                assert!(
                    hit.width > 0 && hit.height == 1 && hit.x >= STRIP_X,
                    "hit {i} invalid at {w}x{h}: {hits:?}"
                );
                assert!(
                    hit.x + hit.width <= w - 2,
                    "hit {i} outside strip at {w}x{h}: {hits:?}"
                );
            }
            assert!(
                hits[0].x + hits[0].width <= hits[1].x,
                "hits overlap at {w}x{h}: {hits:?}"
            );
            let pos = strip.find("агенти").expect("agent strip missing");
            let col = unicode_width::UnicodeWidthStr::width(&strip[..pos]);
            assert!(
                col >= usize::from(STRIP_X + ACCOUNT_STRIP),
                "agent strip under profile chips at {w}x{h}: col {col}"
            );
            a.account = Account::B;
            let strip = row(&mut a, w, h, chat_layout(w, h).strip_y);
            assert!(strip.contains(" ★ ") && strip.contains(" ▲ "), "{w}x{h}");
            assert_eq!(a.account_hits[0], hits[0], "A hit moved at {w}x{h}");
            assert_eq!(a.account_hits[1], hits[1], "B hit moved at {w}x{h}");
            let foot = row(&mut a, w, h, h - 1);
            assert!(
                foot.contains("ліміти"),
                "P limits hint missing at {w}x{h}: {foot:?}"
            );
        }
        // At a very narrow width the A chip is clipped and B is not clickable.
        let _ = row(&mut a, 18, 14, chat_layout(18, 14).strip_y);
        let hits = a.account_hits;
        assert_eq!(
            hits[0],
            Rect::new(STRIP_X, chat_layout(18, 14).strip_y, 2, 1)
        );
        assert_eq!(hits[1], Rect::default());
        let strip = row(&mut a, 18, 14, chat_layout(18, 14).strip_y);
        assert!(!strip.contains('!'), "clipped indicator drawn: {strip:?}");
        a.ready[1] = true;
        let strip = row(&mut a, 89, 38, chat_layout(89, 38).strip_y);
        assert!(strip.contains(" ▲ ") && !strip.contains('!'), "{strip:?}");
        a.ready[1] = false;
        let strip = row(&mut a, 89, 38, chat_layout(89, 38).strip_y);
        assert!(strip.contains(" ▲ !"), "B! indicator missing: {strip:?}");
    }

    #[test]
    fn direct_draw_chats_exposes_hits_only_in_normal_list() {
        let (_tmp, mut a) = fixture();
        for mode in [Mode::Menu, Mode::Search, Mode::Quota, Mode::Help] {
            a.mode = mode;
            let _ = render(&mut a, 89, 38);
            assert_eq!(a.account_hits, [Rect::default(); 8], "{mode:?}");
        }
        a.mode = Mode::List;
        a.nav.map = true;
        let _ = render(&mut a, 89, 38);
        assert_eq!(a.account_hits, [Rect::default(); 8], "map");
        a.nav.map = false;
        a.nav.full = true;
        let _ = render(&mut a, 89, 38);
        assert_eq!(a.account_hits, [Rect::default(); 8], "full");
        a.nav.full = false;
        let _ = render(&mut a, 89, 38);
        assert!(a.account_hits[0].width > 0 && a.account_hits[1].width > 0);
    }

    #[test]
    fn header_agents_strip_uses_all_busy_rows() {
        let (_tmp, mut a) = fixture();
        a.tab = 1; // codex only
        a.refilter();
        let out = render(&mut a, 89, 38);
        assert!(
            out.contains("Розмова 5"),
            "busy row outside the current tab missing from the agents strip"
        );
        assert!(out.contains("агенти ▶"));
        let out = render(&mut a, 72, 14);
        assert!(out.contains("агенти ▶"));
        assert!(out.contains("Розмова 5"));
    }

    #[test]
    fn chats_search_selection_overflow_and_empty_states_render() {
        let (_tmp, mut a) = fixture();
        a.mode = Mode::Search;
        a.filter = "Розмова 1".into();
        a.refilter();
        let out = render(&mut a, 89, 38);
        assert!(out.contains("/ Розмова 1▌"));
        assert!(out.contains("Розмова 1"));

        a.mode = Mode::List;
        let out = render(&mut a, 89, 38);
        assert!(out.contains("/ Розмова 1"));
        assert!(!out.contains("/ Розмова 1▌"));

        a.filter.clear();
        let last = source_tabs(&a.rows).len() - 1;
        a.tab = last;
        a.refilter();
        let out = render(&mut a, 72, 14);
        let label = tab_label(&source_tabs(&a.rows)[last]);
        assert!(
            out.contains(&label),
            "selected chip {label} clipped at 72x14"
        );
        assert!(
            out.contains("›") || out.contains("‹"),
            "overflow indicator missing"
        );

        a.filter = "zzzz".into();
        a.refilter();
        let out = render(&mut a, 89, 38);
        assert!(out.contains("Нічого не знайдено"));

        a.filter.clear();
        a.rows.clear();
        a.visible.clear();
        a.idx = 0;
        a.tab = 0;
        a.refilter();
        let out = render(&mut a, 72, 14);
        assert!(out.contains("Чатів немає"));
        assert!(out.contains("Розмови"));
    }

    fn render_sidebar_raw(a: &mut App, w: u16, h: u16) -> (Vec<String>, bool) {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            {
                let buf = f.buffer_mut();
                for y in 0..h {
                    for x in 31..w {
                        if let Some(cell) = buf.cell_mut((x, y)) {
                            cell.set_char('§')
                                .set_fg(Color::Rgb(1, 2, 3))
                                .set_bg(Color::Rgb(9, 8, 7));
                        }
                    }
                }
            }
            let mut p = Pad::new(f.buffer_mut());
            p.w = 31;
            a.draw_accounts(&mut p, 0);
        })
        .unwrap();
        let buf = term.backend().buffer();
        let mut sentinel = true;
        for y in 0..h {
            for x in 31..w {
                if buf[(x, y)].symbol() != "§" {
                    sentinel = false;
                }
            }
        }
        let rows: Vec<String> = (0..h)
            .map(|y| (0..31.min(w)).map(|x| buf[(x, y)].symbol()).collect())
            .collect();
        (rows, sentinel)
    }

    #[test]
    fn sidebar_draws_strictly_inside_columns_0_to_30() {
        let (_t, mut a) = fixture();
        a.ready = [true; 8];
        a.removed[5] = true;
        a.ready[5] = false;
        a.account = Account::C;
        a.quotas[2].value = Some(json!({
            "alias": "nova",
            "windows": [{"used": 50}, {"used": 30}]
        }));
        a.clock = 1.3;
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 44);
        assert!(sentinel, "sidebar spilled past column 30");
        let all = rows.join("\n");
        for needle in [
            "nova",
            "50%",
            "70%",
            "Додати акаунт",
            "Del",
            "у роботі",
            "7/8",
            "◉",
            "━",
            "─",
        ] {
            assert!(
                all.contains(needle),
                "missing {needle:?} in sidebar:\n{all}"
            );
        }

        let (_t2, mut b) = fixture();
        b.ready = [false; 8];
        for idx in [0, 2, 4] {
            b.ready[idx] = true;
        }
        b.account = Account::C;
        b.quotas[2].value = Some(json!({
            "alias": "orelia",
            "windows": [{"used": 0}, {"used": 100}]
        }));
        b.clock = 4.2;
        let (rows, sentinel) = render_sidebar_raw(&mut b, 100, 38);
        assert!(sentinel, "sidebar spilled past column 30 at 38 rows");
        let all = rows.join("\n");
        for needle in [
            "orelia",
            "100%",
            "0%",
            "Додати акаунт",
            "Del",
            "у роботі",
            "3/8",
            "◉",
            "━━━━━━━━━━━━",
            "────────────",
        ] {
            assert!(
                all.contains(needle),
                "missing {needle:?} in sidebar:\n{all}"
            );
        }
    }

    #[test]
    fn sidebar_quota_meters_are_single_width_and_precise() {
        let (_t, mut a) = fixture();
        a.ready = [true; 8];
        a.account = Account::A;
        a.quotas[0].value = Some(json!({
            "windows": [{"used": 100}, {"used": 0}]
        }));
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 40);
        assert!(sentinel);
        let zero = &rows[4];
        let hundred = &rows[5];
        assert!(zero.contains("────────────"), "0% track missing: {zero:?}");
        assert!(zero.contains("0%"), "0% text missing: {zero:?}");
        assert!(
            !zero.contains('━') && !zero.contains('█') && !zero.contains('▁'),
            "0% drew filled cells: {zero:?}"
        );
        assert!(
            hundred.contains("━━━━━━━━━━━━"),
            "100% fill missing: {hundred:?}"
        );
        assert!(hundred.contains("100%"), "100% text missing: {hundred:?}");
        assert!(
            !hundred.contains('─') && !hundred.contains('█') && !hundred.contains('▁'),
            "100% left track cells: {hundred:?}"
        );
        let all = rows.join("\n");
        assert!(!all.contains('░') && !all.contains('▰'));

        a.quotas[0].value = Some(json!({"windows": [{"used": 62.5}]}));
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 40);
        assert!(sentinel);
        let frac = &rows[4];
        assert!(
            frac.contains("━━━━╸───────"),
            "fractional meter wrong: {frac:?}"
        );
        let pct = format!("{:.0}%", 37.5f64);
        assert!(frac.contains(&pct), "fractional percent missing: {frac:?}");

        a.quotas[0].value = Some(json!({"windows": [{"used": 50}]}));
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 40);
        assert!(sentinel);
        let half = &rows[4];
        assert!(half.contains("━━━━━━──────"), "half meter wrong: {half:?}");
        assert!(half.contains("50%"), "half percent missing: {half:?}");

        a.quotas[0].value = Some(json!({"windows": [{"used": 43.75}]}));
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 40);
        assert!(sentinel);
        let upper_partial = &rows[4];
        assert!(
            upper_partial.contains("━━━━━━━─────"),
            "5..7 eighth partial should render heavy: {upper_partial:?}"
        );
        assert!(
            upper_partial.contains("56%"),
            "56% text missing: {upper_partial:?}"
        );
    }

    #[test]
    fn sidebar_empty_and_loading_quota_states_render() {
        let (_t, mut a) = fixture();
        a.account = Account::A;
        a.quotas[1].value = None;
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 38);
        assert!(sentinel);
        assert!(
            rows[3].contains('×'),
            "ready A close missing: {:?}",
            rows[3]
        );
        assert!(
            !rows[7].contains('×'),
            "unready B shows close glyph: {:?}",
            rows[7]
        );
        assert!(
            rows[8].contains("P → L  увійти"),
            "unready hint missing: {:?}",
            rows[8]
        );

        a.ready[1] = true;
        a.quota_inflight[1] = true;
        a.quotas[1].value = Some(json!({"windows": []}));
        let (rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert!(
            rows[8].contains("оновлення…"),
            "inflight hint missing: {:?}",
            rows[8]
        );
        assert!(
            rows[7].contains('×'),
            "ready B close missing: {:?}",
            rows[7]
        );

        a.quota_inflight[1] = false;
        a.quotas[1].loaded = true;
        a.quotas[1].value = Some(json!({"windows": []}));
        let (rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert!(
            rows[8].contains("—   R оновити"),
            "empty refresh hint missing: {:?}",
            rows[8]
        );
        a.quotas[1].value = None;
        let (rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert!(
            rows[8].contains("—   R оновити"),
            "loaded refresh hint missing: {:?}",
            rows[8]
        );
    }

    #[test]
    fn sidebar_close_select_and_add_controls_follow_geometry() {
        let (_t, mut a) = fixture();
        a.ready = [true; 8];
        a.account = Account::A;
        a.quotas[2].value = Some(json!({"alias": "nova", "windows": [{"used": 50}]}));
        let (rows, sentinel) = render_sidebar_raw(&mut a, 80, 38);
        assert!(sentinel);
        assert_eq!(rows[3].chars().nth(28), Some('×'));
        let hit = a.account_hits[7];
        assert_eq!(hit, Rect::new(0, 31, 30, 3));
        for col in [27u16, 28, 29] {
            a.confirm_remove = None;
            a.account = Account::A;
            a.mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: hit.x + col,
                row: hit.y,
                modifiers: KeyModifiers::NONE,
            });
            assert_eq!(a.confirm_remove, Some(Account::H), "close col {col}");
            assert_eq!(a.account, Account::A, "close col {col} changed selection");
        }
        a.confirm_remove = None;
        a.account = Account::A;
        a.mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: hit.x + 28,
            row: hit.y + 1,
            modifiers: KeyModifiers::NONE,
        });
        assert_eq!(a.account, Account::H, "body row must select H");

        a.account = Account::A;
        a.ready[7] = false;
        let (rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert_eq!(a.add_hit, Rect::new(0, 35, 30, 1));
        assert!(rows[35].contains("Додати акаунт"), "{:?}", rows[35]);
        assert_eq!(rows[35].chars().nth(6), Some('+'));
        assert_eq!(rows[35].chars().nth(28), Some('›'));

        a.ready = [true; 8];
        let (_rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert_eq!(a.add_hit, Rect::default(), "hidden add still clickable");

        a.ready[7] = false;
        a.mode = Mode::Menu;
        let (_rows, _) = render_sidebar_raw(&mut a, 80, 38);
        assert_eq!(a.add_hit, Rect::default(), "non-list add hit exposed");
        a.mode = Mode::List;
    }

    #[test]
    fn sidebar_summary_constellation_and_capacity_work() {
        let (_t, mut a) = fixture();
        a.ready = [false; 8];
        for idx in [0, 2, 4] {
            a.ready[idx] = true;
        }
        a.account = Account::C;
        a.clock = 0.7;
        a.rows = vec![
            Chat {
                id: "1".into(),
                kind: "codex".into(),
                account: Account::C,
                busy: true,
                ..Default::default()
            },
            Chat {
                id: "2".into(),
                kind: "codex".into(),
                account: Account::C,
                busy: true,
                ..Default::default()
            },
            Chat {
                id: "3".into(),
                kind: "codex".into(),
                account: Account::C,
                busy: true,
                child: true,
                ..Default::default()
            },
            Chat {
                id: "4".into(),
                kind: "codex".into(),
                account: Account::A,
                busy: true,
                ..Default::default()
            },
            Chat {
                id: "5".into(),
                kind: "opencode".into(),
                account: Account::C,
                busy: true,
                ..Default::default()
            },
        ];
        a.refilter();
        let (rows, sentinel) = render_sidebar_raw(&mut a, 90, 38);
        assert!(sentinel);
        let all = rows.join("\n");
        assert!(all.contains("◆ C · 2 у роботі"), "{all}");
        assert!(rows[34].contains("◆ C · 2 у роботі"), "{:?}", rows[34]);
        assert!(rows[34].contains("3/8"), "{:?}", rows[34]);
        let region: String = rows[18..34].concat();
        assert!(
            region.contains('◉'),
            "core missing in constellation: {region:?}"
        );
        for icon in ["★", "◆", "✚"] {
            assert!(
                region.contains(icon),
                "connected icon {icon} missing in constellation: {region:?}"
            );
        }
        for icon in ["▲", "●", "■", "☾", "✿"] {
            assert!(
                !region.contains(icon),
                "unconnected icon {icon} in constellation: {region:?}"
            );
        }

        a.ready = [true; 8];
        a.removed = [false; 8];
        a.account = Account::A;
        a.clock = 1.0;
        let (_rows, sentinel) = render_sidebar_raw(&mut a, 90, 38);
        assert!(sentinel);
        let hits: Vec<Rect> = a
            .account_hits
            .iter()
            .copied()
            .filter(|r| r.width > 0 && r.height > 0)
            .collect();
        assert_eq!(hits.len(), 8, "capacity must keep 8 profiles at 38 rows");
        for (i, hit) in a.account_hits.iter().enumerate() {
            assert_eq!(*hit, Rect::new(0, 3 + 4 * i as u16, 30, 3));
        }
        for i in 0..8 {
            for j in (i + 1)..8 {
                let ra = a.account_hits[i];
                let rb = a.account_hits[j];
                let apart = ra.x + ra.width <= rb.x
                    || rb.x + rb.width <= ra.x
                    || ra.y + ra.height <= rb.y
                    || rb.y + rb.height <= ra.y;
                assert!(apart, "hits {i} and {j} overlap: {ra:?} {rb:?}");
            }
        }
    }
}
