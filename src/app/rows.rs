//! The rows of the list.

use std::collections::BTreeMap;

use super::space::{Key, Space};
use super::state::Status;
use crate::source::Item;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tab {
    Agents,
    Projects,
    Usage,
}

impl Tab {
    pub const EACH: [Self; 3] = [Self::Agents, Self::Projects, Self::Usage];

    pub fn label(self) -> &'static str {
        match self {
            Self::Agents => "agents",
            Self::Projects => "projects",
            Self::Usage => "usage",
        }
    }

    pub fn next(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::Agents, true) | (Self::Usage, false) => Self::Projects,
            (Self::Projects, true) | (Self::Agents, false) => Self::Usage,
            (Self::Usage, true) | (Self::Projects, false) => Self::Agents,
        }
    }
}

/// Where agents are that are out of the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Section {
    Parked,
    Stashed,
}

impl Section {
    pub fn label(self) -> &'static str {
        match self {
            Self::Parked => "parked",
            Self::Stashed => "stashed",
        }
    }

    pub fn of(status: Status) -> Option<Self> {
        match status {
            Status { stashed: true, .. } => Some(Self::Stashed),
            Status { parked: true, .. } => Some(Self::Parked),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Row {
    /// Heads the agents of a project.
    Group {
        machine: String,
        project: String,
        branch: String,
    },
    Agent(Key),
    Section(Section, usize),
    Blank,
    /// An open project, by its place in what the app remembers.
    Space(usize),
    Window(usize, usize),
}

impl Row {
    pub fn is_selectable(&self) -> bool {
        matches!(self, Self::Agent(_) | Self::Space(_) | Self::Window(..))
    }

    pub fn agent(&self) -> Option<&Key> {
        match self {
            Self::Agent(key) => Some(key),
            _ => None,
        }
    }

    /// The first row of a project.
    pub fn is_head(&self) -> bool {
        matches!(self, Self::Group { .. } | Self::Space(_))
    }
}

/// An agent to show in the list.
pub struct Entry<'a, R> {
    pub key: &'a Key,
    pub item: &'a Item,
    pub section: Option<Section>,
    /// The agent it hangs below, which is in the same section.
    pub parent: Option<&'a Key>,
    pub rank: R,
    /// Whether it hides the ones below it.
    pub folded: bool,
    /// Whether it shows even where it is folded away.
    pub stands_out: bool,
}

/// How an agent hangs in the tree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Twig {
    /// The lines that lead to it.
    pub gutter: String,
    /// The agent in view that they come from.
    pub parent: Option<Key>,
    /// How many are folded away below it.
    pub hidden: usize,
    /// Whether one of those works.
    pub works: bool,
}

/// The agents by project, in the order of `machines` and by their rank in it,
/// and after them the ones that are out of the way. Those that another one
/// started follow it, wherever they work.
pub fn agents<R: Ord>(
    entries: Vec<Entry<'_, R>>,
    machines: &[&str],
    is_open: impl Fn(Section) -> bool,
) -> Vec<Row> {
    let mut below: BTreeMap<&Key, Vec<&Entry<'_, R>>> = BTreeMap::new();
    for entry in &entries {
        if let Some(parent) = entry.parent {
            below.entry(parent).or_default().push(entry);
        }
    }
    for entries in below.values_mut() {
        entries.sort_by_key(|entry| (entry.item.created_at_ms, entry.key));
    }
    let mut rows = Vec::new();
    for section in [None, Some(Section::Parked), Some(Section::Stashed)] {
        let entries = entries.iter().filter(|entry| entry.section == section);
        let entries: Vec<_> = entries.collect();
        if let Some(section) = section.filter(|_| !entries.is_empty()) {
            if !rows.is_empty() {
                rows.push(Row::Blank);
            }
            rows.push(Row::Section(section, entries.len()));
        }
        if section.is_none_or(&is_open) {
            groups(&entries, &below, machines, &mut rows);
        }
    }
    rows
}

