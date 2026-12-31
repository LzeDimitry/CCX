//! Palette constants and centered text label helper.
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style},
};

pub const BASE: Color = Color::Rgb(4, 2, 8);
pub const TEXT: Color = Color::Rgb(213, 191, 238);
pub const ROSE: Color = Color::Rgb(255, 103, 178);
pub const CYAN: Color = Color::Rgb(84, 235, 240);
pub const PURPLE: Color = Color::Rgb(177, 122, 249);
pub const MUTED: Color = Color::Rgb(170, 144, 199);
pub const FOCUS: Color = Color::Rgb(45, 28, 73);
pub const LOW: Color = Color::Rgb(57, 32, 78);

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
