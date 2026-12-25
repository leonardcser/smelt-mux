//! What all machines used, added up for the usage page.

use std::collections::BTreeMap;

use smelt_control::{UsageBy, UsageGroup, UsageQuery, UsageTotal};

use super::state::now_ms;
use crate::history::{DAY_MS, HOUR_MS, KEPT_MS};

/// The usage of every machine by day, model and project.
#[derive(Default)]
pub struct Usage {
    machines: BTreeMap<String, Result<Vec<UsageGroup>, String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Period {
    Today,
    Week,
    Month,
    All,
}

impl Period {
    pub const EACH: [Self; 4] = [Self::Today, Self::Week, Self::Month, Self::All];

    pub fn label(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::All => "all time",
        }
    }

    /// The next longer one, or the next shorter one.
    pub fn step(self, longer: bool) -> Self {
        step(&Self::EACH, self, longer)
    }

    /// The first day of it.
    fn start(self, today: u64) -> u64 {
        match self {
            Self::Today => today,
            Self::Week => today.saturating_sub(6),
            Self::Month => today.saturating_sub(29),
            Self::All => 0,
        }
    }
}

/// The one after or before `now`, or `now` if it is the last on that side.
fn step<T: Copy + PartialEq>(each: &[T], now: T, forward: bool) -> T {
    let at = each.iter().position(|one| *one == now);
    let to = at.and_then(|at| at.checked_add_signed(if forward { 1 } else { -1 }));
    to.and_then(|to| each.get(to)).copied().unwrap_or(now)
}

/// What the page compares.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Measure {
    Tokens,
    Cost,
}

impl Measure {
    pub const EACH: [Self; 2] = [Self::Tokens, Self::Cost];

    pub fn label(self) -> &'static str {
        match self {
            Self::Tokens => "tokens",
            Self::Cost => "cost",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Tokens => Self::Cost,
            Self::Cost => Self::Tokens,
        }
    }

    /// Nothing for a cost that is not known.
    pub fn of(self, total: &UsageTotal) -> f64 {
        match self {
            Self::Tokens => tokens(total) as f64,
            Self::Cost => total.cost_usd.unwrap_or(0.0),
        }
    }

    pub fn text(self, value: f64) -> String {
        match self {
            Self::Tokens => short(value as u64),
            Self::Cost => dollars(value),
        }
    }
}

/// How far back the load shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Span {
    Hour,
    Day,
    Week,
}

impl Span {
    pub const EACH: [Self; 3] = [Self::Hour, Self::Day, Self::Week];

    pub fn label(self) -> &'static str {
        match self {
            Self::Hour => "1 hour",
            Self::Day => "24 hours",
            Self::Week => "7 days",
        }
    }

    pub fn ms(self) -> u64 {
        match self {
            Self::Hour => HOUR_MS,
            Self::Day => DAY_MS,
            Self::Week => KEPT_MS,
        }
    }

    /// The next longer one, or the next shorter one.
    pub fn step(self, longer: bool) -> Self {
        step(&Self::EACH, self, longer)
    }
}

/// What to list on a line of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Model,
    Project,
    Machine,
}

/// What to ask a machine for: everything at first, and then what may have
/// changed since.
pub fn query(first: bool) -> UsageQuery {
    let yesterday = today().saturating_sub(1) * DAY_MS;
    UsageQuery {
        since_ms: (!first).then_some(yesterday),
        until_ms: None,
        by: vec![UsageBy::Day, UsageBy::Model, UsageBy::Project],
    }
}

fn today() -> u64 {
    now_ms() / DAY_MS
}

/// What was read and written anew, without the cached input, like smelt counts.
pub fn tokens(total: &UsageTotal) -> u64 {
    total.prompt_tokens + total.completion_tokens
}

/// All that the models were given, cached or not.
pub fn input(total: &UsageTotal) -> u64 {
    total.prompt_tokens + total.cache_read_tokens + total.cache_write_tokens
}

impl Usage {
    /// Takes in the answer of a machine to `query`.
    pub fn update(
        &mut self,
        machine: &str,
        query: &UsageQuery,
        answer: Result<Vec<UsageGroup>, String>,
    ) {
        let known = self.machines.entry(machine.to_owned());
        let known = known.or_insert_with(|| Ok(Vec::new()));
        match (known, answer) {
            (Ok(rows), Ok(new)) => {
                let since = query.since_ms.unwrap_or(0);
                rows.retain(|row| row.start_ms.unwrap_or(0) < since);
                rows.extend(new);
            }
            (known @ Err(_), answer) => *known = answer,
            // What is known is still true, only not up to date.
            (Ok(rows), Err(_)) if !rows.is_empty() => {}
            (known, answer) => *known = answer,
        }
    }

    /// The machines that could not tell, and why.
    pub fn errors(&self) -> impl Iterator<Item = (&str, &str)> {
        let machines = self.machines.iter();
        machines.filter_map(|(name, rows)| Some((name.as_str(), rows.as_ref().err()?.as_str())))
    }

    /// Whether any machine has answered.
    pub fn is_known(&self) -> bool {
        self.machines.values().any(Result::is_ok)
    }

