//! Print the styles of a snapshot without replaying terminal control sequences.

use std::fmt::Write;

use smelt_pty::Snapshot;
use smelt_style::cell_width::graphemes;
use smelt_style::palette::ansi_index;
use smelt_style::style::{Color, Style};
use smelt_term::grid::display_width;

pub fn text(snapshot: &Snapshot) -> String {
    let mut output = String::new();
    let mut active = Style::default();
    for (row, line) in snapshot.lines.iter().enumerate() {
        if row > 0 && !line.continues {
            change(&mut output, &mut active, Style::default());
            output.push('\n');
        }
        let mut column = 0;
        let mut spans = line.spans.iter().peekable();
        for glyph in graphemes(&line.text) {
            while spans.peek().is_some_and(|(range, _)| range.end <= column) {
                spans.next();
            }
            let style = spans
                .peek()
                .filter(|(range, _)| range.contains(&column))
                .map(|(_, style)| *style)
                .unwrap_or_default();
            change(&mut output, &mut active, style);
            output.push_str(glyph);
            column += display_width(glyph);
        }
    }
    change(&mut output, &mut active, Style::default());
    output.truncate(output.trim_end().len());
    output
}

fn change(output: &mut String, active: &mut Style, next: Style) {
    if *active == next {
        return;
    }
    *active = next;
    output.push_str("\x1b[0");
    for (enabled, code) in [
        (next.bold, 1),
        (next.dim, 2),
        (next.italic, 3),
        (next.underline, 4),
        (next.reverse, 7),
        (next.crossedout, 9),
    ] {
        if enabled {
            write!(output, ";{code}").unwrap();
        }
    }
    for (color, code) in [(next.fg, 38), (next.bg, 48)] {
        match color {
            Some(Color::Rgb { r, g, b }) => write!(output, ";{code};2;{r};{g};{b}").unwrap(),
            Some(Color::AnsiValue(index)) => write!(output, ";{code};5;{index}").unwrap(),
            Some(color) if let Some(index) = ansi_index(color) => {
                write!(output, ";{code};5;{index}").unwrap()
            }
            _ => {}
        }
    }
    output.push('m');
}
