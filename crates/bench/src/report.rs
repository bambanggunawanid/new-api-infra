//! The result as a person reads it.

use std::fmt::Write as _;
use std::time::Duration;

use crate::process::Work;

/// One run.
#[derive(Clone, Debug)]
pub struct Row {
    pub door: &'static str,
    pub round: usize,
    pub customers: usize,
    /// Whether the model answered at the speed of a model, or all at once.
    pub is_paced: bool,
    /// p50, p95 and p99 of what was added, in milliseconds.
    pub first: [f64; 3],
    pub event: [f64; 3],
    pub answers: usize,
    pub work: Work,
    pub peak: f64,
    pub load: String,
}

/// What does not belong to one load.
#[derive(Clone, Copy, Debug)]
pub struct Facts {
    pub door: &'static str,
    pub start: Duration,
    /// Memory at rest, in MB, before and after the load.
    pub before: f64,
    pub after: f64,
    pub answers: usize,
    /// Requests that reached the model over HTTP/2, and all.
    pub wire: (usize, usize),
}

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub rows: Vec<Row>,
    pub facts: Vec<Facts>,
}

/// What the new server may add at most, in milliseconds (p50, p95, p99): twice what the prototype added in
/// `research/rustcore.md` 7. 00-overview.md 4 asks for a reason when it is slower.
const FIRST_GOAL: [f64; 3] = [1.6, 5.8, 8.8];
const EVENT_GOAL: [f64; 3] = [0.22, 0.88, 3.2];
/// Requests a second that it must reach at least with so many customers: half of the prototype's.
const RATE_GOAL: [(usize, f64); 2] = [(1, 292.0), (64, 1_221.0)];
/// Differences to the old gateway below this share are chance: two series of the same program differ by more.
const CHANCE: f64 = 0.1;
const NAMES: [&str; 3] = ["p50", "p95", "p99"];

fn three(values: [f64; 3]) -> String {
    values.map(|value| format!("{value:.2}")).join(" / ")
}

/// On which machine and with which programs: the scripts say it.
pub fn about() -> String {
    std::env::var("BENCH_ABOUT").map(|text| format!("{}\n\n", text.trim())).unwrap_or_default()
}

/// The one in the middle.
pub fn median(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values.get(values.len() / 2).copied().unwrap_or(f64::NAN)
}

impl Row {
    /// Processor milliseconds of the gateway for one answer.
    fn cpu(&self) -> f64 {
        self.work.gateway * 1000.0 / self.answers.max(1) as f64
    }

    fn rate(&self) -> f64 {
        self.answers as f64 / self.work.seconds
    }

    fn cores(&self) -> f64 {
        self.work.gateway / self.work.seconds
    }

    /// One line of the table of all runs.
    pub fn line(&self) -> String {
        let kind = if self.is_paced { "streams" } else { "at once" };
        format!(
            "| {} | {} | {} {kind} | {} | {} | {:.0} | {:.2} | {:.2} | {:.0} | {:.2} | {} |",
            self.round,
            self.door,
            self.customers,
            three(self.first),
            three(self.event),
            self.rate(),
            self.cpu(),
            self.cores(),
            self.peak,
            self.work.others_cores,
            self.load,
        )
    }
}

impl Report {
    fn of(&self, door: &str, customers: usize, is_paced: bool) -> Vec<&Row> {
        let fits = |row: &&Row| row.door == door && row.customers == customers && row.is_paced == is_paced;
        self.rows.iter().filter(fits).collect()
    }

    /// The loads in the order in which they were measured.
    fn loads(&self, is_paced: bool) -> Vec<usize> {
        let mut loads = Vec::new();
        for row in self.rows.iter().filter(|row| row.is_paced == is_paced) {
            if !loads.contains(&row.customers) {
                loads.push(row.customers);
            }
        }
        loads
    }

