//! The leak test: requests of all kinds from customers of whom a third leaves early, with long streams and open dashboards,
//! on two servers with one database. Whatever the servers took for them they must give back.
//! Half of the requests reach the model over plain HTTP/1.1, the other half over TLS and HTTP/2, as with the real ones.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_client::ask::{Models, Part};
use blance_client::{Account, Http};
use blance_common::{Origin, Secret};
use blance_e2e::{Person, Slot, Stack, Visitor, chat, messages, responses, streamed, with};
use blance_testkit::{Answer, ApiError, Ask, MockModel, TestKey, eventually};
use serde_json::Value;
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use crate::customers::{connections, question};
use crate::new;
use crate::process::{Process, load_average};
use crate::report::about;

const SLOTS: [Slot; 2] = [Slot::Blue, Slot::Green];
const CUSTOMERS: usize = 60;
/// Eight connections that read and one that writes, each with the file and its log, and what a job may open beside them.
const MOST_DATABASE_FILES: i64 = 24;
/// Megabytes that these connections may keep of the database: 2 for each that reads, 16 for the one that writes. They fill
/// with the first requests, or with the first busy hour.
pub const CACHES: f64 = 32.0;
/// Timers and connections come and go by a few. In 24 looks at a server it was one task more at most, and no descriptor.
const FEW: i64 = 3;
/// Megabytes by which live memory may differ between two thirds of a long run. That is 40 bytes a request in 100.000 requests.
const STEADY: f64 = 4.0;

/// How much.
#[derive(Clone, Copy, Debug)]
pub struct Size {
    pub requests: usize,
    /// After each round everybody goes away, and the servers are looked at when nothing runs any more.
    pub rounds: usize,
    /// How long all rounds take together at least: the requests come evenly. Zero: each comes as soon as there is room.
    pub lasts: Duration,
    /// Requests that run at once at most, without the long streams.
    pub at_once: usize,
    pub long_streams: usize,
    /// Open pages of customers and programs that listen to `/api/v1/live`.
    pub dashboards: usize,
    /// How often the servers are looked at under load.
    pub every: Duration,
    /// Megabytes by which live memory may grow after the warm-up: [`CACHES`], or less when the run is too short to fill them.
    pub growth: f64,
    /// How long nobody comes at the end. Connections to the model's maker are closed after 90 seconds without use.
    pub rest: Duration,
}

/// One server at one moment.
#[derive(Clone, Copy, Debug, Default)]
pub struct Reading {
    /// Bytes that the program has asked for and not given back, in MB. This number tells a leak.
    pub heap: f64,
    /// Memory that it occupies, in MB. The allocator keeps some of it for later.
    pub resident: f64,
    pub tasks: i64,
    pub descriptors: i64,
    /// Open connections to the model's maker. They are kept for 90 seconds, so they are counted apart.
    pub upstream: i64,
    /// Open files of the database. The up to eight connections for reading are opened when they are first needed, and stay.
    pub database: i64,
    pub in_flight: i64,
}

/// What went on at that moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Nobody has asked for anything yet. Only the dashboards are open.
    Cold,
    Load,
    /// Nothing ran, and everybody but the dashboards had gone.
    Quiet,
    /// The same after a long time without customers: what is kept only for a while has gone, too.
    Rested,
}

/// Both servers at one moment.
#[derive(Clone, Debug)]
pub struct Point {
    pub requests: usize,
    pub seconds: f64,
    pub servers: [Reading; 2],
    pub holds: i64,
    pub kind: Kind,
    pub load: String,
}

/// Everything that a soak saw.
#[derive(Debug, Default)]
pub struct Curve {
    pub points: Vec<Point>,
    /// The same as in [`Size`].
    pub growth: f64,
    /// How often each kind of request ended in each way.
    pub ends: BTreeMap<String, usize>,
    /// What the servers wrote into their logs as a warning or an error, and how often.
    pub warnings: BTreeMap<String, usize>,
}

impl Curve {
    fn quiet(&self) -> Vec<&Point> {
        self.points.iter().filter(|point| matches!(point.kind, Kind::Quiet | Kind::Rested)).collect()
    }

