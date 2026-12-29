use std::sync::Arc;
use std::time::Duration;

use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use smelt_pty::Terminal;
use smelt_term::{Rect, Surface};
use tokio::sync::mpsc;

use super::keys::Command;
use super::life::Life;
use super::showing::{AWAY, REST};
use super::space::{Direction, Pane, Project};
use super::start::Spot;
use super::state::Saved;
use super::*;
use crate::config::Checkout;
use crate::source::{Events, Later, Past, Plan, Size, State};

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

    fn unnamed(&self) -> &'static str {
        "new"
    }

    fn prepare(&self, _: Size, _: Option<&str>, _: Events) {}

    fn watch(&self, _: Box<dyn Fn(News) + Send + Sync>) -> Later<'_, ()> {
        Box::pin(std::future::pending())
    }

    fn show(&self, _: &str, _: Events) -> Result<Terminal, String> {
        Err("not in a test".into())
    }

    fn plan(&self, events: Events) -> Option<Plan> {
        let command = smelt_pty::Command {
            program: "cat".into(),
            ..smelt_pty::Command::default()
        };
        (self.0 == Kind::Agent).then(|| Plan {
            id: "a9".into(),
            key: "key".into(),
            terminal: Terminal::spawn(command, events),
        })
    }

    fn start(
        &self,
        _: Option<String>,
        _: &str,
        _: Option<Size>,
        _: Events,
    ) -> Later<'_, Result<New, String>> {
        Box::pin(std::future::pending())
    }

    fn revive(&self, _: &str, _: &str) -> Later<'_, Result<String, String>> {
        Box::pin(std::future::pending())
    }

    fn stop(&self, _: &str, _: bool) -> Later<'_, Result<(), String>> {
        Box::pin(std::future::pending())
    }
}

pub fn app() -> App {
    let (tell, _) = mpsc::unbounded_channel();
    let mut app = App::new(Config::default(), Saved::default(), tell).unwrap();
    let feeds = [Kind::Terminal, Kind::Agent].map(|kind| Feed {
        source: Arc::new(Fake(kind)),
        link: Link::Waiting,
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
        ..Item::default()
    };
    News::Items(ids.iter().map(item).collect())
}

/// What a machine says that has the smelt `smelt`.
fn machine_news(smelt: &str) -> About {
    let builds = Builds {
        smelt_mux: "1".into(),
        smelt: smelt.into(),
    };
    About::Now(Load::default(), "/home".into(), builds)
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
        format!("{}[{}]", space.project.name, windows.join(" "))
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

fn reviving(app: &App) -> Vec<Key> {
    app.lives.those(|life| life.comes() && !life.starts())
}

fn press(app: &mut App, keys: &str) {
    for key in keys.chars() {
        let key = KeyEvent::from(KeyCode::Char(key));
        app.input(&mut Surface::default(), Event::Key(key));
    }
}

/// What the app asks.
fn question(app: &App) -> Option<String> {
    match &app.overlay {
        Some(Overlay::Question(question)) => Some(question.text.clone()),
        _ => None,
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
fn focus_can_arrive_before_the_terminal_inventory() {
    let mut app = app();
    let focus = |id: &str| About::Request(crate::open::Request::Focus(id.into()));
    app.hear(0, focus("b1"));
    app.learn(0, AGENT, items(&["b1"]));
    app.learn(0, TERMINAL, items(&["a1", "b1"]));
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));
    app.hear(0, focus("a1"));
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a1")));

    // A late inventory must not interrupt the user typing in a1.
    app.hear(0, focus("c1"));
    press(&mut app, "x");
    app.learn(0, TERMINAL, items(&["a1", "b1", "c1"]));
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a1")));
}

#[test]
fn a_shell_keeps_its_place_across_shutdown_and_loss_of_connection() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2", "b1"]));
    app.learn(0, TERMINAL, items(&["a2", "b1"]));
    assert_eq!(show(&app), "b[b1] a[a1 a2]");
    app.end(&[key(&app, TERMINAL, "a1")], true);
    app.learn(0, TERMINAL, News::Lost("gone".into()));
    app.learn(0, TERMINAL, items(&["b1"]));
    assert_eq!(show(&app), "b[b1] a[a2]");

    let old = key(&app, TERMINAL, "a2");
    app.lives.revive(&old);
    app.learn(0, TERMINAL, items(&["b1", "a9"]));
    app.revived(&old, Ok("a9".into()));
    app.learn(0, TERMINAL, items(&["b1", "a9"]));
    assert_eq!(show(&app), "b[b1] a[a9]");
}

/// Starts from the state on disk, with neither source connected yet.
fn reopen(before: &App) -> App {
    let mut next = app();
    next.saved = serde_json::from_slice(&serde_json::to_vec(&before.saved).unwrap()).unwrap();
    next.show_front();
    next.restore_agents();
    next
}

#[tokio::test]
async fn sleeping_agents_are_listed_but_only_the_focused_one_restarts() {
    let mut first = app();
    first.learn(0, AGENT, items(&["a1", "a2", "a3"]));
    let [one, two, three] = ["a1", "a2", "a3"].map(|id| key(&first, AGENT, id));
    first.open(&one);
    first.open(&two);
    // Processes can disappear before the app stops.
    first.learn(0, AGENT, items(&[]));
    let mut app = reopen(&first);
    assert_eq!(app.agents().count(), 3);
    assert_eq!(app.target(), Some(two.clone()));
    app.learn(0, AGENT, News::Lost("offline".into()));
    app.settle();
    assert!(reviving(&app).is_empty());
    app.learn(0, AGENT, items(&[]));
    app.settle();
    assert_eq!(reviving(&app), std::slice::from_ref(&two));
    app.revived(&two, Err("unavailable".into()));
    app.settle();
    assert!(reviving(&app).is_empty());
    assert!(app.trouble(&two).unwrap().contains("unavailable"));
    assert!(app.retry(&two));
    app.settle();
    assert!(app.lives.is_reviving(&two));
    app.learn(0, AGENT, items(&["a2"]));
    app.revived(&two, Err("already running".into()));
    assert!(app.trouble(&two).is_none());
    app.show_list(Tab::Agents);
    app.select(&Row::Agent(three.clone()));
    app.moved = Instant::now() - REST;
    app.settle();
    assert!(reviving(&app).is_empty());
    assert_eq!(app.agents().count(), 3);
    app.open_row();
    app.settle();
    assert_eq!(reviving(&app), [three]);
    app.end(std::slice::from_ref(&one), true);
    assert!(reopen(&app).item(&one).is_none());
}

#[tokio::test]
async fn a_focused_agent_that_stops_waits_for_enter() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1"]));
    let agent = key(&app, AGENT, "a1");
    app.open(&agent);
    app.settle();
    app.learn(0, AGENT, items(&[]));
    app.settle();
    assert!(reviving(&app).is_empty());
    assert_eq!(
        app.trouble(&agent).as_deref(),
        Some("sleeping - enter to resume")
    );
    app.input(&mut Surface::default(), Event::Key(KeyCode::Enter.into()));
    app.settle();
    assert!(app.lives.is_reviving(&agent));
}

