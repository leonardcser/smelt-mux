//! Runs the app in a terminal: reads its input, listens to the machines and
//! draws.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers, KeyboardEnhancementFlags};
use crossterm::execute;
use smelt_style::palette;
use smelt_term::{Surface, TerminalSession, colors, kitty};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep, timeout};

use super::draw::{Frame, draw};
use super::store::Store;
use super::{App, End, Msg, Screen, Tab};
use crate::config::Config;
use crate::installed::Installed;
use crate::machine::{Machine, reason, retry_after};
use crate::{share, update};

/// The least time between two frames.
const FRAME: Duration = Duration::from_millis(8);
/// How long to wait for the rest of what a program draws in one go.
const PART: Duration = Duration::from_millis(1);
/// How often to look whether a frame that is held can be drawn.
const HELD: Duration = Duration::from_millis(2);
/// How often to draw when nothing happens, for the times in the list.
const IDLE: Duration = Duration::from_secs(1);
/// How often to ask what was used since.
const USAGE: Duration = Duration::from_secs(60);

/// Runs the app, and shows the directory `place` in it if there is one. If the
/// user is `away`, it goes on with that screen and nothing in it counts as seen.
pub async fn run(place: Option<String>, away: Option<Screen>) -> Result<End> {
    let installed = Installed::now();
    let (tell, mut told) = mpsc::unbounded_channel();
    let config = Config::load()?;
    let messages_from = config.messages_from.clone();
    let read_terminals_from = config.read_terminals_from.clone();
    let auto_update = config.auto_update;
    let (mut store, saved) = Store::open()?;
    let mut app = App::new(config, saved, tell.clone())?;
    if let Some(place) = place {
        app.open_place(0, &place);
    }
    let known = colors::query();
    palette::set_terminal(known.colors.palette());
    kitty::set_detected(known.graphics);
    kitty::measure_cells();
    for key in typed_early(&known.input) {
        let _ = tell.send(Msg::Input(Event::Key(key)));
    }
    let mut session = TerminalSession::builder()
        .buffer_capacity(128 * 1024)
        .focus_events(true)
        .bracketed_paste(true)
        // So programs hear keys such as Shift+Enter apart from Enter.
        .keyboard_enhancements(KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES)
        .enter_stdout()?;
    let input = tell.clone();
    std::thread::spawn(move || {
        loop {
            let message = match event::read() {
                Ok(event) => Msg::Input(event),
                Err(error) => Msg::InputEnded(error),
            };
            let ended = matches!(message, Msg::InputEnded(_));
            if input.send(message).is_err() || ended {
                return;
            }
        }
    });
    for (at, station) in app.stations.iter().enumerate() {
        for (feed, known) in station.feeds.iter().enumerate() {
            let source = known.source.clone();
            let tell = tell.clone();
            tokio::spawn(async move {
                let tell = move |news| {
                    let machine = at;
                    let _ = tell.send(Msg::News {
                        machine,
                        feed,
                        news,
                    });
                };
                source.watch(Box::new(tell)).await;
            });
        }
        let (monitor, tell_about) = (station.monitor.clone(), tell.clone());
        tokio::spawn(async move {
            let tell = |about| drop(tell_about.send(Msg::About(at, about)));
            monitor.watch(tell).await;
        });
        tokio::spawn(add_up(at, station.machine.clone(), tell.clone()));
        if auto_update {
            let tell = tell.clone();
            let tell = move |error| drop(tell.send(Msg::Say(error)));
            tokio::spawn(update::keep(station.machine.clone(), tell));
        }
    }
    if let Some((here, others)) = app.stations.split_first() {
        for other in others {
            for (machines, grant) in [
                (&messages_from, share::Grant::Messages),
                (&read_terminals_from, share::Grant::ReadTerminals),
            ] {
                if !machines.contains(&other.machine.name) {
                    continue;
                }
                let (here, other) = (here.machine.clone(), other.machine.clone());
                let tell = tell.clone();
                let tell = move |error| drop(tell.send(Msg::Say(error)));
                tokio::spawn(share::keep(grant, here, other, tell));
            }
        }
    }
    let result = show(
        &mut session,
        &mut app,
        &mut store,
        &mut told,
        installed,
        away,
    )
    .await;
    let saved = store.sync(&mut app.saved);
    drop(session);
    saved?;
    result
}