    /// What did not come back. Empty: nothing leaks. The first quiet point is after a warm-up, the last after a rest.
    pub fn leaks(&self) -> Vec<String> {
        let (quiet, mut found) = (self.quiet(), Vec::new());
        let [first, .., last] = quiet[..] else { return vec!["there is nothing to compare".to_owned()] };
        for (slot, name) in ["blue", "green"].into_iter().enumerate() {
            let (start, end) = (first.servers[slot], last.servers[slot]);
            let mut same = |what: &str, start: i64, end: i64, room: i64| {
                if end > start + room {
                    found.push(format!("{name}: {what} went from {start} to {end}"));
                }
            };
            same("requests that run", 0, end.in_flight, 0);
            // Each connection to the maker has one, and stays for 90 seconds.
            same("tasks", start.tasks - start.upstream, end.tasks - end.upstream, FEW);
            let others = |reading: Reading| reading.descriptors - reading.upstream - reading.database;
            same("descriptors", others(start), others(end), FEW);
            same("files of the database", 0, end.database, MOST_DATABASE_FILES);
            // The warm ones are there before anybody comes. All others are closed when nobody needs them.
            if let (Some(cold), Kind::Rested) = (self.points.iter().find(|point| point.kind == Kind::Cold), last.kind) {
                same("connections to the model", cold.servers[slot].upstream, end.upstream, FEW);
            }
            if end.heap > start.heap + self.growth {
                found.push(format!("{name}: live memory went from {:.1} to {:.1} MB", start.heap, end.heap));
            }
            if end.resident > start.resident * 1.5 + 24.0 {
                found.push(format!("{name}: memory went from {:.0} to {:.0} MB", start.resident, end.resident));
            }
            // A small leak hides below those limits, but it does not end when the caches are full.
            // The last look after a rest shows less, so it is left out here.
            let rounds = quiet[1..].iter().filter(|point| point.kind == Kind::Quiet);
            let rounds: Vec<f64> = rounds.map(|point| point.servers[slot].heap).collect();
            let third = rounds.len() / 3;
            if third >= 2 {
                let mean = |part: &[f64]| part.iter().sum::<f64>() / part.len() as f64;
                let last = rounds.len() - third;
                let (middle, end) = (mean(&rounds[last - third..last]), mean(&rounds[last..]));
                if end > middle + STEADY {
                    found.push(format!("{name}: live memory still grows: {rounds:.1?} MB"));
                }
            }
        }
        if last.holds != 0 {
            found.push(format!("{} holds are open", last.holds));
        }
        found
    }

    /// What shows that the load was not the one that was meant: an answer that nobody expects, or a kind that is missing.
    /// Without this a server that refuses everything would pass, because it takes nothing and gives nothing back.
    pub fn strange(&self) -> Vec<String> {
        let mut found: Vec<String> = Vec::new();
        for (end, count) in &self.ends {
            let (kind, how) = end.split_once(": ").unwrap_or((end, ""));
            let status = how.split(", left ").next().unwrap_or_default();
            let known = KINDS.iter().find(|(name, _)| *name == kind).map_or(&[][..], |(_, statuses)| *statuses);
            if how != "left before the answer" && !known.contains(&status) {
                found.push(format!("{count} times {end}"));
            }
        }
        let count = |fits: &dyn Fn(&str) -> bool| {
            self.ends.iter().filter(|(end, _)| fits(end)).map(|(_, count)| count).sum::<usize>()
        };
        for (kind, statuses) in KINDS {
            if count(&|end| end == format!("{kind}: {}", statuses[0])) == 0 {
                found.push(format!("no '{kind}' ended with {}", statuses[0]));
            }
        }
        let (left, all) = (count(&|end| end.contains(": left") || end.contains(", left")), count(&|_| true));
        if left * 4 < all {
            found.push(format!("only {left} of {all} customers left early"));
        }
        found
    }

    /// The curve as a table.
    pub fn text(&self) -> String {
        let mut text = String::from(
            "| Requests | After, s | | Live memory, MB | Occupied, MB | Tasks | Descriptors | of them to the model | and for the database | Requests running | Open holds | Load |\n|---|---|---|---|---|---|---|---|---|---|---|---|\n",
        );
        for point in &self.points {
            let [blue, green] = point.servers;
            let kind = match point.kind {
                Kind::Cold => "before",
                Kind::Load => "under load",
                Kind::Quiet => "**at rest**",
                Kind::Rested => "**after a rest**",
            };
            let _ = writeln!(
                text,
                "| {} | {:.0} | {kind} | {:.1} + {:.1} | {:.0} + {:.0} | {} + {} | {} + {} | {} + {} | {} + {} | {} + {} | {} | {} |",
                point.requests,
                point.seconds,
                blue.heap,
                green.heap,
                blue.resident,
                green.resident,
                blue.tasks,
                green.tasks,
                blue.descriptors,
                green.descriptors,
                blue.upstream,
                green.upstream,
                blue.database,
                green.database,
                blue.in_flight,
                green.in_flight,
                point.holds,
                point.load,
            );
        }
        text.push_str("\n| Kind of request and how it ended for the customer | Count |\n|---|---|\n");
        for (kind, count) in &self.ends {
            let _ = writeln!(text, "| {kind} | {count} |");
        }
        text.push_str("\n| Warnings in the logs of the servers | Count |\n|---|---|\n");
        for (warning, count) in &self.warnings {
            let _ = writeln!(text, "| {warning} | {count} |");
        }
        text
    }
}

