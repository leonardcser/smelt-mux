//! How busy the machines are and were, below each other on one time axis. Where
//! a chart shows nothing, not even the lines of its scale, the machine was off or
//! asleep.

use smelt_style::style::Color;
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::{AGENT, DIM, Painter, QUIET, fg, level, load, put_all, rgb, shorten};
use crate::app::state::now_ms;
use crate::app::usage::Span;
use crate::app::{Hit, Link, Station};
use crate::history::{STEP_MS, Sample, means, within};
use crate::load::Load;

/// The rows a chart can have. It gets more than `USUAL` only of what the page
/// leaves free.
const TALL: [u16; 4] = [6, 4, 3, 2];
const USUAL: u16 = 4;
/// The cells for the names, for the scale of a chart and between two charts.
const NAMES: u16 = 13;
const SCALE: u16 = 5;
const GAP: u16 = 3;
/// The cells of a chart that is still worth a look.
const LEAST: u16 = 32;
const MEMORY: Color = rgb(135, 175, 215);
const GPU: Color = rgb(175, 135, 175);
/// The lines at 50% and 100%.
const LINE: Color = Color::AnsiValue(239);
/// How bright the lowest row of a chart is, compared to the highest.
const FADED: f64 = 0.7;
/// The dots of a cell, for each of its two columns from the lowest to the highest.
const DOTS: [[u32; 4]; 2] = [[0x40, 0x04, 0x02, 0x01], [0x80, 0x20, 0x10, 0x08]];
/// By when every machine has told of a sample.
const TOLD_MS: u64 = 40 * 1000;

impl Painter<'_> {
    /// The rows that the load takes if it can have `room`.
    pub(super) fn load_rows(&self, room: u16) -> u16 {
        match self.tall(room, USUAL) {
            Some(tall) => self.rows(tall),
            None => 1 + self.app.stations.len() as u16,
        }
    }

    /// The rows for each chart, or nothing if there is no room for them.
    fn tall(&self, room: u16, most: u16) -> Option<u16> {
        let mut each = TALL.into_iter().filter(|tall| *tall <= most);
        each.find(|tall| self.rows(*tall) <= room)
    }

    /// The rows for all machines, with the title and the times.
    fn rows(&self, tall: u16) -> u16 {
        let stations = self.app.stations.iter();
        let each = stations.map(|it| 1 + tall + u16::from(self.error(it).is_some()));
        let gaps = (self.app.stations.len() as u16 - 1) * gap(tall);
        2 + each.sum::<u16>() + gaps
    }

    /// How busy each machine is and was, and what it cannot tell.
    pub(super) fn machines(&mut self, slice: &mut GridSlice<'_>, top: u16) {
        let app = self.app;
        let mut col = slice.put_str(2, top, "Load", fg(Color::White).bold()) + 1;
        let room = slice.width().saturating_sub(2 + NAMES);
        let most = app
            .stations
            .iter()
            .map(|it| measures(it).filter(|it| it.color.is_some()).count() as u16);
        let charts = most.max().unwrap_or(0).min(room / (SCALE + LEAST + GAP));
        let tall = self.tall(slice.height().saturating_sub(top), TALL[0]);
        let Some(tall) = tall.filter(|_| charts > 0) else {
            self.lines(slice, top + 1);
            return;
        };
        for each in Span::EACH {
            let is_shown = each == app.span;
            col = self.pill(slice, (col, top), each.label(), is_shown, Hit::Span(each));
        }
        let each = room / charts;
        let axis = Axis::new(app.span, each - SCALE - GAP);
        let hovered = (0..axis.cells)
            .find(|col| matches!(app.hovered, Some(Hit::Time(ms)) if ms == axis.time(*col)));
        let when = match hovered {
            Some(col) => axis.moment(col),
            None => "now".into(),
        };

        let mut row = top + 1;
        for (at, station) in app.stations.iter().enumerate() {
            row += if at > 0 { gap(tall) } else { 0 };
            let past = |parts| means(&station.past, axis.range(), parts);
            let dots = past(u64::from(axis.cells) * 2);
            let shown = match hovered {
                Some(col) => past(axis.cells.into())[usize::from(col)],
                None => station.load,
            };
            let name = shorten(&station.machine.name, NAMES - 2);
            slice.put_str(2, row, &name, fg(station.color.unwrap_or(QUIET)));
            let (drawn, listed): (Vec<_>, Vec<_>) = (0..)
                .zip(measures(station))
                .partition(|(at, measure)| *at < charts && measure.color.is_some());
            for (row, (_, measure)) in (row + 1..=row + tall).zip(listed) {
                let col = slice.put_str(2, row, &format!("{:<4}", measure.name), fg(DIM));
                put_level(slice, (col, row), measure.used(shown));
            }
            for (at, measure) in drawn {
                let left = 2 + NAMES + at * each + SCALE;
                let col = slice.put_str(left, row, measure.name, fg(Color::White)) + 1;
                let col = put_level(slice, (col, row), measure.used(shown)) + 1;
                let text = format!("{when:<0$}", axis.moment(0).len());
                let mut col = slice.put_str(col, row, &text, fg(QUIET)) + 2;
                let known = within(&station.past, axis.range());
                for (name, value) in measure.sums(known, station.load) {
                    col = slice.put_str(col, row, &format!("{name} "), fg(DIM));
                    col = slice.put_str(col, row, &format!("{value}%"), fg(QUIET)) + 2;
                }
                let place = Rect::new(left, row + 1, axis.cells, tall);
                axis.chart(slice, place, &measure, &dots, hovered);
            }
            row += 1 + tall;
            if let Some(error) = self.error(station) {
                let error = shorten(error, room);
                slice.put_str(2 + NAMES, row, &error, fg(Color::Red));
                row += 1;
            }
        }
        for at in 0..charts {
            let left = 2 + NAMES + at * each + SCALE;
            axis.times(slice, left, row);
            for col in 0..axis.cells {
                let place = Rect::new(left + col, top + 1, 1, row - top - 1);
                let hit = Hit::Time(axis.time(col));
                self.hits.record_local(slice.grid_rect(), place, hit);
            }
        }
    }

    /// One line for each machine, where there is no room for more.
    fn lines(&self, slice: &mut GridSlice<'_>, top: u16) {
        let stations = &self.app.stations;
        let names = stations.iter().map(|it| display_width(&it.machine.name));
        let names = names.max().unwrap_or(0);
        for (row, station) in (top..).zip(stations) {
            let col = put_all(slice, 1, row, &load(station, names), None) + 2;
            if let Some(error) = self.error(station) {
                let error = shorten(error, slice.width().saturating_sub(col + 1));
                slice.put_str(col, row, &error, fg(Color::Red));
            }
        }
    }

    /// Why a machine cannot tell all.
    fn error<'a>(&'a self, station: &'a Station) -> Option<&'a str> {
        let down = station.feeds.iter().find_map(|feed| match &feed.link {
            Link::Down(error) => Some(&**error),
            _ => None,
        });
        let mut errors = self.app.usage.errors();
        let error = errors.find(|(name, _)| *name == station.machine.name);
        down.or(error.map(|(_, error)| error))
    }
}

