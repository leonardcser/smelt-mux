//! The usage page: what all machines used, and how they are.
//! Its charts are filled, and darker towards the bottom.

use smelt_style::style::Color;
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::{AGENT, COST, DIM, Painter, QUIET, RULE, fg, rgb, shorten};
use crate::app::Hit;
use crate::app::usage::{Measure, Part, Period, date, input, price, short, tokens};

/// The row of the days, and the rows around their bars.
const DAYS: u16 = 6;
const AROUND: u16 = 4;
/// The rows of the bars, and whether there are lists, from the most to the least
/// that shows. The load comes first.
const SHAPES: [(u16, bool); 4] = [(8, true), (4, true), (4, false), (2, false)];
/// The cells for the scale on the left of a chart, and a gap.
const SCALE: u16 = 7;
/// How many models or projects always show, if there are as many.
const LEAST: u16 = 3;
/// The cells of the numbers in a list, and of one with names that can be read.
const NUMBERS: u16 = 16;
const LIST: u16 = 27;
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
            let width = display_width(&value).max(display_width(name));
            if col + width >= slice.width() {
                break;
            }
            slice.put_str(col, 3, &value, fg(Color::White).bold());
            slice.put_str(col, 4, name, fg(DIM));
            col += width + 4;
        }
        let room = slice.height().saturating_sub(self.load_rows(0));
        let fits = |(bars, lists): &(u16, bool)| {
            let lists = if *lists { LEAST + 2 } else { 0 };
            DAYS + bars + AROUND + lists <= room
        };
        let shape = SHAPES.into_iter().find(fits);
        let (bars, lists) = shape.unwrap_or(SHAPES[SHAPES.len() - 1]);
        self.days(slice, DAYS, bars);
        let row = DAYS + bars + AROUND;
        let row = if lists { self.parts(slice, row) } else { row };
        self.machines(slice, row);
    }

    /// What each day took as bars, which are `tall`.
    fn days(&mut self, slice: &mut GridSlice<'_>, top: u16, tall: u16) {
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
        let bottom = top + 1 + tall;
        for (row, value) in [(top + 1, most), (top + 1 + tall / 2, most / 2.0)] {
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
            let eighths = (share * f64::from(tall * 8)).ceil() as u64;
            put_bar(slice, Rect::new(col, top + 1, bar, tall), eighths, color);
            let place = Rect::new(col, top + 1, each, tall);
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

    /// What used the most, as many lists side by side as fit. Returns the row below.
    fn parts(&self, slice: &mut GridSlice<'_>, top: u16) -> u16 {
        let app = self.app;
        let measure = app.measure;
        let parts = [
            ("By model", Part::Model),
            ("By project", Part::Project),
            ("By machine", Part::Machine),
        ];
        let across = slice.width().saturating_sub(4);
        let count = (across / LIST).clamp(1, parts.len() as u16);
        let width = (across / count).min(56);
        // Its title and the gap below, and then the load.
        let room = slice.height().saturating_sub(top + 2);
        let load = self.load_rows(room.saturating_sub(LEAST));
        let rows = room.saturating_sub(load).clamp(LEAST, 14);
        let mut most_rows = 0;
        for (at, (title, part)) in parts.into_iter().take(count.into()).enumerate() {
            let col = 2 + at as u16 * width;
            slice.put_str(col, top, title, fg(Color::White).bold());
            let lines = app.usage.parts(app.period, part, measure);
            let most = lines.first().map_or(0.0, |(_, total)| measure.of(total));
            most_rows = most_rows.max(lines.len().min(rows.into()) as u16);
            for (row, (name, total)) in (top + 1..).zip(lines.iter().take(rows.into())) {
                // Name, bar, tokens and cost, with a gap to the next column.
                let room = width.saturating_sub(NUMBERS + 3);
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

#[cfg(test)]
mod tests {
    use smelt_control::{UsageGroup, UsageTotal};
    use smelt_term::HitRegistry;
    use smelt_term::grid::Grid;

    use super::*;
    use crate::app::state::now_ms;
    use crate::app::usage::query;
    use crate::app::{App, Station};
    use crate::history::{HOUR_MS, STEP_MS, Sample};
    use crate::load::Load;
    use crate::machine::Machine;

    /// Four machines that were busy, the third with a GPU.
    fn busy() -> App {
        let mut app = crate::app::tests::app();
        let here = app.stations[0].machine.clone();
        app.stations.clear();
        for (at, name) in ["macbook", "dev", "ai", "bench"].into_iter().enumerate() {
            let load = Load {
                cpu: 20,
                memory: 40,
                disk: 90,
                gpu: (at == 2).then_some(10),
                gpu_memory: (at == 2).then_some(55),
            };
            let samples = (0..60).rev().map(|back| Sample {
                at_ms: now_ms() - back * STEP_MS * 24,
                load,
                peak: None,
            });
            app.stations.push(Station {
                machine: Machine {
                    name: name.into(),
                    ..here.clone()
                },
                color: None,
                load: Some(load),
                past: samples.collect(),
                feeds: Vec::new(),
                builds: None,
                home: String::new(),
                places: Vec::new(),
            });
            let rows = (0..20u64).map(|model| UsageGroup {
                start_ms: Some(now_ms() - HOUR_MS),
                provider: None,
                model: Some(format!("model-{model}")),
                project: None,
                session: None,
                total: UsageTotal {
                    calls: 38_300,
                    prompt_tokens: 449_000_000,
                    completion_tokens: 9_000_000,
                    cache_read_tokens: 9_000_000_000,
                    cost_usd: Some(35_200.0),
                    ..UsageTotal::default()
                },
            });
            app.usage.update(name, &query(true), Ok(rows.collect()));
        }
        app
    }

    fn page(app: &App, width: u16, height: u16) -> String {
        let mut grid = Grid::new(width, height);
        let mut hits = HitRegistry::new();
        let mut painter = Painter {
            app,
            hits: &mut hits,
        };
        painter.usage(&mut grid.slice_mut(Rect::new(0, 0, width, height)));
        let row = |y| {
            let cells = grid.row(y).iter();
            let text: String = cells.map(|cell| cell.symbol.as_str().to_owned()).collect();
            text.trim_end().to_owned() + "\n"
        };
        (0..height).map(row).collect()
    }

    #[test]
    fn a_small_page_shows_less_but_nothing_cut_off() {
        for (width, height) in [(183, 52), (120, 29), (80, 23), (60, 52), (50, 17)] {
            let page = page(&busy(), width, height);
            for name in ["Load", "macbook", "dev", "ai", "bench"] {
                assert!(page.contains(name), "{name}");
            }
            let has_all = page.contains("requests");
            assert_eq!(has_all, width > 50);
            assert!(has_all || !page.contains("req"));
            assert_eq!(page.contains("By model"), height > 23);
            assert_eq!(page.contains("model-1 "), height > 23);
        }
    }
}