/// A sum over all lines of one number of `/metrics`. A number that is missing must not look like zero: then nothing would leak.
fn number(metrics: &str, name: &str) -> f64 {
    let of = |line: &str| {
        let rest = line.strip_prefix(name)?;
        rest.starts_with([' ', '{']).then(|| rest.rsplit(' ').next()?.parse::<f64>().ok())?
    };
    let values: Vec<f64> = metrics.lines().filter_map(of).collect();
    assert!(!values.is_empty(), "/metrics does not say {name}");
    values.iter().sum()
}

struct Looker {
    stack: Arc<Stack>,
    http: reqwest::Client,
    began: Instant,
    done: Arc<AtomicUsize>,
    /// The ports of the model's maker.
    makers: [u16; 2],
}

impl Looker {
    async fn read(&self, slot: Slot) -> (Reading, f64) {
        let url = format!("{}/metrics", self.stack.listeners(slot)[1]);
        let text = self.http.get(url).send().await.unwrap().text().await.unwrap();
        let process = Process(self.stack.process(slot));
        let upstream: usize = self.makers.iter().map(|port| process.connections_to(*port)).sum();
        // Whoever reads nothing about a process reads zeros, and zeros never leak.
        assert!(process.resident() > 1.0 && process.descriptors() > 10, "server {slot:?} is gone");
        #[expect(clippy::cast_possible_truncation, reason = "small whole numbers")]
        let whole = |name: &str| number(&text, name) as i64;
        let reading = Reading {
            heap: number(&text, "heap_live_bytes") / 1_048_576.0,
            resident: process.resident(),
            tasks: whole("tokio_alive_tasks"),
            descriptors: i64::try_from(process.descriptors()).unwrap(),
            upstream: i64::try_from(upstream).unwrap(),
            database: i64::try_from(process.files_named("blance.db")).unwrap(),
            // It appears with the first request.
            in_flight: if self.done.load(Ordering::Relaxed) == 0 { 0 } else { whole("in_flight") },
        };
        (reading, number(&text, "settlements_waiting"))
    }

    async fn look(&self, kind: Kind) -> Point {
        let servers = [self.read(SLOTS[0]).await.0, self.read(SLOTS[1]).await.0];
        let holds = self.stack.db.one::<i64>("SELECT count(*) FROM holds").await;
        Point {
            requests: self.done.load(Ordering::Relaxed),
            seconds: self.began.elapsed().as_secs_f64(),
            servers,
            holds,
            kind,
            load: load_average(),
        }
    }

    /// Waits until nothing runs.
    async fn quiet(&self, kind: Kind) -> Point {
        let nothing = async || {
            for slot in SLOTS {
                let (reading, waiting) = self.read(slot).await;
                if reading.in_flight != 0 || waiting > 0.0 {
                    return false;
                }
            }
            self.stack.db.one::<i64>("SELECT count(*) FROM holds").await == 0
        };
        eventually(Duration::from_secs(120), nothing).await;
        // Connections that customers have closed are noticed a moment later.
        sleep(Duration::from_secs(1)).await;
        self.look(kind).await
    }
}

/// When a customer goes away.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaves {
    Never,
    /// Before anything came.
    AtOnce,
    /// After the head of the answer.
    AfterTheHead,
    /// In the middle of the words.
    InTheMiddle,
}

/// Everything a customer needs.
struct Crowd {
    http: reqwest::Client,
    library: Http,
    doors: [String; 2],
    keys: Vec<TestKey>,
    poor: TestKey,
}