/// The blank rows between two machines with charts of `tall` rows.
fn gap(tall: u16) -> u16 {
    u16::from(tall >= USUAL)
}

/// The time from the left to the right of every chart.
struct Axis {
    span: Span,
    cells: u16,
    end: u64,
}

impl Axis {
    fn new(span: Span, cells: u16) -> Self {
        Self {
            span,
            cells,
            end: (now_ms() - TOLD_MS) / STEP_MS * STEP_MS,
        }
    }

    fn range(&self) -> (u64, u64) {
        (self.end - self.span.ms(), self.end)
    }

    /// When a cell starts.
    fn time(&self, col: u16) -> u64 {
        self.range().0 + self.span.ms() * u64::from(col) / u64::from(self.cells)
    }

    /// When a cell starts, as short as is clear.
    fn moment(&self, col: u16) -> String {
        let time = local(self.time(col));
        let clock = format!("{:02}:{:02}", time.tm_hour, time.tm_min);
        match self.span {
            Span::Hour | Span::Day => clock,
            Span::Week => format!("{} {clock}", weekday(&time)),
        }
    }

    /// One measure over time, with the scale on the left. `past` has two values
    /// for each cell.
    fn chart(
        &self,
        slice: &mut GridSlice<'_>,
        place: Rect,
        measure: &Measure,
        past: &[Option<Load>],
        hovered: Option<u16>,
    ) {
        let tall = place.height;
        // Only with an even number of rows does one start at 50%.
        let half = (tall.is_multiple_of(2) && tall > 2).then_some(tall / 2);
        let scale = [(0, "100%"), (tall - 1, "0%")].into_iter();
        for (row, text) in scale.chain(half.map(|row| (row, "50%"))) {
            slice.put_str(
                place.x - SCALE,
                place.y + row,
                &format!("{text:>4}"),
                fg(QUIET),
            );
        }
        let used = |at: u16| measure.used(past[usize::from(at)]);
        // At least one, so 0% is not the same as nothing.
        let dots = |used: u8| (u32::from(used) * u32::from(tall) * 4).div_ceil(100).max(1);
        for col in 0..self.cells {
            let pair = [used(2 * col), used(2 * col + 1)];
            if pair == [None, None] {
                continue;
            }
            for row in 0..tall {
                let below = u32::from(tall - 1 - row) * 4;
                let mut cell = 0;
                for (used, column) in pair.into_iter().zip(DOTS) {
                    let high = used.map_or(0, dots).saturating_sub(below);
                    cell |= column.iter().take(high as usize).sum::<u32>();
                }
                let (cell, color) = match measure.color {
                    _ if cell == 0 && (row == 0 || half == Some(row)) => (0x09, LINE),
                    _ if hovered == Some(col) => (cell, Color::White),
                    Some(color) => (cell, faded(color, row, tall)),
                    None => (cell, QUIET),
                };
                if let Some(dots) = char::from_u32(0x2800 + cell).filter(|_| cell > 0) {
                    slice.set(place.x + col, place.y + row, dots, fg(color));
                }
            }
        }
    }

