use super::*;
use crate::space::DIM;

const PI: f64 = std::f64::consts::PI;
const SHORT: [&str; 5] = ["Чати", "План", "ШІ", "Сцени", "Пульт"];
const FOOT_WIDE: [(&str, &str); 5] = [
    ("← →", "рух"),
    ("Space · Enter", "підтвердити"),
    ("[ ]", "тема"),
    ("Esc", "назад"),
    ("Q", "вихід"),
];
const FOOT_SMALL: [(&str, &str); 5] = [
    (" [ ]", "тема"),
    ("←→", "рух"),
    ("␣/Enter", "далі"),
    ("Esc", "назад"),
    ("Q", "вихід"),
];
// Points on the actual limbs of the native sakura tree, in its fx/fy space
// (-1..1 across, bottom..top).  The small variant lifts the right-hand branch
// a little so strings still reach plaques on a 14-row screen.
const BRANCH: [(f64, f64); 5] = [
    (-0.765, 0.32),
    (-0.445, 0.635),
    (0.0, 0.68),
    (0.43, 0.69),
    (0.715, 0.165),
];
const BRANCH_SMALL: [(f64, f64); 5] = [
    (-0.765, 0.32),
    (-0.445, 0.635),
    (0.0, 0.68),
    (0.43, 0.69),
    (0.60, 0.35),
];

fn wlen(s: &str) -> u16 {
    crate::space::len(s)
}

fn boxed(p: &Pad<'_>, x: u16, y: u16, w: u16, h: u16) -> Rect {
    let x = x.min(p.w);
    let y = y.min(p.h);
    let w = w.min(p.w - x);
    let h = h.min(p.h - y);
    Rect::new(x, y, w, h)
}

fn clear_box(p: &mut Pad<'_>, x: u16, y: u16, w: u16, h: u16) {
    let r = boxed(p, x, y, w, h);
    p.clear(r);
}

fn compact(p: &Pad<'_>) -> bool {
    p.w < 80 || p.h < 24
}

fn slot(p: &Pad<'_>, i: usize, margin: f64) -> f64 {
    margin + (p.w as f64 - 2.0 * margin) * (i as f64 + 0.5) / PAGES.len() as f64
}

fn summary(app: &App, i: usize) -> String {
    match i {
        0 => format!(
            "Чатів {}  ·  Активних {}",
            app.rows.iter().filter(|r| !r.child).count(),
            app.busy_count()
        ),
        1 => format!("На сьогодні  {}", app.planner.pending_today()),
        2 => "3 режими".into(),
        3 => format!("{} сцен  ·  галерея", NEW.len()),
        _ => format!("{} регуляторів", LENGTH.len()),
    }
}

fn heading(app: &App, p: &mut Pad<'_>, theme: usize, color: Color) {
    p.bold(2, 2, NEW[theme], color);
    let counter = format!("{:02} / 05", app.nav.dest.min(PAGES.len() - 1) + 1);
    p.right(p.w.saturating_sub(2), 2, &counter, CYAN);
}

fn readout(app: &App, p: &mut Pad<'_>, y: u16) {
    let i = app.nav.dest.min(PAGES.len() - 1);
    let name = PAGES[i];
    let s = summary(app, i);
    let n = wlen(name);
    let m = wlen(&s);
    let total = n.saturating_add(3).saturating_add(m);
    if total.saturating_add(4) > p.w {
        let x = p.w.saturating_sub(total) / 2;
        p.bold(x, y, name, ROSE);
        p.text(x.saturating_add(n).saturating_add(3), y, &s, CYAN);
        return;
    }
    let x = (p.w - total) / 2;
    clear_box(
        p,
        x.saturating_sub(2),
        y,
        total.saturating_add(4).min(p.w),
        1,
    );
    p.bold(x, y, name, ROSE);
    p.text(x + n, y, " · ", DIM);
    p.text(x + n + 3, y, &s, CYAN);
}

fn footnote(app: &App, p: &mut Pad<'_>, y: u16) {
    let i = app.nav.dest.min(PAGES.len() - 1);
    let s = summary(app, i);
    let sw = wlen(&s);
    if sw.saturating_add(2) > p.w {
        p.mid(p.w / 2, y, &s, CYAN);
        return;
    }
    let x = (p.w - sw) / 2;
    clear_box(p, x.saturating_sub(2), y, sw.saturating_add(4).min(p.w), 1);
    p.text(x, y, &s, CYAN);
}

