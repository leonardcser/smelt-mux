//! The keys and what they do. A binding is one key or several in a row.

use std::fmt;

use anyhow::{Context, Result, bail};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::space::Direction;
use crate::config::{Action, Bound, Checkout, Config};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stroke {
    code: KeyCode,
    ctrl: bool,
    alt: bool,
}

impl From<KeyEvent> for Stroke {
    fn from(key: KeyEvent) -> Self {
        let code = match key.code {
            // A letter with shift is a capital one, however it arrives.
            KeyCode::Char(c) if key.modifiers.contains(KeyModifiers::SHIFT) => {
                KeyCode::Char(c.to_uppercase().next().unwrap_or(c))
            }
            code => code,
        };
        Self {
            code,
            ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
            alt: key.modifiers.contains(KeyModifiers::ALT),
        }
    }
}

impl Stroke {
    /// The key as a terminal sends it.
    pub fn event(self) -> KeyEvent {
        let mut modifiers = KeyModifiers::NONE;
        modifiers.set(KeyModifiers::CONTROL, self.ctrl);
        modifiers.set(KeyModifiers::ALT, self.alt);
        KeyEvent::new(self.code, modifiers)
    }
}

impl fmt::Display for Stroke {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.ctrl {
            f.write_str("C-")?;
        }
        if self.alt {
            f.write_str("M-")?;
        }
        match self.code {
            KeyCode::Char(' ') => f.write_str("space"),
            KeyCode::Char(c) => write!(f, "{c}"),
            KeyCode::BackTab => f.write_str("S-tab"),
            KeyCode::Up => f.write_str("↑"),
            KeyCode::Down => f.write_str("↓"),
            KeyCode::Left => f.write_str("←"),
            KeyCode::Right => f.write_str("→"),
            code => write!(f, "{}", format!("{code:?}").to_lowercase()),
        }
    }
}

/// Keys in a row, such as `gg` and `C-a c`.
pub fn label(strokes: &[Stroke]) -> String {
    let strokes: Vec<_> = strokes.iter().map(Stroke::to_string).collect();
    let single = strokes.iter().all(|stroke| stroke.chars().count() == 1);
    strokes.join(if single { "" } else { " " })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    // Everywhere.
    Agents,
    Projects,
    Usage,
    Find,
    History,
    NextCall(bool),
    LastProject,
    CloseProject,
    /// Does something in the checkout of what is selected, or the main one.
    Work(Job, Checkout),
    Help,
    Quit,
    /// Passes the prefix on to the program.
    SendPrefix,
    // Windows and splits.
    NewWindow {
        at_end: bool,
    },
    SelectWindow(usize),
    NextWindow(bool),
    LastWindow,
    RenameWindow,
    MoveWindow,
    CloseWindow,
    Split(Direction),
    Focus(Direction),
    NextPane,
    SwapPane(bool),
    Resize(Direction),
    Zoom,
    BreakPane,
    ClosePane,
    Scroll,
    Machines,
    OpenUrl,
    // In the list.
    Move(i32),
    MoveGroup(bool),
    HalfPage(bool),
    First,
    Last,
    Open,
    Type,
    SwitchView(bool),
    /// Moves what is selected in the list.
    Shift(bool),
    /// Hides the agents that one started, or shows them.
    Fold(bool),
    FoldAll(bool),
    ToggleRead,
    ReadAll,
    Stash,
    Park,
    Stop,
    Undo,
    Redo,
    SelectMany,
    Widen(i32),
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    NewAgent,
    Terminal,
    CopyPath,
    /// Runs an action of the config, by its place there.
    Act(usize),
}

use Checkout::{Main, Selected};
use Command::*;
use Job::{Act, CopyPath, NewAgent, Terminal};

impl Command {
    /// Whether a count before its key does it that often.
    pub fn repeats(&self) -> bool {
        matches!(
            self,
            Move(_) | MoveGroup(_) | HalfPage(_) | Shift(_) | Widen(_)
        )
    }
}

