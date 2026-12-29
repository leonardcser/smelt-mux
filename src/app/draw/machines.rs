//! How busy the machines are and were, below each other on one time axis. Where
//! a chart shows nothing, not even the lines of its scale, the machine was off or
//! asleep.

use smelt_style::style::Color;
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::charts::put_bar;
use super::text::{put_all, shorten};
use super::{AGENT, DIM, Painter, QUIET, RULE, fg, level, load, rgb};
use crate::app::state::now_ms;
use crate::app::usage::Span;
use crate::app::{App, Hit, Station};
use crate::history::{STEP_MS, Sample, means, within};
use crate::load::Load;
use crate::machine::OFFLINE;

/// The rows a chart can have. It gets more than `USUAL` only of what the page
/// leaves free.
const TALL: [u16; 5] = [8, 6, 4, 3, 2];
const USUAL: u16 = 6;
/// The cells for the names, for the scale of a chart and between two charts.
const NAMES: u16 = 13;
const SCALE: u16 = 5;
const GAP: u16 = 3;
/// The cells of a chart that is still worth a look.
const LEAST: u16 = 32;
/// The processor has the color of an agent.
const MEMORY: Color = rgb(135, 175, 215);
const GPU: Color = rgb(175, 135, 175);
/// By when every machine has told of a sample.
const TOLD_MS: u64 = 40 * 1000;

impl App {
    /// Clamp to the current screen without losing the preferred position on resize.
    pub fn machine_area(&self, (cols, rows): (u16, u16)) -> Rect {
        let names = self
            .stations
            .iter()
            .map(|s| display_width(&s.machine.name))
            .max()
            .unwrap_or(0)
            .clamp(10, 24);
        let width = cols.min(names + 42);
        let height = rows.min(self.stations.len().saturating_add(3) as u16);
        let (right, bottom) = (cols - width, rows - height);
        let (x, y) = self
            .saved
            .machine_position
            .unwrap_or((right / 2, bottom / 2));
        Rect::new(x.min(right), y.min(bottom), width, height)
    }
}