// Triangular wave with period 2: +1 at even integers, -1 at odd ones.
fn zig(t: f64) -> f64 {
    let u = t * 0.5 + 0.25;
    1.0 - 4.0 * (u - u.floor() - 0.25).abs()
}

fn helix_row(x_cell: f64, strip: Rect, clock: f64, turn: f64) -> f64 {
    let w = strip.width.max(1) as f64;
    let h = strip.height.max(1) as f64;
    let i = x_cell - strip.x as f64;
    let phi = 2.85 * (i + 0.5 - w * 0.5) / h - (0.30 * clock + 4.35 * turn);
    let y_half = 0.44 * phi.sin();
    strip.y as f64 + (y_half + 1.0) * h * 0.5 - 0.5
}

pub(super) fn draw(app: &App, p: &mut Pad<'_>, theme: usize, pos: f64) {
    if theme == 3 || theme >= NEW.len() || p.w < 72 || p.h < 14 {
        return;
    }
    p.head("О Р Б І Т А", app.clock, app.busy_count());
    match theme {
        0 => draw_0(app, p, pos),
        1 => draw_1(app, p, pos),
        2 => draw_2(app, p, pos),
        4 => draw_4(app, p, pos),
        5 => draw_5(app, p, pos),
        _ => {}
    }
    let keys: &[(&str, &str)] = if p.w >= 86 && p.h >= 18 {
        &FOOT_WIDE
    } else {
        &FOOT_SMALL
    };
    p.foot(keys, false);
}

// ───────────────────────────── 0 · Спектр ─────────────────────────────

fn draw_0(app: &App, p: &mut Pad<'_>, pos: f64) {
    if compact(p) {
        draw_0_small(app, p, pos);
        return;
    }
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 0, ROSE);
    readout(app, p, 3);
    let art = boxed(p, 2, 4, w.saturating_sub(4), h.saturating_sub(7));
    p.art(art, clock, scene_id(0), 0.0);
    let min_y = art.y as f64 + 8.5;
    let max_y = h.saturating_sub(6) as f64;
    let cy = (min_y + max_y) * 0.5;
    let amp = ((max_y - min_y) * 0.5).min(h as f64 * 0.18).max(0.5);
    let phase = -pos * TAU / PAGES.len() as f64 + clock * 0.8;
    let wave = |x: f64| -> f64 {
        let u = x / w as f64;
        cy + amp * (1.7 * TAU * u + phase).sin()
    };
    p.path((w as usize) * 3, PURPLE, |f| {
        let x = 2.0 + f * (w as f64 - 4.0);
        (
            x,
            wave(x) + 1.6 * (1.3 * TAU * x / w as f64 - phase * 0.7 + 1.2).sin() + 1.4,
        )
    });
    p.path((w as usize) * 4, mix(CYAN, PURPLE, 0.35), |f| {
        let x = 1.0 + f * (w as f64 - 2.0);
        (x, wave(x))
    });
    for i in 0..PAGES.len() {
        let hot = dest == i;
        let xi = slot(p, i, 6.0).round().clamp(6.0, w as f64 - 7.0) as u16;
        let yi = wave(xi as f64).round().clamp(min_y, max_y) as u16;
        let ix = xi.saturating_sub(5);
        let iy = yi.saturating_sub(8);
        clear_box(p, ix.saturating_sub(1), iy, 12, 10);
        p.glyph(ix, iy, &ICONS[i], hot);
        clear_box(p, xi, yi, 1, 1);
        p.text(xi, yi, "◆", if hot { ROSE } else { CYAN });
        let ly = (yi + 1).min(h.saturating_sub(4));
        if hot {
            p.tag(xi, ly, &format!(" {} ", PAGES[i]), ROSE);
        } else {
            p.mid(xi, ly, PAGES[i], MUTED);
        }
    }
}