    /// Where the new server missed the goal, or the old gateway was better. Empty: nowhere.
    pub fn missed(&self) -> Vec<String> {
        let mut missed = Vec::new();
        let middle = |rows: &[&Row], of: &dyn Fn(&Row) -> f64| median(rows.iter().map(|row| of(row)).collect());
        for customers in self.loads(true) {
            let (old, new) = (self.of("old", customers, true), self.of("new", customers, true));
            if new.is_empty() {
                continue;
            }
            type Of = fn(&Row) -> [f64; 3];
            let kinds: [(&str, Of, [f64; 3]); 2] =
                [("first word", |row| row.first, FIRST_GOAL), ("later events", |row| row.event, EVENT_GOAL)];
            for (what, of, goal) in kinds {
                for at in 0..3 {
                    let ours = middle(&new, &|row| of(row)[at]);
                    let theirs = if old.is_empty() { f64::INFINITY } else { middle(&old, &|row| of(row)[at]) };
                    if ours > goal[at] || ours > theirs * (1.0 + CHANCE) {
                        let (name, goal) = (NAMES[at], goal[at]);
                        missed.push(format!(
                            "{customers} streams, {what}, {name}: {ours:.2} ms, goal {goal:.2}, old gateway {theirs:.2}"
                        ));
                    }
                }
            }
        }
        for (customers, goal) in RATE_GOAL {
            let (old, new) = (self.of("old", customers, false), self.of("new", customers, false));
            if new.is_empty() {
                continue;
            }
            let (ours, theirs) = (middle(&new, &Row::rate), middle(&old, &Row::rate));
            if ours < goal || ours < theirs * (1.0 - CHANCE) {
                missed.push(format!(
                    "{customers} without a pause: {ours:.0} a second, goal {goal:.0}, old gateway {theirs:.0}"
                ));
            }
        }
        missed
    }