#[test]
fn a_saved_pane_alone_lists_its_agent_before_the_machine_connects() {
    let mut first = app();
    first.learn(0, AGENT, items(&["a1"]));
    let agent = key(&first, AGENT, "a1");
    first.open(&agent);
    let mut state = serde_json::to_value(&first.saved).unwrap();
    state.as_object_mut().unwrap().remove("agents");
    first.saved = serde_json::from_value(state).unwrap();
    let next = reopen(&first);
    assert_eq!(list(&next), ">a1");
    assert_eq!(next.cwd(&agent), Some("/a1"));
}

#[tokio::test]
async fn a_terminal_restores_its_conversation_unless_it_is_still_running() {
    let mut first = app();
    first.learn(0, TERMINAL, processes(&[("a8", 7), ("a9", 12)]));
    first.learn(0, AGENT, processes(&[("a2", 12)]));
    let agent = key(&first, AGENT, "a2");
    first.open(&agent);
    for order in [[AGENT, TERMINAL], [TERMINAL, AGENT]] {
        let mut app = reopen(&first);
        let mut live = reopen(&first);
        for feed in order {
            app.learn(0, feed, items(&[]));
            app.settle();
            let running = if feed == AGENT {
                processes(&[("a2", 12)])
            } else {
                processes(&[("a8", 7), ("a9", 12)])
            };
            live.learn(0, feed, running);
            live.settle();
        }
        assert_eq!(show(&app), "a[a8 a2]");
        assert_eq!(app.target(), Some(agent.clone()));
        assert_eq!(reviving(&app), std::slice::from_ref(&agent));
        assert_eq!(show(&live), "a[a8 a9]");
        assert!(reviving(&live).is_empty());
        assert_eq!(live.subject(&live.target().unwrap()), &agent);
        // During shutdown either inventory can empty first.
        for feed in order {
            live.learn(0, feed, items(&[]));
        }
        assert_eq!(reopen(&live).target(), Some(agent.clone()));
    }
}

fn new_one(id: &str) -> New {
    New {
        id: id.into(),
        terminal: None,
    }
}

/// The one that shows and has no ID yet.
fn starting(app: &App) -> Key {
    app.lives.those(Life::starts).remove(0)
}

#[tokio::test]
async fn what_starts_shows_at_once_and_gets_what_was_typed() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "b1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::Split(Direction::Right));
    let new = starting(&app);
    assert_eq!(app.target(), Some(new.clone()));
    assert_eq!(show(&app), format!("b[b1] a[a1+{}]", new.id));
    app.stations[0].feeds[TERMINAL].link = Link::Up;
    app.settle();
    assert!(reviving(&app).is_empty());
    press(&mut app, "ls");
    // Its source may be the first to tell of it.
    app.learn(0, TERMINAL, items(&["a1", "a2", "b1"]));
    app.open(&key(&app, TERMINAL, "b1"));
    app.started(&new, Ok((new_one("a2"), "/".into())));
    assert_eq!(show(&app), "a[a1+a2] b[b1]");
    assert_eq!(
        app.lives
            .get(&key(&app, TERMINAL, "a2"))
            .unwrap()
            .typed
            .len(),
        2
    );
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));
}

#[tokio::test]
async fn an_agent_shows_before_it_starts_and_stays_when_that_fails() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.learn(0, AGENT, items(&["a2"]));
    app.open(&key(&app, AGENT, "a2"));
    app.command(&Command::Work(Job::NewAgent, Checkout::Selected));
    let new = key(&app, AGENT, "a9");
    assert_eq!(app.target(), Some(new.clone()));
    assert!(app.views.get(&new).is_some());
    assert_eq!(app.trouble(&new), None);

    app.started(&new, Err("no room".into()));
    assert_eq!(show(&app), "a[a1 a2 a9]");
    let trouble = app.trouble(&new);
    assert_eq!(trouble.as_deref(), Some("no room - enter tries again"));
    app.input(&mut Surface::default(), Event::Key(KeyCode::Enter.into()));
    assert_eq!(app.trouble(&new), None);
    assert!(app.lives.starts(&new));

    app.started(&new, Ok((new_one("a9"), "/a2".into())));
    app.learn(0, AGENT, items(&["a2", "a9"]));
    assert_eq!(show(&app), "a[a1 a2 a9]");
    assert!(!app.lives.is_busy() && app.views.get(&new).is_some());
}

#[tokio::test]
async fn a_directory_opens_as_the_project_it_turns_out_to_be_in() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.hear(0, machine_news("1"));
    app.open_place(0, "/b1");
    let new = starting(&app);
    assert_eq!(show(&app), format!("a[a1] b1[{}]", new.id));
    app.started(&new, Ok((new_one("b1"), "/b1".into())));
    assert_eq!(show(&app), "a[a1] b1[b1]");
    app.learn(0, TERMINAL, items(&["a1", "b1"]));
    assert_eq!(show(&app), "a[a1] b[b1]");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));

    app.open_place(0, "/c1");
    let failed = starting(&app);
    app.started(&failed, Err("no room".into()));
    let trouble = app.trouble(&failed);
    assert_eq!(trouble.as_deref(), Some("no room - enter tries again"));
    app.input(&mut Surface::default(), Event::Key(KeyCode::Enter.into()));
    assert!(app.lives.starts(&failed));
    app.drop_pane(&failed);
    assert_eq!(show(&app), "a[a1] b[b1]");
}

#[tokio::test]
async fn the_finder_keeps_its_keys_whatever_starts() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::NewWindow { at_end: true });
    let new = starting(&app);
    app.command(&Command::Find);
    press(&mut app, "s");
    app.started(&new, Ok((new_one("a2"), "/".into())));
    app.learn(0, TERMINAL, items(&["a1", "a2"]));
    app.input(&mut Surface::default(), Event::Key(KeyCode::Tab.into()));
    press(&mut app, "j");
    assert_eq!(app.finder.unwrap().query, "sj");
}

#[tokio::test]
async fn keys_of_the_list_work_on_what_the_finder_selects() {
    let mut app = app();
    app.stations[0].home = "/home/me".into();
    app.stations[0].places = vec!["~/dev/one".into(), "~/dev/two".into()];
    app.learn(0, AGENT, items(&["a1", "b2"]));
    let esc = |app: &mut App| app.input(&mut Surface::default(), Event::Key(KeyCode::Esc.into()));
    press(&mut app, "/dev");
    esc(&mut app);
    press(&mut app, "ky");
    assert_eq!(app.copied, ["/home/me/dev/two"]);
    press(&mut app, "ggGy");
    assert_eq!(app.copied[1], "/home/me/dev/one");
    press(&mut app, "i");
    app.input(&mut Surface::default(), Event::Paste("/two".into()));
    esc(&mut app);
    press(&mut app, "y");
    assert_eq!(app.copied[2], "/home/me/dev/two");
    press(&mut app, "/one");
    esc(&mut app);
    press(&mut app, "y");
    assert_eq!(app.copied[3], "/home/me/dev/one");
    esc(&mut app);
    assert!(app.finder.is_none());

    press(&mut app, "/b2");
    esc(&mut app);
    press(&mut app, "s");
    assert_eq!(list(&app), ">a1 stashed");
    press(&mut app, "dd");
    let closed = key(&app, AGENT, "b2");
    assert!(app.lives.is_stopping(&closed));
    assert_eq!(
        app.finder.unwrap().selected().unwrap().place,
        Place::Past(closed)
    );
}