    fn rows(&self, start: u64) -> impl Iterator<Item = (&str, &UsageGroup)> {
        let machines = self.machines.iter();
        let rows = machines.flat_map(|(name, rows)| {
            let rows = rows.iter().flatten();
            rows.map(move |row| (name.as_str(), row))
        });
        rows.filter(move |(_, row)| row.start_ms.unwrap_or(0) >= start * DAY_MS)
    }

    pub fn total(&self, period: Period) -> UsageTotal {
        let mut total = UsageTotal::default();
        for (_, row) in self.rows(period.start(today())) {
            total += row.total;
        }
        total
    }

    /// The lines for each `part`, the largest by `measure` first.
    pub fn parts(&self, period: Period, part: Part, measure: Measure) -> Vec<(String, UsageTotal)> {
        let mut parts = BTreeMap::<String, UsageTotal>::new();
        for (machine, row) in self.rows(period.start(today())) {
            let name = match part {
                Part::Model => row.model.clone(),
                Part::Project => row.project.as_ref().map(|project| project.name.clone()),
                Part::Machine => Some(machine.to_owned()),
            };
            *parts
                .entry(name.unwrap_or_else(|| "unknown".into()))
                .or_default() += row.total;
        }
        let mut parts: Vec<_> = parts.into_iter().collect();
        parts.sort_by(|(_, one), (_, other)| {
            let (one, other) = (measure.of(one), measure.of(other));
            other.total_cmp(&one)
        });
        parts
    }

    /// The last `count` days until today, with the number of each.
    pub fn days(&self, count: usize) -> Vec<(u64, UsageTotal)> {
        let today = today();
        let first = (today + 1).saturating_sub(count as u64);
        let mut days: Vec<_> = (first..=today)
            .map(|day| (day, UsageTotal::default()))
            .collect();
        for (_, row) in self.rows(first) {
            let day = row.start_ms.unwrap_or(0) / DAY_MS;
            if let Some((_, total)) = days.get_mut((day - first) as usize) {
                *total += row.total;
            }
        }
        days
    }
}

/// `day`, counted from 1970, as in `Dec 25`.
pub fn date(day: u64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    // Years start in March here, so a leap day is the last one.
    let day = day + 719_468;
    let of_era = day % 146_097;
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let of_month = of_year - (153 * month + 2) / 5 + 1;
    format!("{} {of_month}", MONTHS[(month as usize + 2) % 12])
}

/// A count such as `1.2M`.
pub fn short(count: u64) -> String {
    let scaled = |unit: u64, name| {
        let value = count as f64 / unit as f64;
        let digits = usize::from(value < 99.95);
        format!("{value:.digits$}{name}")
    };
    match count {
        0..1_000 => count.to_string(),
        1_000..999_950 => scaled(1_000, "k"),
        999_950..999_950_000 => scaled(1_000_000, "M"),
        _ => scaled(1_000_000_000, "B"),
    }
}

pub fn price(total: &UsageTotal) -> String {
    total.cost_usd.map_or_else(|| "-".into(), dollars)
}

/// An amount such as `$1.50` or `$12.9k`.
fn dollars(amount: f64) -> String {
    match amount {
        ..99.995 => format!("${amount:.2}"),
        ..9_999.5 => format!("${amount:.0}"),
        _ => format!("${}", short(amount as u64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(day: u64, model: &str, tokens: u64) -> UsageGroup {
        UsageGroup {
            start_ms: Some(day * DAY_MS),
            provider: None,
            model: Some(model.into()),
            project: None,
            session: None,
            total: UsageTotal {
                calls: 1,
                prompt_tokens: tokens,
                ..UsageTotal::default()
            },
        }
    }

    #[test]
    fn a_refresh_replaces_only_the_days_it_covers() {
        let today = today();
        let mut usage = Usage::default();
        let rows = vec![
            row(today - 9, "a", 1),
            row(today - 1, "a", 2),
            row(today, "b", 4),
        ];
        usage.update("m", &query(true), Ok(rows));
        usage.update("n", &query(true), Ok(vec![row(today, "a", 100)]));
        usage.update(
            "m",
            &query(false),
            Ok(vec![row(today - 1, "a", 2), row(today, "b", 8)]),
        );
        usage.update("m", &query(false), Err("gone".into()));

        let used = |period| tokens(&usage.total(period));
        assert_eq!(Period::EACH.map(used), [108, 110, 111, 111]);
        let machines = usage.parts(Period::Week, Part::Machine, Measure::Tokens);
        assert_eq!(machines[0].0, "n");
        assert_eq!(tokens(&machines[1].1), 10);
        let days: Vec<_> = usage.days(3).iter().map(|(_, day)| tokens(day)).collect();
        assert_eq!(days, [0, 2, 108]);
    }

    #[test]
    fn numbers_and_days_are_short() {
        let counts = [7, 1_234, 99_960, 999_960, 12_345_678, 2_000_000_000];
        assert_eq!(
            counts.map(short),
            ["7", "1.2k", "100k", "1.0M", "12.3M", "2.0B"]
        );
        let amounts = [0.0, 1.5, 99.999, 1_234.4, 12_920.5];
        assert_eq!(
            amounts.map(dollars),
            ["$0.00", "$1.50", "$100", "$1234", "$12.9k"]
        );
        assert_eq!(date(0), "Jan 1");
        assert_eq!(date(11_016), "Feb 29");
        assert_eq!(date(20_812), "Dec 25");
    }
}