/// Every kind of request, and how it may end. The first way must really be there.
const KINDS: [(&str, &[&str]); 18] = [
    ("message stream", &["200"]),
    ("message in one piece", &["200"]),
    ("chat stream", &["200"]),
    ("chat in one piece", &["200"]),
    ("responses stream", &["200"]),
    ("chat stream from Claude", &["200"]),
    ("message stream from GPT", &["200"]),
    ("model maker is down", &["503"]),
    ("answer is cut", &["200"]),
    ("error inside the stream", &["200"]),
    ("count tokens", &["200"]),
    ("unknown model", &["404"]),
    ("wrong request", &["400"]),
    ("large question", &["200"]),
    ("list of models", &["200"]),
    // Whoever tries many wrong keys has to wait.
    ("wrong key", &["401", "429"]),
    ("no credit", &["402"]),
    ("long stream of ten seconds", &["200"]),
];

/// A model over TLS and HTTP/2 has this before its name.
const SECURE: &str = "h2-";

const MESSAGES: &str = "/v1/messages";
const CHAT: &str = "/v1/chat/completions";
const RESPONSES: &str = "/v1/responses";

impl Crowd {
    fn origin(&self, number: usize) -> Origin {
        Origin::parse(&self.doors[number % 2]).unwrap()
    }

    /// Every kind is asked over both ways to the model.
    fn model(number: usize, name: &str) -> String {
        if number / 20 % 2 == 1 { format!("{SECURE}{name}") } else { name.to_owned() }
    }

    /// One request of a kind that depends on its number. Says what it was and how it ended.
    async fn ask(&self, number: usize) -> String {
        let leaves = match number % 9 {
            0 => Leaves::AtOnce,
            3 => Leaves::AfterTheHead,
            6 => Leaves::InTheMiddle,
            _ => Leaves::Never,
        };
        let text = "Halo, apa kabar?";
        let to = |name: &str, body: Value| with(body, "model", Self::model(number, name));
        let (kind, path, body) = match number % 20 {
            0..=5 => return self.ask_with_library(number, leaves).await,
            6 => ("message in one piece", MESSAGES, to("small-1", messages(text))),
            7 => ("chat stream", CHAT, streamed(to("gpt-1", chat(text)))),
            8 => ("chat in one piece", CHAT, to("gpt-1", chat(text))),
            9 => ("responses stream", RESPONSES, streamed(to("gpt-1", responses(text)))),
            10 => ("chat stream from Claude", CHAT, streamed(to("small-1", chat(text)))),
            11 => ("message stream from GPT", MESSAGES, streamed(to("gpt-1", messages(text)))),
            12 => ("model maker is down", MESSAGES, streamed(to("down-1", messages(text)))),
            13 => ("answer is cut", MESSAGES, streamed(to("cut-1", messages(text)))),
            14 => ("error inside the stream", MESSAGES, streamed(to("late-1", messages(text)))),
            15 => ("count tokens", "/v1/messages/count_tokens", {
                let mut body = to("small-1", messages(text));
                body.as_object_mut().unwrap().remove("max_tokens");
                body
            }),
            16 => ("unknown model", MESSAGES, to("nothing-1", messages(text))),
            17 => ("wrong request", MESSAGES, with(messages(text), "messages", "x")),
            18 => ("large question", MESSAGES, streamed(to("small-1", messages(&"satu dua tiga ".repeat(40_000))))),
            _ => ("list of models", "/v1/models", Value::Null),
        };
        let key = &self.keys[number % self.keys.len()];
        let (kind, key) = match number % 100 {
            // The rarest ones, in the place of others.
            36 => ("wrong key", "Bearer sk-blc-0000000000000000000000000000000000".to_owned()),
            56 => ("no credit", self.poor.bearer()),
            _ => (kind, key.bearer()),
        };
        let url = format!("{}{path}", self.doors[number % 2]);
        let request = if body.is_null() {
            self.http.get(url)
        } else {
            self.http.post(url).header("content-type", "application/json").body(body.to_string())
        };
        let end = Self::read(request.header("authorization", key), leaves).await;
        format!("{kind}: {end}")
    }