#[tokio::test]
async fn closing_asks_before_interrupting_work_but_not_for_idle_agents() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    let News::Items(mut agents) = items(&["a2", "a3", "a4"]) else {
        unreachable!()
    };
    agents[0].state = State::Working;
    agents[2].locked = true;
    app.learn(0, AGENT, News::Items(agents));

    press(&mut app, "ggdd");
    assert_eq!(question(&app).as_deref(), Some("close \"a2\"?"));
    assert_eq!(list(&app), ">a2 a3 a4");
    press(&mut app, "n");
    assert_eq!(list(&app), ">a2 a3 a4");
    press(&mut app, "ddy");
    assert_eq!(list(&app), ">a3 a4");
    press(&mut app, "dd");
    assert!(app.overlay.is_none());
    assert_eq!(list(&app), ">a4");

    // One that runs on is selected again, and says why.
    app.stopped(&key(&app, AGENT, "a3"), false, Err("offline".into()));
    assert_eq!(list(&app), ">a3 a4");
    let expected = "\"a3\" did not close: offline";
    assert_eq!(app.message.as_deref(), Some(expected));
    assert!(app.overlay.is_none());

    press(&mut app, "Gdd");
    assert!(app.overlay.is_none());
    let expected = "\"a4\" can only be closed in its own terminal";
    assert_eq!(app.message.as_deref(), Some(expected));
    press(&mut app, "ggVGddy");
    assert_eq!(list(&app), ">a4");

    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::ClosePane);
    assert_eq!(show(&app), "a[a1]");
    press(&mut app, "y");
    assert_eq!(show(&app), "");
}

/// What runs, each as the process that shows it.
fn processes(known: &[(&str, u32)]) -> News {
    let ids: Vec<_> = known.iter().map(|(id, _)| *id).collect();
    let News::Items(mut items) = items(&ids) else {
        unreachable!()
    };
    for (item, (_, process)) in items.iter_mut().zip(known) {
        item.process = Some(*process);
    }
    News::Items(items)
}

#[tokio::test]
async fn a_closed_tab_ends_its_agent_and_comes_back_if_that_fails() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3"]));
    let agents = ["a1", "a2", "a3"].map(|id| key(&app, AGENT, id));
    agents.iter().for_each(|key| app.open(key));
    app.open(&agents[1]);
    let command = smelt_pty::Command {
        program: "cat".into(),
        ..smelt_pty::Command::default()
    };
    let terminal = Terminal::spawn(command, Box::new(app.events()));
    app.views.insert(agents[1].clone(), terminal);
    app.command(&Command::ClosePane);
    assert_eq!(show(&app), "a[a1 a3]");
    assert_eq!(app.agents().count(), 2);
    // What was typed is still there, and so is the user.
    app.stopped(&agents[1], false, Err("offline".into()));
    assert_eq!(show(&app), "a[a1 a2 a3]");
    assert!(app.views.get(&agents[1]).is_some());
    assert_eq!(app.target(), Some(agents[1].clone()));

    // Unless that one went on with something else.
    app.command(&Command::ClosePane);
    app.input(&mut Surface::default(), Event::Paste("x".into()));
    app.stopped(&agents[1], false, Err("offline".into()));
    assert_ne!(app.target(), Some(agents[1].clone()));

    app.open(&agents[1]);
    app.command(&Command::ClosePane);
    app.stopped(&agents[1], false, Ok(()));
    assert!(app.views.get(&agents[1]).is_none());
    app.learn(0, AGENT, items(&["a1", "a3"]));
    assert_eq!(show(&app), "a[a1 a3]");
}

#[tokio::test]
async fn a_terminal_and_the_agent_it_shows_are_one() {
    let mut app = app();
    app.learn(0, AGENT, processes(&[("a1", 11), ("a2", 12)]));
    app.open(&key(&app, AGENT, "a2"));
    app.learn(0, TERMINAL, processes(&[("a8", 7), ("a9", 12)]));
    // The pane of the terminal is the one that stays, with the focus.
    assert_eq!(show(&app), "a[a8 a9]");
    let terminal = key(&app, TERMINAL, "a9");
    assert_eq!(app.target(), Some(terminal.clone()));
    let window = &app.saved.spaces[0].windows[1];
    assert_eq!(app.window_name(window), "a2");

    app.command(&Command::Agents);
    assert_eq!(list(&app), ">a2 a1");
    app.open_row();
    assert_eq!(show(&app), "a[a8 a9]");
    app.command(&Command::Agents);
    press(&mut app, "ddy");
    assert_eq!(list(&app), ">a1");
    assert_eq!(show(&app), "a[a8]");
    app.learn(0, TERMINAL, processes(&[("a8", 7), ("a9", 12)]));
    assert_eq!(show(&app), "a[a8]");
    app.stopped(&key(&app, AGENT, "a2"), true, Err("no".into()));
    assert_eq!(show(&app), "a[a8 a9]");

    // Without its agent it is a terminal like any other.
    app.learn(0, AGENT, processes(&[("a1", 11)]));
    app.learn(0, TERMINAL, processes(&[("a8", 7), ("a9", 9)]));
    assert_eq!(app.window_name(&app.saved.spaces[0].windows[1]), "a9");
    let mut next = reopen(&app);
    next.learn(0, TERMINAL, items(&[]));
    assert_eq!(show(&next), "a[a8 a9]");
    assert!(next.sleeping(&key(&next, AGENT, "a2")));
}

async fn wait_for(what: impl Fn() -> bool) {
    let waits = async {
        while !what() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(10), waits).await;
    ended.expect("the program does nothing");
}

/// Shows a preview of `key` that then says that it shows the session `id`.
async fn show_moving(app: &mut App, key: &Key, id: &str) {
    let command = smelt_pty::Command {
        program: "sh".into(),
        args: vec![
            "-c".into(),
            format!("printf '\\033]7635;session;{id}\\007here'; exec cat"),
        ],
        ..smelt_pty::Command::default()
    };
    let terminal = Terminal::spawn(command, |_| {});
    terminal.resize(80, 24);
    app.views.insert(key.clone(), terminal);
    wait_for(|| app.views.get(key).unwrap().terminal().session().is_some()).await;
}