    /// The times below a chart: where a day or some minutes start, and its end.
    fn times(&self, slice: &mut GridSlice<'_>, left: u16, row: u16) {
        let minutes = match self.span {
            Span::Hour => 10,
            Span::Day => 4 * 60,
            Span::Week => 24 * 60,
        };
        let step = |col| {
            let time = local(self.time(col));
            (time.tm_yday, (time.tm_hour * 60 + time.tm_min) / minutes)
        };
        let now = self.cells - 3;
        slice.put_str(left + now, row, "now", fg(DIM));
        let mut free = 0;
        for col in 1..now {
            if col < free || step(col) == step(col - 1) {
                continue;
            }
            let time = local(self.time(col));
            let text = match self.span {
                Span::Week => format!("{} {}", weekday(&time), time.tm_mday),
                _ => format!("{:02}:{:02}", time.tm_hour, step(col).1 * minutes % 60),
            };
            let end = col + display_width(&text) + 2;
            if end <= now {
                slice.put_str(left + col, row, &text, fg(DIM));
                free = end;
            }
        }
    }
}

/// The color in a row of a chart, darker the lower it is.
fn faded(color: Color, row: u16, tall: u16) -> Color {
    let Color::Rgb { r, g, b } = color else {
        return color;
    };
    let low = f64::from(row) / f64::from(tall.saturating_sub(1).max(1));
    let part = |value: u8| (f64::from(value) * (1.0 - low * (1.0 - FADED))) as u8;
    rgb(part(r), part(g), part(b))
}

/// What to show of a machine. Without a color it has no chart.
struct Measure {
    name: &'static str,
    color: Option<Color>,
    of: fn(&Load) -> Option<u8>,
}

impl Measure {
    fn used(&self, load: Option<Load>) -> Option<u8> {
        (self.of)(&load?)
    }

    /// The mean and the most, also of `now`, which no sample knows yet.
    fn sums(&self, samples: &[Sample], now: Option<Load>) -> Vec<(&'static str, u64)> {
        let values = || samples.iter().filter_map(|sample| (self.of)(&sample.load));
        let peaks = samples
            .iter()
            .map(|sample| sample.peak.unwrap_or(sample.load));
        let peaks = peaks.filter_map(|load| (self.of)(&load));
        let sum: u64 = values().map(u64::from).sum();
        let mean = sum.checked_div(values().count() as u64);
        let most = peaks.chain(self.used(now)).max().map(u64::from);
        let named = [("avg", mean), ("peak", most)];
        named
            .into_iter()
            .filter_map(|(name, value)| Some((name, value?)))
            .collect()
    }
}

/// The ones with a chart come first.
fn measures(station: &Station) -> impl Iterator<Item = Measure> {
    let past = station.past.iter().map(|sample| &sample.load);
    let has_gpu = past.chain(&station.load).any(|load| load.gpu.is_some());
    let measure = |name, color, of| Measure { name, color, of };
    let first = [
        measure("cpu", Some(AGENT), |load| Some(load.cpu)),
        measure("mem", Some(MEMORY), |load| Some(load.memory)),
    ];
    let gpu = has_gpu.then(|| measure("gpu", Some(GPU), |load| load.gpu));
    let disk = measure("disk", None, |load| Some(load.disk));
    let gpu_memory = has_gpu.then(|| measure("vram", None, |load| load.gpu_memory));
    first.into_iter().chain(gpu).chain([disk]).chain(gpu_memory)
}

/// The used percent, in the same room whatever it is.
fn put_level(slice: &mut GridSlice<'_>, (col, row): (u16, u16), used: Option<u8>) -> u16 {
    match used {
        Some(used) => slice.put_str(col, row, &format!("{used:>3}%"), level(used)),
        None => slice.put_str(col, row, "   -", fg(DIM)),
    }
}

/// The time on the clock here.
fn local(ms: u64) -> libc::tm {
    let seconds = (ms / 1000) as libc::time_t;
    // SAFETY: the C library fills in a value that is all numbers.
    unsafe {
        let mut time = std::mem::zeroed();
        libc::localtime_r(&seconds, &mut time);
        time
    }
}

fn weekday(time: &libc::tm) -> &'static str {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    DAYS[time.tm_wday as usize]
}
