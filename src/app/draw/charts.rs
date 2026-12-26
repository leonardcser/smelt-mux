//! The usage page: what all machines used, and how they are.
//! Its charts are filled, and darker towards the bottom.

use smelt_style::style::Color;
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::{AGENT, COST, DIM, Painter, QUIET, RULE, fg, rgb, shorten};
use crate::app::Hit;
use crate::app::usage::{Measure, Part, Period, date, input, price, short, tokens};

/// The rows of a chart without its labels.
const BARS: u16 = 8;
/// The cells for the scale on the left of a chart, and a gap.
const SCALE: u16 = 7;
/// How many models or projects always show, if there are as many.
const LEAST: u16 = 3;
/// How bright the lowest row of a chart is, compared to the highest.
const FADED: f64 = 0.3;

impl Measure {
    fn color(self) -> Color {
        match self {
            Self::Tokens => AGENT,
            Self::Cost => COST,
        }
    }
}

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

    /// What each day took as bars.
    fn days(&mut self, slice: &mut GridSlice<'_>, top: u16) {
        let app = self.app;
        let measure = app.measure;
        let start = 2 + SCALE;
        let room = slice.width().saturating_sub(start + 2);
        let count = match app.period {
            Period::Today | Period::Week => 7,
            Period::Month => 30,
            Period::All => (room / 2).clamp(1, 90),
        };
        let each = (room / count).clamp(1, 10);
        let bar = if each > 2 { each - 1 } else { 1 };
        let days = app.usage.days(count.min(room / each).into());
        let across = each * days.len() as u16;
        let values = days.iter().map(|(_, day)| measure.of(day));
        let most = values.fold(0.0, f64::max);

        let is_hovered = |day: u64| matches!(app.hovered, Some(Hit::Day(at)) if at == day);
        let hovered = days.iter().find(|(day, _)| is_hovered(*day));
        let mut col = 1;
        for each in Measure::EACH {
            let hit = Hit::Measure(each);
            col = self.pill(slice, (col, top), each.label(), each == measure, hit);
        }
        col += 1;
        if let Some((day, used)) = hovered {
            let (tokens, cost) = (short(tokens(used)), price(used));
            col = slice.put_str(col, top, &date(*day), fg(Color::White)) + 2;
            col = slice.put_str(col, top, &format!("{tokens} tokens"), fg(AGENT)) + 2;
            slice.put_str(col, top, &cost, fg(COST));
        } else {
            slice.put_str(col, top, &format!("last {} days", days.len()), fg(DIM));
        }
        let bottom = top + 1 + BARS;
        for (row, value) in [(top + 1, most), (top + 1 + BARS / 2, most / 2.0)] {
            let text = measure.text(value);
            let at = start.saturating_sub(display_width(&text) + 1);
            slice.put_str(at, row, &text, fg(DIM));
            slice.rule_h_range(start, row, across, fg(RULE).dim());
        }
        for (at, (day, used)) in days.iter().enumerate() {
            let col = start + at as u16 * each;
            let color = match is_hovered(*day) {
                true => Color::White,
                false => measure.color(),
            };
            let share = match most > 0.0 {
                true => measure.of(used) / most,
                false => 0.0,
            };
            let eighths = (share * f64::from(BARS * 8)).ceil() as u64;
            put_bar(slice, Rect::new(col, top + 1, bar, BARS), eighths, color);
            let place = Rect::new(col, top + 1, each, BARS);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Day(*day));
        }
        slice.rule_h_range(start, bottom, across, fg(RULE));
        // As many dates as fit, and always the last one.
        let end = start + across;
        let every = (8 / each + 1).max(days.len() as u16 / 8);
        let mut room = end;
        for (at, (day, _)) in days.iter().enumerate().rev().step_by(every.into()) {
            let text = date(*day);
            let width = display_width(&text);
            let col = (start + at as u16 * each).min(end.saturating_sub(width));
            if col + width <= room {
                slice.put_str(col, bottom + 1, &text, fg(DIM));
                room = col.saturating_sub(2);
            }
        }
    }

    /// What used the most, side by side. Returns the row below.
    fn parts(&self, slice: &mut GridSlice<'_>, top: u16) -> u16 {
        let app = self.app;
        let measure = app.measure;
        let parts = [
            ("By model", Part::Model),
            ("By project", Part::Project),
            ("By machine", Part::Machine),
        ];
        let width = (slice.width().saturating_sub(4) / parts.len() as u16).min(56);
        // Its title and the gap below, and then the load.
        let room = slice.height().saturating_sub(top + 2);
        let load = self.load_rows(room.saturating_sub(LEAST));
        let rows = room.saturating_sub(load).clamp(LEAST, 14);
        let mut most_rows = 0;
        for (at, (title, part)) in parts.into_iter().enumerate() {
            let col = 2 + at as u16 * width;
            slice.put_str(col, top, title, fg(Color::White).bold());
            let lines = app.usage.parts(app.period, part, measure);
            let most = lines.first().map_or(0.0, |(_, total)| measure.of(total));
            most_rows = most_rows.max(lines.len().min(rows.into()) as u16);
            for (row, (name, total)) in (top + 1..).zip(lines.iter().take(rows.into())) {
                // Name, bar, tokens and cost, with a gap to the next column.
                let numbers = 16;
                let room = width.saturating_sub(numbers + 3);
                let names = (room * 3 / 5).max(8).min(room);
                slice.put_str(col, row, &shorten(name, names), fg(QUIET));
                let bars = room.saturating_sub(names + 1);
                let share = match most > 0.0 {
                    true => measure.of(total) / most,
                    false => 0.0,
                };
                let cells = (share * f64::from(bars)).ceil() as u16;
                put_line(slice, (col + names + 1, row), cells, measure.color());
                let style = |shown| {
                    fg(if shown == measure {
                        Color::White
                    } else {
                        QUIET
                    })
                };
                let used = format!("{:>7}", short(tokens(total)));
                let end = slice.put_str(col + room + 1, row, &used, style(Measure::Tokens));
                let cost = format!("{:>9}", price(total));
                slice.put_str(end, row, &cost, style(Measure::Cost));
            }
        }
        top + most_rows + 2
    }
}

/// A bar that stands at the bottom of `place` and fills `eighths` of its rows.
pub(super) fn put_bar(slice: &mut GridSlice<'_>, place: Rect, eighths: u64, color: Color) {
    const PARTS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    for row in 0..place.height {
        let below = u64::from(place.height - 1 - row) * 8;
        let part = eighths.saturating_sub(below).min(8) as usize;
        if part == 0 {
            continue;
        }
        let style = fg(faded(color, row, place.height));
        for col in place.x..place.right() {
            slice.set(col, place.y + row, PARTS[part], style);
        }
    }
}

/// The color in a row of a chart.
fn faded(color: Color, row: u16, tall: u16) -> Color {
    let Color::Rgb { r, g, b } = color else {
        return color;
    };
    let low = f64::from(row) / f64::from(tall.saturating_sub(1).max(1));
    let part = |value: u8| (f64::from(value) * (1.0 - low * (1.0 - FADED))) as u8;
    rgb(part(r), part(g), part(b))
}

/// A bar that starts at a cell and goes right.
fn put_line(slice: &mut GridSlice<'_>, (col, row): (u16, u16), cells: u16, color: Color) {
    // Half as high as the row, so the bars of a table stay apart.
    for x in col..col + cells {
        slice.set(x, row, '▄', fg(color));
    }
}
