use std::sync::Arc;

use crossterm::event::{Event, KeyCode, KeyEvent};
use smelt_pty::Terminal;
use smelt_term::Surface;
use tokio::sync::mpsc;

use super::keys::Command;
use super::space::Direction;
use super::state::Saved;
use super::*;
use crate::source::{Events, Later, State};

const TERMINAL: usize = 0;
const AGENT: usize = 1;

struct Fake(Kind);

impl Source for Fake {
    fn name(&self) -> &'static str {
        match self.0 {
            Kind::Agent => "agent",
            Kind::Terminal => "terminal",
        }
    }

    fn kind(&self) -> Kind {
        self.0
    }

    fn watch(&self, _: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()> {
        Box::pin(std::future::pending())
    }

    fn show(&self, _: &str, _: Events) -> Result<Terminal, String> {
        Err("not in a test".into())
    }

    fn start(&self, _: &str) -> Later<'_, Result<String, String>> {
        Box::pin(std::future::pending())
    }

    fn revive(&self, _: &str, _: &str) -> Later<'_, Result<String, String>> {
        Box::pin(std::future::pending())
    }

    fn stop(&self, _: &str) -> Later<'_, Result<(), String>> {
        Box::pin(std::future::pending())
    }
}

fn app() -> App {
    let (tell, _) = mpsc::unbounded_channel();
    let mut app = App::new(Config::default(), Saved::default(), tell).unwrap();
    let feeds = [Kind::Terminal, Kind::Agent].map(|kind| Feed {
        source: Arc::new(Fake(kind)),
        link: Link::Waiting,
        starting: 0,
    });
    app.stations[0].feeds = feeds.into();
    app
}

fn items(ids: &[&str]) -> News {
    let item = |id: &&str| Item {
        id: (*id).into(),
        name: (*id).into(),
        // The first letter names the project.
        project: id[..1].into(),
        cwd: format!("/{id}"),
        branch: String::new(),
        worktree: String::new(),
        state: State::Idle,
        since_ms: 0,
        created_at_ms: 0,
        finished_at_ms: None,
        watched: false,
        background: false,
    };
    News::Items(ids.iter().map(item).collect())
}

fn key(app: &App, feed: usize, id: &str) -> Key {
    Key {
        machine: app.stations[0].machine.name.clone(),
        source: app.stations[0].feeds[feed].source.name().into(),
        id: id.into(),
    }
}

/// The projects with the panes of each window, the one in front last.
fn show(app: &App) -> String {
    let space = |space: &Space| {
        let windows = space.windows.iter().map(|window| {
            let panes = window.panes.all().into_iter();
            panes
                .map(|pane| &*pane.key.id)
                .collect::<Vec<_>>()
                .join("+")
        });
        let windows: Vec<_> = windows.collect();
        format!("{}[{}]", space.project, windows.join(" "))
    };
    let spaces: Vec<_> = app.saved.spaces.iter().map(space).collect();
    spaces.join(" ")
}

/// What the list shows, with a mark at the cursor.
fn list(app: &App) -> String {
    let rows = app.rows.iter().enumerate().filter_map(|(at, row)| {
        let mark = if at == app.cursor { ">" } else { "" };
        match row {
            Row::Agent(key) => Some(format!("{mark}{}", key.id)),
            Row::Section(section, _) => Some(section.label().to_owned()),
            _ => None,
        }
    });
    rows.collect::<Vec<_>>().join(" ")
}

fn press(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let key = KeyEvent::from(KeyCode::Char(key));
        app.input(&mut Surface::default(), Event::Key(key));
    }
}

#[test]
fn a_terminal_has_a_window_from_the_start_and_an_agent_once_opened() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2"]));
    app.learn(0, TERMINAL, items(&["a3", "b1"]));
    assert_eq!(show(&app), "b[b1] a[a3]");
    app.open(&key(&app, AGENT, "a2"));
    assert_eq!(show(&app), "b[b1] a[a3 a2]");
    assert_eq!(app.target(), Some(key(&app, AGENT, "a2")));
}

#[test]
fn a_pane_closes_with_its_program_but_waits_for_a_lost_machine() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2", "b1"]));
    app.learn(0, TERMINAL, items(&["a2", "b1"]));
    assert_eq!(show(&app), "b[b1] a[a2]");
    app.learn(0, TERMINAL, News::Lost("gone".into()));
    app.learn(0, TERMINAL, items(&["b1"]));
    assert_eq!(show(&app), "b[b1] a[a2]");

    let old = key(&app, TERMINAL, "a2");
    app.reviving.insert(old.clone());
    app.learn(0, TERMINAL, items(&["b1", "a9"]));
    app.revived(&old, Ok("a9".into()));
    app.learn(0, TERMINAL, items(&["b1", "a9"]));
    assert_eq!(show(&app), "b[b1] a[a9]");
}