    async fn read(request: reqwest::RequestBuilder, leaves: Leaves) -> String {
        let sent = request.send();
        let answer = if leaves == Leaves::AtOnce {
            match timeout(Duration::from_millis(4), sent).await {
                Err(_) => return "left before the answer".to_owned(),
                Ok(answer) => answer,
            }
        } else {
            sent.await
        };
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(error) => return format!("no answer, {error:?}"),
        };
        let status = answer.status().as_u16();
        if leaves == Leaves::AfterTheHead {
            return format!("{status}, left after the head");
        }
        loop {
            match answer.chunk().await {
                Ok(Some(_)) if leaves == Leaves::InTheMiddle => return format!("{status}, left in the middle"),
                Ok(Some(_)) => {}
                Ok(None) => return status.to_string(),
                Err(_) => return format!("{status}, broken off"),
            }
        }
    }

    /// The same as our own programs do it.
    async fn ask_with_library(&self, number: usize, leaves: Leaves) -> String {
        let (origin, key) = (self.origin(number), &self.keys[number % self.keys.len()]);
        let models = Models::new(&self.library, &origin, &origin, Secret::new(key.secret.expose().clone()));
        let asked = question(&Self::model(number, "small-1"));
        let sent = models.ask(&asked);
        let answer = if leaves == Leaves::AtOnce {
            match timeout(Duration::from_millis(4), sent).await {
                Err(_) => return "message stream: left before the answer".to_owned(),
                Ok(answer) => answer,
            }
        } else {
            sent.await
        };
        let mut answer = match answer {
            Ok(answer) => answer,
            Err(lost) => return format!("message stream: {lost}"),
        };
        if leaves == Leaves::AfterTheHead {
            return "message stream: 200, left after the head".to_owned();
        }
        loop {
            match answer.next().await {
                Ok(Some(Part::Done(done))) if done.receipt.is_some() => return "message stream: 200".to_owned(),
                Ok(Some(Part::Done(_))) | Ok(None) => return "message stream: 200 without a receipt".to_owned(),
                Ok(Some(_)) if leaves == Leaves::InTheMiddle => {
                    return "message stream: 200, left in the middle".to_owned();
                }
                Ok(Some(_)) => {}
                Err(lost) => return format!("message stream: {lost}"),
            }
        }
    }

    /// One stream of about ten seconds after another until the round is over, then the customer leaves. Says how many ended.
    /// With `to_the_end` one is read whole in any case: a round of a quick machine is shorter than a stream.
    async fn long(self: Arc<Self>, number: usize, is_over: Arc<AtomicBool>, to_the_end: bool) -> usize {
        let mut ended = 0;
        while !is_over.load(Ordering::Relaxed) || (to_the_end && ended == 0) {
            let key = self.keys[number % self.keys.len()].bearer();
            let model = if number % 4 < 2 { "long-1".to_owned() } else { format!("{SECURE}long-1") };
            let body = streamed(with(messages("Tell a long story."), "model", model)).to_string();
            let request = self.http.post(format!("{}{MESSAGES}", self.doors[number % 2])).header("authorization", key);
            let mut answer = request.header("content-type", "application/json").body(body).send().await.unwrap();
            assert_eq!(answer.status(), 200);
            while answer.chunk().await.expect("a long stream is not cut").is_some() {
                if is_over.load(Ordering::Relaxed) && (ended > 0 || !to_the_end) {
                    return ended;
                }
            }
            ended += 1;
        }
        ended
    }
}

/// Lets a customer look at the page of the account all the time.
async fn dashboard(stack: &Stack, person: &Person, slot: Slot) -> JoinHandle<()> {
    let port = stack.listeners(slot)[0].rsplit_once(':').unwrap().1.to_owned();
    let site = format!("http://localhost:{port}");
    let mut visitor = Visitor::at(&site);
    visitor.sign_in(person).await;
    let cookies: Vec<String> = visitor.cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
    let http = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
    let get = move |path: &str| http.get(format!("{site}{path}")).header("cookie", cookies.join("; "));
    let mut live = get("/app/live").header("accept", "text/event-stream").send().await.unwrap();
    assert_eq!(live.status(), 200, "{}", live.text().await.unwrap());
    tokio::spawn(async move {
        loop {
            match timeout(Duration::from_secs(5), live.chunk()).await {
                Ok(Ok(Some(_))) => {}
                Ok(_) => live = get("/app/live").header("accept", "text/event-stream").send().await.unwrap(),
                Err(_) => {}
            }
            // As the script of the page does: what changed is loaded again, at most now and then.
            let page = timeout(Duration::from_secs(5), get("/app").send()).await;
            if let Ok(Ok(page)) = page {
                let _ = page.bytes().await;
            }
            sleep(Duration::from_millis(700)).await;
        }
    })
}

/// Lets a program of a customer listen all the time.
async fn listener(stack: &Stack, person: &Person, slot: Slot) -> JoinHandle<()> {
    let token = stack.personal_token(person).await;
    let port = stack.listeners(slot)[0].rsplit_once(':').unwrap().1.to_owned();
    let site = Origin::parse(&format!("http://localhost:{port}")).unwrap();
    tokio::spawn(async move {
        let account = Account::new(&connections(4), &site, Secret::new(token));
        let mut live = account.live();
        while live.next().await.is_ok() {}
    })
}

