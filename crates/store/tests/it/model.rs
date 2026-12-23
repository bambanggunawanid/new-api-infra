//! The ledger against a simple model of itself (10-money.md 3.2 to 3.5).
//!
//! The model keeps no running sums. It has a list of credits and a list of requests, and works out every balance, hold and
//! spending from them, in the words of the contract. After every random step the answer must be the same, the database
//! must show the same numbers, and every invariant must hold.
//!
//! A short run is part of the normal suite. The long one has 100 000 steps:
//! `cargo nextest run --release -p blance-store --run-ignored only model_long`

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use blance_common::{KeyId, Ms, OrderId, PriceId, ProviderId, RequestId, UserId, random_base62, wib};
use blance_money::{Ask, Micros, Usage};
use blance_shapes::{CapPeriod, Code, KeyState};
use blance_store::ledger::{
    self, Admission, Bill, Credit, CreditFrom, Debit, DebitFor, Ending, KeyMoney, LedgerError, Outcome, Refusal,
    Reserve, Resized, Settle, Settled,
};
use blance_store::{StoreError, Tx, purge};
use proptest::collection::vec;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};

use crate::common::*;

/// One rupiah in micro-rupiah.
const ONE: i64 = 1_000_000;
const USERS: usize = 2;
/// The first three belong to the first customer, the last one to the second.
const KEYS: usize = 4;

#[derive(Clone, Debug)]
pub enum Step {
    /// `input` in rupiah; the output costs Rp 1 a token.
    Reserve {
        key: usize,
        takes_gift: bool,
        input: i64,
        asked: u64,
        thinking: bool,
    },
    /// The new hold in percent of the old one.
    Resize {
        which: usize,
        percent: i64,
    },
    /// What was used in percent of the hold, and whether the answer ended at its limit.
    Settle {
        which: usize,
        percent: i64,
        near: Near,
        ending: Ending,
        bill: Bill,
        at_limit: bool,
        second_provider: bool,
    },
    /// Once more for a request that was already closed.
    SettleAgain {
        which: usize,
    },
    Credit {
        user: usize,
        micros: i64,
        from: Source,
    },
    Debit {
        user: usize,
        micros: i64,
        near: Near,
    },
    /// So many percent of what is left of a payment go back.
    TakeBack {
        which: usize,
        percent: i64,
    },
    SetCap {
        key: usize,
        micros: i64,
        near: Near,
        period: CapPeriod,
    },
    Pause {
        key: usize,
        is_paused: bool,
    },
    /// The tool whose answer ended last asks for a long one.
    AskAgain {
        asked: u64,
    },
    /// The next day, week or month of a key begins while one of its requests runs, and another one follows.
    NextPeriod {
        which: usize,
        asked: u64,
    },
    /// Seconds, also backwards.
    Clock {
        seconds: i64,
    },
    /// The server is killed, and the next one releases what it held.
    Crash,
    /// Another server takes this one for dead while it is alive.
    TakenForDead,
    Purge,
}

/// Mistakes live where something just fits or just does not.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Near {
    /// The random number as it is.
    Not,
    /// All that is possible.
    Exactly,
    /// One more than that: a micro-rupiah, or a rupiah for tokens.
    OneMore,
}