fn draw_0_small(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 0, ROSE);
    let bot = h.saturating_sub(4);
    for i in 0..PAGES.len() {
        let c = slot(p, i, 2.0).round().clamp(6.0, w as f64 - 7.0) as u16;
        let ix = c.saturating_sub(5);
        let hot = dest == i;
        clear_box(p, ix.saturating_sub(1), 3, 12, 2);
        p.glyph(ix, 3, &ICONS[i][..4], hot);
        if hot {
            p.tag(c, 5, &format!(" {} ", SHORT[i]), ROSE);
        } else {
            p.mid(c, 5, SHORT[i], MUTED);
        }
    }
    let y0 = 6u16;
    let bh = bot.saturating_sub(y0).max(1);
    let band = boxed(p, 1, y0, w.saturating_sub(2), bh);
    p.art(band, clock, scene_id(0), 0.0);
    let cy = y0 as f64 + bh as f64 * 0.5;
    let amp = (bh as f64 * 0.28).clamp(0.5, 2.4);
    let phase = -pos * 1.25 + clock * 0.8;
    let wave = |x: f64| -> f64 { cy + amp * (1.7 * TAU * x / w as f64 + phase).sin() };
    p.path((w as usize) * 3, PURPLE, |f| {
        let x = 1.0 + f * (w as f64 - 2.0);
        (x, wave(x) + 0.9)
    });
    p.path((w as usize) * 4, mix(CYAN, PURPLE, 0.35), |f| {
        let x = 1.0 + f * (w as f64 - 2.0);
        (x, wave(x))
    });
    for i in 0..PAGES.len() {
        let c = slot(p, i, 2.0).round().clamp(2.0, w as f64 - 3.0) as u16;
        let hot = dest == i;
        let y = wave(c as f64)
            .round()
            .clamp(y0 as f64, bot.saturating_sub(1) as f64) as u16;
        clear_box(p, c, y, 1, 1);
        p.text(
            c,
            y,
            if hot { "◆" } else { "◇" },
            if hot { ROSE } else { CYAN },
        );
    }
    footnote(app, p, bot);
}

// ─────────────────────────── 1 · Затемнення ───────────────────────────

// Moon-phase glyphs: seven columns by six half-block rows (drawn as three
// cell rows, each byte offset eight holds a newline).  Order: total eclipse
// ring, thin left crescent, left half, full sun, right half.
const ECLIPSE_PHASES: [&str; 5] = [
    "  ###  \n #   # \n#     #\n#     #\n #   # \n  ###  ",
    "  ##   \n ##    \n##     \n##     \n ##    \n  ##   ",
    "  ##   \n ###   \n####   \n####   \n ###   \n  ##   ",
    "  ###  \n ##### \n#######\n#######\n ##### \n  ###  ",
    "   ##  \n   ### \n   ####\n   ####\n   ### \n   ##  ",
];

// Share of the light a phase holds at `pos`; circular over the five pages,
// so negative or unwrapped positions work the same as the artwork turn.
fn eclipse_light(i: usize, pos: f64) -> f64 {
    let n = PAGES.len() as f64;
    let mut d = (i as f64 - pos).rem_euclid(n);
    if d > n * 0.5 {
        d = n - d;
    }
    (1.0 - d).clamp(0.0, 1.0)
}

fn rail_centers(p: &Pad<'_>) -> [u16; 5] {
    let mut centers = [0u16; 5];
    for (i, c) in centers.iter_mut().enumerate() {
        let hi = p.w.saturating_sub(4).max(3) as f64;
        *c = slot(p, i, 1.0).round().clamp(3.0, hi) as u16;
    }
    centers
}

fn phase_row(phase: &str, cell_row: usize) -> String {
    let cells = phase.as_bytes();
    let mut s = String::with_capacity(7);
    for col in 0..7usize {
        let top = cells.get(cell_row * 2 * 8 + col) == Some(&b'#');
        let bottom = cells.get((cell_row * 2 + 1) * 8 + col) == Some(&b'#');
        s.push(match (top, bottom) {
            (true, true) => '█',
            (true, false) => '▀',
            (false, true) => '▄',
            (false, false) => ' ',
        });
    }
    s
}

// Span a rail label covers when drawn with p.tag (active, padded by spaces)
// or p.mid (muted).
fn label_span(center: u16, label: &str, hot: bool) -> (u16, u16) {
    let width = wlen(label) + if hot { 2 } else { 0 };
    let start = center.saturating_sub(width / 2);
    (start, start.saturating_add(width.saturating_sub(1)))
}

// One gap accent between two neighbouring phases: a dim rule that warms
// toward rose as the light crosses the midpoint at `i + 0.5`.
fn light_link(p: &mut Pad<'_>, y: u16, x0: u16, x1: u16, pos: f64, i: usize) {
    let x1 = x1.min(p.w.saturating_sub(1));
    if x0 >= p.w || x1 <= x0 {
        return;
    }
    let n = PAGES.len() as f64;
    let mut d = (i as f64 + 0.5 - pos).rem_euclid(n);
    if d > n * 0.5 {
        d = n - d;
    }
    let glow = (1.0 - 2.0 * d).clamp(0.0, 1.0);
    let dim = mix(PURPLE, BASE, 0.55);
    p.line(x0, y, x1 - x0 + 1, mix(dim, ROSE, 0.65 * glow));
}