#[tokio::test]
async fn a_tab_follows_its_user_to_another_session() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "b1"]));
    let [first, second, third, new] = ["a1", "a2", "b1", "a7"].map(|id| key(&app, AGENT, id));
    app.open(&second);
    app.open(&first);
    show_moving(&mut app, &first, "a7").await;
    // The one before may end at the same time.
    app.learn(0, AGENT, items(&["a2", "b1"]));
    assert_eq!(show(&app), "a[a2 a7]");
    assert_eq!(app.target(), Some(new.clone()));
    assert!(app.views.get(&new).is_some());
    app.learn(0, AGENT, items(&["a2", "a7", "b1"]));

    // It goes to the project of the session, and to the tab this has already.
    show_moving(&mut app, &new, "b1").await;
    app.settle();
    assert_eq!(show(&app), "a[a2] b[b1]");
    show_moving(&mut app, &third, "a2").await;
    app.settle();
    assert_eq!(show(&app), "a[a2]");
}

#[tokio::test]
async fn typing_in_the_list_goes_on_in_another_session() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "b1"]));
    press(&mut app, "j");
    let previewed = key(&app, AGENT, "a2");
    show_moving(&mut app, &previewed, "a7").await;
    app.typing = true;
    app.settle();
    assert_eq!(list(&app), "a1 a2 >a7 b1");
    app.learn(0, AGENT, items(&["a1", "b1"]));
    assert_eq!(list(&app), "a1 >a7 b1");
    app.learn(0, AGENT, items(&["a1", "a7", "b1"]));
    assert_eq!(list(&app), "a1 >a7 b1");
    assert!(app.typing);
    assert_eq!(show(&app), "");
}

#[test]
fn a_directory_shows_what_is_open_there_and_waits_for_its_machine() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2", "b1"]));
    app.open(&key(&app, TERMINAL, "b1"));
    app.open_place(0, "/a1");
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "b1")));
    app.hear(0, machine_news("1"));
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a1")));
    let elsewhere = format!("{}:/a2", app.stations[0].machine.name);
    app.open_place(0, &elsewhere);
    assert_eq!(app.target(), Some(key(&app, TERMINAL, "a2")));
}

#[tokio::test]
async fn closing_and_stashing_keep_the_first_selected_line_or_move_up() {
    for action in ["dd", "s"] {
        for (selection, next) in [
            ("j", "a3"),
            ("jjj", "a3"),
            ("jvj", "a4"),
            ("jjvk", "a4"),
            ("jjvj", "a2"),
            ("jjjvk", "a2"),
            ("v3j", "b1"),
            ("4j", "a4"),
            ("jjjvj", "a3"),
            ("4jvk", "a3"),
        ] {
            let mut app = app();
            app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4", "b1", "c1"]));
            press(&mut app, selection);
            press(&mut app, action);
            assert_eq!(
                app.target(),
                Some(key(&app, AGENT, next)),
                "{selection}{action}"
            );
            assert!(app.anchor.is_none());
        }
    }
}

#[tokio::test]
async fn selecting_every_agent_leaves_a_valid_cursor_or_an_empty_list() {
    for selection in ["vG", "Gvgg"] {
        let mut app = app();
        app.learn(0, AGENT, items(&["a1", "a2", "b1"]));
        press(&mut app, selection);
        press(&mut app, "s");
        assert_eq!(list(&app), "stashed >a1 a2 b1");
        press(&mut app, "vGs");
        assert_eq!(list(&app), ">a1 a2 b1");
        press(&mut app, selection);
        press(&mut app, "dd");
        assert!(app.rows.is_empty());
        assert!(app.anchor.is_none());
    }
}

#[test]
fn the_cursor_opens_the_section_it_moves_into_and_loops() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4"]));
    press(&mut app, "jjvjsgg");
    assert_eq!(list(&app), ">a1 a2 stashed");
    app.command(&Command::Move(-1));
    assert_eq!(list(&app), "a1 a2 stashed a3 >a4");
    app.command(&Command::Move(1));
    assert_eq!(list(&app), ">a1 a2 stashed");
    app.command(&Command::Move(2));
    assert_eq!(list(&app), "a1 a2 stashed >a3 a4");
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 >a3 stashed");
    app.command(&Command::Move(1));
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 a3 >a4");
    app.command(&Command::Stash);
    assert_eq!(list(&app), "a1 a2 >a3 stashed");
    press(&mut app, "s");
    assert_eq!(list(&app), "a1 >a2 stashed");
    press(&mut app, "jvjs");
    assert_eq!(list(&app), "a1 a2 >a3 a4");
}

#[test]
fn agents_are_in_the_order_of_their_tabs_and_move_with_them() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4"]));
    app.open(&key(&app, AGENT, "a3"));
    app.learn(0, TERMINAL, items(&["a9"]));
    app.open(&key(&app, AGENT, "a2"));
    app.command(&Command::Agents);
    assert_eq!(list(&app), "a3 >a2 a1 a4");
    press(&mut app, "K");
    assert_eq!(show(&app), "a[a2 a9 a3]");
    assert_eq!(list(&app), ">a2 a3 a1 a4");
    // One without a tab gets one to have a place among them.
    press(&mut app, "GK");
    assert_eq!(show(&app), "a[a2 a9 a3 a4]");
    assert_eq!(list(&app), "a2 a3 >a4 a1");
    app.open(&key(&app, AGENT, "a4"));
    app.saved.spaces[0].move_to(0);
    app.command(&Command::Agents);
    assert_eq!(list(&app), ">a4 a2 a3 a1");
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

#[test]
fn the_tabs_stay_with_what_is_selected() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "b1", "b2"]));
    app.learn(0, TERMINAL, items(&["a3", "c1"]));
    app.open(&key(&app, AGENT, "b1"));
    let tab = |app: &mut App| {
        app.command(&Command::SwitchView(true));
        app.rows.get(app.cursor).cloned()
    };
    let agent = |app: &App, id| Some(Row::Agent(key(app, AGENT, id)));
    let window = |app: &App, feed, id| Some(Row::Window(key(app, feed, id)));

    app.command(&Command::Agents);
    assert_eq!(app.rows.get(app.cursor).cloned(), agent(&app, "b1"));
    assert_eq!(tab(&mut app), window(&app, AGENT, "b1"));
    assert_eq!(tab(&mut app), None);
    assert_eq!(tab(&mut app), agent(&app, "b1"));

    // One without a window leads to its project, and back to itself.
    press(&mut app, "ggj");
    let project = Project {
        machine: key(&app, AGENT, "a2").machine,
        name: "a".into(),
    };
    assert_eq!(tab(&mut app), Some(Row::Space(project)));
    tab(&mut app);
    assert_eq!(tab(&mut app), agent(&app, "a2"));

    // A project without agents leads to the agent from before, and back.
    tab(&mut app);
    press(&mut app, "G");
    let last = window(&app, TERMINAL, "c1");
    assert_eq!(app.rows.get(app.cursor).cloned(), last);
    tab(&mut app);
    assert_eq!(tab(&mut app), agent(&app, "a2"));
    assert_eq!(tab(&mut app), last);
}

