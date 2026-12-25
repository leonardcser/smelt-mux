//! How busy the machines are and were, below each other on one time axis. Where
//! nothing shows, the machine was off or asleep.

use smelt_style::style::Color;
use smelt_term::display_width;
use smelt_term::geometry::Rect;
use smelt_term::grid::GridSlice;

use super::charts::put_bar;
use super::{AGENT, DIM, Painter, QUIET, fg, level, load, put_all, shorten};
use crate::app::state::now_ms;
use crate::app::usage::Span;
use crate::app::{Hit, Link, Station};
use crate::history::{STEP_MS, means};
use crate::load::Load;

/// The rows for the processor: as many as fit of the first to the last.
const TALL: [u16; 2] = [3, 2];
/// Of what is not the processor.
const OTHER: Color = Color::AnsiValue(110);
/// The first cell of the strips, after a name and a number.
const LEFT: u16 = 13;

impl Painter<'_> {
    /// The rows that the load takes if it can have `room`.
    pub(super) fn load_rows(&self, room: u16) -> u16 {
        let stations = &self.app.stations;
        match self.tall(room) {
            Some(tall) => 2 + stations.iter().map(|it| rows(it, tall)).sum::<u16>(),
            None => 1 + stations.len() as u16,
        }
    }

    /// The rows for each processor, or nothing if there is no room for strips.
    fn tall(&self, room: u16) -> Option<u16> {
        let stations = &self.app.stations;
        let all = |tall: &u16| 2 + stations.iter().map(|it| rows(it, *tall)).sum::<u16>();
        TALL.into_iter().find(|tall| all(tall) <= room)
    }

    /// How busy each machine is and was, and what it cannot tell.
    pub(super) fn machines(&mut self, slice: &mut GridSlice<'_>, top: u16) {
        let app = self.app;
        let mut col = slice.put_str(2, top, "Load", fg(Color::White).bold()) + 1;
        let Some(tall) = self.tall(slice.height().saturating_sub(top)) else {
            self.lines(slice, top + 1);
            return;
        };
        for each in Span::EACH {
            let is_shown = each == app.span;
            col = self.pill(slice, (col, top), each.label(), is_shown, Hit::Span(each));
        }
        let span = app.span.ms();
        // Between the times below.
        let hours = match app.span {
            Span::Day => 4,
            Span::Week => 24,
        };
        let room = slice.width().saturating_sub(LEFT + 2);
        let count = u64::from(room).min(span / STEP_MS);
        let end = now_ms() / STEP_MS * STEP_MS;
        let time = |at: u64| end - span + span * at / count;
        let is_hovered = |at: u64| matches!(app.hovered, Some(Hit::Time(ms)) if ms == time(at));
        let hovered = (0..count).find(|at| is_hovered(*at));
        if let Some(at) = hovered {
            slice.put_str(col + 1, top, &moment(time(at)), fg(Color::White));
        }

        let mut row = top + 1;
        for station in &app.stations {
            let past = means(&station.past, (end - span, end), count);
            let shown = match hovered {
                Some(at) => past[at as usize],
                None => station.load,
            };
            let name = shorten(&station.machine.name, LEFT - 3);
            slice.put_str(2, row, &name, fg(station.color.unwrap_or(QUIET)));
            for (name, tall, color, used) in measures(station, tall) {
                let bottom = row + tall;
                slice.put_str(2, bottom - 1, name, fg(DIM));
                let (text, style) = match shown.and_then(|load| used(&load)) {
                    Some(used) => (format!("{used:>3}%"), level(used)),
                    None => ("  -".into(), fg(DIM)),
                };
                slice.put_str(7, bottom - 1, &text, style);
                row = bottom;
                let Some(color) = color else { continue };
                for (col, (at, load)) in (LEFT..).zip((0..).zip(&past)) {
                    let Some(used) = load.as_ref().and_then(used) else {
                        continue;
                    };
                    let color = if hovered == Some(at) {
                        Color::White
                    } else {
                        color
                    };
                    let eighths = (u64::from(used) * u64::from(tall) * 8).div_ceil(100).max(1);
                    put_bar(slice, (col, bottom), 1, eighths, color);
                }
            }
            if let Some(error) = self.error(station) {
                let error = shorten(error, room);
                slice.put_str(LEFT, row - 1, &error, fg(Color::Red));
            }
        }
        for (col, at) in (LEFT..).zip(0..count) {
            let place = Rect::new(col, top + 1, 1, row - top - 1);
            self.hits
                .record_local(slice.grid_rect(), place, Hit::Time(time(at)));
        }

        // Where a day or a few hours start.
        let part = |at| {
            let time = local(time(at));
            (time.tm_yday, time.tm_hour / hours)
        };
        let mut free = LEFT;
        for at in 1..count {
            let col = LEFT + at as u16;
            if col < free || part(at) == part(at - 1) {
                continue;
            }
            let time = local(time(at));
            let text = match hours {
                24 => day(&time),
                _ => format!("{}:00", time.tm_hour),
            };
            if col + display_width(&text) <= LEFT + room {
                free = slice.put_str(col, row, &text, fg(DIM)) + 2;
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

/// What to show of a machine: the name, the rows, the color of its strip if it
/// has one, and the used percents.
type Measure = (&'static str, u16, Option<Color>, fn(&Load) -> Option<u8>);

fn measures(station: &Station, tall: u16) -> impl Iterator<Item = Measure> {
    let mut known = station.past.iter().map(|sample| &sample.load);
    let has_gpu = known.any(|load| load.gpu.is_some());
    let has_gpu = has_gpu || station.load.is_some_and(|load| load.gpu.is_some());
    let gpu: Measure = ("gpu", 1, Some(OTHER), |load| load.gpu);
    let first: [Measure; 2] = [
        ("cpu", tall, Some(AGENT), |load| Some(load.cpu)),
        ("mem", 1, Some(OTHER), |load| Some(load.memory)),
    ];
    let disk: Measure = ("disk", 1, None, |load| Some(load.disk));
    first
        .into_iter()
        .chain(has_gpu.then_some(gpu))
        .chain([disk])
}

fn rows(station: &Station, tall: u16) -> u16 {
    measures(station, tall).map(|(_, rows, ..)| rows).sum()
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

/// As in `Fri 25`.
fn day(time: &libc::tm) -> String {
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    format!("{} {}", DAYS[time.tm_wday as usize], time.tm_mday)
}

fn moment(ms: u64) -> String {
    let time = local(ms);
    format!("{} {}:{:02}", day(&time), time.tm_hour, time.tm_min)
}