async fn show<W: Write>(
    session: &mut TerminalSession<W>,
    app: &mut App,
    store: &mut Store,
    told: &mut UnboundedReceiver<Msg>,
    mut installed: Installed,
    away: Option<Screen>,
) -> Result<End> {
    let mut surface = Surface::default();
    app.input(&mut surface, Event::FocusGained);
    if let Some(screen) = away {
        app.input(&mut surface, Event::FocusLost);
        if screen == Screen::List {
            app.show_list(Tab::Agents);
        }
    }
    let mut drawn = Instant::now();
    let mut has_output = true;
    loop {
        app.is_old = installed.is_new();
        if app.is_old && app.can_restart() {
            return Ok(End::Replaced(app.screen));
        }
        let wait = app.settle();
        let frame = draw(session, &mut surface, app)?;
        // A key changes nothing by itself. What the program does with it shows
        // at once.
        if frame == Frame::New || has_output {
            drawn = Instant::now();
        }
        let wait = wait.unwrap_or(IDLE).min(match frame {
            Frame::Held => HELD,
            _ => IDLE,
        });
        has_output = false;
        let Ok(message) = timeout(wait, told.recv()).await else {
            continue;
        };
        let mut next = message;
        while let Some(message) = next {
            let is_output = matches!(message, Msg::View(_));
            has_output |= is_output;
            handle(app, &mut surface, message)?;
            next = told.try_recv().ok();
            if next.is_none() {
                let part = if is_output { PART } else { Duration::ZERO };
                let rest = FRAME.saturating_sub(drawn.elapsed()).max(part);
                next = timeout(rest, told.recv()).await.ok().flatten();
            }
            if drawn.elapsed() >= FRAME {
                break;
            }
        }
        if let Some(message) = next {
            handle(app, &mut surface, message)?;
        }
        for text in std::mem::take(&mut app.copied) {
            execute!(session.writer(), CopyToClipboard::to_clipboard_from(text))?;
        }
        app.save(store);
        if app.quit {
            return Ok(End::Done(0));
        }
    }
}

fn handle(app: &mut App, surface: &mut Surface, message: Msg) -> Result<()> {
    match message {
        Msg::Input(event) => app.input(surface, event),
        Msg::InputEnded(error) => return Err(error.into()),
        Msg::About(machine, about) => app.hear(machine, about),
        Msg::News {
            machine,
            feed,
            news,
        } => app.learn(machine, feed, news),
        Msg::View(event) => app.view_event(event),
        Msg::Started(key, result) => app.started(&key, result),
        Msg::Revived(key, result) => app.revived(&key, result),
        Msg::Stopped(key, now, result) => app.stopped(&key, now, result),
        Msg::Past(machine, feed, past) => app.learn_past(machine, feed, past),
        Msg::Said(text, keys) => app.learn_said(&text, keys),
        Msg::Uploaded(id, result) => app.uploaded(id, result),
        Msg::Usage(machine, query, answer) => {
            let name = &app.stations[machine].machine.name;
            app.usage.update(name, &query, answer);
        }
        Msg::Main(machine, job, Ok(path)) => app.work_in(machine, job, path),
        Msg::Main(machine, _, Err(error)) => {
            let name = &app.stations[machine].machine.name;
            app.message = Some(format!("{name}: {error}"));
        }
        Msg::Say(error) => app.message = Some(error),
        Msg::Places(machine, places) => {
            app.stations[machine].places = places;
            app.offer_places();
        }
    }
    Ok(())
}

/// The keys in what was typed before the app read any. Nothing if some of it may
/// be half of a longer sequence.
fn typed_early(input: &[u8]) -> Vec<KeyEvent> {
    let text = std::str::from_utf8(input).unwrap_or_default();
    if text.contains('\x1b') {
        return Vec::new();
    }
    let key = |c: char| match c {
        '\r' | '\n' => KeyCode::Enter.into(),
        '\t' => KeyCode::Tab.into(),
        '\x7f' => KeyCode::Backspace.into(),
        '\x01'..='\x1a' => {
            let letter = char::from(c as u8 - 1 + b'a');
            KeyEvent::new(KeyCode::Char(letter), KeyModifiers::CONTROL)
        }
        c => KeyCode::Char(c).into(),
    };
    text.chars().map(key).collect()
}

/// Asks a machine for all it used, and then for what is new.
async fn add_up(at: usize, machine: Machine, tell: UnboundedSender<Msg>) {
    let mut first = true;
    loop {
        let query = super::usage::query(first);
        let answer = machine.host.usage(&query).await;
        first &= answer.is_err();
        let answer = answer.map_err(reason);
        let pause = answer
            .as_ref()
            .err()
            .map_or(USAGE, |error| retry_after(error, USAGE));
        if tell.send(Msg::Usage(at, query, answer)).is_err() {
            return;
        }
        sleep(pause).await;
    }
}

impl App {
    /// What cannot be saved now is tried again.
    fn save(&mut self, store: &mut Store) {
        if !std::mem::take(&mut self.unsaved) {
            return;
        }
        match store.sync(&mut self.saved) {
            Ok(false) => {}
            Ok(true) => {
                self.find_starters();
                self.refresh();
            }
            Err(error) => {
                self.message = Some(format!("cannot save: {error:#}"));
                self.unsaved = true;
            }
        }
    }

    fn view_event(&mut self, event: smelt_pty::Event) {
        if let smelt_pty::Event::Copy(text) = event {
            self.copied.push(text);
        }
        self.close_ended_popup();
    }
}