/// Shows a program that ends with `code`, until it did.
async fn show_ending(app: &mut App, key: &Key, code: i32) {
    let command = smelt_pty::Command {
        program: "sh".into(),
        args: vec!["-c".into(), format!("exit {code}")],
        cwd: None,
        env: Vec::new(),
    };
    let terminal = Terminal::spawn(command, |_| {});
    terminal.resize(80, 24);
    app.views.insert(key.clone(), terminal);
    wait_for(|| app.views.ended().next().is_some()).await;
    app.settle();
}

#[tokio::test]
async fn a_shell_exit_closes_its_pane_but_a_preview_exit_keeps_the_conversation() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2"]));
    app.learn(0, TERMINAL, items(&["b1", "b2"]));
    let agents = ["a1", "a2"].map(|id| key(&app, AGENT, id));
    agents.iter().for_each(|key| app.open(key));

    let shell = key(&app, TERMINAL, "b2");
    show_ending(&mut app, &shell, 1).await;
    app.learn(0, TERMINAL, items(&["b1", "b2"]));
    assert_eq!(show(&app), "b[b1] a[a1 a2]");

    show_ending(&mut app, &agents[0], 0).await;
    show_ending(&mut app, &agents[1], 1).await;
    app.learn(0, AGENT, items(&[]));
    assert_eq!(show(&app), "b[b1] a[a1 a2]");
    assert_eq!(reopen(&app).agents().count(), 2);
}

#[test]
fn a_machine_with_another_build_is_told_until_it_has_the_same() {
    let mut app = app();
    let (tell, _) = mpsc::unbounded_channel();
    let config = Config {
        machines: vec!["box".into()],
        ..Config::default()
    };
    let other = App::new(config, Saved::default(), tell).unwrap();
    app.stations.extend(other.stations.into_iter().skip(1));
    app.hear(1, machine_news("1"));
    assert_eq!(app.other_builds(), [""; 0]);
    app.hear(0, machine_news("2"));
    assert_eq!(app.other_builds(), ["box has smelt 1, here is 2"]);
    app.hear(1, machine_news("2"));
    assert_eq!(app.other_builds(), [""; 0]);
}

#[test]
fn a_click_beside_the_rows_of_the_sidebar_stops_typing() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1"]));
    press(&mut app, "i");
    assert!(app.typing);
    app.hits.record(Rect::new(0, 0, 20, 10), Hit::Sidebar);
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 5,
        row: 9,
        modifiers: KeyModifiers::NONE,
    };
    app.input(&mut Surface::default(), Event::Mouse(click));
    assert!(!app.typing);
}

#[test]
fn the_machine_panel_captures_its_drag_and_leaves_outside_clicks_to_the_list() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1"]));
    press(&mut app, "i");
    app.machine_top = Some(0);
    let mut surface = Surface::new(100, 30);
    app.hits.record(surface.area(), Hit::Sidebar);
    let area = app.machine_area(surface.terminal_size());
    assert_eq!(area.x, (100 - area.width) / 2);
    assert_eq!(area.y, (30 - area.height) / 2);
    let mut mouse = |app: &mut App, kind, column, row| {
        app.input(
            &mut surface,
            Event::Mouse(MouseEvent {
                kind,
                column,
                row,
                modifiers: KeyModifiers::NONE,
            }),
        );
    };
    let left = MouseButton::Left;
    mouse(&mut app, MouseEventKind::Down(left), area.x + 3, area.y + 1);
    mouse(&mut app, MouseEventKind::Drag(left), 8, 4);
    mouse(&mut app, MouseEventKind::Up(left), 8, 4);
    assert!(app.typing);
    assert_eq!(app.saved.machine_position, Some((5, 3)));
    assert_eq!(app.machine_area((40, 3)), Rect::new(0, 0, 40, 3));
    assert_eq!(
        app.machine_area((100, 30)),
        Rect::new(5, 3, area.width, area.height)
    );
    mouse(&mut app, MouseEventKind::Down(left), 0, 0);
    assert!(!app.typing);
    assert!(app.machine_top.is_some());
}

#[test]
fn the_rest_of_a_scroll_stays_out_of_what_shows_next() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2", "a3", "a4"]));
    let mouse = |app: &mut App, kind| {
        app.hits.clear();
        let hit = match app.screen {
            Screen::List => Hit::Sidebar,
            Screen::Front => Hit::Pane(key(app, AGENT, "a1")),
        };
        app.hits.record(Rect::new(0, 0, 20, 10), hit);
        let event = MouseEvent {
            kind,
            column: 5,
            row: 5,
            modifiers: KeyModifiers::NONE,
        };
        app.input(&mut Surface::default(), Event::Mouse(event));
    };
    app.open(&key(&app, AGENT, "a1"));
    mouse(&mut app, MouseEventKind::ScrollDown);
    app.show_list(Tab::Agents);
    assert_eq!(list(&app), ">a1 a2 a3 a4");
    mouse(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(list(&app), ">a1 a2 a3 a4");
    // The fingers are down again.
    mouse(&mut app, MouseEventKind::Moved);
    mouse(&mut app, MouseEventKind::ScrollDown);
    assert_eq!(list(&app), "a1 >a2 a3 a4");
}

#[test]
fn the_last_project_is_the_one_that_was_in_front_before() {
    let mut app = app();
    let agents = [("a1", "/p"), ("a2", "/p"), ("b1", "/q"), ("c1", "/r")];
    app.learn(0, AGENT, working_in(&agents));
    let front = |app: &App| app.target().unwrap().id;
    for id in ["c1", "b1", "a1", "a2"] {
        app.show_list(Tab::Agents);
        app.open(&key(&app, AGENT, id));
    }
    app.command(&Command::LastWindow);
    assert_eq!(front(&app), "a1");
    app.command(&Command::LastProject);
    assert_eq!(front(&app), "b1");
    app.command(&Command::LastProject);
    assert_eq!(front(&app), "a1");
    app.command(&Command::LastWindow);
    assert_eq!(front(&app), "a2");
}