fn groups<R: Ord>(
    entries: &[&Entry<'_, R>],
    below: &BTreeMap<&Key, Vec<&Entry<'_, R>>>,
    machines: &[&str],
    rows: &mut Vec<Row>,
) {
    let mut projects: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for entry in entries.iter().filter(|entry| entry.parent.is_none()) {
        let machine = &*entry.key.machine;
        let place = machines.iter().position(|name| *name == machine);
        let project = (place, machine, &*entry.item.project);
        projects.entry(project).or_default().push(entry);
    }
    for ((_, machine, project), mut tops) in projects {
        tops.sort_by(|a, b| (&a.rank, a.key).cmp(&(&b.rank, b.key)));
        // A linked worktree has a branch of its own.
        let main = entries.iter().find(|entry| {
            (&*entry.key.machine, &*entry.item.project) == (machine, project)
                && entry.item.worktree.is_empty()
        });
        rows.push(Row::Group {
            machine: machine.to_owned(),
            project: project.to_owned(),
            branch: main.map_or_else(String::new, |entry| entry.item.branch.clone()),
        });
        for top in tops {
            rows.push(Row::Agent(top.key.clone()));
            hang(top, top.folded, below, rows);
        }
    }
}

/// Adds the agents below `entry`.
fn hang<R>(
    entry: &Entry<'_, R>,
    folded: bool,
    below: &BTreeMap<&Key, Vec<&Entry<'_, R>>>,
    rows: &mut Vec<Row>,
) {
    for entry in below.get(entry.key).into_iter().flatten() {
        if !folded || entry.stands_out {
            rows.push(Row::Agent(entry.key.clone()));
        }
        hang(entry, folded || entry.folded, below, rows);
    }
}

/// The open projects with their windows, in the order of `machines`.
pub fn spaces(spaces: &[Space], machines: &[&str]) -> Vec<Row> {
    let mut order: Vec<usize> = (0..spaces.len()).collect();
    order.sort_by_key(|&at| {
        let space = &spaces[at];
        let machine = machines.iter().position(|name| *name == space.machine);
        (machine, &space.project)
    });
    let rows = order.into_iter().flat_map(|at| {
        let windows = 0..spaces[at].windows.len();
        std::iter::once(Row::Space(at)).chain(windows.map(move |window| Row::Window(at, window)))
    });
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::State;

    #[test]
    fn agents_are_grouped_by_project_and_the_quiet_ones_come_last() {
        let agent = |machine: &str, id: &str, project: &str, worktree: &str| {
            let key = Key {
                machine: machine.into(),
                source: "smelt".into(),
                id: id.into(),
            };
            let item = Item {
                id: id.into(),
                name: id.into(),
                project: project.into(),
                cwd: String::new(),
                branch: format!("{id}-branch"),
                worktree: worktree.into(),
                state: State::Idle,
                since_ms: 0,
                created_at_ms: 0,
                finished_at_ms: None,
                watched: false,
                background: false,
                stays: false,
                process: None,
                unused: false,
                started_by: None,
            };
            (key, item)
        };
        let known = [
            agent("dev", "a", "app", ""),
            agent("mac", "b", "zoo", "tree"),
            agent("mac", "c", "zoo", ""),
            agent("mac", "stashed", "app", ""),
        ];
        let show = |is_open: bool| -> Vec<String> {
            let rows = agents(
                known
                    .iter()
                    .map(|(key, item)| Entry {
                        key,
                        item,
                        section: (key.id == "stashed").then_some(Section::Stashed),
                        parent: None,
                        // The later ones come first.
                        rank: std::cmp::Reverse(&key.id),
                        folded: false,
                        stands_out: false,
                    })
                    .collect(),
                &["mac", "dev"],
                |_| is_open,
            );
            let rows = rows.into_iter().map(|row| match row {
                Row::Group {
                    machine,
                    project,
                    branch,
                } => format!("{machine}:{project} {branch}"),
                Row::Agent(key) => key.id,
                Row::Section(section, count) => format!("{} {count}", section.label()),
                _ => String::new(),
            });
            rows.collect()
        };
        let front = ["mac:zoo c-branch", "c", "b", "dev:app a-branch", "a", ""];
        assert_eq!(show(false), [&front[..], &["stashed 1"]].concat());
        let stashed = ["stashed 1", "mac:app stashed-branch", "stashed"];
        assert_eq!(show(true), [&front[..], &stashed].concat());
    }
}