fn eclipse_rail(app: &App, p: &mut Pad<'_>, top: u16, full: bool, pos: f64) {
    let dest = app.nav.dest.min(PAGES.len() - 1);
    let centers = rail_centers(p);
    let label_y = if full { top + 3 } else { top };
    let line_y = if full { top + 1 } else { label_y };
    clear_box(p, 0, top, p.w, if full { 4 } else { 1 });
    if full {
        let phases = ECLIPSE_PHASES.iter().copied();
        for (i, (center, phase)) in centers.iter().zip(phases).enumerate() {
            let light = eclipse_light(i, pos).max(if i == dest { 0.55 } else { 0.0 });
            let color = mix(mix(PURPLE, BASE, 0.3), ROSE, light);
            let gx = center.saturating_sub(3);
            for r in 0..3usize {
                let row = phase_row(phase, r);
                p.text(gx, top + r as u16, &row, color);
            }
        }
    }
    for (i, (center, label)) in centers.iter().zip(PAGES.iter()).enumerate() {
        if i == dest {
            p.tag(*center, label_y, &format!(" {label} "), ROSE);
        } else {
            let color = mix(MUTED, ROSE, 0.4 * eclipse_light(i, pos));
            p.mid(*center, label_y, label, color);
        }
    }
    for (i, pair) in centers.windows(2).enumerate() {
        let (c0, c1) = (pair[0], pair[1]);
        let end = if full {
            c0 + 3
        } else {
            label_span(c0, PAGES[i], i == dest).1
        };
        let start = if full {
            c1.saturating_sub(3)
        } else {
            label_span(c1, PAGES[i + 1], i + 1 == dest).0
        };
        light_link(p, line_y, end + 2, start.saturating_sub(2), pos, i);
    }
}