/// The commands by the names the config uses, with their usual keys and what
/// they do.
fn commands() -> Vec<(Place, &'static str, Command, &'static str, &'static str)> {
    use Direction::*;
    use Place::*;
    vec![
        (Front, "agents", Agents, "<prefix>j", "agents"),
        (Front, "projects", Projects, "<prefix>s", "projects"),
        (Front, "usage", Usage, "<prefix>U", "usage"),
        (Front, "find", Find, "<prefix>f", "find anything"),
        (Front, "history", History, "<prefix>h", "agents that ended"),
        (
            Front,
            "next-call",
            NextCall(true),
            "<prefix>i",
            "next agent that needs you",
        ),
        (
            Front,
            "last-project",
            LastProject,
            "<prefix>L",
            "last project",
        ),
        (
            Front,
            "close-project",
            CloseProject,
            "<prefix>K",
            "close project",
        ),
        (
            Front,
            "new-agent",
            Work(NewAgent, Selected),
            "<prefix>a",
            "new agent",
        ),
        (
            Front,
            "new-window",
            NewWindow { at_end: false },
            "<prefix>c",
            "new window",
        ),
        (
            Front,
            "new-window-at-end",
            NewWindow { at_end: true },
            "<prefix>C",
            "new window at the end",
        ),
        (
            Front,
            "next-window",
            NextWindow(true),
            "<prefix>n",
            "next window",
        ),
        (
            Front,
            "previous-window",
            NextWindow(false),
            "<prefix>p",
            "previous window",
        ),
        (Front, "last-window", LastWindow, "<prefix>l", "last window"),
        (
            Front,
            "rename-window",
            RenameWindow,
            "<prefix>,",
            "rename window",
        ),
        (Front, "move-window", MoveWindow, "<prefix>.", "move window"),
        (
            Front,
            "close-window",
            CloseWindow,
            "<prefix>&",
            "close window",
        ),
        (
            Front,
            "split-right",
            Split(Right),
            "<prefix>%",
            "split to the right",
        ),
        (
            Front,
            "split-down",
            Split(Down),
            "<prefix>\"",
            "split below",
        ),
        (
            Front,
            "focus-left",
            Focus(Left),
            "<prefix><left>",
            "pane on the left",
        ),
        (
            Front,
            "focus-right",
            Focus(Right),
            "<prefix><right>",
            "pane on the right",
        ),
        (Front, "focus-up", Focus(Up), "<prefix><up>", "pane above"),
        (
            Front,
            "focus-down",
            Focus(Down),
            "<prefix><down>",
            "pane below",
        ),
        (Front, "next-pane", NextPane, "<prefix>o", "next pane"),
        (
            Front,
            "swap-back",
            SwapPane(false),
            "<prefix>{",
            "swap with the pane before",
        ),
        (
            Front,
            "swap-forward",
            SwapPane(true),
            "<prefix>}",
            "swap with the pane after",
        ),
        (
            Front,
            "resize-left",
            Resize(Left),
            "<prefix><C-h> <prefix><C-left>",
            "move the edge left",
        ),
        (
            Front,
            "resize-right",
            Resize(Right),
            "<prefix><C-l> <prefix><C-right>",
            "move the edge right",
        ),
        (
            Front,
            "resize-up",
            Resize(Up),
            "<prefix><C-k> <prefix><C-up>",
            "move the edge up",
        ),
        (
            Front,
            "resize-down",
            Resize(Down),
            "<prefix><C-j> <prefix><C-down>",
            "move the edge down",
        ),
        (Front, "zoom", Zoom, "<prefix>z", "only this pane, and back"),
        (
            Front,
            "break-pane",
            BreakPane,
            "<prefix>!",
            "move the pane to a window",
        ),
        (Front, "close-pane", ClosePane, "<prefix>x", "close pane"),
        (Front, "scroll", Scroll, "<prefix>[", "scroll and copy"),
        (Front, "machines", Machines, "<prefix>m", "machine stats"),
        (
            Front,
            "open-url",
            OpenUrl,
            "<prefix>u",
            "open the last link",
        ),
        (Front, "help", Help, "<prefix>?", "keys"),
        (Front, "quit", Quit, "<prefix>d", "quit, everything runs on"),
        (
            Front,
            "send-prefix",
            SendPrefix,
            "<prefix><prefix>",
            "send the prefix",
        ),
        (List, "down", Move(1), "j <down> <C-n>", "down"),
        (List, "up", Move(-1), "k <up> <C-p>", "up"),
        (List, "first", First, "gg <M-<>", "first"),
        (List, "last", Last, "G <M->>", "last"),
        (
            List,
            "half-page-down",
            HalfPage(true),
            "<C-d>",
            "half a page down",
        ),
        (
            List,
            "half-page-up",
            HalfPage(false),
            "<C-u>",
            "half a page up",
        ),
        (List, "next-project", MoveGroup(true), "}", "next project"),
        (
            List,
            "previous-project",
            MoveGroup(false),
            "{",
            "previous project",
        ),
        (
            List,
            "next-call",
            NextCall(true),
            "n",
            "next unread or active",
        ),
        (
            List,
            "previous-call",
            NextCall(false),
            "N",
            "previous unread or active",
        ),
        (List, "fold", Fold(true), "h <left>", "fold, or go up"),
        (List, "unfold", Fold(false), "l <right>", "unfold"),
        (List, "fold-all", FoldAll(true), "zM", "fold all"),
        (List, "unfold-all", FoldAll(false), "zR", "unfold all"),
        (List, "open", Open, "<enter>", "open"),
        (List, "type", Type, "i", "type in the preview"),
        (List, "next-view", SwitchView(true), "<tab>", "next view"),
        (
            List,
            "previous-view",
            SwitchView(false),
            "<S-tab>",
            "previous view",
        ),
        (List, "find", Find, "/", "find"),
        (
            List,
            "new-agent",
            Work(NewAgent, Selected),
            "a",
            "new agent",
        ),
        (
            List,
            "new-agent-in-main",
            Work(NewAgent, Main),
            "A",
            "new agent in main",
        ),
        (List, "terminal", Work(Terminal, Selected), "t", "terminal"),
        (
            List,
            "terminal-in-main",
            Work(Terminal, Main),
            "T",
            "terminal in main",
        ),
        (List, "stop", Stop, "dd", "stop"),
        (List, "undo", Undo, "u <C-z>", "undo"),
        (List, "redo", Redo, "<C-r>", "redo"),
        (List, "select-many", SelectMany, "v V", "select several"),
        (List, "move-down", Shift(true), "J", "move it down"),
        (List, "move-up", Shift(false), "K", "move it up"),
        (List, "toggle-read", ToggleRead, "<space>", "read or unread"),
        (List, "read-all", ReadAll, "R", "mark all read"),
        (List, "stash", Stash, "s", "stash"),
        (List, "park", Park, "w", "park until done"),
        (
            List,
            "copy-path",
            Work(CopyPath, Selected),
            "y",
            "copy the path",
        ),
        (
            List,
            "copy-path-of-main",
            Work(CopyPath, Main),
            "Y",
            "copy the path of main",
        ),
        (List, "narrower", Widen(-4), "H", "narrower list"),
        (List, "wider", Widen(4), "L", "wider list"),
        (List, "help", Help, "?", "keys"),
        (List, "close", Close, "q <esc>", "close"),
    ]
}