#[tokio::test]
async fn the_list_shows_what_the_user_did_before_a_source_tells() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2"]));
    let agents = ["a1", "a2"].map(|id| key(&app, AGENT, id));
    let here = app.stations[0].machine.name.clone();
    let start = |app: &mut App| {
        let place = ("/a1".into(), Checkout::Selected);
        app.start(Kind::Agent, &here, place, Spot::Own);
        app.show_list(Tab::Agents);
    };
    start(&mut app);
    assert_eq!(list(&app), ">a9 a1 a2");
    app.learn(0, AGENT, items(&["a1", "a2"]));
    let new = key(&app, AGENT, "a9");
    app.started(&new, Err("no".into()));
    assert_eq!(list(&app), ">a1 a2");

    app.close_pane(&new);
    start(&mut app);
    app.started(&new, Ok((new_one("a9"), "/a1".into())));
    assert_eq!(list(&app), ">a9 a1 a2");
    app.learn(0, AGENT, items(&["a1", "a2", "a9"]));
    assert_eq!(list(&app), ">a9 a1 a2");

    // Its user closes it, which its source does not know for a while.
    app.open(&agents[0]);
    app.end(&agents[..1], true);
    app.show_list(Tab::Agents);
    app.learn(0, AGENT, items(&["a1", "a2", "a9"]));
    assert_eq!(list(&app), ">a9 a2");
    app.learn(0, AGENT, items(&["a2", "a9"]));

    // One that comes back is there before it is told that it was gone, and as
    // the user left it.
    press(&mut app, "Gsjddy");
    assert_eq!(list(&app), ">a9");
    press(&mut app, "u");
    assert_eq!(list(&app), ">a9 stashed");
    app.learn(0, AGENT, items(&["a9"]));
    assert_eq!(list(&app), ">a9 stashed");
    app.revived(&agents[1], Ok("a2".into()));
    app.learn(0, AGENT, items(&["a2", "a9"]));
    assert_eq!(list(&app), ">a9 stashed");
    press(&mut app, "jddy");
    app.learn(0, AGENT, items(&["a9"]));
    press(&mut app, "u");
    assert_eq!(list(&app), ">a9 stashed");
}

/// Agents of one project, each with the one that started it and whether it needs
/// its user.
fn started(agents: &[(&str, &str, State)]) -> News {
    let ids: Vec<_> = agents.iter().map(|(id, ..)| *id).collect();
    let News::Items(mut news) = items(&ids) else {
        unreachable!()
    };
    for (item, (_, starter, state)) in news.iter_mut().zip(agents) {
        item.started_by = Some(starter.to_string()).filter(|id| !id.is_empty());
        item.state = state.clone();
        item.since_ms = u64::MAX;
        item.finished_at_ms = Some(u64::MAX - 1);
    }
    News::Items(news)
}

/// The list as a tree, with how many are folded away.
fn tree(app: &App) -> String {
    let keys = app.rows.iter().filter_map(Row::agent);
    let rows = keys.map(|key| {
        let twig = &app.twigs[key];
        let hidden = match twig.hidden {
            0 => String::new(),
            count => format!(" +{count}"),
        };
        format!("{}{}{hidden}\n", twig.gutter, key.id)
    });
    rows.collect()
}

#[tokio::test]
async fn call_keys_cycle_active_agents_when_none_need_you() {
    let mut app = app();
    let mut agents = [
        ("a1", "", State::Working),
        ("a2", "", State::Waiting),
        ("a3", "", State::NeedsYou),
    ];
    app.learn(0, AGENT, started(&agents));
    app.show_list(Tab::Agents);
    press(&mut app, "ggn");
    assert_eq!(list(&app), "a1 a2 >a3");

    agents[2].2 = State::Working;
    app.learn(0, AGENT, started(&agents));
    press(&mut app, "n");
    assert_eq!(list(&app), ">a1 a2 a3");
    press(&mut app, "n");
    assert_eq!(list(&app), "a1 >a2 a3");
    press(&mut app, "NN");
    assert_eq!(list(&app), "a1 a2 >a3");
}

const TEAM: [(&str, &str, State); 7] = [
    ("a1", "", State::Idle),
    ("a2", "", State::Idle),
    ("a3", "a1", State::Working),
    ("a4", "a3", State::Idle),
    ("a5", "a3", State::Idle),
    ("a6", "a1", State::Idle),
    ("b7", "dev/a6", State::Idle),
];

#[tokio::test]
async fn agents_hang_below_the_one_that_started_them_and_fold() {
    let mut app = app();
    app.learn(0, AGENT, started(&TEAM));
    app.show_list(Tab::Agents);
    assert_eq!(tree(&app), "a1 +5\na2\n");
    press(&mut app, "zR");
    let open = "a1\n├─ a3\n│  ├─ a4\n│  └─ a5\n└─ a6\n   └─ b7\na2\n";
    assert_eq!(tree(&app), open);

    press(&mut app, "ggjjhhhh");
    assert_eq!(list(&app), ">a1 a2");
    assert_eq!(tree(&app), "a1 +5\na2\n");
    press(&mut app, "l");
    assert_eq!(tree(&app), "a1\n├─ a3 +2\n└─ a6\n   └─ b7\na2\n");
    press(&mut app, "zR");
    assert_eq!(tree(&app), open);
    press(&mut app, "GkzM");
    assert_eq!(list(&app), ">a1 a2");

    // One that needs its user shows, and so does the one they look at.
    let mut asks = TEAM;
    asks[4].2 = State::NeedsYou;
    app.learn(0, AGENT, started(&asks));
    assert_eq!(tree(&app), "a1 +4\n└─ a5\na2\n");
    app.open(&key(&app, AGENT, "a6"));
    app.show_list(Tab::Agents);
    assert_eq!(list(&app), "a1 a5 >a6 a2");
    press(&mut app, "j");
    assert_eq!(list(&app), "a1 a5 >a2");

    // They move and go away together.
    press(&mut app, "zRK");
    assert_eq!(list(&app), ">a2 a1 a3 a4 a5 a6 b7");
    press(&mut app, "js");
    assert_eq!(list(&app), ">a2 stashed");
    let calls = app
        .agents()
        .filter(|(key, item)| app.status(key, item).calls());
    assert_eq!(calls.map(|(key, _)| &*key.id).collect::<Vec<_>>(), ["a2"]);
}

#[tokio::test]
async fn what_an_agent_finishes_is_news_for_the_one_that_started_it() {
    let mut app = app();
    let calls = |app: &App| {
        let calls = app
            .agents()
            .filter(|(key, item)| app.status(key, item).calls());
        calls
            .map(|(key, _)| key.id.clone())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut team = TEAM;
    team[3].2 = State::NeedsYou;
    app.learn(0, AGENT, started(&team));
    assert_eq!(calls(&app), "a1 a2 a4");

    // One that the user talks to is theirs, but not one that they only answer.
    for id in ["a4", "a6"] {
        let key = key(&app, AGENT, id);
        app.type_into(&key, Event::Key(KeyCode::Enter.into()));
    }
    let News::Items(mut later) = started(&TEAM) else {
        unreachable!()
    };
    later
        .iter_mut()
        .for_each(|item| item.finished_at_ms = Some(u64::MAX));
    app.learn(0, AGENT, News::Items(later));
    assert_eq!(calls(&app), "a1 a2 a6");
}

#[tokio::test]
async fn closing_a_split_window_says_how_much_ends() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::CloseWindow);
    assert_eq!(question(&app).as_deref(), Some("close \"a1\"?"));
    press(&mut app, "n");
    app.command(&Command::Split(Direction::Right));
    app.command(&Command::CloseWindow);
    assert_eq!(question(&app).as_deref(), Some("close 2 panes?"));
    press(&mut app, "n");
    app.command(&Command::ClosePane);
    assert_ne!(question(&app).as_deref(), Some("close 2 panes?"));
}

