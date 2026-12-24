//! Many customers with a watch. They use the library of our own programs, `blance-client`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use blance_client::ask::{Models, Part, Question, Turn};
use blance_client::{Http, Limits, Program};
use blance_common::{Origin, Secret};
use tokio::time::Instant;

use crate::maker::{Pace, stamp};
use crate::process::{Process, Watch, Work};

/// An address with everybody who has a key there.
#[derive(Clone)]
pub struct Door {
    pub name: &'static str,
    pub api: String,
    pub model: String,
    pub keys: Vec<String>,
    /// The program behind it.
    pub process: Process,
}

/// What the customers do together.
#[derive(Clone, Copy, Debug)]
pub struct Load {
    /// Each of them asks again as soon as an answer is complete.
    pub customers: usize,
    /// How long it is measured, after everybody has begun.
    pub time: Duration,
    /// How the model answers. The customers begin one after the other within one answer, as real ones do.
    pub pace: Pace,
}

/// What they saw. Times in microseconds.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// Added to the first word: from sending to reading it, without the time that the model took.
    pub first: Vec<u32>,
    /// Added to every later event: from the model's sending to the customer's reading.
    pub event: Vec<u32>,
    /// Answers that began while it was measured and came whole.
    pub whole: usize,
    /// All whole answers, also those before and after.
    pub all: usize,
    pub failed: usize,
    /// The first reason.
    pub why: Option<String>,
    pub work: Work,
    /// The most memory of the gateway, in MB.
    pub peak: f64,
}

impl Seen {
    pub fn add(&mut self, other: Self) {
        self.first.extend(other.first);
        self.event.extend(other.event);
        self.whole += other.whole;
        self.all += other.all;
        self.failed += other.failed;
        self.why = self.why.take().or(other.why);
    }
}

/// Milliseconds below which this share of the values lies.
pub fn percentile(values: &[u32], share: f64) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a place in a list")]
    let place = ((sorted.len() as f64 * share).ceil() as usize).saturating_sub(1);
    sorted.get(place.min(sorted.len().saturating_sub(1))).map_or(0.0, |value| f64::from(*value) / 1000.0)
}

/// The client library for this many customers at once. It waits long for a receipt: a busy disk is no missing one.
pub fn connections(customers: usize) -> Http {
    let limits = Limits { receipt: Duration::from_secs(30), ..Limits::default() };
    Http::builder(Program::Cli, "0.0.0").most_idle(customers).limits(limits).build().unwrap()
}

/// About 250 tokens, the size of a question in a chat.
pub fn question(model: &str) -> Question {
    let turns = vec![Turn::user("satu dua tiga empat lima ".repeat(40))];
    Question { model: model.to_owned(), system: "Jawab dengan singkat.".to_owned(), turns, longest: 1_000 }
}

/// One request. The error says what the customer saw.
async fn ask(models: &Models, question: &Question, seen: &mut Seen, is_measured: bool) -> Result<(), String> {
    let sent = stamp();
    let mut answer = models.ask(question).await.map_err(|lost| lost.to_string())?;
    let mut is_first = true;
    while let Some(part) = answer.next().await.map_err(|lost| lost.to_string())? {
        let now = stamp();
        let Part::Text(text) = part else { continue };
        if !is_measured {
            continue;
        }
        let mut marks = text.split('@').skip(1).filter_map(|word| word.parse::<u64>().ok());
        let short = |time: u64| u32::try_from(time).unwrap_or(u32::MAX);
        match (std::mem::take(&mut is_first), marks.next(), marks.next()) {
            (true, Some(arrived), Some(said)) => {
                seen.first.push(short((now - sent).saturating_sub(said.saturating_sub(arrived))));
            }
            (false, Some(said), None) => seen.event.push(short(now.saturating_sub(said))),
            _ => return Err(format!("an event without its marks: {text}")),
        }
    }
    Ok(())
}

/// Lets them all work and measures.
pub async fn run(door: &Door, load: Load) -> Seen {
    let http = connections(load.customers);
    let origin = Origin::parse(&door.api).unwrap();
    let question = Arc::new(question(&door.model));
    let is_over = Arc::new(AtomicBool::new(false));
    let is_measured = Arc::new(AtomicBool::new(false));
    let in_window = Arc::new(AtomicUsize::new(0));
    let everybody = load.pace.whole().max(Duration::from_secs(1));
    let work: Vec<_> = (0..load.customers)
        .map(|number| {
            let key = Secret::new(door.keys[number % door.keys.len()].clone());
            let models = Models::new(&http, &origin, &origin, key);
            let (question, is_over, is_measured) = (question.clone(), is_over.clone(), is_measured.clone());
            let in_window = in_window.clone();
            let turn = Instant::now() + everybody.mul_f64(number as f64 / load.customers as f64);
            tokio::spawn(async move {
                let mut seen = Seen::default();
                tokio::time::sleep_until(turn).await;
                while !is_over.load(Ordering::Relaxed) {
                    let counts = is_measured.load(Ordering::Relaxed);
                    match ask(&models, &question, &mut seen, counts).await {
                        Ok(()) => {
                            seen.all += 1;
                            // Whoever ends in the window counts: as many began before it as end after it.
                            if is_measured.load(Ordering::Relaxed) && !is_over.load(Ordering::Relaxed) {
                                in_window.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        Err(why) => {
                            seen.failed += 1;
                            seen.why.get_or_insert(why);
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    }
                }
                seen
            })
        })
        .collect();
    tokio::time::sleep(everybody).await;
    door.process.forget_peak();
    let watch = Watch::start(door.process);
    is_measured.store(true, Ordering::Relaxed);
    tokio::time::sleep(load.time).await;
    is_over.store(true, Ordering::Relaxed);
    let mut all = Seen { work: watch.stop(), peak: door.process.peak(), ..Seen::default() };
    let whole = in_window.load(Ordering::Relaxed);
    for one in work {
        all.add(one.await.unwrap());
    }
    all.whole = whole;
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_percentile_is_a_value_that_was_measured() {
        let values: Vec<u32> = (1..=100).rev().map(|ms| ms * 1000).collect();
        let near = |share, wanted: f64| assert!((percentile(&values, share) - wanted).abs() < 1e-9);
        near(0.5, 50.0);
        near(0.95, 95.0);
        near(0.99, 99.0);
        near(1.0, 100.0);
        assert!(percentile(&[], 0.5).abs() < 1e-9);
    }

    #[tokio::test]
    async fn what_a_gateway_adds_is_measured_without_the_time_of_the_model() {
        let maker = crate::maker::Maker::start().await;
        let pace = Pace { first: Duration::from_millis(60), gap: Duration::from_millis(5), events: 10 };
        maker.go_at(pace);
        let door = Door {
            name: "direct",
            api: maker.url(),
            model: "m".to_owned(),
            keys: vec!["k".to_owned()],
            process: Process::own(),
        };
        let seen = run(&door, Load { customers: 2, time: Duration::from_millis(600), pace }).await;
        assert_eq!((seen.failed, seen.why), (0, None));
        assert!(seen.whole >= 2 && seen.event.len() == seen.first.len() * 9, "{} {}", seen.whole, seen.event.len());
        // Nothing stands in between: far less than the 60 ms of the model.
        assert!(percentile(&seen.first, 0.5) < 30.0 && percentile(&seen.event, 0.5) < 30.0);
    }
}
