//! CCX glyph atlas. Each clip is independently compressed. Only the current
//! clip is kept decoded, including in the settings preview.
use crate::catalog::Chat;
use chrono::{Local, Timelike};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Modifier, Style},
};
use std::cell::RefCell;
use std::f64::consts::TAU;

pub const BASE: Color = Color::Rgb(8, 7, 25);
pub const TEXT: Color = Color::Rgb(213, 186, 255);
pub const ROSE: Color = Color::Rgb(255, 116, 204);
pub const CYAN: Color = Color::Rgb(112, 219, 255);
pub const PURPLE: Color = Color::Rgb(177, 129, 255);
pub const MUTED: Color = Color::Rgb(171, 147, 204);
pub const FOCUS: Color = Color::Rgb(45, 28, 73);
pub const LOW: Color = Color::Rgb(52, 36, 92);

const ATLAS: &[u8] = include_bytes!("../assets/motion.ccx");
const PIX: usize = 11;
struct Clip {
    id: usize,
    w: usize,
    h: usize,
    count: usize,
    data: Vec<u8>,
}
impl Clip {
    fn get(id: usize) -> Option<Self> {
        if id == 0 {
            return None;
        }
        let mut bytes = ATLAS;
        for n in 1..=id {
            let len = u32::from_le_bytes(bytes.get(..4)?.try_into().ok()?) as usize;
            let body = bytes.get(4..4 + len)?;
            if n == id {
                if len == 0 {
                    return None;
                }
                let data = zstd::bulk::decompress(body, 6 * 1024 * 1024).ok()?;
                let num = |i| u16::from_le_bytes([data[i], data[i + 1]]) as usize;
                if data.len() < 6 {
                    return None;
                }
                let (w, h, count) = (num(0), num(2), num(4));
                if w * h * count == 0 || data.len() != 6 + w * h * count * PIX {
                    return None;
                }
                return Some(Self {
                    id,
                    w,
                    h,
                    count,
                    data,
                });
            }
            bytes = &bytes[4 + len..];
        }
        None
    }
    fn paint(&self, f: &mut Frame<'_>, area: Rect, phase: f64, themed: bool, lobby: bool) {
        let (w, h) = (area.width as usize, area.height as usize);
        let (dw, dh) = if lobby {
            (w, h)
        } else {
            let ratio = (w as f64 / self.w as f64)
                .min(h as f64 / self.h as f64)
                .min(1.);
            (
                (self.w as f64 * ratio).round() as usize,
                (self.h as f64 * ratio).round() as usize,
            )
        };
        let off = 6
            + (phase.rem_euclid(1.) * self.count as f64).floor() as usize % self.count
                * self.w
                * self.h
                * PIX;
        let buf = f.buffer_mut();
        for y in 0..dh {
            let row = off + (y * self.h / dh) * self.w * PIX;
            for x in 0..dw {
                let i = row + x * self.w / dw * PIX;
                let p = &self.data[i..i + PIX];
                let c = char::from_u32(u32::from_le_bytes([p[0], p[1], p[2], p[3]])).unwrap_or(' ');
                let bg = Color::Rgb(p[7], p[8], p[9]);
                if c.is_control() || (c == ' ' && bg == BASE) {
                    continue;
                }
                let dst = &mut buf[(
                    area.x + ((w - dw) / 2 + x) as u16,
                    area.y + ((h - dh) / 2 + y) as u16,
                )];
                dst.set_char(c).set_fg(Color::Rgb(p[4], p[5], p[6]));
                if !themed || bg != BASE {
                    dst.set_bg(bg);
                }
                if p[10] != 0 {
                    dst.modifier.insert(Modifier::BOLD)
                }
            }
        }
    }
}
thread_local! {static CLIP:RefCell<Option<Clip>>=const{RefCell::new(None)};}
fn sprite(f: &mut Frame<'_>, a: Rect, id: usize, phase: f64, themed: bool, lobby: bool) {
    if a.is_empty() {
        return;
    }
    CLIP.with_borrow_mut(|entry| {
        if entry.as_ref().is_none_or(|c| c.id != id) {
            *entry = Clip::get(id)
        }
        if let Some(clip) = entry {
            clip.paint(f, a, phase, themed, lobby)
        }
    });
}

