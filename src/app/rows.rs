//! The rows of the list.

use std::collections::BTreeMap;

use super::space::{Key, Space};
use super::state::Status;
use crate::source::Item;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

    /// The first row of a project.
    pub fn is_head(&self) -> bool {
        matches!(self, Self::Group { .. } | Self::Space(_))
    }
}

/// The agents by project, in the order of `machines` and by their `rank` in it,
/// and after them the ones that are out of the way.
pub fn agents<'a, R: Ord>(
    agents: impl Iterator<Item = (&'a Key, &'a Item)>,
    machines: &[&str],
    status: impl Fn(&Key, &Item) -> Status,
    rank: impl Fn(&Key, &Item) -> R,
    is_open: impl Fn(Section) -> bool,
) -> Vec<Row> {
    let mut sections: [BTreeMap<_, Vec<_>>; 3] = Default::default();
    for (key, item) in agents {
        let section = match Section::of(status(key, item)) {
            None => 0,
            Some(Section::Parked) => 1,
            Some(Section::Stashed) => 2,
        };
        let machine = machines.iter().position(|name| *name == key.machine);
        let project = (machine, item.project.as_str());
        let agents = sections[section].entry(project).or_default();
        agents.push((rank(key, item), key, item));
    }
    let [front, parked, stashed] = sections;
    let mut rows = groups(front);
    for (section, projects) in [(Section::Parked, parked), (Section::Stashed, stashed)] {
        if projects.is_empty() {
            continue;
        }
        if !rows.is_empty() {
            rows.push(Row::Blank);
        }
        let count = projects.values().map(Vec::len).sum();
        rows.push(Row::Section(section, count));
        if is_open(section) {
            rows.extend(groups(projects));
        }
    }
    rows
}

type Projects<'a, R> = BTreeMap<(Option<usize>, &'a str), Vec<(R, &'a Key, &'a Item)>>;

fn groups<R: Ord>(projects: Projects<'_, R>) -> Vec<Row> {
    let mut rows = Vec::new();
    for ((_, project), mut agents) in projects {
        agents.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
        // A linked worktree has a branch of its own.
        let main = agents.iter().find(|(_, _, item)| item.worktree.is_empty());
        rows.push(Row::Group {
            machine: agents[0].1.machine.clone(),
            project: project.to_owned(),
            branch: main.map_or_else(String::new, |(_, _, item)| item.branch.clone()),
        });
        rows.extend(
            agents
                .into_iter()
                .map(|(_, key, _)| Row::Agent(key.clone())),
        );
    }
    rows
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
                known.iter().map(|(key, item)| (key, item)),
                &["mac", "dev"],
                |key, _| Status {
                    unread: false,
                    stashed: key.id == "stashed",
                    parked: false,
                },
                // The later ones come first.
                |key, _| std::cmp::Reverse(key.id.clone()),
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