#[tokio::test]
async fn an_agent_ends_with_those_it_started_or_alone() {
    let mut app = app();
    app.learn(0, AGENT, started(&TEAM));
    app.show_list(Tab::Agents);
    press(&mut app, "zRggdd");
    assert_eq!(
        question(&app).as_deref(),
        Some("close \"a1\" and 5 sub-agents?")
    );
    press(&mut app, "n");
    assert_eq!(app.agents().count(), 7);
    press(&mut app, "ddo");
    assert_eq!(tree(&app), "a2\na3\n├─ a4\n└─ a5\na6\n└─ b7\n");
    press(&mut app, "Gkddy");
    assert_eq!(tree(&app), "a2\na3\n├─ a4\n└─ a5\n");
}

/// Agents that work in these directories, each named after its project.
fn working_in(agents: &[(&str, &str)]) -> News {
    let ids: Vec<_> = agents.iter().map(|(id, _)| *id).collect();
    let News::Items(mut news) = items(&ids) else {
        unreachable!()
    };
    for (item, (_, cwd)) in news.iter_mut().zip(agents) {
        item.cwd = (*cwd).into();
        item.project = cwd.rsplit('/').next().unwrap().into();
    }
    News::Items(news)
}

#[test]
fn a_window_goes_to_the_project_that_its_agent_goes_to() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a3"]));
    app.learn(0, AGENT, items(&["a1", "a2"]));
    let [first, second] = ["a1", "a2"].map(|id| key(&app, AGENT, id));
    app.open(&second);
    app.open(&first);
    app.command(&Command::RenameWindow);
    press(&mut app, "x");
    app.input(&mut Surface::default(), Event::Key(KeyCode::Enter.into()));

    // The one that nobody looks at goes alone.
    app.learn(0, AGENT, working_in(&[("a1", "/a"), ("a2", "/b")]));
    assert_eq!(show(&app), "b[a2] a[a3 a1]");
    assert_eq!(app.target(), Some(first.clone()));
    // The one in front takes its user along, and keeps its name.
    app.learn(0, AGENT, working_in(&[("a1", "/b"), ("a2", "/b")]));
    assert_eq!(show(&app), "a[a3] b[a2 a1]");
    assert_eq!(app.target(), Some(first.clone()));
    let window = app.space().unwrap().window().unwrap();
    assert_eq!(app.window_name(window), "x");

    // Only its own pane leaves a split.
    let beside = Pane {
        key: key(&app, TERMINAL, "a3"),
        resume: None,
        cwd: "/a".into(),
        name: String::new(),
    };
    app.saved.spaces.remove(0);
    let window = app.space_mut().unwrap().window_mut().unwrap();
    window.split(Axis::Horizontal, beside);
    window.focus = first.clone();
    app.learn(0, AGENT, working_in(&[("a1", "/c"), ("a2", "/b")]));
    assert_eq!(show(&app), "b[a2 a3] c[a1]");
    assert_eq!(app.target(), Some(first));
}

#[tokio::test]
async fn the_finder_offers_each_place_once_and_before_its_agents() {
    let mut app = app();
    app.hear(0, machine_news("1"));
    let places = [
        "~/dev",
        "~/dev/web",
        "~/dev/web/docs",
        "~/dev/api",
        "~/dev/old",
    ];
    app.stations[0].places = places.map(str::to_owned).into();
    let agents = [("fix-api", "/home/dev/web"), ("tests", "/home/dev/api")];
    app.learn(0, AGENT, working_in(&agents));
    app.open(&key(&app, AGENT, "fix-api"));

    let find = |app: &mut App, query: &str| -> Vec<String> {
        app.command(&Command::Find);
        press(app, query);
        let finder = app.finder.as_ref().unwrap();
        let found = (0..finder.found.len()).map(|row| finder.at(row).unwrap().text.clone());
        let found = found.collect();
        app.leave_finder();
        found
    };
    let web = ["~/dev/web", "web  fix-api", "~/dev/web/docs"];
    assert_eq!(find(&mut app, "web"), web);
    let api = ["web  fix-api", "~/dev/api", "api  tests"];
    assert_eq!(find(&mut app, "api"), api);
    // What is used comes first, but not where the user is.
    assert_eq!(find(&mut app, "")[0], "~/dev/api");

    app.saved
        .visits
        .add(&app.stations[0].machine.name, "~/dev/old".into(), 1);
    assert_eq!(find(&mut app, "dev")[2], "~/dev/old");

    app.command(&Command::Find);
    press(&mut app, "web");
    app.input(&mut Surface::default(), Event::Key(KeyCode::Enter.into()));
    assert_eq!(show(&app), "web[fix-api]");
    app.command(&Command::Find);
    press(&mut app, "web");
    let ctrl_t = KeyEvent::new(KeyCode::Char('t'), KeyModifiers::CONTROL);
    app.input(&mut Surface::default(), Event::Key(ctrl_t));
    let new = starting(&app);
    assert_eq!(show(&app), format!("web[fix-api {}]", new.id));
    assert_eq!(app.cwd(&new), Some("/home/dev/web"));
}

#[test]
fn projects_drill_down_to_a_pane_and_fold_back_to_its_project() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2"]));
    let first = key(&app, TERMINAL, "a1");
    let space = &mut app.saved.spaces[0];
    let second = space.windows.pop().unwrap().panes.all()[0].clone();
    space.windows[0].split(Axis::Horizontal, second);
    let project = Row::Space(space.project.clone());
    let window = Row::Window(space.windows[0].focus.clone());
    app.show_list(Tab::Projects);
    app.select(&project);
    assert_eq!(app.rows.len(), 2);
    press(&mut app, "lll");
    assert_eq!(app.in_view(), (vec![first.clone()], None));
    press(&mut app, "hh");
    assert_eq!(app.selected_row(), Some(window));
    assert_eq!(app.rows.len(), 2);
    press(&mut app, "zRlzM");
    assert_eq!(app.rows, [project]);
    press(&mut app, "zRll");
    app.open_row();
    assert_eq!(app.screen, Screen::Front);
    assert_eq!(app.target(), Some(first));
}

#[test]
fn project_preview_stays_under_the_cursor_until_a_click() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1", "a2"]));
    app.show_list(Tab::Projects);
    let mouse = |app: &mut App, at, kind| {
        app.hits.clear();
        app.hits.record(Rect::new(0, 0, 20, 1), Hit::Row(at));
        let event = MouseEvent {
            kind,
            column: 1,
            row: 0,
            modifiers: KeyModifiers::NONE,
        };
        app.input(&mut Surface::default(), Event::Mouse(event));
    };
    let first = key(&app, TERMINAL, "a1");
    let second = key(&app, TERMINAL, "a2");
    app.select(&Row::Window(first.clone()));
    mouse(&mut app, 2, MouseEventKind::Moved);
    assert_eq!(app.in_view(), (vec![first], None));
    mouse(&mut app, 2, MouseEventKind::Down(MouseButton::Left));
    assert_eq!(app.in_view(), (vec![second], None));
}