fn fit_width(s: &str, max: u16) -> String {
    if wlen(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0u16;
    for ch in s.chars() {
        let cw = wlen(ch.encode_utf8(&mut [0u8; 4]));
        if used.saturating_add(cw).saturating_add(1) > max {
            break;
        }
        out.push(ch);
        used = used.saturating_add(cw);
    }
    out.push('…');
    out
}

// Row 2 already carries the heading on the left and the page counter on the
// right, so the readout is centred in the gap between them.  When the page
// name plus summary does not fit there, only the fitted summary is shown.
fn eclipse_readout(app: &App, p: &mut Pad<'_>, y: u16) {
    let i = app.nav.dest.min(PAGES.len() - 1);
    let name = PAGES[i];
    let s = summary(app, i);
    let left = 2 + wlen(NEW[1]) + 2;
    let right = p.w.saturating_sub(2 + wlen("00 / 00") + 2);
    if right <= left {
        return;
    }
    let avail = right - left;
    clear_box(p, left, y, avail, 1);
    let n = wlen(name);
    let total = n.saturating_add(3).saturating_add(wlen(&s));
    if total <= avail {
        let x = left + (avail - total) / 2;
        p.bold(x, y, name, ROSE);
        p.text(x + n, y, " · ", DIM);
        p.text(x + n + 3, y, &s, CYAN);
        return;
    }
    let fitted = fit_width(&s, avail);
    let fw = wlen(&fitted);
    p.text(left + avail.saturating_sub(fw) / 2, y, &fitted, CYAN);
}

fn draw_1(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    heading(app, p, 1, ROSE);
    eclipse_readout(app, p, 2);
    // Full rail = three glyph rows plus labels; on short screens collapse it
    // to the single label row so the artwork keeps at least seven rows.
    let full = h >= 18;
    let rail_h = if full { 4u16 } else { 1u16 };
    let rail_top = h.saturating_sub(3 + rail_h);
    let art = boxed(p, 0, 3, w, rail_top.saturating_sub(3));
    // The native scene is the eclipse itself; pass the unwrapped turn as is.
    p.art(art, app.clock, scene_id(1), pos);
    eclipse_rail(app, p, rail_top, full, pos);
}

// ──────────────────────────── 2 · Кристал ─────────────────────────────

fn draw_2(app: &App, p: &mut Pad<'_>, pos: f64) {
    if compact(p) {
        draw_2_small(app, p, pos);
        return;
    }
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 2, CYAN);
    readout(app, p, 3);
    let art = boxed(p, 2, 4, w.saturating_sub(4), h.saturating_sub(7));
    p.art(art, clock, scene_id(2), 0.0);
    let cx = w as f64 * 0.5;
    let gh = h.saturating_sub(7) as f64;
    let cy = 4.0 + gh * 0.5;
    let ry = (gh * 0.33)
        .min(cy - 8.5)
        .min((h as f64 - 8.5 - cy) / 0.809)
        .max(1.5);
    let rx = (w as f64 * 0.36)
        .min((w as f64 * 0.5 - 7.0) / 0.951)
        .max(12.0);
    let vert = |k: usize| -> (f64, f64) {
        let a = -PI * 0.5 + k as f64 * TAU / 5.0;
        (cx + rx * a.cos(), cy + ry * a.sin())
    };
    for k in 0..PAGES.len() {
        let (vx, vy) = vert(k);
        let col = if k == dest {
            ROSE
        } else if (k + 1) % PAGES.len() == dest {
            mix(ROSE, PURPLE, 0.45)
        } else {
            mix(PURPLE, BASE, 0.35)
        };
        p.path(80, col, |f| (cx + (vx - cx) * f, cy + (vy - cy) * f));
        let (ux, uy) = vert((k + 2) % PAGES.len());
        p.path(120, mix(PURPLE, CYAN, 0.2), |f| {
            (vx + (ux - vx) * f, vy + (uy - vy) * f)
        });
    }
    let th = -PI * 0.5 + pos * TAU / 5.0 + 0.16 * (clock * 0.9).sin();
    let ex = cx + rx * th.cos() * 0.93;
    let ey = cy + ry * th.sin() * 0.93;
    p.path(140, CYAN, |f| (cx + (ex - cx) * f, cy + (ey - cy) * f));
    p.path(60, INK, |f| {
        (cx + (ex - cx) * f * 0.55, cy + (ey - cy) * f * 0.55)
    });
    p.path(60, PURPLE, |f| {
        (cx + (ex - cx) * f + 1.5, cy + (ey - cy) * f + 0.75)
    });
    if cy - ((cy - ry).round() + 4.0) > 1.0 {
        let ccx = cx.round().clamp(2.0, w as f64 - 3.0) as u16;
        let ccy = cy.round().clamp(4.0, h as f64 - 5.0) as u16;
        clear_box(p, ccx.saturating_sub(1), ccy.saturating_sub(1), 3, 3);
        p.text(ccx, ccy, "◆", ROSE);
    }
    for k in 0..PAGES.len() {
        let (vx, vy) = vert(k);
        let hot = dest == k;
        let sx = vx.round().clamp(6.0, w as f64 - 7.0) as u16;
        let sy = vy.round().clamp(8.0, h as f64 - 8.0) as u16;
        let ix = sx.saturating_sub(5);
        let iy = sy.saturating_sub(4);
        clear_box(p, ix.saturating_sub(1), iy.saturating_sub(1), 12, 10);
        p.glyph(ix, iy, &ICONS[k], hot);
        let ly = (sy + 4).min(h.saturating_sub(4));
        if hot {
            p.tag(sx, ly, &format!(" {} ", PAGES[k]), ROSE);
        } else {
            p.mid(sx, ly, PAGES[k], MUTED);
        }
    }
}

