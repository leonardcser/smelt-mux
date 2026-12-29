//! The status line at the bottom.

use smelt_style::style::{Color, Style};
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::text::{put_input, put_right, shorten};
use super::{AGENT, BADGE, BAR, CRITICAL, DIM, Painter, QUIET, TERMINAL, fg, level};
use crate::app::finder::Scope;
use crate::app::keys::{Command, Job, Place as Works, label};
use crate::app::overlay::{Ask, Overlay};
use crate::app::rows::Tab;
use crate::app::space::Space;
use crate::app::{Hit, Screen};
use crate::config::Checkout;

/// The cells that the name of a window may take on the status line.
const WINDOW: u16 = 20;

impl Painter<'_> {
    pub fn status_line(&mut self, slice: &mut GridSlice<'_>) {
        let app = self.app;
        let bar = Style::new().bg(BAR);
        slice.fill_row(0, bar);
        let badge = |slice: &mut GridSlice<'_>, text: &str, color| {
            slice.put_str(0, 0, &format!(" {text} "), fg(color).bg(BADGE).bold()) + 1
        };
        match &app.overlay {
            Some(Overlay::Popup(popup)) => {
                let col = badge(slice, &popup.title, Color::White);
                if !popup.terminal.is_running() {
                    let how = match popup.terminal.exit() {
                        Some(smelt_pty::Exit::Code(code)) => format!("ended with exit code {code}"),
                        Some(smelt_pty::Exit::Failed(error)) => error,
                        _ => "ended".into(),
                    };
                    slice.put_str(col, 0, &format!("{how}, any key closes it"), bar.fg(QUIET));
                }
                return;
            }
            Some(Overlay::Question(question)) => {
                let text = shorten(&question.text, slice.width().saturating_sub(24));
                let col = slice.put_str(1, 0, &text, bar.fg(AGENT).bold()) + 2;
                let col = question.answers.iter().fold(col, |col, answer| {
                    let col = slice.put_str(col, 0, answer.key, bar.fg(Color::White).bold());
                    slice.put_str(col, 0, &format!(" {}  ", answer.text), bar.fg(DIM))
                });
                let col = slice.put_str(col, 0, "any key", bar.fg(Color::White).bold());
                slice.put_str(col, 0, " no", bar.fg(DIM));
                return;
            }
            Some(Overlay::Prompt(prompt)) => {
                let (text, hint) = match prompt.ask {
                    Ask::WindowName => ("rename window", "empty for its own name"),
                    Ask::WindowNumber => ("move window to", "a number"),
                };
                let col = badge(slice, text, Color::White);
                let col = put_input(slice, col, 0, slice.width() / 2, &prompt.text) + 2;
                slice.put_str(col, 0, hint, bar.fg(DIM));
                return;
            }
            Some(Overlay::Help(page)) => {
                badge(slice, "KEYS", Color::White);
                let mut parts = Vec::new();
                let hints: &[_] = match page.is_last() {
                    true => &[("any key", " back")],
                    false => &[("any key", " more  "), ("esc", " back")],
                };
                for (key, about) in hints {
                    parts.push(((*key).to_owned(), fg(Color::White).bold()));
                    parts.push(((*about).to_owned(), fg(DIM)));
                }
                put_right(slice, 0, &parts);
                return;
            }
            None => {}
        }
        // What follows the prefix shows in a panel above, once the user waits.
        if !app.strokes.is_empty() && app.strokes[0] != app.keys.prefix {
            let col = badge(slice, &label(&app.strokes), AGENT);
            self.next_keys(slice, col);
            return;
        }
        if let Some(count) = app.count {
            badge(slice, &count.to_string(), AGENT);
            return;
        }
        let in_front = app.screen == Screen::Front;
        let mode = match (&app.finder, app.typing, app.anchor) {
            (Some(finder), ..) if finder.typing => match finder.scope {
                Scope::Places => Some(("FIND", Color::White)),
                Scope::Past => Some(("HISTORY", Color::White)),
            },
            (Some(_), ..) => Some(("NORMAL", Color::White)),
            (_, true, _) => Some(("INSERT", Color::Green)),
            (.., Some(_)) => Some(("SELECT", Color::Yellow)),
            _ => None,
        };
        let col = match (app.space().filter(|_| in_front), mode) {
            (Some(space), _) => self.windows(slice, space),
            (None, Some((text, color))) => badge(slice, text, color),
            (None, None) => Tab::EACH.into_iter().fold(0, |col, tab| {
                let is_shown = app.tab == tab;
                self.pill(slice, (col, 0), tab.label(), is_shown, Hit::Tab(tab))
            }),
        };
        let upload = app.target().and_then(|key| Some(&app.upload(&key)?.about));
        if let Some(message) = app.message.as_ref().or(upload) {
            let text = shorten(message, slice.width().saturating_sub(col + 2));
            slice.put_str(col + 1, 0, &text, bar.fg(AGENT));
            return;
        }
        let hints = self.hints();
        let mut status = self.warnings(slice.width().saturating_sub(col + 2));
        if !status.is_empty() {
            let end = status.len();
            status.extend(hints.iter().cloned());
            if put_right(slice, col, &status) || put_right(slice, col, &status[..end]) {
                return;
            }
        }
        put_right(slice, col, &hints);
    }

    fn warnings(&self, mut room: u16) -> Vec<(String, Style)> {
        let mut parts = Vec::new();
        for station in &self.app.stations {
            let Some(load) = station
                .load
                .filter(|load| load.disk >= CRITICAL && !station.is_offline())
            else {
                continue;
            };
            let name = shorten(&station.machine.name, 16);
            let warning = [
                (name, fg(station.color.unwrap_or(QUIET))),
                (" disk ".into(), fg(Color::White)),
                (format!("{}%  ", load.disk), level(load.disk)),
            ];
            let width = warning
                .iter()
                .map(|(text, _)| display_width(text))
                .sum::<u16>();
            if width <= room {
                parts.extend(warning);
                room -= width;
            }
        }
        parts
    }

    /// The windows of the project in front. One with an agent shows how it
    /// is, one with a terminal its program, and both the name the user gave them.
    pub fn windows(&mut self, slice: &mut GridSlice<'_>, space: &Space) -> u16 {
        let badge = Style::new().bg(BADGE).bold();
        let mut col = slice.put_str(0, 0, " ", badge);
        if let Some(color) = self
            .app
            .station(&space.project.machine)
            .and_then(|at| at.color)
        {
            col = slice.put_str(col, 0, &space.project.machine, badge.fg(color));
            col = slice.put_str(col, 0, ":", badge.fg(Color::White));
        }
        let project = format!("{} ", space.project.name);
        col = slice.put_str(col, 0, &project, badge.fg(Color::White)) + 1;
        for (at, window) in space.windows.iter().enumerate() {
            let active = at == space.active;
            let style = match active {
                true => fg(Color::White).bg(BAR).bold(),
                false => fg(QUIET).bg(BAR),
            };
            let start = col;
            col = slice.put_str(col, 0, &(at + 1).to_string(), style);
            let (glyph, color) = self.app.window_glyph(window);
            let is_agent = glyph != TERMINAL;
            if is_agent {
                col = slice.put_str(col, 0, &format!(" {glyph}"), style.fg(color));
            }
            if !is_agent || window.name.is_some() {
                let name = shorten(&self.app.window_name(window), WINDOW);
                col = slice.put_str(col, 0, &format!(" {name}"), style);
            }
            if window.zoomed {
                col = slice.put_str(col, 0, " Z", style);
            }
            let place = Rect::new(start, 0, col.saturating_sub(start), 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Window(at));
            col += 2;
        }
        col
    }

    /// Keys for the current view or latency to the focused machine.
    pub fn hints(&self) -> Vec<(String, Style)> {
        let app = self.app;
        let mut parts = Vec::new();
        let mut hint = |key: &str, about: &str| {
            parts.push((key.to_owned(), fg(Color::White).bold()));
            parts.push((format!(" {about}  "), fg(DIM)));
        };
        let key = |command| app.keys.keys(Works::List, &command).unwrap_or_default();
        if let Some(finder) = &app.finder {
            if finder.typing {
                hint("enter", "open");
                hint("C-t", "new terminal");
                hint("esc", "normal");
            } else {
                hint(
                    &key(Command::Work(Job::CopyPath, Checkout::Selected)),
                    "copy path",
                );
                hint(&key(Command::Type), "type");
                hint("esc", "back");
            }
        } else if app.typing {
            hint("C-g", "back");
        } else if app.screen == Screen::List {
            match app.tab {
                Tab::Usage => {
                    hint("h l", "period");
                    hint("j k", "tokens or cost");
                    hint("H L", "load");
                }
                Tab::Agents => hint(&key(Command::Type), "insert"),
                Tab::Projects => {}
            }
            hint(&key(Command::Help), "keys");
        } else if let Some(station) = app.target().and_then(|key| app.station(&key.machine))
            && !station.machine.here
            && !station.is_offline()
            && let Some(ms) = station.latency_ms
        {
            parts.push(("● ".into(), fg(AGENT)));
            parts.push((format!("{ms}ms"), fg(QUIET)));
        }
        if let Some((last, _)) = parts.last_mut() {
            last.truncate(last.trim_end().len());
        }
        parts
    }

    /// The bindings that may follow the keys so far.
    fn next_keys(&self, slice: &mut GridSlice<'_>, mut col: u16) {
        let app = self.app;
        let in_list = app.is_in_list();
        let end = slice.width();
        for binding in app.keys.after(in_list, &app.strokes) {
            let keys = label(&binding.strokes[app.strokes.len()..]);
            let width = display_width(&keys) + display_width(&binding.about) + 3;
            if col + width > end {
                break;
            }
            let bold = fg(Color::White).bg(BAR).bold();
            col = slice.put_str(col, 0, &keys, bold) + 1;
            col = slice.put_str(col, 0, &binding.about, fg(DIM).bg(BAR)) + 2;
        }
    }
}

#[tokio::test]
async fn disk_warning_keeps_machine_color_and_highlights_only_the_percentage() {
    let mut app = crate::app::tests::app();
    let station = &mut app.stations[0];
    station.machine.name = "dev".into();
    station.color = Some(Color::Cyan);
    station.load = Some(crate::load::Load {
        disk: 97,
        ..Default::default()
    });
    let mut hits = smelt_term::HitRegistry::new();
    let painter = Painter {
        app: &app,
        hits: &mut hits,
    };
    let warning = painter.warnings(14);
    assert_eq!(warning[0], ("dev".into(), fg(Color::Cyan)));
    assert_eq!(warning[1], (" disk ".into(), fg(Color::White)));
    assert_eq!(warning[2], ("97%  ".into(), fg(Color::Red).bold()));
    assert!(painter.warnings(13).is_empty());
}