/// Where a key works.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// In front of the programs, and in the list too.
    Front,
    /// Only in the list.
    List,
}

pub struct Binding {
    pub place: Place,
    pub strokes: Vec<Stroke>,
    pub command: Command,
    pub about: String,
}

pub struct Keymap {
    pub prefix: Stroke,
    pub bindings: Vec<Binding>,
    pub actions: Vec<Action>,
}

/// What the strokes so far mean.
#[derive(Debug, PartialEq, Eq)]
pub enum Match {
    Run(Command),
    /// More keys may follow.
    Longer,
    None,
}

impl Binding {
    /// Whether only one of the two can work.
    fn clashes(&self, other: &Self) -> bool {
        let (a, b) = (&self.strokes, &other.strokes);
        self.place == other.place && (a.starts_with(b) || b.starts_with(a))
    }
}

impl Keymap {
    pub fn new(config: &Config) -> Result<Self> {
        let prefix = config.prefix.as_deref().unwrap_or("<C-a>");
        let [prefix] = parse(prefix, None)?[..] else {
            bail!("the prefix is a single key");
        };
        let mut bindings = Vec::new();
        for (place, _, command, keys, about) in commands() {
            for keys in keys.split(' ') {
                bindings.push(Binding {
                    place,
                    strokes: parse(keys, Some(prefix))?,
                    command: command.clone(),
                    about: about.to_owned(),
                });
            }
        }
        // They count from one, and the last key is for the tenth.
        for (index, number) in (1..=9).chain([0]).enumerate() {
            bindings.push(Binding {
                place: Place::Front,
                strokes: parse(&format!("<prefix>{number}"), Some(prefix))?,
                command: SelectWindow(index),
                about: "window by number".into(),
            });
        }
        // The prefix starts the same keys in the list.
        bindings.retain(|known| known.place == Place::Front || known.strokes[0] != prefix);
        let own = configured(config, prefix, &mut bindings)?;
        bindings.retain(|known| !own.iter().any(|binding| binding.clashes(known)));
        bindings.extend(own);
        Ok(Self {
            prefix,
            bindings,
            actions: config.actions.values().cloned().collect(),
        })
    }

