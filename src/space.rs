//! Terminal-cell drawing shared by Orbita, the planner and the assistant.
use crate::art::{BASE, CYAN, LOW, MUTED, PURPLE, ROSE, TEXT};
use chrono::Local;
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Style, Stylize},
};
use std::f64::consts::PI;
use unicode_width::UnicodeWidthStr;

pub const INK: Color = Color::Rgb(242, 229, 255);
pub const DIM: Color = Color::Rgb(116, 85, 142);
pub const SCENES: [&str; 6] = [
    "Спектр",
    "Затемнення",
    "Кристал",
    "Пульсар",
    "Сакура",
    "ДНК",
];
/// Maps an index in [`SCENES`] to the artwork id understood by [`Pad::art`].
/// Unknown indices fall back to the pulsar scene id `3`.
pub fn scene_id(i: usize) -> usize {
    const IDS: [usize; 6] = [0, 1, 2, 3, 7, 8];
    IDS.get(i).copied().unwrap_or(3)
}
pub fn mix(a: Color, b: Color, f: f64) -> Color {
    let (Color::Rgb(r, g, h), Color::Rgb(x, y, z)) = (a, b) else {
        return a;
    };
    let lerp = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * f.clamp(0., 1.)) as u8;
    Color::Rgb(lerp(r, x), lerp(g, y), lerp(h, z))
}
pub fn ease(v: f64) -> f64 {
    let v = v.clamp(0., 1.);
    v * v * (3. - 2. * v)
}
pub fn window(selected: usize, len: usize, size: usize) -> usize {
    selected
        .saturating_sub(size / 2)
        .min(len.saturating_sub(size))
}
pub fn len(s: &str) -> u16 {
    s.width().min(u16::MAX as usize) as u16
}
unsafe extern "C" {
    fn ccx_light(out: *mut u8, w: i32, h: i32, t: f64, turn: f64, kind: i32);
    fn ccx_world(out: *mut u8, w: i32, h: i32, t: f64, turn: f64, kind: i32);
}
pub struct Pad<'a> {
    pub b: &'a mut Buffer,
    pub w: u16,
    pub h: u16,
}
impl<'a> Pad<'a> {
    pub fn new(b: &'a mut Buffer) -> Self {
        Self {
            w: b.area.width,
            h: b.area.height,
            b,
        }
    }
    pub fn write(&mut self, x: u16, y: u16, max: u16, s: &str, style: Style) {
        if x >= self.w || y >= self.h || max == 0 {
            return;
        }
        let clean;
        let text = if s.chars().any(char::is_control) {
            clean = s.replace(char::is_control, " ");
            &clean
        } else {
            s
        };
        self.b
            .set_stringn(x, y, text, max.min(self.w - x) as usize, style);
    }
    pub fn text(&mut self, x: u16, y: u16, s: &str, c: Color) {
        self.write(x, y, self.w, s, Style::new().fg(c))
    }
    pub fn bold(&mut self, x: u16, y: u16, s: &str, c: Color) {
        self.write(x, y, self.w, s, Style::new().fg(c).bold())
    }
    pub fn clip(&mut self, x: u16, y: u16, n: u16, s: &str, c: Color) {
        self.write(x, y, n, s, Style::new().fg(c))
    }
    pub fn mid(&mut self, x: u16, y: u16, s: &str, c: Color) {
        self.text(x.saturating_sub(len(s) / 2), y, s, c)
    }
    pub fn right(&mut self, x: u16, y: u16, s: &str, c: Color) {
        self.text(x.saturating_sub(len(s)), y, s, c)
    }
    pub fn tag(&mut self, x: u16, y: u16, s: &str, c: Color) {
        self.write(
            x.saturating_sub(len(s) / 2),
            y,
            self.w,
            s,
            Style::new().fg(BASE).bg(c).bold(),
        )
    }
    pub fn line(&mut self, x: u16, y: u16, w: u16, c: Color) {
        self.text(x, y, &"─".repeat(w.into()), c)
    }
    pub fn highlight(&mut self, x: u16, y: u16, w: u16, c: Color) {
        for i in 0..w {
            let bg = mix(BASE, c, 0.245 - 0.20 * i as f64 / w as f64);
            if let Some(cell) = self.b.cell_mut((x + i, y)) {
                cell.set_bg(bg);
            }
        }
        self.text(x, y, "▌", c)
    }
    pub fn clear(&mut self, area: Rect) {
        for p in area.intersection(self.b.area).positions() {
            self.b[p].reset();
            self.b[p].set_bg(BASE);
        }
    }
    pub fn bar(&mut self, x: u16, y: u16, w: u16, pct: f64, c: Color) {
        self.text(x, y, &"━".repeat(w.into()), LOW);
        self.text(
            x,
            y,
            &"━".repeat((pct.clamp(0., 100.) * w as f64 / 100.).round() as usize),
            c,
        )
    }
    pub fn path(&mut self, steps: usize, c: Color, pos: impl Fn(f64) -> (f64, f64)) {
        for j in 0..=steps {
            let (x, y) = pos(j as f64 / steps as f64);
            if x < 0. || y < 0. || x >= self.w as f64 || y >= self.h as f64 {
                continue;
            }
            let cell = &mut self.b[(x as u16, y as u16)];
            let bit =
                [1, 8, 2, 16, 4, 32, 64, 128][(y * 4.) as usize % 4 * 2 + (x * 2.) as usize % 2];
            let prev = cell.symbol().chars().next().unwrap_or(' ') as u32;
            let code = if (0x2800..=0x28ff).contains(&prev) {
                prev
            } else {
                0x2800
            };
            cell.set_char(char::from_u32(code | bit).unwrap()).set_fg(c);
        }
    }
    pub fn art(&mut self, r: Rect, t: f64, scene: usize, turn: f64) {
        let r = r.intersection(self.b.area);
        if r.is_empty() {
            return;
        }
        let (w, h) = (i32::from(r.width), i32::from(r.height));
        // The native sampler only receives a fresh, tightly packed tile. Each cell
        // has a little-endian scalar, two RGB triples and one reserved style byte.
        let mut data = vec![[0u8; 11]; w as usize * h as usize];
        for p in &mut data {
            p[7..10].copy_from_slice(&[4, 2, 8]);
        }
        let ptr = data.as_mut_ptr().cast();
        // SAFETY: both routines iterate exactly h rows, w columns, stride 11;
        // there are no offsets into the parent terminal or retained pointers.
        unsafe {
            if scene < 3 {
                ccx_light(ptr, w, h, t, turn, scene as i32)
            } else {
                ccx_world(ptr, w, h, t, turn, scene as i32 - 3)
            }
        }
        for (p, v) in r.positions().zip(data) {
            let cell = &mut self.b[p];
            cell.reset();
            let ch = if v[1] == 0x28 {
                char::from_u32(0x2800 + v[0] as u32).unwrap()
            } else {
                ' '
            };
            cell.set_char(ch)
                .set_fg(Color::Rgb(v[4], v[5], v[6]))
                .set_bg(Color::Rgb(v[7], v[8], v[9]));
        }
    }
    pub fn glyph(&mut self, x: u16, y: u16, rows: &[&str], selected: bool) {
        for (j, pair) in rows.as_chunks::<2>().0.iter().enumerate() {
            for (i, (a, b)) in pair[0].bytes().zip(pair[1].bytes()).enumerate() {
                let ch = match (a, b) {
                    (49, 49) => "█",
                    (49, _) => "▀",
                    (_, 49) => "▄",
                    _ => continue,
                };
                let f = i as f64 / (pair[0].len() - 1) as f64;
                self.text(
                    x + i as u16,
                    y + j as u16,
                    ch,
                    if !selected {
                        PURPLE
                    } else if f < 0.5 {
                        mix(CYAN, PURPLE, f * 2.)
                    } else {
                        mix(PURPLE, ROSE, f * 2. - 1.)
                    },
                )
            }
        }
    }
    pub fn head(&mut self, title: &str, t: f64, busy: usize) {
        self.glyph(
            2,
            0,
            &[
                "0111011101001",
                "1000100000110",
                "1000100000110",
                "0111011101001",
            ],
            true,
        );
        self.text(17, 1, "╱", DIM);
        self.bold(20, 1, title, INK);
        let pulse: String = (0..6)
            .map(|i| {
                if busy == 0 {
                    '▁'
                } else {
                    ['▁', '▂', '▃', '▄', '▅', '▆']
                        [(2.5 + 2.4 * (4. * t + i as f64 * 1.45).sin()).round() as usize]
                }
            })
            .collect();
        if self.w < 88 {
            self.right(self.w - 2, 1, &format!("У роботі  {busy}"), CYAN);
            return;
        }
        self.text(self.w - 47, 1, &pulse, CYAN);
        self.bold(self.w - 39, 1, &format!("У роботі  {busy}"), CYAN);
        self.right(
            self.w - 2,
            1,
            &Local::now().format("%d.%m   %H:%M").to_string(),
            MUTED,
        )
    }
    pub fn foot(&mut self, keys: &[(&str, &str)], menu: bool) {
        self.line(2, self.h - 3, self.w - 4, LOW);
        let mut x = 2;
        if menu {
            self.tag(6, self.h - 1, " Пробіл ", ROSE);
            self.text(12, self.h - 1, "Орбіта", TEXT);
            x = 24
        }
        for (k, label) in keys {
            if x + len(k) + len(label) + 3 > self.w {
                break;
            }
            self.bold(x, self.h - 1, k, ROSE);
            self.text(x + len(k) + 2, self.h - 1, label, MUTED);
            x += len(k) + len(label) + 7;
        }
    }
    pub fn dial(&mut self, x: u16, y: u16, r: f64, n: usize, total: usize, hot: bool) {
        let circ = |f: f64| {
            let a = (2. * f - 1.) * 0.82 * PI;
            (
                x as f64 + 0.5 + r * 2.5 * a.sin(),
                y as f64 + 0.5 - r * a.cos(),
            )
        };
        let f = n as f64 / (total - 1) as f64;
        self.path(125, LOW, circ);
        self.path(125, if hot { ROSE } else { PURPLE }, |k| circ(k * f));
        let (a, b) = circ(f);
        self.text(a as u16, b as u16, "◆", if hot { ROSE } else { CYAN })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(id: usize, w: u16, h: u16, t: f64, turn: f64) -> Buffer {
        let mut b = Buffer::empty(Rect::new(0, 0, w, h));
        Pad::new(&mut b).art(Rect::new(0, 0, w, h), t, id, turn);
        b
    }

    fn glyphs(b: &Buffer) -> String {
        let mut s = String::new();
        for y in b.area.y..b.area.bottom() {
            for x in b.area.x..b.area.right() {
                s.push_str(b[(x, y)].symbol());
            }
        }
        s
    }

    fn valid(symbol: &str) -> bool {
        let c = symbol.chars().next().unwrap_or(' ');
        c == ' ' || ('\u{2800}'..='\u{28ff}').contains(&c)
    }

    fn ink(b: &Buffer) -> usize {
        let mut n = 0;
        for y in b.area.y..b.area.bottom() {
            for x in b.area.x..b.area.right() {
                let c = b[(x, y)].symbol().chars().next().unwrap_or(' ');
                if c != ' ' && c != '\u{2800}' {
                    n += 1;
                }
            }
        }
        n
    }

    #[test]
    fn scene_table_maps_to_pad_ids() {
        assert_eq!(
            SCENES,
            [
                "Спектр",
                "Затемнення",
                "Кристал",
                "Пульсар",
                "Сакура",
                "ДНК"
            ]
        );
        let ids: Vec<usize> = (0..SCENES.len()).map(scene_id).collect();
        assert_eq!(ids, vec![0, 1, 2, 3, 7, 8]);
        assert_eq!(scene_id(6), 3);
        assert_eq!(scene_id(99), 3);
        assert_eq!(scene_id(usize::MAX), 3);
    }

    #[test]
    fn showcase_scenes_are_deterministic_and_animated() {
        let (w, h) = (72, 14);
        for id in [scene_id(4), scene_id(5)] {
            let base = glyphs(&render(id, w, h, 1.0, 0.0));
            assert_eq!(
                base,
                glyphs(&render(id, w, h, 1.0, 0.0)),
                "deterministic {id}"
            );
            assert!(ink(&render(id, w, h, 1.0, 0.0)) > 20, "ink {id}");
            // t provides idle motion.
            let idle = glyphs(&render(id, w, h, 4.0, 0.0));
            assert_ne!(base, idle, "time should animate scene {id}");
            // Every page turn advances the motion and the turn value stays unwrapped.
            let turn1 = glyphs(&render(id, w, h, 1.0, 1.0));
            let turn2 = glyphs(&render(id, w, h, 1.0, 2.0));
            let turn_far = glyphs(&render(id, w, h, 1.0, 40.0));
            assert_ne!(base, turn1, "turn 0->1 should animate scene {id}");
            assert_ne!(turn1, turn2, "turn 1->2 should keep moving scene {id}");
            assert!(ink(&render(id, w, h, 1.0, 40.0)) > 20, "far turn {id}");
            assert_ne!(turn1, turn_far);
        }
    }

    #[test]
    fn showcase_scenes_stay_in_bounds_on_every_layout() {
        for (w, h) in [
            (185u16, 38u16),
            (89, 38),
            (72, 14),
            (20, 14),
            (2, 1),
            (1, 1),
        ] {
            for id in [scene_id(4), scene_id(5)] {
                let b = render(id, w, h, 3.5, 2.25);
                for y in 0..h {
                    for x in 0..w {
                        assert!(
                            valid(b[(x, y)].symbol()),
                            "scene {id} wrote a non Braille glyph at {x},{y} on {w}x{h}"
                        );
                    }
                }
                if w >= 20 && h >= 14 {
                    assert!(ink(&b) > 20, "scene {id} should draw on {w}x{h}");
                }
            }
        }
    }

    #[test]
    fn eclipse_phases_are_distinct_at_a_fixed_clock() {
        let (w, h, t) = (80, 24, 1.0);
        let id = scene_id(1);
        let turns = [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5];
        let frames: Vec<String> = turns
            .iter()
            .map(|&turn| glyphs(&render(id, w, h, t, turn)))
            .collect();
        for i in 0..turns.len() {
            assert!(
                ink(&render(id, w, h, t, turns[i])) > 20,
                "eclipse phase {} should draw",
                turns[i]
            );
            for j in (i + 1)..turns.len() {
                assert_ne!(
                    frames[i], frames[j],
                    "eclipse phases {} and {} should differ",
                    turns[i], turns[j]
                );
            }
        }
    }

    #[test]
    fn eclipse_turn_wraps_every_five_and_handles_negative_positions() {
        let (w, h, t) = (72, 20, 1.5);
        let id = scene_id(1);
        for turn in [0.0, 0.5, 1.0, 1.5, 2.0, 2.5, 3.0, 3.5, 4.0, 4.5] {
            let base = glyphs(&render(id, w, h, t, turn));
            assert_eq!(
                base,
                glyphs(&render(id, w, h, t, turn + 5.0)),
                "eclipse turn {turn} should repeat after +5"
            );
            assert_eq!(
                base,
                glyphs(&render(id, w, h, t, turn + 10.0)),
                "eclipse turn {turn} should repeat after +10"
            );
            assert_eq!(
                base,
                glyphs(&render(id, w, h, t, turn - 5.0)),
                "eclipse turn {turn} should repeat after -5"
            );
        }
        for (neg, pos) in [
            (-0.5, 4.5),
            (-1.0, 4.0),
            (-2.5, 2.5),
            (-5.0, 0.0),
            (-6.5, 3.5),
        ] {
            assert_eq!(
                glyphs(&render(id, w, h, t, neg)),
                glyphs(&render(id, w, h, t, pos)),
                "negative eclipse turn {neg} should equal {pos}"
            );
        }
    }

    #[test]
    fn eclipse_side_switch_at_three_has_no_outside_shadow_jump() {
        let (w, h, t) = (80, 24, 2.0);
        let id = scene_id(1);
        let before = glyphs(&render(id, w, h, t, 3.0 - 1e-3));
        let at = glyphs(&render(id, w, h, t, 3.0));
        let after = glyphs(&render(id, w, h, t, 3.0 + 1e-3));
        assert_eq!(before, at, "eclipse should stay unobscured at turn 3");
        assert_eq!(
            at, after,
            "eclipse side switch at turn 3 should be seamless"
        );
    }

    #[test]
    fn art_clips_to_its_rect_and_leaves_the_rest_untouched() {
        for id in [scene_id(4), scene_id(5), scene_id(0)] {
            let mut b = Buffer::empty(Rect::new(0, 0, 80, 24));
            let target = Rect::new(60, 16, 40, 20);
            let area = target.intersection(b.area);
            let before: Vec<String> = (0..24)
                .flat_map(|y| (0..80).map(move |x| (x, y)))
                .map(|(x, y)| b[(x, y)].symbol().to_string())
                .collect();
            Pad::new(&mut b).art(target, 2.0, id, 1.0);
            for y in 0..24u16 {
                for x in 0..80u16 {
                    let now = b[(x, y)].symbol().to_string();
                    let inside =
                        x >= area.x && x < area.right() && y >= area.y && y < area.bottom();
                    if inside {
                        assert!(valid(&now), "clipped scene {id} glyph at {x},{y}");
                    } else {
                        assert_eq!(
                            before[y as usize * 80 + x as usize],
                            now,
                            "scene {id} leaked outside its rect at {x},{y}"
                        );
                    }
                }
            }
        }
    }
}
