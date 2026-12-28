//! The keys and what they do: all of them, those that can follow, and those to
//! begin with.

use smelt_style::style::{Color, Style};
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::text::shorten;
use super::{AGENT, DIM, Painter, QUIET, RULE, fg, light};
use crate::app::App;
use crate::app::keys::{Binding, Command, Job, Place as Works, label};
use crate::app::overlay::Page;
use crate::config::Checkout;

impl Painter<'_> {
    /// What can follow the prefix, above the status line of the whole `screen`.
    pub fn prefix_keys(&self, screen: &mut GridSlice<'_>) {
        let app = self.app;
        let known = app.keys.after(app.is_in_list(), &app.strokes);
        let lines = key_lines(known, app.strokes.len());
        let rows = lines.len().div_ceil(across(&lines, screen.width())) as u16;
        let rows = rows.min(screen.height().saturating_sub(2));
        let top = screen.height().saturating_sub(rows + 2);
        let place = Rect::new(0, top, screen.width(), rows + 1);
        let mut panel = screen.slice_mut(place);
        panel.fill(
            Rect::new(0, 0, place.width, place.height),
            ' ',
            Style::new(),
        );
        panel.rule_h(0, fg(RULE));
        put_lines(&mut panel, 1, rows, &lines, columns(&lines));
        light::adapt(&mut panel);
    }

    /// How to begin, while there is nothing to show.
    pub fn welcome(&self, slice: &mut GridSlice<'_>) {
        let keys = &self.app.keys;
        let list = |command| (Works::List, command);
        let known = [
            (
                list(Command::Work(Job::NewAgent, Checkout::Selected)),
                "start an agent here",
            ),
            (
                list(Command::Work(Job::Terminal, Checkout::Selected)),
                "open a terminal here",
            ),
            (list(Command::Find), "find a project or a directory"),
            (
                (Works::Front, Command::History),
                "go on with an agent of before",
            ),
            (list(Command::Help), "see all keys"),
        ];
        let lines = known.into_iter().filter_map(|((works, command), about)| {
            Some((keys.keys(works, &command)?, about.to_owned()))
        });
        let lines: Vec<_> = lines.collect();
        put_lines(slice, 1, lines.len() as u16, &lines, columns(&lines));
        let prefix = label(&[keys.prefix]);
        let text = format!("{prefix} works everywhere. Press it and wait to see what can follow.");
        let room = slice.width().saturating_sub(4);
        slice.put_str(2, lines.len() as u16 + 2, &shorten(&text, room), fg(DIM));
        light::adapt(slice);
    }

    pub fn help(&self, slice: &mut GridSlice<'_>, page: Page) {
        let lines = help_lines(self.app);
        let (rows, fits) = help_room(&lines, slice.width(), slice.height());
        let from = (page.at * fits).min(lines.len());
        let to = (from + fits).min(lines.len());
        let widths = columns(&lines);
        put_lines(slice, 1, rows, &lines[from..to], widths);
    }
}

/// How many pages all the keys take.
pub fn help_pages(app: &App, width: u16, height: u16) -> usize {
    let lines = help_lines(app);
    lines.len().div_ceil(help_room(&lines, width, height).1)
}

/// The rows of a page, and how many lines it has room for.
fn help_room(lines: &[(String, String)], width: u16, height: u16) -> (u16, usize) {
    let rows = height.saturating_sub(1).max(1);
    (rows, usize::from(rows) * across(lines, width))
}

fn help_lines(app: &App) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for (works, title) in [(Works::Front, "Everywhere"), (Works::List, "In the list")] {
        if !lines.is_empty() {
            lines.push(Default::default());
        }
        lines.push((title.to_owned(), String::new()));
        let known = app.keys.bindings.iter();
        lines.extend(key_lines(known.filter(|binding| binding.place == works), 0));
    }
    lines
}

/// The keys of bindings without the first `typed` ones, and what they do. The
/// same command on several keys is one line.
fn key_lines<'a>(
    bindings: impl Iterator<Item = &'a Binding>,
    typed: usize,
) -> Vec<(String, String)> {
    let mut lines: Vec<(String, String)> = Vec::new();
    for binding in bindings {
        let keys = label(&binding.strokes[typed..]);
        match lines.iter_mut().find(|(_, about)| *about == binding.about) {
            // The first number stands for all.
            Some(_) if matches!(binding.command, Command::SelectWindow(_)) => {}
            Some((line, _)) => line.push_str(&format!(", {keys}")),
            None => lines.push((keys, binding.about.clone())),
        }
    }
    lines
}

/// The cells for the keys in `lines`, and those for a whole line.
fn columns(lines: &[(String, String)]) -> (u16, u16) {
    let widest = |text: fn(&(String, String)) -> &String| {
        let widths = lines.iter().map(|line| display_width(text(line)));
        widths.max().unwrap_or(0)
    };
    let keys = widest(|(keys, _)| keys) + 2;
    (keys, keys + widest(|(_, about)| about) + 3)
}

/// How many columns of `lines` fit next to each other.
fn across(lines: &[(String, String)], width: u16) -> usize {
    (width / columns(lines).1).max(1).into()
}

/// Writes `lines` from the row `top` in columns of `rows` lines. One without
/// what it does is a title.
fn put_lines(
    slice: &mut GridSlice<'_>,
    top: u16,
    rows: u16,
    lines: &[(String, String)],
    (keys_width, column): (u16, u16),
) {
    let rows = usize::from(rows.max(1));
    for (at, (keys, about)) in lines.iter().enumerate() {
        let (col, row) = (2 + (at / rows) as u16 * column, top + (at % rows) as u16);
        let color = if about.is_empty() {
            AGENT
        } else {
            Color::White
        };
        slice.put_str(col, row, keys, fg(color).bold());
        slice.put_str(col + keys_width, row, about, fg(QUIET));
    }
}