    /// What the strokes mean. In the list, its own keys come first.
    pub fn find(&self, in_list: bool, strokes: &[Stroke]) -> Match {
        let find = |place| {
            let bindings = self.bindings.iter();
            let mut works = bindings
                .filter(|binding| binding.place == place && binding.strokes.starts_with(strokes));
            match works.next() {
                Some(binding) if binding.strokes.len() == strokes.len() => {
                    Match::Run(binding.command.clone())
                }
                Some(_) => Match::Longer,
                None => Match::None,
            }
        };
        match in_list.then(|| find(Place::List)) {
            None | Some(Match::None) => find(Place::Front),
            Some(found) => found,
        }
    }

    /// The bindings that `strokes` may still become.
    pub fn after<'a>(
        &'a self,
        in_list: bool,
        strokes: &'a [Stroke],
    ) -> impl Iterator<Item = &'a Binding> {
        self.bindings
            .iter()
            .filter(move |binding| in_list || binding.place == Place::Front)
            .filter(|binding| binding.strokes.starts_with(strokes))
    }

    /// The keys of a command, for hints.
    pub fn keys(&self, place: Place, command: &Command) -> Option<String> {
        let mut bound = self.bindings.iter();
        bound
            .find(|binding| binding.place == place && binding.command == *command)
            .map(|binding| label(&binding.strokes))
    }
}

/// The bindings of the config. Takes those from `defaults` that it turns off.
fn configured(
    config: &Config,
    prefix: Stroke,
    defaults: &mut Vec<Binding>,
) -> Result<Vec<Binding>> {
    let mut own: Vec<Binding> = Vec::new();
    let mut bind = |binding: Binding| {
        if let Some(other) = own.iter().find(|other| other.clashes(&binding)) {
            let [keys, others] = [&binding, other].map(|it| label(&it.strokes));
            bail!("the config binds {keys} and {others}, and only one of them can work");
        }
        own.push(binding);
        Ok(())
    };
    for (place, keys) in [(Place::Front, &config.keys), (Place::List, &config.list)] {
        for (keys, bound) in keys {
            let strokes = parse(keys, Some(prefix))?;
            let Bound::Command(wanted) = bound else {
                defaults.retain(|known| known.place != place || known.strokes != strokes);
                continue;
            };
            let (_, _, command, _, about) = commands()
                .into_iter()
                .find(|(at, name, ..)| *at == place && name == wanted)
                .with_context(|| format!("no such command: {wanted}"))?;
            bind(Binding {
                place,
                strokes,
                command,
                about: about.to_owned(),
            })?;
        }
    }
    for (index, (keys, action)) in config.actions.iter().enumerate() {
        let strokes = parse(keys, Some(prefix))?;
        let about = Some(&action.description).filter(|about| !about.is_empty());
        bind(Binding {
            place: if strokes[0] == prefix {
                Place::Front
            } else {
                Place::List
            },
            strokes,
            command: Work(Act(index), action.checkout),
            about: about.unwrap_or(&action.cmd).clone(),
        })?;
    }
    Ok(own)
}

/// Reads keys such as `gg`, `<C-d>` and `<prefix>c`.
fn parse(keys: &str, prefix: Option<Stroke>) -> Result<Vec<Stroke>> {
    let mut strokes = Vec::new();
    let mut rest = keys;
    while let Some(first) = rest.chars().next() {
        let named = rest.strip_prefix('<').and_then(|after| {
            // The key itself may be `>`, as in `<M->>`.
            let mut ends = after.match_indices('>').map(|(at, _)| at);
            let end = ends.find(|at| *at > 0 && !after[..*at].ends_with('-'))?;
            Some((&after[..end], &after[end + 1..]))
        });
        if let Some((name, after)) = named {
            strokes.push(match (name, prefix) {
                ("prefix", Some(prefix)) => prefix,
                _ => parse_named(name).with_context(|| format!("unknown key <{name}>"))?,
            });
            rest = after;
        } else {
            strokes.push(Stroke {
                code: KeyCode::Char(first),
                ctrl: false,
                alt: false,
            });
            rest = &rest[first.len_utf8()..];
        }
    }
    if strokes.is_empty() {
        bail!("a binding needs a key");
    }
    Ok(strokes)
}