impl Painter<'_> {
    /// Live readings over the current view. Keep the column edges fixed as values change.
    pub(super) fn machine_panel(&self, screen: &mut GridSlice<'_>, top: usize) {
        let stations = &self.app.stations;
        let area = self.app.machine_area((screen.width(), screen.height()));
        let (width, height) = (area.width, area.height);
        let mut panel = screen.slice_mut(area);
        let bar = super::BAR;
        let header = fg(Color::White).bg(super::RAISED).bold();
        let quiet = fg(QUIET).bg(bar);
        panel.fill_row(0, header);
        panel.put_str(2, 0, "Machines", header);
        let rows = usize::from(height.saturating_sub(3).max(1));
        let first = top.min(stations.len().saturating_sub(rows));
        let hint = if stations.len() > rows {
            format!(
                "{}-{} of {}   wheel scroll   drag to move",
                first + 1,
                first + rows,
                stations.len()
            )
        } else {
            "drag to move".to_owned()
        };
        let at = width.saturating_sub(display_width(&hint) + 2);
        if at > 10 {
            panel.put_str(at, 0, &hint, fg(QUIET).bg(super::RAISED));
        }
        let name_width = width.saturating_sub(42).max(8);
        let stride = if width < name_width + 42 { 6 } else { 7 };
        let edge = |i: u16| 2 + name_width + (i + 1) * stride + if i == 4 { 2 } else { 0 };
        panel.fill_row(1, quiet);
        panel.put_str(2, 1, "HOST", quiet);
        for (i, label) in ["CPU", "MEM", "GPU", "DISK", "RTT"].into_iter().enumerate() {
            let end = edge(i as u16);
            if end < width {
                panel.put_str(end - display_width(label), 1, label, quiet);
            }
        }
        for (i, station) in stations.iter().skip(first).take(rows).enumerate() {
            let y = i as u16 + 2;
            panel.fill_row(y, quiet);
            let name = shorten(&station.machine.name, name_width);
            panel.put_str(
                2,
                y,
                &name,
                fg(station.color.unwrap_or(Color::White)).bg(bar),
            );
            let offline = station.is_offline();
            let Some(load) = station.load.filter(|_| !offline) else {
                let state = if offline {
                    "offline"
                } else if station.trouble().is_some() {
                    "unavailable"
                } else {
                    "connecting"
                };
                panel.put_str(name_width + 4, y, state, quiet);
                continue;
            };
            let values = [Some(load.cpu), Some(load.memory), load.gpu, Some(load.disk)];
            for (i, value) in values.into_iter().enumerate() {
                let end = edge(i as u16);
                if end >= width {
                    continue;
                }
                if let Some(used) = value {
                    let text = format!("{used}%");
                    panel.put_str(end - display_width(&text), y, &text, level(used).bg(bar));
                } else {
                    panel.put_str(end - 1, y, "-", quiet);
                }
            }
            if edge(4) < width {
                let latency = station.latency_ms.filter(|_| !station.machine.here);
                let text = latency.map_or_else(|| "-".to_owned(), |ms| format!("{ms}ms"));
                let text = shorten(&text, stride + 1);
                panel.put_str(edge(4) - display_width(&text), y, &text, quiet);
            }
        }
        if height > 3 {
            panel.fill_row(height - 1, quiet);
        }
    }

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
        let each = stations.map(|it| match has_chart(it) {
            true => 1 + tall + u16::from(self.error(it).is_some()),
            false => 1,
        });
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
        // Below the last chart of each column.
        let mut ends = vec![row; charts.into()];
        for (at, station) in app.stations.iter().enumerate() {
            row += if at > 0 { gap(tall) } else { 0 };
            let name = shorten(&station.machine.name, NAMES - 2);
            slice.put_str(2, row, &name, fg(station.color.unwrap_or(QUIET)));
            if !has_chart(station) {
                let text = match station.is_offline() {
                    true => OFFLINE,
                    false => "connecting",
                };
                slice.put_str(2 + NAMES, row, text, fg(DIM));
                row += 1;
                ends.fill(row);
                continue;
            }
            let past = means(&station.past, axis.range(), axis.cells.into());
            let shown = match hovered {
                Some(col) => past[usize::from(col)],
                None => station.load,
            };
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
                axis.chart(slice, place, &measure, &past, hovered);
                ends[usize::from(at)] = place.bottom() + u16::from(self.error(station).is_some());
            }
            row += 1 + tall;
            if let Some((error, color)) = self.error(station) {
                let error = shorten(error, room);
                slice.put_str(2 + NAMES, row, &error, fg(color));
                row += 1;
            }
        }
        for (at, end) in (0..).zip(ends) {
            let left = 2 + NAMES + at * each + SCALE;
            axis.times(slice, left, end);
            for col in 0..axis.cells {
                let place = Rect::new(left + col, top + 1, 1, end - top - 1);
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
            if let Some((error, color)) = self.error(station) {
                let error = shorten(error, slice.width().saturating_sub(col + 1));
                slice.put_str(col, row, &error, fg(color));
            }
        }
    }

    /// Why a machine cannot tell all, and the color to say it in.
    fn error<'a>(&'a self, station: &'a Station) -> Option<(&'a str, Color)> {
        if station.is_offline() {
            return Some((OFFLINE, DIM));
        }
        let mut errors = self.app.usage.errors();
        let usage = errors.find(|(name, _)| *name == station.machine.name);
        // A usage query notices last that the machine is back.
        let usage = usage.map(|(_, error)| error).filter(|it| *it != OFFLINE);
        Some((station.trouble().or(usage)?, Color::Red))
    }
}

/// Whether there is anything to draw. A machine that is offline or did not
/// answer yet may have told nothing.
fn has_chart(station: &Station) -> bool {
    !station.past.is_empty() || !station.is_offline() && !station.is_connecting()
}

/// The blank rows between two machines with charts of `tall` rows.
fn gap(tall: u16) -> u16 {
    u16::from(tall >= 4)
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

    /// One measure over time, with the scale on the left. `past` has a value for
    /// each cell.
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
        for (col, past) in (0..self.cells).zip(past) {
            let Some(used) = measure.used(*past) else {
                continue;
            };
            let cell = Rect::new(place.x + col, place.y, 1, tall);
            for row in [Some(0), half].into_iter().flatten() {
                slice.set(cell.x, cell.y + row, '─', fg(RULE));
            }
            // At least one, so 0% is not the same as nothing.
            let eighths = (u64::from(used) * u64::from(tall) * 8).div_ceil(100).max(1);
            let color = match measure.color {
                Some(color) if hovered != Some(col) => color,
                _ => Color::White,
            };
            put_bar(slice, cell, eighths, color);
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