    /// Medians of the runs, then every run.
    pub fn text(&self) -> String {
        let mut text = format!("# Old gateway and new server under the same load\n\n{}", about());
        let middle = |rows: &[&Row], of: &dyn Fn(&Row) -> f64| median(rows.iter().map(|row| of(row)).collect());
        text.push_str("Median of the runs. 'direct' is the same measurement without a gateway: what customers, model and system add by themselves.\n\n");
        text.push_str("| Streams at once | | Added to the first word, ms (p50 / p95 / p99) | Added to each later event, ms (p50 / p95 / p99) | Processor time for one answer, ms | Cores used | Most memory, MB |\n|---|---|---|---|---|---|---|\n");
        for customers in self.loads(true) {
            for door in ["direct", "old", "new"] {
                let rows = self.of(door, customers, true);
                if rows.is_empty() {
                    continue;
                }
                let first = [0, 1, 2].map(|at| middle(&rows, &|row| row.first[at]));
                let event = [0, 1, 2].map(|at| middle(&rows, &|row| row.event[at]));
                let own = if door == "direct" {
                    "| | |".to_owned()
                } else {
                    let (cpu, cores, peak) =
                        (middle(&rows, &Row::cpu), middle(&rows, &Row::cores), middle(&rows, &|row| row.peak));
                    format!("| {cpu:.2} | {cores:.2} | {peak:.0} |")
                };
                let _ = writeln!(text, "| {customers} | {door} | {} | {} {own}", three(first), three(event));
            }
        }
        text.push_str("\nThe model answers at once with 50 events; everybody asks again immediately.\n\n");
        text.push_str("| Customers | | Requests a second | Processor time for one answer, ms | Cores used | Most memory, MB |\n|---|---|---|---|---|---|\n");
        for customers in self.loads(false) {
            for door in ["old", "new"] {
                let rows = self.of(door, customers, false);
                if !rows.is_empty() {
                    let _ = writeln!(
                        text,
                        "| {customers} | {door} | {:.0} | {:.2} | {:.2} | {:.0} |",
                        middle(&rows, &Row::rate),
                        middle(&rows, &Row::cpu),
                        middle(&rows, &Row::cores),
                        middle(&rows, &|row| row.peak)
                    );
                }
            }
        }
        text.push_str("\n| | Start until the first good answer, ms | Memory at rest after the start, MB | At rest after the load, MB | Answers, all of them charged |\n|---|---|---|---|---|\n");
        for door in ["old", "new"] {
            let facts: Vec<&Facts> = self.facts.iter().filter(|facts| facts.door == door).collect();
            let middle = |of: &dyn Fn(&Facts) -> f64| median(facts.iter().map(|facts| of(facts)).collect());
            if !facts.is_empty() {
                let _ = writeln!(
                    text,
                    "| {door} | {:.0} | {:.0} | {:.0} | {} |",
                    middle(&|facts| facts.start.as_secs_f64() * 1000.0),
                    middle(&|facts| facts.before),
                    middle(&|facts| facts.after),
                    facts.iter().map(|facts| facts.answers).sum::<usize>()
                );
            }
        }
        for door in ["old", "new"] {
            let wires: Vec<(usize, usize)> = self.facts.iter().filter(|f| f.door == door).map(|f| f.wire).collect();
            let sum = |of: fn(&(usize, usize)) -> usize| wires.iter().map(of).sum::<usize>();
            if !wires.is_empty() {
                let (http2, all) = (sum(|wire| wire.0), sum(|wire| wire.1));
                let _ =
                    writeln!(text, "\nThe {door} one asked the model {all} times, {http2} times of them over HTTP/2.");
            }
        }
        let missed = self.missed();
        text.push_str("\n**The goal** is at most twice what the prototype added (first word 1.6 / 5.8 / 8.8 ms, later events 0.22 / 0.88 / 3.2 ms), at least half of its requests a second (292 and 1,221), and in none of these more than 10 % worse than the old gateway. ");
        let _ = if missed.is_empty() {
            writeln!(text, "It was reached everywhere.")
        } else {
            writeln!(text, "It was missed here:\n\n- {}", missed.join("\n- "))
        };
        text.push_str("\nEvery run. 'Others' are the cores that programs used which have nothing to do with the measurement; 'load' is the load average of the last minute, in which our own programs count.\n\n");
        text.push_str("| Run | | Load | First word, ms | Later events, ms | Answers a second | ms for one | Cores | Memory | Others | Load |\n|---|---|---|---|---|---|---|---|---|---|---|\n");
        for row in &self.rows {
            let _ = writeln!(text, "{}", row.line());
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_result_shows_the_run_in_the_middle_and_every_single_one() {
        let row = |door, round, value| Row {
            door,
            round,
            customers: 32,
            is_paced: true,
            first: [value; 3],
            event: [value / 10.0; 3],
            answers: 100,
            work: Work { seconds: 5.0, gateway: 1.0, ..Work::default() },
            peak: 30.0,
            load: "1.00".to_owned(),
        };
        let rows = vec![row("old", 1, 9.0), row("old", 2, 3.0), row("old", 3, 4.0), row("new", 1, 1.0)];
        let text = Report { rows, facts: Vec::new() }.text();
        assert!(text.contains("| 32 | old | 4.00 / 4.00 / 4.00 | 0.40 / 0.40 / 0.40 | 10.00 | 0.20 | 30 |"), "{text}");
        assert_eq!(text.matches("32 streams").count(), 4);
        assert!(text.contains("It was reached everywhere"), "{text}");
    }

    #[test]
    fn e46_a_missed_goal_is_named_and_so_is_an_old_gateway_that_was_better() {
        let row = |door, customers, is_paced, first: [f64; 3], answers| Row {
            door,
            round: 1,
            customers,
            is_paced,
            first,
            event: [0.1; 3],
            answers,
            work: Work { seconds: 1.0, ..Work::default() },
            peak: 0.0,
            load: String::new(),
        };
        let missed = |rows| Report { rows, facts: Vec::new() }.missed().join("; ");
        let good = [1.0, 2.0, 3.0];
        assert_eq!(missed(vec![row("old", 1, true, [2.0, 3.0, 4.0], 0), row("new", 1, true, good, 0)]), "");
        assert_eq!(missed(vec![row("old", 1, false, good, 300), row("new", 1, false, good, 400)]), "");
        let slow = missed(vec![row("old", 1, true, [20.0; 3], 0), row("new", 1, true, [1.0, 2.0, 9.0], 0)]);
        assert_eq!(slow, "1 streams, first word, p99: 9.00 ms, goal 8.80, old gateway 20.00");
        let worse = missed(vec![row("old", 200, true, [0.8, 3.0, 4.0], 0), row("new", 200, true, good, 0)]);
        assert_eq!(worse, "200 streams, first word, p50: 1.00 ms, goal 1.60, old gateway 0.80");
        let chance = missed(vec![row("old", 200, true, [0.95, 3.0, 4.0], 0), row("new", 200, true, good, 0)]);
        assert_eq!(chance, "");
        assert!(missed(vec![row("new", 64, false, good, 1_000)]).contains("goal 1221"));
        assert!(
            missed(vec![row("old", 64, false, good, 3_000), row("new", 64, false, good, 2_000)])
                .contains("gateway 3000")
        );
    }
}