fn parse_named(name: &str) -> Option<Stroke> {
    let (mut ctrl, mut alt, mut rest) = (false, false, name);
    while let Some((modifier, after)) = rest.split_at_checked(2) {
        match modifier {
            "C-" => ctrl = true,
            "M-" => alt = true,
            _ => break,
        }
        rest = after;
    }
    let mut chars = rest.chars();
    let code = match (chars.next(), chars.next()) {
        (Some(c), None) => KeyCode::Char(c),
        _ => match rest.to_ascii_lowercase().as_str() {
            "enter" | "cr" => KeyCode::Enter,
            "space" => KeyCode::Char(' '),
            "tab" => KeyCode::Tab,
            "s-tab" => KeyCode::BackTab,
            "esc" => KeyCode::Esc,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "bs" | "backspace" => KeyCode::Backspace,
            _ => return None,
        },
    };
    Some(Stroke { code, ctrl, alt })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strokes(keys: &str) -> Vec<Stroke> {
        parse(keys, parse_named("C-a")).unwrap()
    }

    #[test]
    fn keys_are_read_in_vim_notation() {
        assert_eq!(label(&strokes("<prefix>j")), "C-a j");
        assert_eq!(label(&strokes("<space>gs")), "space g s");
        assert_eq!(label(&strokes("<C-M-left><")), "C-M-← <");
        assert_eq!(label(&strokes("<M-<><M->>")), "M-< M->");
        assert!(parse("<nope>", None).is_err());
        assert!(parse("", None).is_err());
    }

    fn keymap(config: &str) -> Result<Keymap> {
        Keymap::new(&toml::from_str(config)?)
    }

    fn find(map: &Keymap, in_list: bool, keys: &str) -> Match {
        map.find(in_list, &parse(keys, Some(map.prefix)).unwrap())
    }

    #[test]
    fn config_changes_keys_and_adds_actions() {
        let map = keymap(
            r#"
            prefix = "<C-b>"
            [keys]
            "<M-x>" = "zoom"
            [list]
            "gg" = "last"
            "<M-x>" = "down"
            [actions."<space>gs"]
            cmd = "smelt diff"
            checkout = "main"
            "#,
        )
        .unwrap();
        assert_eq!(find(&map, false, "<C-b>"), Match::Longer);
        let new_window = Match::Run(NewWindow { at_end: false });
        assert_eq!(find(&map, false, "<C-b>c"), new_window);
        assert_eq!(find(&map, false, "<C-b>3"), Match::Run(SelectWindow(2)));
        assert_eq!(find(&map, false, "<M-x>"), Match::Run(Zoom));
        assert_eq!(find(&map, true, "<M-x>"), Match::Run(Move(1)));
        assert_eq!(find(&map, false, "j"), Match::None);
        assert_eq!(find(&map, true, "j"), Match::Run(Move(1)));
        assert_eq!(find(&map, true, "gg"), Match::Run(Last));
        assert_eq!(
            find(&map, true, "<space>gs"),
            Match::Run(Work(Act(0), Main))
        );
    }

    #[test]
    fn keys_of_the_config_replace_the_defaults_they_clash_with() {
        let map = keymap("[list]\nd = 'stash'\ngx = 'help'\ns = false").unwrap();
        assert_eq!(find(&map, true, "d"), Match::Run(Stash));
        assert_eq!(find(&map, true, "gg"), Match::Run(First));
        assert_eq!(find(&map, true, "gx"), Match::Run(Help));
        assert_eq!(find(&map, true, "s"), Match::None);
        assert_eq!(find(&map, true, "<space>"), Match::Run(ToggleRead));
        let map = keymap("[actions.'<space>g']\ncmd = 'x'").unwrap();
        assert_eq!(find(&map, true, "<space>"), Match::Longer);
        // The prefix works in the list too, whatever the key did there.
        let map = keymap("prefix = '<C-d>'").unwrap();
        assert_eq!(find(&map, true, "<C-d>"), Match::Longer);
    }

    #[test]
    fn a_config_with_keys_that_cannot_work_is_refused() {
        for wrong in [
            "[keys]\nx = 'nope'",
            "[keys]\nx = true",
            "[list]\nx = 'help'\nxy = 'stash'",
            "[list]\nx = 'help'\n[actions.x]\ncmd = 'x'",
        ] {
            assert!(keymap(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn the_defaults_do_not_clash() {
        let map = Keymap::new(&Config::default()).unwrap();
        for (at, binding) in map.bindings.iter().enumerate() {
            let clash = map.bindings[..at].iter().find(|it| it.clashes(binding));
            assert!(clash.is_none(), "{}", label(&binding.strokes));
        }
    }
}