/// The service, and a second maker of the same models who speaks HTTP/2 over TLS.
async fn prepare() -> (Stack, MockModel) {
    let stack = new::plan().prepare().await;
    let secure = MockModel::builder().tls().start().await;
    let plain = &stack.outside.model;
    let first = stack.db.provider(SECURE, &secure.url(), secure.key()).await;
    stack.db.model(&format!("{SECURE}small-1"), first).await;
    for (name, wire, model) in [
        ("Other", "openai", "gpt-1"),
        // Providers of their own: what goes wrong there must not close the others.
        ("Down", "anthropic", "down-1"),
        ("Cut", "anthropic", "cut-1"),
        ("Late", "anthropic", "late-1"),
        ("Long", "anthropic", "long-1"),
    ] {
        for (maker, before) in [(plain, ""), (&secure, SECURE)] {
            let new = |new: &mut blance_testkit::NewProvider| {
                (new.wire, new.base_url, new.secret) = (wire, maker.url(), maker.key().to_owned());
                if wire == "openai" {
                    "openai".clone_into(&mut new.preset);
                }
            };
            let provider = stack.db.provider_with(&format!("{before}{name}"), new).await;
            stack.db.model(&format!("{before}{model}"), provider).await;
        }
    }
    let gap = Duration::from_millis;
    let rule = move |ask: &Ask| {
        Some(match ask.model.trim_start_matches(SECURE) {
            "down-1" => Answer::error(ApiError::internal()),
            "cut-1" => Answer::long(20).gap(gap(2)).cut_after(8),
            "late-1" => Answer::long(20).gap(gap(2)).error_after(8, ApiError::overloaded()),
            "long-1" => Answer::long(400).gap(gap(25)),
            _ if ask.stream => Answer::long(20).gap(gap(5)),
            _ if ask.endpoint.generates() => Answer::long(20),
            _ => return None,
        })
    };
    plain.when(rule);
    secure.when(rule);
    (stack, secure)
}