#[test]
fn a_split_gets_what_starts_even_if_its_source_is_faster() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    let start = |app: &mut App, told: &[&str], id: &str| {
        app.stations[0].feeds[TERMINAL].starting += 1;
        app.learn(0, TERMINAL, items(told));
        let spot = Spot::Beside(key(app, TERMINAL, "a1"), Direction::Right);
        app.started((0, TERMINAL), "/".into(), spot, Ok(id.into()));
    };
    start(&mut app, &["a1", "a2"], "a2");
    assert_eq!(show(&app), "a[a1+a2]");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a2")));
    start(&mut app, &["a1", "a2"], "a3");
    app.learn(0, TERMINAL, items(&["a1", "a2", "a3"]));
    assert_eq!(show(&app), "a[a1+a3+a2]");
}

#[test]
fn a_directory_opens_as_the_project_it_is_in() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.stations[0].feeds[TERMINAL].starting += 1;
    app.started((0, TERMINAL), "/".into(), Spot::Own, Ok("b1".into()));
    assert_eq!(show(&app), "a[a1]");
    app.learn(0, TERMINAL, items(&["a1", "b1"]));
    assert_eq!(show(&app), "a[a1] b[b1]");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));
}

#[test]
fn a_directory_shows_what_is_open_there_and_waits_for_its_machine() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2", "b1"]));
    app.open(&key(&app, TERMINAL, "b1"));
    app.open_place(0, "/a1");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));
    app.learn(0, TERMINAL, News::Machine(Load::default(), "/home".into()));
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a1")));
    let elsewhere = format!("{}:/a2", app.stations[0].machine.name);
    app.open_place(0, &elsewhere);
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a2")));
}

#[test]
fn the_cursor_opens_the_section_it_moves_into_and_loops() {
    let mut app = app();
    for id in ["a3", "a4"] {
        let agent = key(&app, AGENT, id);
        app.saved.toggle_stash(&agent);
    }
    app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4"]));
    app.command(&Command::First);
    assert_eq!(list(&app), ">a1 a2 stashed");
    app.command(&Command::Move(-1));
    assert_eq!(list(&app), "a1 a2 stashed a3 >a4");
    app.command(&Command::Move(1));
    assert_eq!(list(&app), ">a1 a2 stashed");
    app.command(&Command::Move(2));
    assert_eq!(list(&app), "a1 a2 stashed >a3 a4");
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 a3 stashed >a4");
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 >a3 a4");
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 >a4 stashed");
}

#[test]
fn agents_move_among_those_of_their_project_with_a_count() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4", "b1"]));
    assert_eq!(list(&app), ">a1 a2 a3 a4 b1");
    press(&mut app, "J");
    assert_eq!(list(&app), "a2 >a1 a3 a4 b1");
    press(&mut app, "9J");
    assert_eq!(list(&app), "a2 a3 a4 >a1 b1");
    press(&mut app, "vk2K");
    assert_eq!(list(&app), ">a4 a1 a2 a3 b1");
    press(&mut app, "s");
    assert_eq!(list(&app), ">a2 a3 b1 stashed");
    press(&mut app, "3jj");
    assert_eq!(list(&app), "a2 a3 b1 stashed a4 >a1");
}

#[test]
fn marks_are_undone_and_done_again() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3"]));
    press(&mut app, "sjs");
    assert_eq!(list(&app), ">a2 stashed");
    press(&mut app, "u");
    assert_eq!(list(&app), "a2 >a3 stashed");
    press(&mut app, "u");
    assert_eq!(list(&app), ">a1 a2 a3");
    app.command(&Command::Redo);
    assert_eq!(list(&app), "a2 a3 stashed >a1");
    press(&mut app, "ggs");
    app.command(&Command::Redo);
    assert_eq!(app.message.as_deref(), Some("nothing to redo"));
}

#[test]
fn a_checkout_has_one_terminal() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2"]));
    app.learn(0, AGENT, items(&["a2"]));
    app.open(&key(&app, AGENT, "a2"));
    app.command(&Command::Agents);
    press(&mut app, "t");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a2")));
}