pub fn label(f: &mut Frame<'_>, a: Rect, row: u16, s: &str, color: Color) {
    if row >= a.height {
        return;
    }
    let offset = a
        .width
        .saturating_sub(unicode_width::UnicodeWidthStr::width(s) as u16)
        / 2;
    f.buffer_mut().set_stringn(
        a.x + offset,
        a.y + row,
        s,
        a.width as usize,
        Style::new().fg(color),
    );
}
pub fn sky(f: &mut Frame<'_>, a: Rect, t: f64) {
    let buf = f.buffer_mut();
    for y in 0..a.height {
        let q = f64::from(y) / f64::from(a.height);
        for x in 0..a.width {
            let u = f64::from(x) / f64::from(a.width);
            let z = (1. + (4. * u + 3. * q + t * 0.22).cos()) * 0.5;
            let r = (8. + 11. * q * z) as u8;
            let c = &mut buf[(a.x + x, a.y + y)];
            c.set_bg(Color::Rgb(
                r,
                7 + (z * 6.) as u8,
                25 + (17. * z + q * 6.) as u8,
            ));
            let seed = u32::from(y) * 31337 + u32::from(x) * 727;
            if seed.wrapping_mul(1812433253) % 173 == 1 {
                c.set_char(if (t + seed as f64).sin() > 0.91 {
                    '✦'
                } else {
                    '·'
                })
                .set_fg(LOW);
            }
        }
    }
}
pub fn effect(f: &mut Frame<'_>, a: Rect, id: usize, t: f64, themed: bool) {
    if themed {
        sky(f, a, t)
    }
    if !(1..=40).contains(&id) {
        return;
    }
    sprite(f, a, id, t / 4.8, themed, false);
    if matches!(id, 7..=25 | 27 | 28 | 30 | 32 | 36) {
        label(f, a, 0, "Демонстраційні дані", MUTED)
    }
}
pub fn intro(f: &mut Frame<'_>, a: Rect, id: usize, phase: f64, themed: bool) {
    if themed && (1..=2).contains(&id) {
        sky(f, a, phase);
        sprite(f, a, id + 54, phase, true, false);
    } else {
        effect(f, a, id, phase * 4.8, themed)
    }
}
fn dot(f: &mut Frame<'_>, a: Rect, x: f64, y: f64, c: char, fg: Color) {
    let (x, y) = (x.round() as i32, y.round() as i32);
    if (0..a.width as i32).contains(&x) && (0..a.height as i32).contains(&y) {
        f.buffer_mut()[(a.x + x as u16, a.y + y as u16)]
            .set_char(c)
            .set_fg(fg);
    }
}
pub fn scene(
    f: &mut Frame<'_>,
    a: Rect,
    id: usize,
    t: f64,
    rows: &[Chat],
    selected: Option<&Chat>,
    kick: f64,
) {
    if a.width < 4 || a.height < 3 {
        return;
    }
    let x = a.width as f64 / 2.;
    let y = a.height as f64 / 2.;
    let radius = (x - 1.).min(2. * y - 2.);
    match id {
        5 => {
            if rows.is_empty() {
                label(f, a, a.height / 2, "Немає розмов", MUTED)
            }
            for (i, row) in rows.iter().take(400).enumerate() {
                let angle = t * 0.07 + i as f64 * 2.399963;
                let d = ((i + 1) as f64 / rows.len().min(400) as f64).sqrt();
                let (ch, col) = if selected.is_some_and(|c| c.id == row.id && c.kind == row.kind) {
                    ('◈', TEXT)
                } else if row.busy {
                    ('▶', ROSE)
                } else if row.kind == "codex" {
                    ('⠂', CYAN)
                } else {
                    ('⠁', PURPLE)
                };
                dot(
                    f,
                    a,
                    x + (x - 1.) * d * angle.cos(),
                    y + (y - 1.) * d * angle.sin(),
                    ch,
                    col,
                );
            }
        }
        6 => {
            let now = Local::now();
            for i in 0..60 {
                let theta = i as f64 * TAU / 60.;
                let active = i == now.second();
                dot(
                    f,
                    a,
                    x + radius * theta.sin(),
                    y - 0.5 * radius * theta.cos(),
                    if active {
                        '◆'
                    } else if i % 5 == 0 {
                        '•'
                    } else {
                        '·'
                    },
                    if active { ROSE } else { PURPLE },
                );
            }
            label(
                f,
                a,
                a.height / 2,
                &now.format("%H:%M:%S").to_string(),
                CYAN,
            );
            if a.height >= 10 {
                label(
                    f,
                    a,
                    a.height / 2 + 2,
                    &now.format("%d · %m · %Y").to_string(),
                    MUTED,
                )
            }
        }
        _ => sprite(f, a, id + 41, t / 12., true, true),
    }
    if (0.0..1.0).contains(&kick) {
        for i in 0..54 {
            let theta = i as f64 * 2.399963;
            let v = kick.sqrt() * (0.4 + ((i * 101) % 71) as f64 / 80.);
            dot(
                f,
                a,
                x + x * v * theta.cos(),
                y + y * v * theta.sin(),
                '✦',
                if i % 3 == 0 { CYAN } else { ROSE },
            );
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decode_every_frame() {
        for n in 1..=56 {
            if n == 46 || n == 47 {
                continue;
            }
            let clip = Clip::get(n).expect("invalid clip");
            for pixel in clip.data[6..].as_chunks::<PIX>().0 {
                let c = char::from_u32(u32::from_le_bytes(pixel[..4].try_into().unwrap())).unwrap();
                assert!(!c.is_control());
            }
        }
    }
}
