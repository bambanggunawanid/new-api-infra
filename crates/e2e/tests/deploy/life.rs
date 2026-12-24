//! What goes on in a shop while releases change: somebody who asks and looks at Home, people who forget their passwords, and
//! people who write to the bot. Everything is written down, and nothing may be missing or happen twice.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use blance_e2e::PATIENCE;
use blance_testkit::Page;
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::RUNTIME;
use crate::seed::FORGETFUL;
use crate::town::{Town, ask};

/// The first chat of somebody who writes to the bot.
const CHAT: i64 = 5_000;

/// Milliseconds since 1970, which the browser on the same computer also counts.
fn now() -> i64 {
    i64::try_from(SystemTime::UNIX_EPOCH.elapsed().unwrap().as_millis()).unwrap()
}

#[derive(Default)]
struct Notes {
    stop: AtomicBool,
    /// Requests of Budi: their number and when the answer was there.
    asked: Mutex<Vec<(String, i64)>>,
    faults: Mutex<Vec<String>>,
    forgot: AtomicUsize,
    /// When each chat wrote its one line.
    wrote: Mutex<Vec<Instant>>,
}

impl Notes {
    fn fault(&self, what: String) {
        self.faults.lock().unwrap().push(what);
    }

    async fn pause(&self, time: Duration) -> bool {
        tokio::time::sleep(time).await;
        !self.stop.load(Ordering::SeqCst)
    }
}

pub struct Life {
    notes: Arc<Notes>,
    begin: Instant,
    tasks: Vec<JoinHandle<()>>,
}

/// What came of it.
#[derive(Debug)]
pub struct Told {
    pub requests: usize,
    /// The longest time from the answer to the row on the open page.
    pub slowest_row_ms: i64,
    pub mails: usize,
    pub replies: usize,
    pub slowest_reply_ms: u128,
}

impl Life {
    /// Begins. `page` is Home, and it will never be loaded again.
    pub fn begin(town: &Town, page: &Page) -> Self {
        let watch = "window.seen = {}; window.loaded = 'once';
            new MutationObserver(() => document.querySelectorAll('#finished [id^=req-]').forEach(row => { window.seen[row.id] ??= Date.now(); }))
                .observe(document.body, { childList: true, subtree: true }); 1";
        town.wait(page.run(watch));
        let notes = Arc::new(Notes::default());
        let (client, key, own) = (town.client(), town.budi.key.clone(), notes.clone());
        let asks = RUNTIME.spawn(async move {
            while own.pause(Duration::from_millis(700)).await {
                match ask(&client, &key).await {
                    Ok(id) => own.asked.lock().unwrap().push((id, now())),
                    Err(why) => own.fault(format!("a request of Budi: {why}")),
                }
            }
        });
        let visitors: Vec<_> = (0..FORGETFUL).map(|n| town.visitor(&format!("198.51.100.{}", 100 + n))).collect();
        let own = notes.clone();
        let forgets = RUNTIME.spawn(async move {
            for (number, mut visitor) in visitors.into_iter().enumerate() {
                if !own.pause(Duration::from_millis(1500)).await {
                    return;
                }
                let got = visitor.get("/forgot").await;
                if got.status != 200 {
                    own.fault(format!("/forgot: {} {}", got.status, got.words()));
                    continue;
                }
                let got = visitor.send("/forgot", &[("email", &format!("wanda{number}@example.com"))]).await;
                if got.status >= 400 {
                    own.fault(format!("/forgot was sent: {} {}", got.status, got.words()));
                    continue;
                }
                own.forgot.store(number + 1, Ordering::SeqCst);
            }
        });
        let (own, telegram) = (notes.clone(), std::ops::Deref::deref(&town.telegram).clone());
        let writes = RUNTIME.spawn(async move {
            while own.pause(Duration::from_secs(2)).await {
                let mut wrote = own.wrote.lock().unwrap();
                telegram.user_says(CHAT + i64::try_from(wrote.len()).unwrap(), "/help");
                wrote.push(Instant::now());
            }
        });
        Self { notes, begin: Instant::now(), tasks: vec![asks, forgets, writes] }
    }

