//! The same load on the old gateway and on our server, one after the other, several times.

use std::path::PathBuf;
use std::time::Duration;

use crate::customers::{Door, Load, Seen, percentile, run as ask};
use crate::maker::{Maker, Pace};
use crate::new::New;
use crate::old::Prepared;
use crate::process::{Process, Watch, load_average};
use crate::report::{Facts, Report, Row};

/// Customers, each with one key. Nobody sends more than a few streams at once.
const CUSTOMERS: usize = 100;
/// Others may use so many cores before a run counts as disturbed.
const CALM: f64 = 0.4;

const fn ms(time: u64) -> Duration {
    Duration::from_millis(time)
}

/// Streams at once, and how the model answers them.
const STREAMS: [(usize, Pace); 4] = [
    // One after the other: short answers, so that there are enough of them.
    (1, Pace { first: ms(20), gap: ms(5), events: 10 }),
    (32, Pace { first: ms(200), gap: ms(40), events: 25 }),
    (200, Pace { first: ms(200), gap: ms(40), events: 50 }),
    (500, Pace { first: ms(200), gap: ms(40), events: 50 }),
];

/// Customers who ask again at once, and a model that needs no time.
const AT_ONCE: [usize; 2] = [1, 64];
const NO_PAUSE: Pace = Pace { first: Duration::ZERO, gap: Duration::ZERO, events: 50 };

/// Whether the gateways reach the model as they reach the real ones, over TLS (`BENCH_TLS=1`), or over plain HTTP/1.1.
fn is_secure() -> bool {
    std::env::var("BENCH_TLS").is_ok_and(|text| text == "1")
}

fn seconds(name: &str, usual: u64) -> Duration {
    Duration::from_secs(std::env::var(name).ok().and_then(|text| text.parse().ok()).unwrap_or(usual))
}

/// With real-time priority others cannot disturb a run, however busy they are.
fn is_undisturbed(others_cores: f64) -> bool {
    others_cores < CALM || std::env::var_os("BENCH_REAL_TIME").is_some()
}

/// Waits a while for the others on this machine to be quiet.
async fn wait_for_calm(gateway: Process) {
    if is_undisturbed(f64::INFINITY) {
        return;
    }
    let until = tokio::time::Instant::now() + seconds("BENCH_PATIENCE", 15);
    while tokio::time::Instant::now() < until {
        let watch = Watch::start(gateway);
        tokio::time::sleep(ms(500)).await;
        if watch.stop().others_cores < CALM {
            return;
        }
    }
}

/// One run; once more when others disturbed it, and then the calmer of the two.
async fn measured(maker: &Maker, door: &Door, load: Load, answers: &mut usize) -> anyhow::Result<Seen> {
    maker.go_at(load.pace);
    let mut best: Option<Seen> = None;
    for _ in 0..2 {
        wait_for_calm(door.process).await;
        let seen = ask(door, load).await;
        anyhow::ensure!(seen.failed == 0, "{} with {}: {:?}", door.name, load.customers, seen.why);
        *answers += seen.all;
        if best.as_ref().is_none_or(|best| seen.work.others_cores < best.work.others_cores) {
            best = Some(seen);
        }
        if best.as_ref().is_some_and(|best| is_undisturbed(best.work.others_cores)) {
            break;
        }
    }
    Ok(best.unwrap_or_default())
}

/// Everything that is measured at one door.
async fn visit(maker: &Maker, door: &Door, round: usize, report: &mut Report) -> anyhow::Result<usize> {
    let mut answers = 0;
    let warm = Load { customers: 32, time: ms(1_000), pace: Pace { gap: Duration::ZERO, ..STREAMS[0].1 } };
    maker.go_at(warm.pace);
    answers += ask(door, warm).await.all;
    let paced = STREAMS.iter().map(|(customers, pace)| (*customers, *pace, true));
    let at_once = AT_ONCE.iter().map(|customers| (*customers, NO_PAUSE, false));
    for (customers, pace, is_paced) in paced.chain(at_once) {
        let load = Load { customers, time: seconds("BENCH_SECONDS", 5), pace };
        let seen = measured(maker, door, load, &mut answers).await?;
        let row = Row {
            door: door.name,
            round,
            customers,
            is_paced,
            first: [0.5, 0.95, 0.99].map(|share| percentile(&seen.first, share)),
            event: [0.5, 0.95, 0.99].map(|share| percentile(&seen.event, share)),
            answers: seen.whole,
            work: seen.work,
            peak: seen.peak,
            load: load_average(),
        };
        println!("{}", row.line());
        report.rows.push(row);
    }
    Ok(answers)
}

/// Memory when nobody asks anything.
async fn rest(process: Process) -> f64 {
    tokio::time::sleep(Duration::from_secs(4)).await;
    process.resident()
}

fn check(name: &str, answers: usize, charged: usize) -> anyhow::Result<()> {
    anyhow::ensure!(answers == charged, "{name}: {answers} answers and {charged} of them charged");
    Ok(())
}

/// Compares the two and writes the result into the folder `BENCH_OUT`.
pub async fn run(rounds: usize) -> anyhow::Result<()> {
    let folder = PathBuf::from(std::env::var_os("BENCH_OUT").unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&folder)?;
    let maker = Maker::start().await;
    let url = if is_secure() { maker.secure_url() } else { maker.url() };
    let doors = std::env::var("BENCH_DOORS").unwrap_or_else(|_| "direct,old,new".to_owned());
    let is_wanted = |door: &str| doors.split(',').any(|one| one == door);
    let old = if is_wanted("old") { Some(Prepared::new(&url, CUSTOMERS).await?) } else { None };
    let mut report = Report::default();
    for round in 1..=rounds {
        let direct = Door {
            name: "direct",
            api: maker.url(),
            model: "m".to_owned(),
            keys: vec!["none".to_owned()],
            process: Process::own(),
        };
        if is_wanted("direct") {
            visit(&maker, &direct, round, &mut report).await?;
        }
        // Who comes first changes: a machine that gets warmer or busier must not favour one of them.
        for is_old in if round % 2 == 1 { [true, false] } else { [false, true] } {
            if is_old {
                let Some(old) = &old else { continue };
                let old = old.start().await?;
                let before = rest(old.door.process).await;
                maker.count_anew();
                let answers = visit(&maker, &old.door, round, &mut report).await?;
                let after = rest(old.door.process).await;
                check("the old gateway", answers, old.charged().await?)?;
                report.facts.push(Facts {
                    door: "old",
                    start: old.start,
                    before,
                    after,
                    answers,
                    wire: maker.count_anew(),
                });
            } else if is_wanted("new") {
                let new = New::start(&url, CUSTOMERS).await;
                let before = rest(new.door.process).await;
                maker.count_anew();
                let answers = visit(&maker, &new.door, round, &mut report).await?;
                let after = rest(new.door.process).await;
                check("the new server", answers, new.charged().await)?;
                report.facts.push(Facts {
                    door: "new",
                    start: new.start,
                    before,
                    after,
                    answers,
                    wire: maker.count_anew(),
                });
            }
        }
        std::fs::write(folder.join("compare.md"), report.text())?;
    }
    println!("\n{}", report.text());
    println!("The same text is in {}", folder.join("compare.md").display());
    let missed = report.missed();
    anyhow::ensure!(missed.is_empty(), "the goal was missed:\n{}", missed.join("\n"));
    Ok(())
}
