//! The usage page: what all machines used, and how they are.

use smelt_style::style::{Color, Style};
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::{AGENT, DIM, Painter, QUIET, RULE, fg, load, put_all, shorten};
use crate::app::usage::{Part, Period, date, input, price, short, tokens};
use crate::app::{Hit, Link};

/// The rows of the chart without its labels.
const BARS: u16 = 8;
/// The cells for the scale on the left of the chart.
const SCALE: u16 = 7;

impl Painter<'_> {
    pub(super) fn usage(&mut self, slice: &mut GridSlice<'_>) {
        let app = self.app;
        let mut col = 1;
        for period in Period::EACH {
            let is_shown = period == app.period;
            let hit = Hit::Period(period);
            col = self.pill(slice, (col, 1), period.label(), is_shown, hit);
        }
        if !app.usage.is_known() {
            let failed = app.usage.errors().count() == app.stations.len();
            let text = match failed {
                true => "no machine can tell what was used",
                false => "adding up",
            };
            slice.put_str(2, 3, text, fg(DIM));
            self.machines(slice, 5);
            return;
        }
        let total = app.usage.total(app.period);
        let cached = (total.cache_read_tokens * 100).checked_div(input(&total));
        let mut col = 2;
        for (value, name) in [
            (short(tokens(&total)), "tokens"),
            (price(&total), "cost"),
            (short(total.completion_tokens), "output"),
            (format!("{}%", cached.unwrap_or(0)), "input cached"),
            (short(total.calls), "requests"),
        ] {
            slice.put_str(col, 3, &value, fg(Color::White).bold());
            slice.put_str(col, 4, name, fg(DIM));
            col += display_width(&value).max(display_width(name)) + 4;
        }
        self.days(slice, 6);
        let row = 6 + BARS + 4;
        let row = self.parts(slice, row);
        self.machines(slice, row);
    }

    /// The tokens of each day as bars.
    fn days(&mut self, slice: &mut GridSlice<'_>, top: u16) {
        let app = self.app;
        let room = slice.width().saturating_sub(SCALE + 4);
        let count = match app.period {
            Period::Today | Period::Week => 7,
            Period::Month => 30,
            Period::All => (room / 2).clamp(1, 90),
        };
        let each = (room / count).clamp(1, 10);
        let bar = if each > 2 { each - 1 } else { 1 };
        let days = app.usage.days(count.min(room / each).into());
        let most = days.iter().map(|(_, day)| tokens(day)).max().unwrap_or(0);

        let hovered = days.iter().find(|(day, _)| Some(*day) == app.hovered);
        let col = slice.put_str(2, top, "Tokens per day", fg(Color::White).bold()) + 2;
        if let Some((day, used)) = hovered {
            let text = format!("{}  {}  {}", date(*day), short(tokens(used)), price(used));
            slice.put_str(col, top, &text, fg(AGENT));
        } else {
            slice.put_str(col, top, &format!("last {} days", days.len()), fg(DIM));
        }
        let bottom = top + 1 + BARS;
        for (row, value) in [(top + 1, most), (top + 1 + BARS / 2, most / 2)] {
            let text = short(value);
            let at = SCALE.saturating_sub(display_width(&text));
            slice.put_str(at, row, &text, fg(DIM));
            slice.rule_h_range(SCALE + 1, row, each * days.len() as u16, fg(RULE).dim());
        }
        for (at, (day, used)) in days.iter().enumerate() {
            let col = SCALE + 1 + at as u16 * each;
            let color = match Some(*day) == app.hovered {
                true => Color::White,
                false => AGENT,
            };
            let eighths = (tokens(used) * u64::from(BARS) * 8).div_ceil(most.max(1));
            put_bar(slice, (col, bottom), bar, eighths, color);
            let place = Rect::new(col, top + 1, each, BARS);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Day(*day));
        }
        slice.rule_h_range(SCALE + 1, bottom, each * days.len() as u16, fg(RULE));
        // As many dates as fit, and always the last one.
        let end = SCALE + 1 + days.len() as u16 * each;
        let every = (8 / each + 1).max(days.len() as u16 / 8);
        let mut room = end;
        for (at, (day, _)) in days.iter().enumerate().rev().step_by(every.into()) {
            let text = date(*day);
            let width = display_width(&text);
            let col = (SCALE + 1 + at as u16 * each).min(end.saturating_sub(width));
            if col + width <= room {
                slice.put_str(col, bottom + 1, &text, fg(DIM));
                room = col.saturating_sub(2);
            }
        }
    }

    /// What used the most, side by side. Returns the row below.
    fn parts(&self, slice: &mut GridSlice<'_>, top: u16) -> u16 {
        let app = self.app;
        let parts = [
            ("By model", Part::Model),
            ("By project", Part::Project),
            ("By machine", Part::Machine),
        ];
        let width = (slice.width().saturating_sub(4) / parts.len() as u16).min(56);
        let machines = app.stations.len() as u16 + 3;
        let rows = slice.height().saturating_sub(top + machines).clamp(3, 14);
        let mut most_rows = 0;
        for (at, (title, part)) in parts.into_iter().enumerate() {
            let col = 2 + at as u16 * width;
            slice.put_str(col, top, title, fg(Color::White).bold());
            let lines = app.usage.parts(app.period, part);
            let most = lines.first().map_or(0, |(_, total)| tokens(total));
            most_rows = most_rows.max(lines.len().min(rows.into()) as u16);
            for (row, (name, total)) in (top + 1..).zip(lines.iter().take(rows.into())) {
                let used = tokens(total);
                // Name, bar, tokens and cost, with a gap to the next column.
                let numbers = 16;
                let room = width.saturating_sub(numbers + 3);
                let names = (room * 3 / 5).max(8).min(room);
                slice.put_str(col, row, &shorten(name, names), fg(QUIET));
                let bars = room.saturating_sub(names + 1);
                let eighths = (used * u64::from(bars) * 8).div_ceil(most.max(1));
                put_line(slice, (col + names + 1, row), eighths);
                let text = format!("{:>7}{:>9}", short(used), price(total));
                slice.put_str(col + room + 1, row, &text, fg(Color::White));
            }
        }
        top + most_rows + 2
    }

    /// How busy each machine is, and what it cannot tell.
    fn machines(&self, slice: &mut GridSlice<'_>, top: u16) {
        let app = self.app;
        slice.put_str(2, top, "Load", fg(Color::White).bold());
        let names = app
            .stations
            .iter()
            .map(|it| display_width(&it.machine.name));
        let names = names.max().unwrap_or(0);
        for (row, station) in (top + 1..).zip(&app.stations) {
            let col = put_all(slice, 1, row, &load(station, names), None) + 2;
            let down = station.feeds.iter().find_map(|feed| match &feed.link {
                Link::Down(error) => Some(&**error),
                _ => None,
            });
            let mut errors = app.usage.errors();
            let error = errors.find(|(name, _)| *name == station.machine.name);
            if let Some(error) = down.or(error.map(|(_, error)| error)) {
                let error = shorten(error, slice.width().saturating_sub(col + 1));
                slice.put_str(col, row, &error, fg(Color::Red));
            }
        }
    }
}

/// A bar that stands on the row above `bottom`.
fn put_bar(slice: &mut GridSlice<'_>, at: (u16, u16), width: u16, eighths: u64, color: Color) {
    const PARTS: [char; 8] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇'];
    let (col, bottom) = at;
    let full = (eighths / 8) as u16;
    for x in col..col + width {
        for up in 0..full {
            slice.set(x, bottom - 1 - up, '█', fg(color));
        }
        let part = PARTS[(eighths % 8) as usize];
        if part != ' ' {
            slice.set(x, bottom - 1 - full, part, fg(color));
        }
    }
}

/// A bar that starts at a cell and goes right.
fn put_line(slice: &mut GridSlice<'_>, (col, row): (u16, u16), eighths: u64) {
    // Half as high as the row, so the bars of a table stay apart.
    let cells = (eighths.div_ceil(8)) as u16;
    for x in col..col + cells {
        slice.set(x, row, '▄', Style::new().fg(AGENT));
    }
}