fn draw_2_small(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 2, CYAN);
    let bot = h.saturating_sub(4);
    for i in 0..PAGES.len() {
        let c = slot(p, i, 2.0).round().clamp(6.0, w as f64 - 6.0) as u16;
        let ix = c.saturating_sub(5);
        let hot = dest == i;
        let sy = if i % 2 == 0 { 3u16 } else { 4u16 };
        clear_box(p, ix.saturating_sub(1), sy, 12, 2);
        p.glyph(ix, sy, &ICONS[i][..4], hot);
        if hot {
            p.tag(c, sy + 2, &format!(" {} ", SHORT[i]), ROSE);
        } else {
            p.mid(c, sy + 2, SHORT[i], MUTED);
        }
    }
    let y0 = 7u16;
    let bh = bot.saturating_sub(y0).max(1);
    let band = boxed(p, 1, y0, w.saturating_sub(2), bh);
    p.art(band, clock, scene_id(2), 0.0);
    let cx = w as f64 * 0.5;
    let cy = y0 as f64 + bh as f64 * 0.5;
    let amp = (bh as f64 * 0.28).clamp(0.5, 2.0);
    let step = 11.0;
    let drive = -pos * 0.85 + clock * 0.22;
    let beam = |x: f64| -> f64 { cy + amp * zig((x - cx) / step + drive) };
    let lo = 2.0;
    let hi = w as f64 - 2.0;
    let k0 = ((lo - cx) / step + drive).floor() as i32 - 1;
    let k1 = ((hi - cx) / step + drive).ceil() as i32 + 1;
    for k in k0..=k1 {
        if k % 2 != 0 {
            continue;
        }
        let x = cx + (k as f64 - drive) * step;
        if x < lo || x > hi {
            continue;
        }
        let y = cy + amp * zig(k as f64);
        let y2 = 2.0 * cy - y;
        p.path(24, mix(PURPLE, BASE, 0.2), |f| (x, y + (y2 - y) * f));
    }
    p.path((w as usize) * 3, mix(CYAN, PURPLE, 0.3), |f| {
        let x = lo + (hi - lo) * f;
        (x, beam(x))
    });
    p.path((w as usize) * 3, PURPLE, |f| {
        let x = lo + (hi - lo) * f;
        (x, beam(x) + 0.9)
    });
    for i in 0..PAGES.len() {
        let c = slot(p, i, 2.0).round().clamp(2.0, w as f64 - 3.0) as u16;
        let hot = dest == i;
        let y = beam(c as f64)
            .round()
            .clamp(y0 as f64, bot.saturating_sub(1) as f64) as u16;
        clear_box(p, c, y, 1, 1);
        p.text(
            c,
            y,
            if hot { "◆" } else { "◇" },
            if hot { ROSE } else { CYAN },
        );
    }
    footnote(app, p, bot);
}

// ───────────────────────────── 4 · Сакура ─────────────────────────────

fn branch_at(art: Rect, b: (f64, f64)) -> (f64, f64) {
    (
        art.x as f64 + (b.0 + 1.0) * 0.5 * art.width as f64,
        art.y as f64 + (1.0 - b.1) * 0.5 * art.height as f64,
    )
}

fn blooms(p: &mut Pad<'_>, art: Rect, clock: f64, pos: f64) {
    let n = (art.width as usize / 9).clamp(8, 26);
    for k in 0..n {
        let fx = (k as f64 * 0.618_033_988_75 + 0.13) % 1.0;
        let fy = (k as f64 * 0.371_948_3 + 0.29) % 1.0;
        let x = art.x as f64 + 3.0 + fx * (art.width as f64 - 6.0);
        let y = art.y as f64
            + art.height as f64 * (0.20 + 0.26 * fy)
            + 0.6 * (clock * 1.3 + k as f64 * 1.7).sin();
        let pulse = 0.5 + 0.5 * (clock * 1.9 + k as f64 * 2.13 + pos * 0.7).sin();
        let c = if k % 3 == 0 {
            mix(ROSE, INK, 0.35 + 0.4 * pulse)
        } else {
            mix(BASE, ROSE, 0.55 + 0.45 * pulse)
        };
        p.path(10, c, |f| {
            let a = k as f64 + f * TAU;
            (x + 0.9 * a.cos(), y + 0.45 * a.sin())
        });
    }
}

fn draw_4(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    if w >= 80 && h >= 24 {
        sakura_hang(app, p, pos, w >= 120 && h >= 28);
    } else {
        sakura_small(app, p, pos);
    }
}