#[test]
fn a_selected_window_stays_selected_when_projects_come_and_go() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["b1", "c1"]));
    app.show_list(Tab::Projects);
    let window = key(&app, TERMINAL, "c1");
    app.select(&Row::Window(window.clone()));
    app.learn(0, TERMINAL, items(&["a1", "b1", "c1"]));
    assert_eq!(app.target(), Some(window.clone()));
    app.learn(0, TERMINAL, items(&["c1"]));
    assert_eq!(app.target(), Some(window));
}

#[test]
fn a_new_version_waits_until_nobody_is_there_and_nothing_would_be_lost() {
    let mut app = app();
    assert!(!app.can_restart());
    app.input(&mut Surface::default(), Event::FocusLost);
    assert!(!app.can_restart(), "the user may be back soon");
    app.left_at = Instant::now() - AWAY;
    assert!(app.can_restart());
    app.command(&Command::Help);
    assert!(!app.can_restart());
    app.overlay = None;
    app.input(&mut Surface::default(), Event::FocusGained);
    assert!(!app.can_restart());
}

#[tokio::test]
async fn nothing_is_typed_into_a_program_that_is_covered() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a2"]));
    app.open(&key(&app, AGENT, "a2"));
    app.command(&Command::Work(Job::NewAgent, Checkout::Selected));
    let paste = |app: &mut App| {
        app.input(&mut Surface::default(), Event::Paste("x".into()));
        app.lives
            .iter()
            .map(|(_, life)| life.typed.len())
            .sum::<usize>()
    };
    app.command(&Command::Help);
    assert_eq!(paste(&mut app), 0);
    press(&mut app, "q");
    assert_eq!(paste(&mut app), 1);
}

#[tokio::test]
async fn nothing_goes_on_with_a_terminal_closed_before_its_source_told_of_it() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::NewWindow { at_end: true });
    let new = starting(&app);
    app.started(&new, Ok((new_one("a2"), "/".into())));
    let new = key(&app, TERMINAL, "a2");
    app.end(std::slice::from_ref(&new), true);
    assert!(app.lives.is_busy());
    app.stopped(&new, true, Ok(()));
    assert!(!app.lives.is_busy());
}

#[tokio::test]
async fn nothing_goes_on_with_a_shell_that_exits_before_its_source_told_of_it() {
    let mut app = app();
    app.learn(0, TERMINAL, items(&["a1"]));
    app.open(&key(&app, TERMINAL, "a1"));
    app.command(&Command::NewWindow { at_end: true });
    let new = starting(&app);
    app.started(&new, Ok((new_one("a2"), "/".into())));
    let new = key(&app, TERMINAL, "a2");
    show_ending(&mut app, &new, 0).await;
    assert_eq!(show(&app), "a[a1]");
    assert!(!app.lives.is_busy());
}

/// What the finder offers, the best first.
fn found(app: &App) -> Vec<String> {
    let finder = app.finder.as_ref().unwrap();
    let rows = 0..finder.found.len();
    rows.map(|row| finder.at(row).unwrap().text.clone())
        .collect()
}

/// An agent that ended, by its ID, its title and when that was.
fn ended(id: &str, title: &str, ended_at_ms: u64) -> Past {
    let News::Items(mut items) = items(&[id]) else {
        unreachable!()
    };
    Past {
        item: items.remove(0),
        title: title.into(),
        ended_at_ms,
    }
}

#[tokio::test]
async fn the_history_goes_on_with_the_agent_that_ended_last() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1"]));
    let mut helper = ended("a4", "look it up", 300);
    helper.item.started_by = Some("a2".into());
    let mut orphan = ended("a5", "clean up", 50);
    orphan.item.started_by = Some("gone".into());
    let past = vec![
        ended("a1", "runs", 400),
        ended("a2", "fix the parser", 100),
        ended("b3", "write docs", 200),
        helper,
        orphan,
    ];
    app.learn_past(0, AGENT, past);
    app.command(&Command::History);
    let shown = ["b  write docs", "a  fix the parser", "a  clean up"];
    assert_eq!(found(&app), shown);
    // What another agent started shows once it is asked for.
    press(&mut app, "look");
    assert_eq!(found(&app), ["a  look it up"]);
    app.command(&Command::History);
    app.accept();
    let last = key(&app, AGENT, "b3");
    assert_eq!(reviving(&app), std::slice::from_ref(&last));
    assert_eq!(app.target(), Some(last));
    assert!(app.finder.is_none());
}

#[tokio::test]
async fn a_closed_agent_is_the_first_in_the_history_at_once() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2"]));
    app.learn_past(0, AGENT, vec![ended("a3", "before", 100)]);
    press(&mut app, "ggdd");
    let closed = key(&app, AGENT, "a1");
    app.command(&Command::History);
    assert_eq!(found(&app), ["a  a1", "a  before"]);
    app.accept();
    assert_eq!(app.target(), Some(closed.clone()));
    // It is back, so there is nothing to undo.
    app.command(&Command::Undo);
    assert_eq!(app.message.as_deref(), Some("nothing to undo"));
}

#[tokio::test]
async fn the_history_finds_what_was_said_after_what_the_titles_say() {
    let mut app = app();
    let past = vec![
        ended("a1", "a crash", 100),
        ended("a2", "other", 200),
        ended("a3", "unrelated", 300),
    ];
    app.learn_past(0, AGENT, past);
    app.command(&Command::History);
    press(&mut app, "crash");
    assert_eq!(found(&app), ["a  a crash"]);
    let said = vec![key(&app, AGENT, "a2")];
    app.learn_said("cra", vec![key(&app, AGENT, "a3")]);
    app.learn_said("crash", said);
    assert_eq!(found(&app), ["a  a crash", "a  other"]);
}

#[tokio::test]
async fn an_agent_that_would_lose_something_asks_unless_its_user_went_on() {
    let mut app = app();
    app.learn(0, AGENT, items(&["a1", "a2"]));
    let agent = key(&app, AGENT, "a1");
    let refuses = || Err("the prompt has unsent text".into());
    press(&mut app, "ggdd");
    app.stopped(&agent, false, refuses());
    let expected = "the prompt has unsent text, close \"a1\"?";
    assert_eq!(question(&app).as_deref(), Some(expected));
    press(&mut app, "n");
    assert_eq!(list(&app), ">a1 a2");
    press(&mut app, "ddj");
    app.stopped(&agent, false, refuses());
    assert_eq!(question(&app), None);
    assert!(app.message.unwrap().contains("unsent text"));
}

#[test]
fn a_closed_agent_that_slept_comes_back_asleep() {
    let mut first = app();
    first.learn(0, AGENT, items(&["a1", "a2"]));
    let mut app = reopen(&first);
    app.show_list(Tab::Agents);
    press(&mut app, "ggdd");
    assert_eq!(list(&app), ">a2");
    press(&mut app, "u");
    assert_eq!(app.agents().count(), 2);
    assert!(app.sleeping(&key(&app, AGENT, "a1")));
    assert!(reviving(&app).is_empty());
}
