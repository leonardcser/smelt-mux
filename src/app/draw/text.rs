//! Puts text where there is little room.

use smelt_style::style::{Color, Style};
use smelt_term::display_width;
use smelt_term::grid::GridSlice;

use super::{BAR, fg};
use crate::app::state::now_ms;

pub fn put_all(
    slice: &mut GridSlice<'_>,
    mut col: u16,
    row: u16,
    parts: &[(String, Style)],
    bg: Option<Color>,
) -> u16 {
    for (text, style) in parts {
        let style = Style {
            bg: style.bg.or(bg),
            ..*style
        };
        col = slice.put_str(col, row, text, style);
    }
    col
}

/// Writes at the right end of the status line. False when that is not free after
/// `col`.
pub fn put_right(slice: &mut GridSlice<'_>, col: u16, parts: &[(String, Style)]) -> bool {
    let width: u16 = parts.iter().map(|(text, _)| display_width(text)).sum();
    let at = slice.width().saturating_sub(width + 1);
    let is_free = at > col;
    if is_free {
        put_all(slice, at, 0, parts, Some(BAR));
    }
    is_free
}

/// A line of text that is typed, with the cursor at its end. A long one loses
/// its start.
pub fn put_input(slice: &mut GridSlice<'_>, col: u16, row: u16, room: u16, text: &str) -> u16 {
    let col = put_end(slice, col, row, room, text, fg(Color::White));
    slice.put_str(col, row, " ", Style::new().reverse());
    slice.set_terminal_cursor_position(col, row);
    col + 1
}

/// As much of the end of `text` as fits in `room` cells.
pub fn put_end(
    slice: &mut GridSlice<'_>,
    col: u16,
    row: u16,
    room: u16,
    text: &str,
    style: Style,
) -> u16 {
    let mut shown = text;
    while display_width(shown) > room {
        let mut chars = shown.chars();
        chars.next();
        shown = chars.as_str();
    }
    slice.put_str(col, row, shown, style)
}

/// `text` in at most `width` cells.
pub fn shorten(text: &str, width: u16) -> String {
    if display_width(text) <= width {
        return text.to_owned();
    }
    let mut short = smelt_term::truncate_width(text, width.saturating_sub(1));
    if width > 0 {
        short.push('…');
    }
    short
}

/// How long ago something was, in its largest unit.
pub fn age(at_ms: u64) -> String {
    let seconds = now_ms().saturating_sub(at_ms) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        _ => format!("{}d", seconds / 86_400),
    }
}
