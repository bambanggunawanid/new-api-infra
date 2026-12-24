//! Everything is added up again from the raw rows, with a calendar of its own, from one end of the world to the other.

use std::collections::BTreeMap;

use blance_accounts::Customer;
use blance_common::{Ms, Zone};
use blance_store::ledger::{self, Credit, CreditFrom};
use blance_store::{Conn, StoreError};
use blance_testkit::TestDb;
use blance_views::{Cursor, Entry, GroupBy, Period, RequestFilter, StateFilter, date, day};

use crate::RP;
use crate::world::{World, world};

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

impl World {
    async fn read<T: Send + 'static>(
        &self,
        ask: impl FnOnce(&Conn, &Customer) -> Result<T, StoreError> + Send + 'static,
    ) -> T {
        let who = self.db.customer_now(self.who.user).await;
        self.db.read(move |c| ask(c, &who)).await
    }

    /// The requests of this customer as they lie in the table.
    async fn rows(&self) -> Vec<Raw> {
        self.read(|c, who| {
            let mut statement = c.prepare(
                "SELECT started_at, k.public_id, m.slug, r.state, cost, tokens_read, tokens_out,
                        tokens_plain + tokens_write_5m + tokens_write_1h + tokens_read
                 FROM requests r, api_keys k, models m WHERE k.id = r.key_id AND m.id = r.model_id AND r.user_id = ?1",
            )?;
            let rows = statement.query_map([who.user], |r| {
                let count = |column: usize| r.get::<_, i64>(column).map(i64::unsigned_abs);
                Ok(Raw {
                    at: r.get(0)?,
                    key: r.get(1)?,
                    model: r.get(2)?,
                    state: r.get(3)?,
                    cost: r.get(4)?,
                    tokens: [count(7)?, count(5)?, count(6)?],
                    times: 1,
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }

    /// What was refused, as if each group were a request at its first moment.
    async fn refusals(&self) -> Vec<Raw> {
        self.read(|c, who| {
            let mut statement = c.prepare(
                "SELECT first_at, k.public_id, model, count FROM refusals f, api_keys k
                 WHERE k.id = f.key_id AND f.user_id = ?1",
            )?;
            let rows = statement.query_map([who.user], |r| {
                Ok(Raw {
                    at: r.get(0)?,
                    key: r.get(1)?,
                    model: r.get(2)?,
                    state: "refused".to_owned(),
                    cost: 0,
                    tokens: [0; 3],
                    times: r.get::<_, i64>(3)?.unsigned_abs(),
                })
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }
}

struct Raw {
    at: i64,
    key: String,
    model: String,
    state: String,
    cost: i64,
    /// Input, read from a cache, output.
    tokens: [u64; 3],
    times: u64,
}

impl Raw {
    fn fits(&self, filter: &RequestFilter) -> bool {
        filter.key.is_none_or(|key| key.to_string() == self.key)
            && filter.model.as_ref().is_none_or(|model| *model == self.model)
            && filter.state.is_none_or(|state| {
                state.as_str() == self.state || (state == StateFilter::Failed && self.state == "refused")
            })
    }
}

/// A calendar whose days begin so many hours before those of Greenwich.
#[derive(Clone, Copy)]
struct Calendar(i64);

impl Calendar {
    fn day(self, at: i64) -> i64 {
        (at + self.0 * HOUR).div_euclid(DAY)
    }

    fn start(self, day: i64) -> i64 {
        day * DAY - self.0 * HOUR
    }
}

#[tokio::test]
async fn sums_are_those_of_the_raw_rows_in_jakarta() {
    check("Asia/Jakarta", Calendar(7)).await;
}

#[tokio::test]
async fn sums_are_those_of_the_raw_rows_in_the_far_east() {
    check("Pacific/Kiritimati", Calendar(14)).await;
    check("Asia/Tokyo", Calendar(9)).await;
}

#[tokio::test]
async fn sums_are_those_of_the_raw_rows_in_the_far_west() {
    check("Pacific/Pago_Pago", Calendar(-11)).await;
    check("Etc/GMT+12", Calendar(-12)).await;
}

async fn check(zone: &str, calendar: Calendar) {
    let w = world(zone, 77 + calendar.0.unsigned_abs()).await;
    let (rows, refusals) = (w.rows().await, w.refusals().await);
    let today = calendar.day(w.db.store.now().get());
    for days in [1_u32, 2, 7, 30, 400] {
        let inside = |row: &&Raw| calendar.day(row.at) > today - i64::from(days);
        let ran: Vec<&Raw> = rows.iter().filter(inside).collect();
        let refused: Vec<&Raw> = refusals.iter().filter(inside).collect();
        for key in [None, Some(w.keys[0].id), Some(w.keys[1].id), Some(w.other_key.id)] {
            for model in [None, Some("b-model".to_owned())] {
                for state in [None, Some(StateFilter::Ok), Some(StateFilter::Left), Some(StateFilter::Failed)] {
                    let period = Period::Last(days);
                    let filter = RequestFilter { period, key, model: model.clone(), state, cause: None, ended: false };
                    check_list(&w, calendar, &filter, &ran, &refused).await;
                }
            }
        }
        check_usage(&w, days, &ran).await;
    }
    check_statement(&w, calendar, &rows).await;
    check_floors(&w, calendar, &rows).await;
}

/// Totals and days of the list, and every row of it once, page by page.
async fn check_list(w: &World, calendar: Calendar, filter: &RequestFilter, ran: &[&Raw], refused: &[&Raw]) {
    let what = format!("{filter:?}, {} hours", calendar.0);
    let of: Vec<&&Raw> = ran.iter().filter(|r| r.fits(filter)).collect();
    let ended: Vec<&&Raw> = of.iter().filter(|r| r.state != "running").copied().collect();
    let refused: u64 = refused.iter().filter(|r| r.fits(filter)).map(|r| r.times).sum();
    let (mut after, mut seen, mut groups) = (None::<Cursor>, Vec::new(), 0);
    loop {
        let (f, is_first) = (filter.clone(), after.is_none());
        let page = w.read(move |c, who| blance_views::requests(c, who, &f, after.as_ref(), 37)).await;
        for entry in page.groups.iter().flat_map(|group| &group.rows) {
            match entry {
                Entry::Request(line) => seen.push(line.request.id),
                Entry::Refused(group) => groups += group.times,
            }
        }
        if is_first {
            let sum = page.totals.usage;
            let tokens = |n: usize| ended.iter().map(|r| r.tokens[n]).sum::<u64>();
            assert_eq!(sum.requests, ended.len() as u64, "{what}");
            assert_eq!(sum.cost_idr_micro.get(), ended.iter().map(|r| r.cost).sum::<i64>(), "{what}");
            assert_eq!([sum.input_tokens, sum.cached_tokens, sum.output_tokens], [0, 1, 2].map(tokens), "{what}");
            assert_eq!(page.totals.refused, refused, "{what}");
            let mut by_day: BTreeMap<i64, i64> = BTreeMap::new();
            for row in &ended {
                *by_day.entry(calendar.day(row.at)).or_default() += row.cost;
            }
            for sum in &page.days {
                let day = calendar.day(sum.starts_at.get());
                assert_eq!(sum.starts_at.get(), calendar.start(day), "{what}");
                assert_eq!(sum.usage.cost_idr_micro.get(), by_day.remove(&day).unwrap_or(0), "{what} {}", sum.date);
            }
            assert!(by_day.values().all(|cost| *cost == 0), "{what}: {by_day:?}");
        }
        after = page.next.map(|next| Cursor::parse(&next.to_string()).unwrap());
        if after.is_none() {
            break;
        }
    }
    assert_eq!((seen.len(), groups), (of.len(), refused), "{what}");
    seen.sort_unstable();
    seen.dedup();
    assert_eq!(seen.len(), of.len(), "{what}");
}

async fn check_usage(w: &World, days: u32, ran: &[&Raw]) {
    let zone = w.db.customer_now(w.who.user).await.zone;
    for by in [GroupBy::Day, GroupBy::Model, GroupBy::Key] {
        let report = w.read(move |c, who| blance_views::usage(c, who, Period::Last(days), by, None, None)).await;
        for group in &report.groups {
            let is_in = |r: &&&Raw| match by {
                GroupBy::Day => date(&zone, Ms::new(r.at)) == group.id,
                GroupBy::Model => r.model == group.id,
                GroupBy::Key => r.key == group.id,
            };
            let cost: i64 = ran.iter().filter(is_in).map(|r| r.cost).sum();
            assert_eq!(group.usage.cost_idr_micro.get(), cost, "{days} {by:?} {}", group.id);
        }
        assert_eq!(report.total.cost_idr_micro.get(), ran.iter().map(|r| r.cost).sum::<i64>());
    }
}

/// The balance after every day is all credit less all cost until then.
async fn check_statement(w: &World, calendar: Calendar, rows: &[Raw]) {
    let ledger: Vec<(i64, i64)> = w
        .read(|c, who| {
            let mut statement = c.prepare("SELECT at, amount FROM ledger WHERE user_id = ?1")?;
            let rows = statement.query_map([who.user], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await;
    let balance_at = |end: i64| {
        ledger.iter().filter(|l| l.0 < end).map(|l| l.1).sum::<i64>()
            - rows.iter().filter(|r| r.at < end).map(|r| r.cost).sum::<i64>()
    };
    for days in [1, 7, 30] {
        let statement = w.read(move |c, who| blance_views::statement(c, who, Period::Last(days))).await;
        assert_eq!(statement.opening_idr_micro.get(), balance_at(statement.span.from.get()), "{days}");
        assert_eq!(statement.closing_idr_micro.get(), balance_at(i64::MAX), "{days}");
        let mut last = None;
        for line in statement.lines.iter().rev() {
            let day = calendar.day(line.at.get());
            if last != Some(day) {
                let balance = balance_at(calendar.start(day + 1));
                assert_eq!(line.balance_idr_micro.get(), balance, "{days} {}", line.date);
            }
            last = Some(day);
            assert!(!line.balance_idr_micro.is_negative());
        }
    }
}

async fn check_floors(w: &World, calendar: Calendar, rows: &[Raw]) {
    let floor = w.read(blance_views::floor).await;
    assert_eq!(floor.difference(), RP(0));
    for one in &floor.days {
        let day = calendar.day(one.starts_at.get());
        let cost: i64 = rows.iter().filter(|r| calendar.day(r.at) == day).map(|r| r.cost).sum();
        assert_eq!(one.spent.iter().map(|s| s.amount_idr_micro.get()).sum::<i64>(), cost, "{}", one.date);
    }
    for id in [w.keys[0].id, w.keys[2].id] {
        let ask = move |c: &Conn, who: &Customer| {
            Ok((blance_views::key_floor(c, who, id)?, blance_views::key(c, who, id, 7)?.row.key))
        };
        let (floor, key) = w.read(ask).await;
        assert_eq!(floor.difference(), RP(0));
        let since = key.period_started_at.get();
        let cost: i64 = rows.iter().filter(|r| r.key == id.to_string() && r.at >= since).map(|r| r.cost).sum();
        assert_eq!(key.spent_idr_micro.get(), cost);
    }
}

#[tokio::test]
async fn nothing_of_another_customer_can_be_reached_by_id_or_cursor() {
    let w = world("Asia/Jakarta", 5).await;
    let theirs = w.other_key.id;
    let (who, other) = (w.who.customer.clone(), w.other.user);
    let request =
        w.db.one::<String>(format!("SELECT public_id FROM requests WHERE user_id = {} LIMIT 1", other.0)).await;
    let refused =
        w.db.one::<String>(format!("SELECT last_request FROM refusals WHERE user_id = {} LIMIT 1", other.0)).await;
    let order = w.db.order(&w.other).await;
    w.db.read(move |c| {
        let gone = |found: bool| assert!(!found);
        gone(blance_views::key(c, &who, theirs, 7).is_ok());
        gone(blance_views::key_floor(c, &who, theirs).is_ok());
        gone(blance_views::request(c, &who, request.parse().unwrap()).is_ok());
        gone(blance_views::receipt(c, &who, request.parse().unwrap()).is_ok());
        gone(blance_views::request(c, &who, refused.parse().unwrap()).is_ok());
        gone(blance_views::payment(c, &who, order).is_ok());
        for text in [request.clone(), refused.clone(), order.to_string(), theirs.to_string(), "budi".to_owned()] {
            assert!(blance_views::find(c, &who, &text)?.is_empty(), "{text}");
        }
        let filter = RequestFilter { key: Some(theirs), period: Period::All, ..RequestFilter::default() };
        let page = blance_views::requests(c, &who, &filter, None, 200)?;
        assert_eq!((page.totals.sent(), page.groups.len(), page.causes.len(), page.running.len()), (0, 0, 0, 0));
        let usage = blance_views::usage(c, &who, Period::All, GroupBy::Key, Some(theirs), None)?;
        assert!(usage.groups.is_empty());
        // Places that somebody made up, in every list.
        let now = c.now().get();
        for at in [0, 1, now, now + DAY, (1 << 53) - 1] {
            for tie in [request.as_str(), "zzz", "!", "req_'--", "ref_%", "INV-1' OR 1=1--"] {
                let Some(cursor) = Cursor::parse(&format!("{at}~{tie}")) else { continue };
                for state in [None, Some(StateFilter::Ok), Some(StateFilter::Running), Some(StateFilter::Refused)] {
                    for model in [None, Some("a-model".to_owned())] {
                        let filter = RequestFilter { state, model, period: Period::All, ..RequestFilter::default() };
                        let page = blance_views::requests(c, &who, &filter, Some(&cursor), 200)?;
                        for entry in page.groups.iter().flat_map(|g| &g.rows) {
                            let id = match entry {
                                Entry::Request(line) => line.request.key_id,
                                Entry::Refused(group) => group.key_id.unwrap(),
                            };
                            assert_ne!(id, theirs);
                        }
                    }
                }
                assert!(blance_views::payments(c, &who, Some(&cursor), 200)?.rows.is_empty());
            }
        }
        Ok(())
    })
    .await;
}

#[test]
fn every_day_of_every_zone_that_can_be_chosen_is_a_day() {
    let start = Ms::parse("2026-01-01T12:00:00Z").unwrap();
    let mut wrong = Vec::new();
    for name in Zone::choices() {
        let zone = Zone::parse(&name).unwrap();
        let mut at = zone.day_start(start);
        for _ in 0..400 {
            let next = zone.day_start_plus(at, 1);
            let hours = (next.get() - at.get()) / HOUR;
            let text = date(&zone, at);
            let ok = (22..=26).contains(&hours)
                && at.get() % HOUR == 0
                && day(&zone, &text) == Some(at)
                && date(&zone, Ms::new(next.get() - 1)) == text
                && date(&zone, next) > text;
            if !ok {
                wrong.push(format!("{name} {text}: {hours} hours, read back as {:?}", day(&zone, &text)));
            }
            at = next;
        }
    }
    assert!(wrong.is_empty(), "{} days: {:#?}", wrong.len(), &wrong[..wrong.len().min(8)]);
}

#[tokio::test]
async fn an_import_and_a_gift_stand_on_the_floor() {
    let db = TestDb::new();
    let rina = db.customer("rina").await;
    let user = rina.user;
    for (from, amount) in [(CreditFrom::Import { old_id: 9 }, 70_000), (CreditFrom::Welcome, 5_000)] {
        db.write(move |tx| {
            ledger::credit(tx, &Credit { user, from, amount: RP(amount), actor: "system".to_owned() })
                .map_err(|error| StoreError::Unreadable(error.to_string()))
        })
        .await;
    }
    let provider = db.provider_with("Anthropic", |_| ()).await;
    let model = db.model("m", provider).await;
    let old = db.key_with(&rina, |new| (new.spent, new.cap) = (RP(30_000), RP(50_000))).await;
    db.request(&old, &model, 12_000).await;
    let who = rina.customer.clone();
    let (floor, key) =
        db.read(move |c| Ok((blance_views::floor(c, &who)?, blance_views::key_floor(c, &who, old.id)?))).await;
    assert_eq!((floor.difference(), key.difference()), (RP(0), RP(0)));
    assert_eq!((floor.free_idr_micro, key.free_idr_micro, key.before_idr_micro), (RP(63_000), RP(8_000), RP(30_000)));
}