fn sakura_hang(app: &App, p: &mut Pad<'_>, pos: f64, full: bool) {
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 4, ROSE);
    let art = boxed(p, 0, 3, w, h.saturating_sub(6));
    let turn = 0.30 * pos + 0.06 * (pos * 1.3).sin();
    p.art(art, clock, scene_id(4), turn);
    blooms(p, art, clock, pos);
    let spacing = w as f64 / PAGES.len() as f64;
    let min_top = art.y as f64 + if full { 9.0 } else { 8.0 };
    let max_top = h.saturating_sub(13) as f64;
    let lo = min_top.min(max_top);
    let hi = max_top.max(min_top);
    for i in 0..PAGES.len() {
        let hot = dest == i;
        let label = if full { PAGES[i] } else { SHORT[i] };
        let (bx, by) = branch_at(art, BRANCH[i]);
        let swing = if hot {
            (clock * 1.6).sin() + 0.45 * (pos * 1.1 + i as f64).sin()
        } else {
            0.20 * (clock * 0.8 + i as f64 * 1.3).sin()
        };
        let px = ((i as f64 + 0.5) * spacing + swing)
            .round()
            .clamp(8.0, w as f64 - 8.0);
        let top = (by + 3.4).clamp(lo, hi);
        let pu = px as u16;
        let tu = top.round().clamp(art.y as f64 + 2.0, h as f64 - 12.0) as u16;
        let ix = pu.saturating_sub(5);
        let bar_y = tu.saturating_sub(1);
        let sy = bar_y as f64 - 0.2;
        p.path(
            ((sy - by).max(1.0) * 4.0) as usize,
            if hot { ROSE } else { PURPLE },
            |f| (bx + (px - bx) * f, by + (sy - by) * f),
        );
        let bx0 = ix.saturating_sub(1);
        p.line(
            bx0,
            bar_y,
            12.min(w.saturating_sub(bx0)),
            if hot { ROSE } else { mix(PURPLE, ROSE, 0.25) },
        );
        clear_box(p, bx0, tu, 12, 8);
        p.glyph(ix, tu, &ICONS[i], hot);
        let ly = (tu + 8).min(h.saturating_sub(4));
        let lab = format!(" {label} ");
        let lw = wlen(&lab);
        let lx = pu.saturating_sub(lw / 2);
        clear_box(p, lx.saturating_sub(1), ly, lw.saturating_add(2), 1);
        if hot {
            p.tag(pu, ly, &lab, ROSE);
            let s = summary(app, i);
            let sw = wlen(&s);
            let sy2 = (ly + 1).min(h.saturating_sub(4));
            let sx = pu
                .saturating_sub(sw / 2)
                .min(w.saturating_sub(sw.saturating_add(1)))
                .max(1);
            clear_box(p, sx.saturating_sub(1), sy2, sw.saturating_add(2), 1);
            p.text(sx, sy2, &s, CYAN);
        } else {
            p.mid(pu, ly, label, MUTED);
        }
    }
}

fn sakura_small(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 4, ROSE);
    let bot = h.saturating_sub(4);
    let art = boxed(p, 0, 3, w, h.saturating_sub(6));
    let turn = 0.30 * pos + 0.06 * (pos * 1.3).sin();
    p.art(art, clock, scene_id(4), turn);
    blooms(p, art, clock, pos);
    let min_top = art.y as f64 + 2.0;
    let max_top = bot.saturating_sub(3) as f64;
    let lo = min_top.min(max_top);
    let hi = max_top.max(min_top);
    let tu = (art.y as f64 + art.height as f64 * 0.45)
        .round()
        .clamp(lo, hi) as u16;
    let bar_y = tu.saturating_sub(1);
    for i in 0..PAGES.len() {
        let hot = dest == i;
        let label = SHORT[i];
        let (bx, by) = branch_at(art, BRANCH_SMALL[i]);
        let swing = if hot {
            ((clock * 1.7).sin() + 0.4 * (pos * 1.15).sin()).round()
        } else {
            0.0
        };
        let px = (slot(p, i, 2.0) + swing).clamp(6.0, w as f64 - 7.0);
        let pu = px.round() as u16;
        let ix = pu.saturating_sub(5);
        let sy = bar_y as f64 - 0.15;
        let by2 = by.min(sy - 0.2);
        p.path(
            ((sy - by2).max(1.0) * 4.0) as usize,
            if hot { ROSE } else { PURPLE },
            |f| (bx + (px - bx) * f, by2 + (sy - by2) * f),
        );
        let bx0 = ix.saturating_sub(1);
        p.line(
            bx0,
            bar_y,
            12.min(w.saturating_sub(bx0)),
            if hot { ROSE } else { PURPLE },
        );
        clear_box(p, bx0, tu, 12, 2);
        p.glyph(ix, tu, &ICONS[i][..4], hot);
        let ly = (tu + 2).min(bot.saturating_sub(1));
        let lab = format!(" {label} ");
        let lw = wlen(&lab);
        let lx = pu.saturating_sub(lw / 2);
        clear_box(p, lx.saturating_sub(1), ly, lw.saturating_add(2), 1);
        if hot {
            p.tag(pu, ly, &lab, ROSE);
            let s = summary(app, i);
            let sw = wlen(&s);
            let sy2 = (ly + 1).min(bot);
            let sx = pu
                .saturating_sub(sw / 2)
                .min(w.saturating_sub(sw.saturating_add(1)))
                .max(1);
            clear_box(p, sx.saturating_sub(1), sy2, sw.saturating_add(2), 1);
            p.text(sx, sy2, &s, CYAN);
        } else {
            p.mid(pu, ly, label, MUTED);
        }
    }
}

// ────────────────────────────── 5 · ДНК ───────────────────────────────