impl Near {
    fn or(self, most: i64, one: i64, random: i64) -> i64 {
        match self {
            Self::Not => random,
            Self::Exactly => most.max(1),
            Self::OneMore => most.max(0) + one,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Source {
    Payment,
    Operator,
    Gift,
}

pub fn step() -> impl Strategy<Value = Step> {
    use Step as S;
    let ending = prop_oneof![
        6 => Just(Ending::Ok),
        1 => Just(Ending::Cut),
        1 => Just(Ending::Left),
        1 => Just(Ending::Stopped),
        1 => Just(Ending::Failed),
    ];
    let bill = prop_oneof![8 => Just(Bill::Customer), 1 => Just(Bill::Nobody), 1 => Just(Bill::Us)];
    let period =
        prop_oneof![Just(CapPeriod::Total), Just(CapPeriod::Day), Just(CapPeriod::Week), Just(CapPeriod::Month)];
    let asked = prop_oneof![Just(0u64), Just(200), Just(4_096), Just(8_192), Just(32_000), 1u64..40_000];
    let percent = prop_oneof![3 => 0i64..=100, 1 => 100i64..180];
    let near = || prop_oneof![3 => Just(Near::Not), 1 => Just(Near::Exactly), 1 => Just(Near::OneMore)];
    let source = prop_oneof![1 => Just(Source::Payment), 1 => Just(Source::Operator), 3 => Just(Source::Gift)];
    // Often a whole number of rupiah, sometimes one that ends in fractions.
    let money = |most: i64| prop_oneof![(1..most).prop_map(|n| n * ONE), 1..most * ONE];
    let seconds = prop_oneof![
        8 => 0i64..200,
        5 => 3_600i64..90_000,
        3 => -4_000i64..0,
        1 => -90_000i64..0,
        // The clock was days or months ahead.
        1 => -10_000_000i64..-86_400,
        // Far enough that most runs pass the 400 days after which requests are purged.
        2 => 500_000i64..25_000_000,
    ];
    prop_oneof![
        30 => (0..KEYS, prop::bool::weighted(0.2), 0i64..3_000, asked, prop::bool::weighted(0.1))
            .prop_map(|(key, takes_gift, input, asked, thinking)| S::Reserve { key, takes_gift, input, asked, thinking }),
        10 => (any::<usize>(), 0i64..220).prop_map(|(which, percent)| S::Resize { which, percent }),
        24 => (any::<usize>(), percent, near(), ending, bill, any::<bool>(), prop::bool::weighted(0.2)).prop_map(
            |(which, percent, near, ending, bill, at_limit, second_provider)| {
                S::Settle { which, percent, near, ending, bill, at_limit, second_provider }
            }
        ),
        4 => any::<usize>().prop_map(|which| S::SettleAgain { which }),
        9 => (0..USERS, money(40_000), source).prop_map(|(user, micros, from)| {
            // Half of the gifts have the usual amount, so that the same one also comes twice.
            let micros = if from == Source::Gift && micros % 2 == 0 { 10_000 * ONE } else { micros };
            // The second customer mostly pays, so that sometimes a payment goes back and only the gift is left.
            let is_payment = from == Source::Operator && user == 1 && micros / ONE % 16 != 0;
            let from = if is_payment { Source::Payment } else { from };
            S::Credit { user, micros, from }
        }),
        4 => (0..USERS, money(40_000), near()).prop_map(|(user, micros, near)| S::Debit { user, micros, near }),
        5 => (any::<usize>(), prop_oneof![1 => 1i64..=100, 2 => Just(100)])
            .prop_map(|(which, percent)| S::TakeBack { which, percent }),
        7 => (0..KEYS, money(60_000), near(), period)
            .prop_map(|(key, micros, near, period)| S::SetCap { key, micros, near, period }),
        7 => (8_000u64..128_000).prop_map(|asked| S::AskAgain { asked }),
        4 => (any::<usize>(), 1u64..9_000).prop_map(|(which, asked)| S::NextPeriod { which, asked }),
        2 => (0..KEYS, prop::bool::weighted(0.2)).prop_map(|(key, is_paused)| S::Pause { key, is_paused }),
        9 => seconds.prop_map(|seconds| S::Clock { seconds }),
        1 => Just(S::Crash),
        2 => Just(S::TakenForDead),
        2 => Just(S::Purge),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum State {
    Running {
        hold: i64,
    },
    /// Its server was taken for dead.
    Lost,
    Settled,
}

#[derive(Clone, Debug)]
struct Request {
    id: RequestId,
    key: usize,
    started: Ms,
    state: State,
    asked: u64,
    limit: u64,
    hold_last: i64,
    cost: i64,
    absorbed: i64,
    /// When it ended, and whether at a limit that was lowered because money was short.
    ended: Option<(Ms, bool)>,
    /// Only the hourly totals are left.
    is_purged: bool,
}

#[derive(Debug)]
struct Key {
    user: usize,
    made: Ms,
    cap: i64,
    period: CapPeriod,
    since: Ms,
    is_paused: bool,
    /// Refused for the cap, and nothing accepted since.
    is_stopped: bool,
    last_used: Option<Ms>,
}

#[derive(Debug)]
struct Model {
    keys: Vec<Key>,
    requests: Vec<Request>,
    /// Customer, amount (below zero when it was taken), source.
    credits: Vec<(usize, i64, Source)>,
    /// Customer, and what is left of the payment.
    payments: Vec<(usize, OrderId, i64)>,
    is_strict: [bool; USERS],
    /// Requests from before this time are only kept as hourly totals.
    details_from: Ms,
}

/// What a request is told.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Verdict {
    Yes { hold: i64, limit: u64 },
    No { code: Code, cut_at: Option<u64> },
}

/// What everybody can see of a key.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Seen {
    spent: i64,
    held: i64,
    left: i64,
    spent_ever: i64,
    since: Ms,
    state: KeyState,
}

impl Model {
    fn user_of(&self, request: &Request) -> usize {
        self.keys[request.key].user
    }

    fn balance(&self, user: usize) -> i64 {
        let credit: i64 = self.credits.iter().filter(|c| c.0 == user).map(|c| c.1).sum();
        credit - self.requests.iter().filter(|r| self.user_of(r) == user).map(|r| r.cost).sum::<i64>()
    }

    fn held(&self, of: impl Fn(&Request) -> bool) -> i64 {
        let hold = |r: &Request| if let State::Running { hold } = r.state { hold } else { 0 };
        self.requests.iter().filter(|r| of(r)).map(hold).sum()
    }

    /// Something else than the welcome gift has come in, and it was not a payment that went back. What an operator took
    /// does not count.
    fn has_paid(&self, user: usize) -> bool {
        self.credits.iter().any(|c| c.0 == user && c.1 > 0 && c.2 == Source::Operator)
            || self.payments.iter().any(|p| p.0 == user && p.2 > 0)
    }

    fn free(&self, user: usize) -> i64 {
        self.balance(user) - self.held(|r| self.user_of(r) == user)
    }

    /// The sum of what the requests of a key cost that belong to its period.
    fn spent(&self, key: usize) -> i64 {
        self.spent_in(key, self.keys[key].period, self.keys[key].since)
    }

    fn spent_in(&self, key: usize, period: CapPeriod, since: Ms) -> i64 {
        let is_in = |r: &&Request| r.key == key && belongs(r.started, period, since);
        self.requests.iter().filter(is_in).map(|r| r.cost).sum()
    }

    fn is_in_period(&self, request: &Request) -> bool {
        let key = &self.keys[request.key];
        belongs(request.started, key.period, key.since)
    }

    fn under_cap(&self, key: usize) -> i64 {
        self.keys[key].cap - self.spent(key)
    }

    /// For a key time never runs backwards, by at most one day: a time further ahead than that was a wrong clock.
    fn moment(&self, key: usize, now: Ms) -> Ms {
        self.moment_in(key, self.keys[key].period, now)
    }

    fn moment_in(&self, key: usize, period: CapPeriod, now: Ms) -> Ms {
        let made = self.made(key, period, now);
        let key = &self.keys[key];
        let newest = key.since.max(key.last_used.unwrap_or(key.since));
        if newest > now.plus(DAY) {
            reached("the clock was wrong");
            now.max(made)
        } else {
            now.max(made).max(newest)
        }
    }

    /// When the key was made. That is not believed either when it is more than a day ahead, except for the period
    /// `total`, which begins with the key whatever the clock said then.
    fn made(&self, key: usize, period: CapPeriod, now: Ms) -> Ms {
        let made = self.keys[key].made;
        if made > now.plus(DAY) && period != CapPeriod::Total { Ms::new(0) } else { made }
    }

    /// Where the window begins that contains a moment: 00:00 in Jakarta, Monday, the 1st.
    fn window(&self, key: usize, period: CapPeriod, now: Ms) -> Ms {
        let (at, made) = (self.moment_in(key, period, now), self.made(key, period, now));
        match period {
            CapPeriod::Total => made,
            CapPeriod::Day => wib::day_start(at).max(made),
            CapPeriod::Week => wib::week_start(at).max(made),
            CapPeriod::Month => wib::month_start(at).max(made),
        }
    }

    /// Whether the window that contains now is another one than that of the key: strictly later, never "different",
    /// except when the one of the key has not even begun.
    fn is_new(&self, key: usize, now: Ms) -> bool {
        let since = self.keys[key].since;
        self.window(key, self.keys[key].period, now) > since || since > self.moment(key, now)
    }

    fn begin_period(&mut self, key: usize, now: Ms) {
        if self.is_new(key, now) {
            reached("period began");
            let start = self.window(key, self.keys[key].period, now);
            (self.keys[key].since, self.keys[key].is_stopped) = (start, false);
        }
    }

    /// `max(0, min(balance − held, cap − spent − held))`, and nothing for a request of another period.
    fn room(&self, request: &Request) -> i64 {
        if !self.is_in_period(request) {
            return 0;
        }
        let under_cap = self.under_cap(request.key) - self.held(|r| r.key == request.key);
        self.free(self.user_of(request)).min(under_cap).max(0)
    }

    fn reserve(&mut self, key: usize, takes_gift: bool, ask: &Ask, now: Ms) -> Verdict {
        let user = self.keys[key].user;
        let balance = self.balance(user);
        if self.keys[key].is_paused {
            return Verdict::No { code: Code::KeyPaused, cut_at: None };
        }
        if balance > 0 && !takes_gift && !self.has_paid(user) {
            return Verdict::No { code: Code::ModelNotAllowed, cut_at: None };
        }
        self.begin_period(key, now);
        let under_cap = self.under_cap(key);
        let held = self.held(|r| r.key == key);
        let (key_left, balance_left) = (under_cap - held, self.free(user));
        let left = balance_left.min(key_left);
        let smaller_of = |key: i64, balance: i64| if key < balance { Code::KeyCap } else { Code::BalanceExhausted };
        let (input, price) = (ask.input.get(), ask.output_rate);
        let (asked, floor) = (i64::try_from(ask.asked).unwrap(), i64::try_from(ask.floor).unwrap());
        let least = input + floor * price;
        let refusal = if left < least {
            let alone = balance.min(under_cap);
            Some((if alone >= least { Code::CreditReserved } else { smaller_of(under_cap, balance) }, None))
        } else {
            None
        };
        let enough = (left - input) / price;
        let limit = asked.min((enough / 3).max(enough.min(8_192)).max(floor));
        let is_lowered = refusal.is_none() && limit < asked;
        let cut_before = is_lowered.then(|| self.cut_before(key, now)).flatten();
        // Here it counts what is left beside everything that runs.
        let refusal = refusal.or_else(|| cut_before.map(|n| (smaller_of(key_left, balance_left), Some(n))));
        if let Some((code, cut_at)) = refusal {
            let used_up = (self.keys[key].cap - under_cap + held) * 100 >= self.keys[key].cap * 80;
            reached(if used_up { "refused near the cap" } else { "refused far from the cap" });
            self.keys[key].is_stopped |= code == Code::KeyCap && used_up;
            return Verdict::No { code, cut_at };
        }
        (self.keys[key].last_used, self.keys[key].is_stopped) = (Some(self.moment(key, now)), false);
        Verdict::Yes { hold: input + limit * price, limit: u64::try_from(limit).unwrap() }
    }

    /// Never twice in a row: the limit of the key's newest finished request, when it was cut there less than 120 s ago.
    fn cut_before(&self, key: usize, now: Ms) -> Option<u64> {
        let finished = self.requests.iter().filter(|r| r.key == key && !r.is_purged);
        let newest =
            finished.filter_map(|r| Some((r.ended?, r.id.0, r.limit))).max_by_key(|((at, _), id, _)| (*at, *id));
        let ((ended, was_cut), _, limit) = newest?;
        (was_cut && now.get().abs_diff(ended.get()) < 120_000).then_some(limit)
    }

    /// Charges what fits into the hold, and more while key and balance have room. The rest is our loss.
    fn settle(&mut self, at: usize, used: i64, s: &Settle, now: Ms) -> (Outcome, i64, i64) {
        let request = &self.requests[at];
        let (outcome, hold) = match request.state {
            State::Running { hold } => (Outcome::Closed, hold),
            State::Lost => (Outcome::Late, 0),
            State::Settled => return (Outcome::Nothing, request.cost, request.absorbed),
        };
        let used = if s.ending == Ending::Failed || s.bill == Bill::Nobody { 0 } else { used };
        let cost = if s.bill == Bill::Us { 0 } else { used.min(hold + self.room(request)) };
        let user = self.user_of(request);
        self.is_strict[user] |= used > cost;
        let request = &mut self.requests[at];
        let was_cut = request.limit < request.asked && s.stop_reason.as_deref() == Some("max_tokens");
        (request.state, request.cost, request.absorbed) = (State::Settled, cost, used - cost);
        request.hold_last = request.hold_last.max(cost);
        request.ended = Some((now.max(request.started), was_cut));
        (outcome, cost, used - cost)
    }

    fn resize(&mut self, at: usize, amount: i64) -> Resized {
        let request = &self.requests[at];
        let State::Running { hold } = request.state else { return Resized::Gone };
        let difference = (hold - amount).abs();
        if difference <= 50 * ONE || difference * 5 <= hold {
            return Resized::Kept { hold: Micros::new(hold) };
        }
        let room = self.room(request);
        if amount - hold > room {
            return Resized::NoRoom { hold: Micros::new(hold), room: Micros::new(room) };
        }
        (self.requests[at].state, self.requests[at].hold_last) = (State::Running { hold: amount }, amount);
        Resized::Done { hold: Micros::new(amount) }
    }

    /// Everything that runs is released, free for the customer.
    fn lose_all(&mut self, now: Ms) {
        for request in self.requests.iter_mut().filter(|r| matches!(r.state, State::Running { .. })) {
            (request.state, request.ended) = (State::Lost, Some((now.max(request.started), false)));
        }
    }

    fn purge(&mut self, now: Ms) {
        let before = now.minus(DAY * 400);
        let before = self.details_from.max(Ms::new(before.get() - before.get() % 3_600_000));
        self.details_from = before;
        for request in &mut self.requests {
            request.is_purged |= request.started < before && !matches!(request.state, State::Running { .. });
        }
        let since = now.minus(DAY * 30);
        for user in 0..USERS {
            let is_recent = |r: &Request| Ms::new(r.started.get() - r.started.get() % 3_600_000) >= since;
            let cost_us = |r: &Request| self.user_of(r) == user && r.absorbed > 0 && is_recent(r);
            self.is_strict[user] &= self.requests.iter().any(cost_us);
        }
    }

    /// What the pages show now. A period that is over is over here too, before the next request says so.
    fn seen(&self, key: usize, now: Ms) -> Seen {
        let (is_new, period) = (self.is_new(key, now), self.keys[key].period);
        let since = if is_new { self.window(key, period, now) } else { self.keys[key].since };
        let (spent, held) = (self.spent_in(key, period, since), self.held(|r| r.key == key));
        let spent_ever = self.requests.iter().filter(|r| r.key == key).map(|r| r.cost).sum();
        let key = &self.keys[key];
        let state = if key.is_paused {
            KeyState::Paused
        } else if key.cap - spent < ONE || (key.is_stopped && !is_new) {
            KeyState::AtCap
        } else if spent * 100 >= key.cap * 80 {
            KeyState::NearCap
        } else if key.last_used.is_none() {
            KeyState::Unused
        } else {
            KeyState::Working
        };
        Seen { spent, held, left: (key.cap - spent - held).max(0), spent_ever, since, state }
    }

    fn pick(&self, which: usize, of: impl Fn(&Request) -> bool) -> Option<usize> {
        let fitting: Vec<usize> = (0..self.requests.len()).filter(|at| of(&self.requests[*at])).collect();
        (!fitting.is_empty()).then(|| fitting[which % fitting.len()])
    }
}

/// Whether a request that was reserved then lies in the period that began at `since`.
fn belongs(started: Ms, period: CapPeriod, since: Ms) -> bool {
    let end = match period {
        CapPeriod::Total => return true,
        CapPeriod::Day => wib::next_day(since),
        CapPeriod::Week => wib::next_week(since),
        CapPeriod::Month => wib::next_month(since),
    };
    since <= started && started < end
}

/// A database, a second server on the same file, and the model that says what both must show.
struct Run {
    db: Db,
    other: Db,
    model: Model,
}

type Checked = Result<(), TestCaseError>;

thread_local! {
    /// What the random steps have reached so far. A run that never gets anywhere proves nothing.
    static REACHED: RefCell<BTreeMap<String, u32>> = const { RefCell::new(BTreeMap::new()) };
}

fn reached(what: impl Into<String>) {
    REACHED.with_borrow_mut(|reached| *reached.entry(what.into()).or_default() += 1);
}

/// Everything a long run must have reached.
const ALL: [&str; 33] = [
    "accepted",
    "accepted, lowered",
    "key_paused",
    "api_key_spend_limit_exceeded",
    "credit_balance_exhausted",
    "credit_reserved",
    "cut twice",
    "model_not_allowed",
    "period began",
    "the clock was wrong",
    "refused near the cap",
    "refused far from the cap",
    "payment taken back",
    "payment taken back: only the gift is left",
    "payment taken back: not free",
    "resize: done",
    "resize: gone",
    "resize: kept",
    "resize: no room",
    "settle: in full",
    "settle: hold raised",
    "settle: partly absorbed",
    "resize: hold of an earlier period",
    "settle: hold of an earlier period",
    "settle: late",
    "settle: late, no room",
    "settle: nothing",
    "gift twice",
    "gift in conflict",
    "debit",
    "debit: not free",
    "crash with holds",
    "purged",
];

impl Run {
    async fn new() -> Self {
        let db = Db::empty();
        db.write(|tx| {
            shop(tx)?;
            // The model that takes the gift costs the same per token as the other one.
            tx.execute_batch(
                "INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                 SELECT 40, 4, 1, input, output, write_5m, write_1h, read, 0, 'test' FROM prices WHERE id = 1",
            )?;
            for (user, period) in [(1, CapPeriod::Day), (1, CapPeriod::Month), (2, CapPeriod::Week)] {
                key(tx, UserId(user), RP(20_000), period)?;
            }
            Ok(())
        })
        .await;
        let now = db.store.now();
        let made = |user, cap, period| Key {
            user,
            made: now,
            cap: cap * ONE,
            period,
            since: now,
            is_paused: false,
            is_stopped: false,
            last_used: None,
        };
        let keys = vec![
            made(0, 50_000, CapPeriod::Total),
            made(0, 20_000, CapPeriod::Day),
            made(0, 20_000, CapPeriod::Month),
            made(1, 20_000, CapPeriod::Week),
        ];
        let credits = vec![(0, 100_000 * ONE, Source::Operator)];
        let model = Model {
            keys,
            requests: Vec::new(),
            credits,
            payments: Vec::new(),
            is_strict: [false; USERS],
            details_from: Ms::new(0),
        };
        Self { other: db.second(), db, model }
    }

    fn now(&self) -> Ms {
        self.db.store.now()
    }

    /// One step in both, and the same answer from both.
    async fn step(&mut self, step: Step) -> Checked {
        match step {
            Step::Reserve { key, takes_gift, input, asked, thinking } => {
                let floor = asked.min(if thinking { 10_000 + 4_096 } else { 4_096 });
                self.reserve(key, takes_gift, Ask { input: RP(input), output_rate: RATE, asked, floor }).await
            }
            Step::Resize { which, percent } => {
                match self.model.pick(which, |r| r.state != State::Settled && !r.is_purged) {
                    Some(at) => self.resize(at, percent).await,
                    None => Ok(()),
                }
            }
            Step::Settle { which, percent, near, ending, bill, at_limit, second_provider } => {
                let Some(at) = self.model.pick(which, |r| r.state != State::Settled && !r.is_purged) else {
                    return Ok(());
                };
                let hold = match self.model.requests[at].state {
                    State::Running { hold } => hold,
                    State::Lost | State::Settled => self.model.requests[at].hold_last,
                };
                let settle = Settle {
                    bill,
                    provider: second_provider.then_some(ProviderId(2)),
                    stop_reason: Some(if at_limit { "max_tokens" } else { "end_turn" }.to_owned()),
                    ..Settle::new(self.model.requests[at].id, ending)
                };
                // The most that can be charged: the hold and the room that is left beside it.
                let running = if self.model.requests[at].state == State::Lost { 0 } else { hold };
                let most = (running + self.model.room(&self.model.requests[at])) / ONE;
                self.settle(at, near.or(most, 1, hold / ONE * percent / 100).min(900_000), settle).await
            }
            Step::SettleAgain { which } => {
                match self.model.pick(which, |r| r.state == State::Settled && !r.is_purged) {
                    Some(at) => self.settle(at, 777, Settle::new(self.model.requests[at].id, Ending::Ok)).await,
                    None => Ok(()),
                }
            }
            Step::Credit { user, micros, from } => self.credit(user, micros, from).await,
            Step::Debit { user, micros, near } => self.debit(user, near.or(self.model.free(user), 1, micros)).await,
            Step::TakeBack { which, percent } => self.take_back(which, percent).await,
            Step::SetCap { key, micros, near, period } => {
                // Just enough for what was spent, or for one rupiah more than that.
                self.set_cap(key, near.or(self.model.spent(key), ONE, micros), period).await
            }
            Step::AskAgain { asked } => {
                let newest = self.model.requests.iter().filter_map(|r| Some((r.ended?.0, r.id.0, r.key))).max();
                let Some((_, _, key)) = newest else { return Ok(()) };
                self.reserve(key, false, Ask { input: RP(9), output_rate: RATE, asked, floor: asked.min(4_096) }).await
            }
            Step::NextPeriod { which, asked } => {
                let Some(at) = self.model.pick(which, |r| matches!(r.state, State::Running { .. })) else {
                    return Ok(());
                };
                let key = self.model.requests[at].key;
                let moment = self.model.moment(key, self.now());
                self.db.clock.set(match self.model.keys[key].period {
                    CapPeriod::Total | CapPeriod::Day => wib::next_day(moment),
                    CapPeriod::Week => wib::next_week(moment),
                    CapPeriod::Month => wib::next_month(moment),
                });
                self.reserve(key, false, Ask { input: RP(1), output_rate: RATE, asked, floor: asked.min(4_096) }).await
            }
            Step::Pause { key, is_paused } => {
                self.model.keys[key].is_paused = is_paused;
                let state = if is_paused { "paused" } else { "active" };
                self.db
                    .write(move |tx| Ok(tx.execute("UPDATE api_keys SET state = ?2 WHERE id = ?1", (id(key), state))?))
                    .await;
                Ok(())
            }
            Step::Clock { seconds } => {
                let by = Duration::from_secs(seconds.unsigned_abs());
                self.db.clock.set(if seconds < 0 { self.now().minus(by) } else { self.now().plus(by) });
                Ok(())
            }
            Step::Crash => {
                // Whatever the server had in memory is gone. The next one finds its holds without a lease.
                let next = self.other.second();
                let dead = std::mem::replace(&mut self.db, std::mem::replace(&mut self.other, next));
                self.release(dead.store.instance().to_owned()).await
            }
            Step::TakenForDead => self.release(self.db.store.instance().to_owned()).await,
            Step::Purge => {
                self.model.purge(self.now());
                let purged = purge::run(&self.db.store).await.map_err(|e| TestCaseError::fail(e.to_string()))?;
                if purged.iter().any(|(name, _)| *name == "requests") {
                    reached("purged");
                }
                Ok(())
            }
        }
    }

    async fn reserve(&mut self, key: usize, takes_gift: bool, ask: Ask) -> Checked {
        let (now, balance) = (self.now(), self.model.free(self.model.keys[key].user));
        let expected = self.model.reserve(key, takes_gift, &ask, now);
        let model = if takes_gift { (FLAT, PriceId(40)) } else { (MODEL, PriceId(1)) };
        let reserve = Reserve { key: id(key), model: model.0, price: model.1, ..want(ask) };
        let (got, request) = match self.db.write(move |tx| ledger::reserve(tx, &reserve)).await {
            Admission::Reserved(r) => {
                prop_assert_eq!((r.key, r.started_at), (id(key), self.model.moment(key, now)));
                prop_assert_eq!((r.asked, r.is_lowered()), (ask.asked, r.limit < ask.asked));
                prop_assert!(r.hold.get() <= balance);
                (Verdict::Yes { hold: r.hold.get(), limit: r.limit }, Some(r))
            }
            Admission::Refused(refusal) => {
                let cut_at = match &refusal {
                    Refusal::Short(short) => {
                        prop_assert!(short.least <= short.most && short.fits <= ask.asked);
                        prop_assert_eq!(short.cut_at.is_some(), short.left >= short.least);
                        short.cut_at
                    }
                    _ => None,
                };
                (Verdict::No { code: refusal.code(), cut_at }, None)
            }
        };
        prop_assert_eq!(got, expected);
        match got {
            Verdict::Yes { limit, .. } => reached(if limit < ask.asked { "accepted, lowered" } else { "accepted" }),
            Verdict::No { cut_at: Some(_), .. } => reached("cut twice"),
            Verdict::No { code, .. } => reached(code.as_str()),
        }
        if let Some(r) = request {
            self.model.requests.push(Request {
                id: r.request,
                key,
                started: r.started_at,
                state: State::Running { hold: r.hold.get() },
                asked: r.asked,
                limit: r.limit,
                hold_last: r.hold.get(),
                cost: 0,
                absorbed: 0,
                ended: None,
                is_purged: false,
            });
        }
        Ok(())
    }

    async fn resize(&mut self, at: usize, percent: i64) -> Checked {
        let request = self.model.requests[at].clone();
        let amount = request.hold_last / 100 * percent;
        let expected = self.model.resize(at, amount);
        let stop = Settle {
            bill: Bill::Us,
            usage: Usage { input: 5, ..Usage::default() },
            error_code: Some("input_larger_than_reserved".to_owned()),
            ..Settle::new(request.id, Ending::Stopped)
        };
        let settle = stop.clone();
        // What does not fit is ended in the same transaction, at our cost.
        let got = self
            .db
            .write(move |tx| {
                let resized = ledger::resize(tx, request.id, Micros::new(amount))?;
                if matches!(resized, Resized::NoRoom { .. }) {
                    ledger::settle(tx, &settle)?;
                }
                Ok(resized)
            })
            .await;
        prop_assert_eq!(got, expected);
        if !self.model.is_in_period(&request) && amount > request.hold_last {
            reached("resize: hold of an earlier period");
        }
        reached(match got {
            Resized::Done { .. } => "resize: done",
            Resized::Kept { .. } => "resize: kept",
            Resized::NoRoom { .. } => "resize: no room",
            Resized::Gone => "resize: gone",
        });
        if matches!(got, Resized::NoRoom { .. }) {
            let now = self.now();
            prop_assert_eq!(self.model.settle(at, 5 * ONE, &stop, now), (Outcome::Closed, 0, 5 * ONE));
        }
        Ok(())
    }

    /// Settles with so many rupiah of use: output up to the limit, the rest input.
    async fn settle(&mut self, at: usize, rupiah: i64, mut settle: Settle) -> Checked {
        let used = u64::try_from(rupiah).unwrap();
        let output = used.min(self.model.requests[at].limit);
        settle.usage = Usage { input: used - output, output, ..Usage::default() };
        let now = self.now();
        let before = self.model.requests[at].clone();
        let expected = self.model.settle(at, rupiah * ONE, &settle, now);
        let got = self.db.settle(settle).await;
        reached(match got.outcome {
            Outcome::Nothing => "settle: nothing",
            Outcome::Late if got.absorbed.is_positive() => "settle: late, no room",
            Outcome::Late => "settle: late",
            Outcome::Closed if !self.model.is_in_period(&before) => "settle: hold of an earlier period",
            Outcome::Closed if got.cost.is_positive() && got.absorbed.is_positive() => "settle: partly absorbed",
            Outcome::Closed if got.cost.get() > before.hold_last => "settle: hold raised",
            Outcome::Closed => "settle: in full",
        });
        prop_assert_eq!((got.outcome, got.cost.get(), got.absorbed.get()), expected);
        let Settled { hold, balance, key_left, .. } = got;
        let key = self.model.requests[at].key;
        prop_assert_eq!(hold.get(), self.model.requests[at].hold_last);
        prop_assert_eq!(balance.get(), self.model.balance(self.model.keys[key].user));
        prop_assert_eq!(key_left.get(), self.model.seen(key, now).left);
        Ok(())
    }

    async fn credit(&mut self, user: usize, micros: i64, from: Source) -> Checked {
        let (owner, amount) = (customer_id(user), Micros::new(micros));
        let order = OrderId::new(self.now());
        let posted = self
            .db
            .store
            .write(move |tx| {
                let from = match from {
                    Source::Operator => CreditFrom::Add { form: random_base62(22), note: note(tx, owner)? },
                    Source::Gift => CreditFrom::Welcome,
                    Source::Payment => {
                        paid_order(tx, order, owner, amount)?;
                        CreditFrom::Topup(order)
                    }
                };
                ledger::credit(tx, &Credit { user: owner, from, amount, actor: "test".to_owned() })
            })
            .await;
        let gift = self.model.credits.iter().find(|c| from == Source::Gift && (c.0, c.2) == (user, from));
        match (gift.copied(), posted) {
            // The welcome gift comes once. With another amount it is a mistake that somebody has to look at.
            (Some((_, before, _)), Ok(posted)) => {
                prop_assert!(before == micros && !posted.is_new);
                reached("gift twice");
            }
            (Some((_, before, _)), Err(LedgerError::Conflict)) => {
                prop_assert!(before != micros);
                reached("gift in conflict");
            }
            (None, Ok(posted)) => {
                prop_assert!(posted.is_new);
                self.model.credits.push((user, micros, from));
                if from == Source::Payment {
                    self.model.payments.push((user, order, micros));
                }
                prop_assert_eq!(posted.balance_after.get(), self.model.balance(user));
            }
            (_, Err(error)) => prop_assert!(false, "{error:?}"),
        }
        Ok(())
    }

    async fn debit(&mut self, user: usize, micros: i64) -> Checked {
        let (owner, amount, free) = (customer_id(user), Micros::new(micros), self.model.free(user));
        let posted = self
            .db
            .store
            .write(move |tx| {
                let why = DebitFor::Take { form: random_base62(22), note: note(tx, owner)? };
                ledger::debit(tx, &Debit { user: owner, why, amount, actor: "test".to_owned() })
            })
            .await;
        match posted {
            Ok(posted) => {
                prop_assert!(micros <= free, "more was taken than was free");
                reached("debit");
                self.model.credits.push((user, -micros, Source::Operator));
                prop_assert_eq!(posted.balance_after.get(), self.model.balance(user));
            }
            Err(LedgerError::NotFree { free: said }) => {
                prop_assert!(micros > free && said.get() == free);
                reached("debit: not free");
            }
            Err(error) => prop_assert!(false, "{error:?}"),
        }
        Ok(())
    }

    /// A payment goes back, whole or in part, as far as it is free.
    async fn take_back(&mut self, which: usize, percent: i64) -> Checked {
        let open: Vec<usize> = (0..self.model.payments.len()).filter(|at| self.model.payments[*at].2 > 0).collect();
        if open.is_empty() {
            return Ok(());
        }
        let at = open[which % open.len()];
        let (user, order, left) = self.model.payments[at];
        let micros = (left / 100 * percent).max(1);
        let micros = if percent == 100 { left } else { micros };
        let (owner, amount, free) = (customer_id(user), Micros::new(micros), self.model.free(user));
        let posted = self
            .db
            .store
            .write(move |tx| {
                let why = DebitFor::Reversal(order);
                let posted = ledger::debit(tx, &Debit { user: owner, why, amount, actor: "test".to_owned() })?;
                let sql = "UPDATE orders SET state = 'reversed', taken_back = taken_back + ?2 WHERE id = ?1";
                tx.execute(sql, (order, amount))?;
                Ok::<_, LedgerError>(posted)
            })
            .await;
        match posted {
            Ok(posted) => {
                prop_assert!(micros <= free && posted.is_new);
                self.model.credits.push((user, -micros, Source::Payment));
                self.model.payments[at].2 -= micros;
                prop_assert_eq!(posted.balance_after.get(), self.model.balance(user));
                reached("payment taken back");
                if !self.model.has_paid(user) && self.model.balance(user) > 0 {
                    reached("payment taken back: only the gift is left");
                }
            }
            Err(LedgerError::NotFree { free: said }) => {
                prop_assert!(micros > free && said.get() == free);
                reached("payment taken back: not free");
            }
            Err(error) => prop_assert!(false, "{error:?}"),
        }
        Ok(())
    }

    async fn set_cap(&mut self, key: usize, micros: i64, period: CapPeriod) -> Checked {
        let now = self.now();
        if self.model.keys[key].period == period {
            self.model.begin_period(key, now);
        } else {
            self.model.keys[key].since = self.model.window(key, period, now);
        }
        let changed = &mut self.model.keys[key];
        (changed.cap, changed.period, changed.is_stopped) = (micros, period, false);
        let got = self.db.write(move |tx| ledger::set_cap(tx, id(key), Micros::new(micros), period, now)).await;
        prop_assert_eq!(seen(&got), self.model.seen(key, now));
        Ok(())
    }

    /// The other server releases what the first one holds.
    async fn release(&mut self, instance: String) -> Checked {
        let running = self.model.requests.iter().filter(|r| matches!(r.state, State::Running { .. })).count();
        self.model.lose_all(self.now());
        // After a crash the survivor is the main server, so ask one that never holds anything.
        let released = self.other.write(move |tx| ledger::release_lost(tx, &instance)).await;
        prop_assert_eq!(released, u64::try_from(running).unwrap());
        if released > 0 {
            reached("crash with holds");
        }
        Ok(())
    }

    /// Both servers show what the model says, and every invariant holds.
    async fn compare(&self, server: &Db) -> Checked {
        let now = self.now();
        let (wallets, keys, violations) = server
            .read(move |c| {
                let wallets =
                    (0..USERS).map(|user| ledger::wallet(c, customer_id(user))).collect::<Result<Vec<_>, _>>()?;
                let keys = (0..KEYS).map(|key| ledger::key_money(c, id(key), now)).collect::<Result<Vec<_>, _>>()?;
                Ok((wallets, keys, ledger::check(c)?))
            })
            .await;
        for (user, wallet) in wallets.iter().enumerate() {
            let model = &self.model;
            let expected = (model.balance(user), model.free(user), model.is_strict[user], model.has_paid(user));
            prop_assert_eq!((wallet.balance.get(), wallet.free.get(), wallet.strict_bound, wallet.paid), expected);
        }
        for (key, money) in keys.iter().enumerate() {
            prop_assert_eq!(seen(money), self.model.seen(key, now), "key {}", key);
        }
        // Here the clock jumps while requests run, so holds look old. Nothing else may be wrong.
        let wrong: Vec<_> = violations.into_iter().filter(|v| v.rule != "INV-8").collect();
        prop_assert!(wrong.is_empty(), "{:#?}", wrong);
        Ok(())
    }

    /// At the end every single request, too.
    async fn compare_requests(&self) -> Checked {
        let rows: Vec<(RequestId, String, i64, i64, i64)> = self
            .db
            .read(|c| {
                let mut statement =
                    c.prepare("SELECT id, state, cost, absorbed, hold_last FROM requests ORDER BY id")?;
                let rows = statement.query_map((), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await;
        let kept: Vec<&Request> = self.model.requests.iter().filter(|r| !r.is_purged).collect();
        prop_assert_eq!(rows.len(), kept.len());
        for (row, request) in rows.iter().zip(kept) {
            prop_assert_eq!(
                (row.0, row.2, row.3, row.4),
                (request.id, request.cost, request.absorbed, request.hold_last)
            );
            let is_right = match request.state {
                State::Running { .. } => row.1 == "running",
                State::Lost => row.1 == "lost",
                State::Settled => row.1 != "running" && row.1 != "lost",
            };
            prop_assert!(is_right, "{:?} is {}", request, row.1);
        }
        Ok(())
    }
}

fn id(key: usize) -> KeyId {
    KeyId(i64::try_from(key).unwrap() + 1)
}

fn customer_id(user: usize) -> UserId {
    UserId(i64::try_from(user).unwrap() + 1)
}

fn seen(money: &KeyMoney) -> Seen {
    Seen {
        spent: money.spent.get(),
        held: money.held.get(),
        left: money.left.get(),
        spent_ever: money.spent_ever.get(),
        since: money.period_start,
        state: money.state,
    }
}

fn paid_order(tx: &Tx, order: OrderId, user: UserId, amount: Micros) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, credited, created_at, updated_at,
                             expires_at)
         VALUES (?1, ?2, 'bank', 'tripay', 'sandbox', 50000, 'credited', ?3, 0, 0, 0)",
        (order, user, amount),
    )?;
    Ok(())
}

/// So many random runs of so many steps each. Returns what they never reached.
fn runs(cases: u32, steps: usize) -> Vec<&'static str> {
    let config = Config { cases, failure_persistence: None, max_shrink_time: 20_000, ..Config::default() };
    let result = TestRunner::new(config).run(&vec(step(), steps), |steps| {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let mut run = Run::new().await;
            run.compare(&run.db).await?;
            for step in steps {
                run.step(step).await?;
                run.compare(&run.db).await?;
            }
            run.compare(&run.other).await?;
            run.compare_requests().await
        })
    });
    if let Err(error) = result {
        panic!("{error}");
    }
    let reached = REACHED.take();
    println!("{reached:#?}");
    ALL.into_iter().filter(|what| !reached.contains_key(*what)).collect()
}

/// Three tests, so that they share the cores.
#[test]
fn model_short_1() {
    runs(8, 100);
}

#[test]
fn model_short_2() {
    runs(8, 100);
}

#[test]
fn model_short_3() {
    runs(4, 200);
}

/// Together these are 100 000 steps. They are several tests so that each ends within a minute and they share the cores.
/// Only an optimised build is fast enough for that.
macro_rules! long {
    ($($name:ident)*) => {$(
        #[test]
        #[ignore = "takes a minute"]
        fn $name() {
            let missed = runs(10, 500);
            assert!(missed.is_empty(), "never reached: {missed:?}");
        }
    )*};
}

long!(
    model_long_01 model_long_02 model_long_03 model_long_04 model_long_05 model_long_06 model_long_07 model_long_08 model_long_09 model_long_10 model_long_11 model_long_12 model_long_13 model_long_14 model_long_15 model_long_16 model_long_17 model_long_18 model_long_19 model_long_20
);