    /// Lets everybody finish and looks at what came of it.
    pub fn end(self, town: &Town, page: &Page) -> Told {
        self.notes.stop.store(true, Ordering::SeqCst);
        town.wait(async {
            for task in self.tasks {
                task.await.unwrap();
            }
        });
        let faults = self.notes.faults.lock().unwrap().join("\n");
        assert!(faults.is_empty(), "in {} s:\n{faults}", self.begin.elapsed().as_secs());
        let asked = self.notes.asked.lock().unwrap().clone();
        let (forgot, wrote) = (self.notes.forgot.load(Ordering::SeqCst), self.notes.wrote.lock().unwrap().clone());

        // The page is the same one, and it was told of every request.
        let last = format!("#finished #req-{}", asked.last().expect("a request").0);
        town.wait(page.wait_for(&last));
        assert_eq!(town.wait(page.run("window.loaded")), "once", "the page was loaded again");
        let seen: BTreeMap<String, i64> = serde_json::from_value(town.wait(page.run("window.seen"))).unwrap();
        let missing: Vec<i64> = asked
            .iter()
            .filter(|(id, _)| !seen.contains_key(&format!("req-{id}")))
            .map(|(_, at)| at % 1_000_000)
            .collect();
        let streams = "jq -r 'select(.path == \"/app/live\") | \"\\(.t) \\(.st) \\(.dur) \\(.up)\"' /opt/blance/logs/edge/access-*.log";
        assert!(
            missing.is_empty(),
            "the open page never showed {} of {}, from {missing:?}\n{}",
            missing.len(),
            asked.len(),
            town.machine.run(streams).text
        );
        let slowest_row_ms = asked.iter().map(|(id, at)| seen[&format!("req-{id}")] - at).max().unwrap();

        // The jobs of a server that has just lost them may still be on their way: whatever comes twice, comes soon.
        let letters = || town.letters.lock().unwrap().clone();
        // One mail of Budi is among them: he has signed in from a new place.
        let all = town.wait(tokio::time::timeout(PATIENCE * 2, async {
            while letters().iter().filter(|to| to.starts_with("wanda")).count() < forgot {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }));
        if all.is_err() {
            let waiting =
                "SELECT public_id, kind, state, tries, next_at - created_at, sent_at - created_at, reply FROM outbox";
            panic!("of {forgot} mails these came: {:?}\n{}", letters(), town.one(waiting));
        }
        let replies = || town.telegram.calls("sendMessage");
        let all = town.wait(tokio::time::timeout(PATIENCE, async {
            while replies().len() < wrote.len() {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }));
        if all.is_err() {
            let answered: Vec<i64> =
                replies().iter().filter_map(|call| call.body["chat_id"].as_i64()).map(|chat| chat - CHAT).collect();
            let without: Vec<(usize, u64)> = wrote
                .iter()
                .enumerate()
                .filter(|(number, _)| !answered.contains(&i64::try_from(*number).unwrap()))
                .map(|(number, at)| (number, at.duration_since(self.begin).as_secs()))
                .collect();
            let logs = town.machine.run("docker logs --tail 30 blance-bot-1 2>&1").text;
            panic!("no answer to {} of {}, number and second: {without:?}\n{logs}", without.len(), wrote.len());
        }
        town.wait(tokio::time::sleep(Duration::from_secs(3)));
        let mut mails = BTreeMap::<String, u32>::new();
        letters().into_iter().for_each(|to| *mails.entry(to).or_default() += 1);
        assert!(mails.values().all(|times| *times == 1), "a mail came twice: {mails:?}");
        assert_eq!(mails.len(), forgot, "some mails are missing: {mails:?}");
        let mut chats = BTreeMap::<i64, u32>::new();
        let mut slowest_reply_ms = 0;
        for reply in replies() {
            assert!(reply.ok(), "{reply:?}");
            let chat = reply.body["chat_id"].as_i64().unwrap();
            *chats.entry(chat).or_default() += 1;
            let asked = wrote[usize::try_from(chat - CHAT).unwrap()];
            slowest_reply_ms = slowest_reply_ms.max(reply.at.duration_since(asked).as_millis());
        }
        assert!(chats.values().all(|times| *times == 1), "the bot answered twice: {chats:?}");
        assert_eq!(chats.len(), wrote.len(), "the bot did not answer everybody: {chats:?}");
        Told { requests: asked.len(), slowest_row_ms, mails: forgot, replies: wrote.len(), slowest_reply_ms }
    }
}