fn draw_5(app: &App, p: &mut Pad<'_>, pos: f64) {
    if compact(p) {
        draw_5_small(app, p, pos);
        return;
    }
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 5, CYAN);
    readout(app, p, 3);
    let strip_h = h.saturating_sub(17).max(5);
    let strip = boxed(p, 2, 4, w.saturating_sub(4), strip_h);
    let turn = 0.35 * pos;
    p.art(strip, clock, scene_id(5), turn);
    let icon_y = 5 + strip_h;
    let scy = strip.y as f64 + strip_h as f64 * 0.5 - 0.5;
    let bottom = (strip.y + strip_h - 1) as f64;
    for i in 0..PAGES.len() {
        let hot = dest == i;
        let sx = slot(p, i, 6.0).round().clamp(6.0, w as f64 - 7.0) as u16;
        let sy = helix_row(sx as f64, strip, clock, turn)
            .round()
            .clamp(strip.y as f64, bottom) as u16;
        let ix = sx.saturating_sub(5);
        p.path(
            ((icon_y as f64 - sy as f64).max(1.0) * 4.0) as usize,
            if hot { ROSE } else { mix(PURPLE, BASE, 0.2) },
            |f| {
                (
                    sx as f64 + 0.5,
                    sy as f64 + (icon_y as f64 - 0.6 - sy as f64) * f,
                )
            },
        );
        let oy = (2.0 * scy - sy as f64)
            .round()
            .clamp(strip.y as f64, bottom) as u16;
        if oy != sy {
            clear_box(p, sx, oy, 1, 1);
            p.text(sx, oy, "·", PURPLE);
        }
        clear_box(p, sx, sy, 1, 1);
        if hot {
            p.tag(sx, sy, "◆", ROSE);
        } else {
            p.text(sx, sy, "◆", CYAN);
        }
        clear_box(p, ix.saturating_sub(1), icon_y, 12, 9);
        p.glyph(ix, icon_y, &ICONS[i], hot);
        let ly = (icon_y + 8).min(h.saturating_sub(4));
        if hot {
            p.tag(sx, ly, &format!(" {} ", PAGES[i]), ROSE);
        } else {
            p.mid(sx, ly, PAGES[i], MUTED);
        }
    }
}

fn draw_5_small(app: &App, p: &mut Pad<'_>, pos: f64) {
    let (w, h) = (p.w, p.h);
    let (dest, clock) = (app.nav.dest, app.clock);
    heading(app, p, 5, CYAN);
    let bot = h.saturating_sub(4);
    let strip_h = h.saturating_sub(10).max(4);
    let strip = boxed(p, 1, 3, w.saturating_sub(2), strip_h);
    let turn = 0.35 * pos;
    p.art(strip, clock, scene_id(5), turn);
    let icon_y = 3 + strip_h;
    let label_y = icon_y + 2;
    let scy = strip.y as f64 + strip_h as f64 * 0.5 - 0.5;
    let bottom = (strip.y + strip_h - 1) as f64;
    for i in 0..PAGES.len() {
        let hot = dest == i;
        let xi = slot(p, i, 2.0).round().clamp(6.0, w as f64 - 6.0) as u16;
        let sy = helix_row(xi as f64, strip, clock, turn)
            .round()
            .clamp(strip.y as f64, bottom) as u16;
        p.path(
            ((icon_y as f64 - sy as f64).max(1.0) * 4.0) as usize,
            if hot { ROSE } else { PURPLE },
            |f| {
                (
                    xi as f64 + 0.5,
                    sy as f64 + (icon_y as f64 - 0.8 - sy as f64) * f,
                )
            },
        );
        let oy = (2.0 * scy - sy as f64)
            .round()
            .clamp(strip.y as f64, bottom) as u16;
        if oy != sy {
            clear_box(p, xi, oy, 1, 1);
            p.text(xi, oy, "·", PURPLE);
        }
        clear_box(p, xi, sy, 1, 1);
        if hot {
            p.tag(xi, sy, "◆", ROSE);
        } else {
            p.text(xi, sy, "◆", CYAN);
        }
        let ix = xi.saturating_sub(5);
        clear_box(p, ix.saturating_sub(1), icon_y, 12, 2);
        p.glyph(ix, icon_y, &ICONS[i][..4], hot);
        if hot {
            p.tag(xi, label_y, &format!(" {} ", SHORT[i]), ROSE);
        } else {
            p.mid(xi, label_y, SHORT[i], MUTED);
        }
    }
    footnote(app, p, bot);
}