/// Runs everything and gives the curve.
pub async fn run(size: Size) -> Curve {
    let (stack, secure) = prepare().await;
    let stack = Arc::new(stack);
    let people = new::customers(&stack, CUSTOMERS).await;
    let poor = stack.customer_with_credit("poor", 0).await;
    let poor = stack.db.key(&poor.buyer).await;
    for slot in SLOTS {
        stack.start_in(slot).await;
    }
    let mut watching = Vec::new();
    for number in 0..size.dashboards {
        let (person, slot) = (&people[number % people.len()].0, SLOTS[number % 2]);
        watching.push(if number % 4 < 2 {
            dashboard(&stack, person, slot).await
        } else {
            listener(&stack, person, slot).await
        });
    }
    let doors = SLOTS.map(|slot| stack.listeners(slot)[0].clone());
    let keys: Vec<TestKey> = people.iter().map(|(_, key)| key.clone()).collect();
    let done = Arc::new(AtomicUsize::new(0));
    let http = reqwest::Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
    let makers = [stack.outside.model.port(), secure.port()];
    let looker = Arc::new(Looker { stack: stack.clone(), http, began: Instant::now(), done: done.clone(), makers });
    let ends = Arc::new(Mutex::new(BTreeMap::<String, usize>::new()));
    let points = Arc::new(Mutex::new(vec![looker.look(Kind::Cold).await]));
    // A server that has never worked has no pools, no prepared statements and no history of its customers.
    let warm = (size.requests / 20).max(size.at_once * 4);
    let round = size.requests / size.rounds;
    let pace = size.lasts.div_f64(size.requests.max(1) as f64);
    for (index, part) in std::iter::once(warm).chain(std::iter::repeat_n(round, size.rounds)).enumerate() {
        let crowd = Arc::new(Crowd {
            http: reqwest::Client::builder().tls_certs_only([]).no_proxy().tcp_nodelay(true).build().unwrap(),
            library: connections(size.at_once),
            doors: doors.clone(),
            keys: keys.clone(),
            poor: poor.clone(),
        });
        let is_over = Arc::new(AtomicBool::new(false));
        // In the last round one customer of each server stays to the end.
        let stays = |number| index == size.rounds && number < SLOTS.len();
        let long: Vec<_> = (0..size.long_streams)
            .map(|number| tokio::spawn(crowd.clone().long(number, is_over.clone(), stays(number))))
            .collect();
        let watch = {
            let (looker, points) = (looker.clone(), points.clone());
            tokio::spawn(async move {
                loop {
                    sleep(size.every).await;
                    let point = looker.look(Kind::Load).await;
                    points.lock().unwrap().push(point);
                }
            })
        };
        let (left, begun) = (Arc::new(AtomicUsize::new(0)), Instant::now());
        let workers: Vec<_> = (0..size.at_once)
            .map(|_| {
                let (crowd, left, done, ends) = (crowd.clone(), left.clone(), done.clone(), ends.clone());
                tokio::spawn(async move {
                    loop {
                        let number = left.fetch_add(1, Ordering::Relaxed);
                        if number >= part {
                            break;
                        }
                        tokio::time::sleep_until(begun + pace.mul_f64(number as f64)).await;
                        let end = crowd.ask(number).await;
                        done.fetch_add(1, Ordering::Relaxed);
                        *ends.lock().unwrap().entry(end).or_default() += 1;
                    }
                })
            })
            .collect();
        for worker in workers {
            worker.await.unwrap();
        }
        watch.abort();
        is_over.store(true, Ordering::Relaxed);
        for one in long {
            *ends.lock().unwrap().entry("long stream of ten seconds: 200".to_owned()).or_default() +=
                one.await.unwrap();
        }
        drop(crowd);
        let point = looker.quiet(Kind::Quiet).await;
        println!("{} requests, {:.0} s: {:?}", point.requests, point.seconds, point.servers);
        points.lock().unwrap().push(point);
        // The stand-in remembers every call; that is not what is tested.
        stack.outside.model.forget();
        secure.forget();
    }
    if !size.rest.is_zero() {
        sleep(size.rest).await;
        let point = looker.quiet(Kind::Rested).await;
        points.lock().unwrap().push(point);
    }
    stack.db.is_sound().await;
    for one in watching {
        assert!(!one.is_finished(), "a dashboard was sent away");
        one.abort();
    }
    let (points, ends) = (std::mem::take(&mut *points.lock().unwrap()), std::mem::take(&mut *ends.lock().unwrap()));
    let mut warnings = BTreeMap::new();
    for line in stack.log_text().lines().filter(|line| !line.contains("\"level\":\"INFO\"")) {
        let line: Value = serde_json::from_str(line).unwrap_or_else(|_| line.into());
        let from = line["from"].as_str().map(|from| format!(" ({from})")).unwrap_or_default();
        let text = line["message"].as_str().map_or_else(|| line.to_string(), str::to_owned);
        *warnings.entry(format!("{text}{from}")).or_default() += 1;
    }
    Curve { points, growth: size.growth, ends, warnings }
}

