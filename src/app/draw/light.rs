//! The colors on a light background. The app picks them for a dark one.

use smelt_style::palette::{self, ansi_index};
use smelt_style::style::{Color, Style};
use smelt_term::grid::GridSlice;

/// How bright a color can be and still show on white.
const BRIGHTEST: f32 = 0.42;

/// Makes what the app wrote in `slice` readable if the background is light.
/// Programs pick their own colors.
pub fn adapt(slice: &mut GridSlice<'_>) {
    if !palette::terminal().is_light() {
        return;
    }
    for row in 0..slice.height() {
        for col in 0..slice.width() {
            if let Some(style) = slice.cell(col, row).map(|cell| cell.style()) {
                slice.restyle(col, row, on_light(style));
            }
        }
    }
}

pub fn on_light(style: Style) -> Style {
    Style {
        fg: style.fg.map(turn),
        bg: style.bg.map(turn),
        ..style
    }
}

fn turn(color: Color) -> Color {
    match color {
        Color::White => Color::Black,
        Color::Black => Color::White,
        // The grays, from the darkest to the lightest.
        Color::AnsiValue(gray @ 232..) => Color::AnsiValue(232 + (255 - gray)),
        color => match (ansi_index(color), color.rgb()) {
            // The terminal picks these, and the bright ones fade into its background.
            (Some(bright @ 9..=14), _) => Color::AnsiValue(bright - 8),
            (None, Some(rgb)) => darken(rgb),
            _ => color,
        },
    }
}

fn darken((r, g, b): (u8, u8, u8)) -> Color {
    let luma = (0.299 * f32::from(r) + 0.587 * f32::from(g) + 0.114 * f32::from(b)) / 255.0;
    let part = |part: u8| (f32::from(part) * (BRIGHTEST / luma).min(1.0)) as u8;
    Color::Rgb {
        r: part(r),
        g: part(g),
        b: part(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn light_and_dark_swap_and_bright_colors_darken() {
        let bar = Style::new().fg(Color::White).bg(Color::AnsiValue(234));
        let light = Style::new().fg(Color::Black).bg(Color::AnsiValue(253));
        assert_eq!(on_light(bar), light);
        assert_eq!(turn(Color::Yellow), Color::AnsiValue(3));
        assert_eq!(turn(Color::DarkRed), Color::DarkRed);
        let yellow = Color::Rgb {
            r: 234,
            g: 179,
            b: 8,
        };
        assert!(matches!(
            turn(yellow),
            Color::Rgb {
                r: 100..180,
                g: 80..140,
                ..
            }
        ));
        let brown = Color::Rgb {
            r: 90,
            g: 50,
            b: 10,
        };
        assert_eq!(turn(brown), brown);
    }
}
