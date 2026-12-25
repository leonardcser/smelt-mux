//! Runs the app in a terminal: reads its input, listens to the machines and
//! draws.

use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::clipboard::CopyToClipboard;
use crossterm::event::{self, KeyboardEnhancementFlags};
use crossterm::execute;
use smelt_style::palette;
use smelt_term::{Surface, TerminalSession, colors};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::time::{sleep, timeout};

use super::draw::draw;
use super::state::Saved;
use super::{App, Msg};
use crate::config::Config;
use crate::machine::Machine;

/// The least time between two frames.
const FRAME: Duration = Duration::from_millis(8);
/// How often to draw when nothing happens, for the times in the list.
const IDLE: Duration = Duration::from_secs(1);
/// How often to ask what was used since.
const USAGE: Duration = Duration::from_secs(60);

/// Runs the app, and shows the directory `place` in it if there is one.
pub async fn run(place: Option<String>) -> Result<()> {
    let (tell, mut told) = mpsc::unbounded_channel();
    let mut app = App::new(Config::load()?, Saved::load()?, tell.clone())?;
    if let Some(place) = place {
        app.open_place(0, &place);
    }
    palette::set_terminal(colors::query().colors.palette());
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
        tokio::spawn(add_up(at, station.machine.clone(), tell.clone()));
    }
    let result = show(&mut session, &mut app, &mut told).await;
    let saved = app.saved.save();
    drop(session);
    result.and(saved)
}

async fn show<W: Write>(
    session: &mut TerminalSession<W>,
    app: &mut App,
    told: &mut UnboundedReceiver<Msg>,
) -> Result<()> {
    let mut surface = Surface::default();
    loop {
        let wait = app.settle();
        draw(session, &mut surface, app)?;
        let drawn = Instant::now();
        let wait = wait.unwrap_or(IDLE).min(IDLE);
        let Ok(message) = timeout(wait, told.recv()).await else {
            continue;
        };
        let mut next = message;
        while let Some(message) = next {
            handle(app, &mut surface, message)?;
            next = told.try_recv().ok();
            if next.is_none() {
                // What a program draws in one go often comes in parts.
                let rest = FRAME.saturating_sub(drawn.elapsed());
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
        if std::mem::take(&mut app.unsaved) {
            app.saved.save()?;
        }
        if app.quit {
            return Ok(());
        }
    }
}

fn handle(app: &mut App, surface: &mut Surface, message: Msg) -> Result<()> {
    match message {
        Msg::Input(event) => app.input(surface, event),
        Msg::InputEnded(error) => return Err(error.into()),
        Msg::News {
            machine,
            feed,
            news,
        } => app.learn(machine, feed, news),
        Msg::View(event) => app.view_event(event),
        Msg::Started {
            machine,
            feed,
            cwd,
            spot,
            result,
        } => app.started((machine, feed), cwd, spot, result),
        Msg::Revived(key, result) => app.revived(&key, result),
        Msg::Stopped(key, result) => app.stopped(&key, result),
        Msg::Usage(machine, query, answer) => {
            let name = &app.stations[machine].machine.name;
            app.usage.update(name, &query, answer);
        }
        Msg::Main(machine, job, Ok(path)) => app.work_in(machine, job, path),
        Msg::Main(_, _, Err(error)) => app.message = Some(error),
        Msg::Places(machine, places) => {
            app.stations[machine].places = places;
            app.offer_places();
        }
    }
    Ok(())
}

/// Asks a machine for all it used, and then for what is new.
async fn add_up(at: usize, machine: Machine, tell: UnboundedSender<Msg>) {
    let mut first = true;
    loop {
        let query = super::usage::query(first);
        let answer = machine.host.usage(&query).await;
        first &= answer.is_err();
        let answer = answer.map_err(|error| error.to_string());
        if tell.send(Msg::Usage(at, query, answer)).is_err() {
            return;
        }
        sleep(USAGE).await;
    }
}

impl App {
    fn view_event(&mut self, event: smelt_pty::Event) {
        if let smelt_pty::Event::Copy(text) = event {
            self.copied.push(text);
        }
        // One that failed stays, so its user can read why.
        let ended = |popup: &super::Popup| popup.terminal.exit() == Some(smelt_pty::Exit::Code(0));
        self.popup.take_if(|popup| ended(popup));
    }
}