/// `blance-bench soak`: runs it, writes the curve into the folder `BENCH_OUT`, and fails when something leaks.
pub async fn command(requests: usize, minutes: usize) -> anyhow::Result<()> {
    let folder = PathBuf::from(std::env::var_os("BENCH_OUT").unwrap_or_else(|| ".".into()));
    std::fs::create_dir_all(&folder)?;
    let curve = run(Size {
        requests,
        lasts: Duration::from_secs(60 * u64::try_from(minutes)?),
        rounds: 10,
        at_once: 150,
        long_streams: 40,
        dashboards: 24,
        every: Duration::from_secs(10),
        growth: CACHES,
        rest: Duration::from_secs(100),
    })
    .await;
    let leaks = [curve.leaks(), curve.strange()].concat();
    let verdict = if leaks.is_empty() { "Everything came back.".to_owned() } else { leaks.join("\n") };
    let text = format!("# Leak test, two servers on one database\n\n{}{verdict}\n\n{}", about(), curve.text());
    std::fs::write(folder.join("soak.md"), &text)?;
    println!("{text}\nThe same text is in {}", folder.join("soak.md").display());
    anyhow::ensure!(leaks.is_empty(), "something did not come back");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(heap: f64, change: impl FnOnce(&mut Point)) -> Point {
        let one =
            Reading { heap, resident: 60.0, tasks: 100, descriptors: 60, upstream: 10, database: 6, in_flight: 0 };
        let mut point =
            Point { requests: 0, seconds: 0.0, servers: [one; 2], holds: 0, kind: Kind::Quiet, load: String::new() };
        change(&mut point);
        point
    }

    fn leaks(points: Vec<Point>) -> String {
        Curve { points, growth: CACHES, ..Curve::default() }.leaks().join("; ")
    }

    #[test]
    fn a_curve_that_comes_back_has_no_leak_whatever_happened_in_between() {
        let busy = point(90.0, |p| (p.kind, p.holds, p.servers[0].tasks) = (Kind::Load, 300, 2_000));
        let rounds = [12.0, 12.4, 12.1, 12.6, 12.3, 12.5, 12.2].map(|heap| point(heap, |_| ()));
        assert_eq!(leaks(std::iter::once(busy).chain(rounds).collect()), "");
    }

    #[test]
    fn each_thing_that_stays_is_named() {
        let start = || point(12.0, |_| ());
        type Change = fn(&mut Point);
        let cases: [(&str, Change); 7] = [
            ("files of the database went from 0 to 40", |p| p.servers[0].database = 40),
            ("tasks went from 90 to 110", |p| p.servers[1].tasks = 120),
            ("descriptors went from 44 to 64", |p| p.servers[0].descriptors = 80),
            ("live memory went from 12.0 to 50.0", |p| p.servers[0].heap = 50.0),
            ("memory went from 60 to 200", |p| p.servers[0].resident = 200.0),
            ("requests that run went from 0 to 1", |p| p.servers[0].in_flight = 1),
            ("3 holds are open", |p| p.holds = 3),
        ];
        for (says, change) in cases {
            let found = leaks(vec![start(), point(12.0, change)]);
            assert!(found.contains(says), "{found}");
        }
        let slowly = (0..12).map(|round| point(12.0 + f64::from(round) * 2.0, |_| ())).collect();
        assert!(leaks(slowly).contains("still grows"));
        // The caches of the database fill in the first rounds.
        let caches = (0..12).map(|round| point(12.0 + f64::from(round.min(4)) * 6.0, |_| ())).collect();
        assert_eq!(leaks(caches), "");
    }

    #[test]
    fn e46_a_load_that_was_not_the_one_that_was_meant_is_told() {
        let good = |change: fn(&mut BTreeMap<String, usize>)| {
            let mut ends = BTreeMap::new();
            for (kind, statuses) in KINDS {
                ends.insert(format!("{kind}: {}", statuses[0]), 60);
                ends.insert(format!("{kind}: {}, left in the middle", statuses[0]), 20);
                ends.insert(format!("{kind}: left before the answer"), 20);
            }
            change(&mut ends);
            Curve { ends, ..Curve::default() }.strange().join("; ")
        };
        assert_eq!(good(|_| ()), "");
        assert_eq!(
            good(|ends| _ = ends.insert("chat stream: 503".to_owned(), 1)),
            "1 times chat stream: 503",
            "a single one"
        );
        assert!(good(|ends| _ = ends.remove("no credit: 402")).contains("no 'no credit' ended with 402"));
        assert!(good(|ends| ends.retain(|end, _| !end.contains("left"))).contains("only 0 of"));
    }

    #[test]
    fn connections_to_the_model_that_stay_after_a_rest_are_told() {
        let cold = point(12.0, |p| (p.kind, p.servers) = (Kind::Cold, p.servers.map(|s| Reading { upstream: 2, ..s })));
        let rested = |upstream| {
            point(12.0, |p| {
                p.kind = Kind::Rested;
                p.servers = p.servers.map(|s| Reading {
                    upstream,
                    tasks: s.tasks - s.upstream + upstream,
                    descriptors: s.descriptors - s.upstream + upstream,
                    ..s
                });
            })
        };
        assert_eq!(leaks(vec![cold.clone(), point(12.0, |_| ()), rested(4)]), "");
        let found = leaks(vec![cold, point(12.0, |_| ()), rested(9)]);
        assert!(found.contains("connections to the model went from 2 to 9"), "{found}");
    }

    #[test]
    fn a_slow_leak_is_not_hidden_by_the_rest_at_the_end() {
        let mut points: Vec<Point> = (0..11).map(|round| point(12.0 + f64::from(round) * 1.5, |_| ())).collect();
        points.push(point(8.0, |p| p.kind = Kind::Rested));
        assert!(leaks(points).contains("still grows"));
    }

    #[test]
    #[should_panic(expected = "does not say heap_live_bytes")]
    fn a_number_that_is_missing_is_no_zero() {
        number("in_flight 3\n", "heap_live_bytes");
    }

    #[test]
    fn a_number_of_the_metrics_is_the_sum_of_its_lines() {
        let text =
            "# TYPE a gauge\nin_flight 3\nin_flight_other 9\nupstream{provider=\"x\"} 2\nupstream{provider=\"y\"} 5\n";
        assert!((number(text, "in_flight") - 3.0).abs() < 1e-9);
        assert!((number(text, "upstream") - 7.0).abs() < 1e-9);
    }
}
