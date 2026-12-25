//! Passwords on the machine: Argon2id, one at a time, with a short line in front. A flood of sign-ins must never take the
//! processor away from model requests.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher as _, PasswordVerifier as _};
use argon2::{Algorithm, Argon2, Params, Version};
use blance_common::Secret;
use tokio::sync::oneshot;
use unicode_normalization::UnicodeNormalization as _;

const MEMORY_KIB: u32 = 19_456;
const ROUNDS: u32 = 2;
const LANES: u32 = 1;
const PREFIX: &str = "$argon2id$v=19$m=19456,t=2,p=1$";
/// A hash that no password fits, with the usual settings: checked when there is no account, so that the time is the same.
const NOBODY: &str = "$argon2id$v=19$m=19456,t=2,p=1$bm8gc3VjaCBhY2NvdW50$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
/// More than any password that is accepted when it is chosen.
const MOST_BYTES: usize = 1_024;
const PATIENCE: Duration = Duration::from_secs(5);

/// A password as somebody typed it, in the one spelling that counts: "é" is one character, however it was typed.
#[derive(Clone, Debug)]
pub struct Typed(Secret<String>);

impl Typed {
    pub fn new(text: &str) -> Self {
        // A longer text is never right. It keeps enough bytes to be recognised as too long.
        let cut = text.char_indices().find(|(at, _)| *at > MOST_BYTES).map_or(text, |(at, _)| &text[..at]);
        Self(Secret::new(cut.nfc().collect()))
    }

    pub fn expose(&self) -> &str {
        self.0.expose()
    }

    pub(crate) fn is_too_long(&self) -> bool {
        self.expose().len() > MOST_BYTES
    }
}

/// Too many people are signing in at once. 503, try again in a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

/// What a check says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Wrong,
    Right,
    /// Right, but kept in an older way: hash it again.
    RightButOld,
}

/// Who waits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    /// Somebody who is signed in and confirms who they are. Goes before the others.
    Confirming,
    Customers,
    /// Operators have a permit of their own, so a flood of customers never keeps them out.
    Operators,
}

/// The permits.
pub struct Hashing {
    customers: Arc<Gate>,
    operators: Arc<Gate>,
}

impl Hashing {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        Self { customers: Gate::new((cores / 2).max(1), 32, PATIENCE), operators: Gate::new(1, 4, PATIENCE) }
    }

    async fn enter(&self, line: Line) -> Result<Permit, Busy> {
        match line {
            Line::Operators => self.operators.enter(false).await,
            Line::Confirming => self.customers.enter(true).await,
            Line::Customers => self.customers.enter(false).await,
        }
    }

    /// Hashes a new password.
    pub async fn hash(&self, line: Line, password: Typed) -> Result<Secret<String>, Busy> {
        self.run(line, move || hash(password.expose())).await?.ok_or(Busy)
    }

    /// Checks a password. `stored` is `None` when there is no such account: the same work is done.
    pub async fn check(&self, line: Line, stored: Option<Secret<String>>, password: Typed) -> Result<Verdict, Busy> {
        self.run(line, move || match stored {
            Some(stored) if !password.is_too_long() => verify(password.expose(), stored.expose()),
            _ => {
                verify(password.expose(), NOBODY);
                Verdict::Wrong
            }
        })
        .await
    }

    async fn run<T: Send + 'static>(&self, line: Line, work: impl FnOnce() -> T + Send + 'static) -> Result<T, Busy> {
        let permit = self.enter(line).await?;
        let done = tokio::task::spawn_blocking(move || {
            let result = work();
            // Given back only now: whoever asked may be gone already, but the processor was busy until here.
            drop(permit);
            result
        });
        done.await.map_err(|_| Busy)
    }
}

fn argon2() -> Option<Argon2<'static>> {
    let params = Params::new(MEMORY_KIB, ROUNDS, LANES, None).ok()?;
    Some(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn hash(password: &str) -> Option<Secret<String>> {
    argon2()?.hash_password(password.as_bytes()).ok().map(|hash| Secret::new(hash.to_string()))
}

fn verify(password: &str, stored: &str) -> Verdict {
    if stored.starts_with("$2") {
        // bcrypt reads 72 bytes and no more: a longer password would pass with its beginning alone.
        let right = password.len() <= 72 && bcrypt::verify(password, stored).unwrap_or(false);
        return if right { Verdict::RightButOld } else { Verdict::Wrong };
    }
    let (Some(argon2), Ok(parsed)) = (argon2(), PasswordHash::new(stored)) else { return Verdict::Wrong };
    match argon2.verify_password(password.as_bytes(), &parsed) {
        Err(_) => Verdict::Wrong,
        Ok(()) if stored.starts_with(PREFIX) => Verdict::Right,
        Ok(()) => Verdict::RightButOld,
    }
}

/// A small number of permits, and two lines of people who wait for one.
struct Gate {
    lines: Mutex<Lines>,
    most_waiting: usize,
    patience: Duration,
}

struct Lines {
    free: usize,
    first: VecDeque<oneshot::Sender<Permit>>,
    second: VecDeque<oneshot::Sender<Permit>>,
    /// How often the first line went while somebody waited in the second.
    passed_over: u8,
}

impl Lines {
    /// Who is next: the first line, but every third time the second one, so that nobody who confirms again and again keeps
    /// others from signing in.
    fn next(&mut self) -> Option<oneshot::Sender<Permit>> {
        let is_seconds_turn = self.passed_over >= 2 || self.first.is_empty();
        if is_seconds_turn && let Some(next) = self.second.pop_front() {
            self.passed_over = 0;
            return Some(next);
        }
        self.passed_over = if self.second.is_empty() { 0 } else { self.passed_over + 1 };
        self.first.pop_front()
    }
}

/// Leave to use one processor. Handed on when it is dropped.
struct Permit(Arc<Gate>);

impl Gate {
    fn new(permits: usize, most_waiting: usize, patience: Duration) -> Arc<Self> {
        let lines = Lines { free: permits, first: VecDeque::new(), second: VecDeque::new(), passed_over: 0 };
        Arc::new(Self { lines: Mutex::new(lines), most_waiting, patience })
    }

    async fn enter(self: &Arc<Self>, is_first: bool) -> Result<Permit, Busy> {
        let turn = {
            let mut lines = self.lines.lock().unwrap_or_else(PoisonError::into_inner);
            if lines.free > 0 {
                lines.free -= 1;
                return Ok(Permit(self.clone()));
            }
            lines.first.retain(|waiting| !waiting.is_closed());
            lines.second.retain(|waiting| !waiting.is_closed());
            if lines.first.len() + lines.second.len() >= self.most_waiting {
                return Err(Busy);
            }
            let (call, turn) = oneshot::channel();
            if is_first {
                lines.first.push_back(call);
            } else {
                lines.second.push_back(call);
            }
            turn
        };
        // A permit that arrives in the moment of giving up is dropped with the channel, and so handed on.
        tokio::time::timeout(self.patience, turn).await.map_err(|_| Busy)?.map_err(|_| Busy)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        let next = {
            let mut lines = self.0.lines.lock().unwrap_or_else(PoisonError::into_inner);
            let next = lines.next();
            if next.is_none() {
                lines.free += 1;
            }
            next
        };
        // Somebody who has left does not take it: it comes back, is dropped here, and goes to the next one.
        if let Some(next) = next {
            drop(next.send(Self(self.0.clone())));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn right_wrong_and_nobody() {
        let hashing = Hashing::new();
        let stored = hashing.hash(Line::Customers, Typed::new("kopi susu gula aren")).await.unwrap();
        assert!(stored.expose().starts_with(PREFIX));
        let check = |stored: Option<&Secret<String>>, password: &str| {
            hashing.check(Line::Confirming, stored.cloned(), Typed::new(password))
        };
        assert_eq!(check(Some(&stored), "kopi susu gula aren").await, Ok(Verdict::Right));
        assert_eq!(check(Some(&stored), "kopi susu").await, Ok(Verdict::Wrong));
        assert_eq!(check(None, "kopi susu gula aren").await, Ok(Verdict::Wrong));
        assert_eq!(check(Some(&stored), &"a".repeat(1 << 20)).await, Ok(Verdict::Wrong));
        assert_eq!(check(Some(&Secret::new("garbage".to_owned())), "x").await, Ok(Verdict::Wrong));
    }

    #[tokio::test]
    async fn security_6_of_the_operators_one_runs_and_four_wait_whatever_the_customers_do() {
        let hashing = Arc::new(Hashing::new());
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let mut customers = Vec::new();
        for _ in 0..(cores / 2).max(1) {
            customers.push(hashing.enter(Line::Customers).await.unwrap());
        }
        let running = hashing.enter(Line::Operators).await.unwrap();
        let mut waiting: Vec<_> = (0..5).map(|_| Box::pin(hashing.enter(Line::Operators))).collect();
        let answers = futures_util::future::join_all(waiting.iter_mut().map(|one| {
            // Looked at once: whoever has no place in the line hears it at once.
            futures_util::future::poll_immediate(one)
        }));
        let refused: Vec<bool> = answers.await.into_iter().map(|answer| answer.is_some_and(|r| r.is_err())).collect();
        assert_eq!(refused, [false, false, false, false, true]);
        drop(running);
        assert!(waiting.remove(0).await.is_ok());
    }

    #[test]
    fn nobody_costs_the_same_work_as_somebody() {
        let parsed = PasswordHash::new(NOBODY).unwrap();
        assert!(NOBODY.starts_with(PREFIX) && parsed.hash.is_some() && parsed.salt.is_some());
    }

    #[test]
    fn a_password_of_the_old_gateway_is_right_once_more_and_then_renewed() {
        let old = bcrypt::hash("pa55word-lama", 4).unwrap();
        assert_eq!(verify("pa55word-lama", &old), Verdict::RightButOld);
        assert_eq!(verify("x", &old), Verdict::Wrong);
        assert_eq!(verify(&"a".repeat(73), &bcrypt::hash("a".repeat(72), 4).unwrap()), Verdict::Wrong);
        assert_eq!(verify("x", "$2y$garbage"), Verdict::Wrong);
        let weak = Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::new(64, 1, 1, None).unwrap());
        let weak = weak.hash_password(b"lama").unwrap().to_string();
        assert_eq!(verify("lama", &weak), Verdict::RightButOld);
    }

    #[test]
    fn the_same_letters_are_the_same_password_however_they_are_typed() {
        assert_eq!(Typed::new("caf\u{e9} au lait").expose(), Typed::new("cafe\u{301} au lait").expose());
        assert!(format!("{:?}", Typed::new("geheim")).contains("[secret]"));
        assert!(Typed::new(&"é".repeat(600)).is_too_long() && !Typed::new(&"a".repeat(1_024)).is_too_long());
    }

    #[tokio::test]
    async fn the_line_is_short_and_whoever_confirms_goes_first() {
        let gate = Gate::new(1, 2, Duration::from_secs(60));
        let running = gate.enter(false).await.unwrap();
        let order = Arc::new(Mutex::new(Vec::new()));
        let wait = |name: &'static str, first: bool| {
            let (gate, order) = (gate.clone(), order.clone());
            tokio::spawn(async move {
                let permit = gate.enter(first).await.unwrap();
                order.lock().unwrap().push(name);
                drop(permit);
            })
        };
        let waiting = |count: usize| {
            let gate = gate.clone();
            async move {
                loop {
                    let lines = {
                        let l = gate.lines.lock().unwrap();
                        l.first.len() + l.second.len()
                    };
                    if lines == count {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            }
        };
        let second = wait("sign-in", false);
        waiting(1).await;
        let first = wait("confirm", true);
        waiting(2).await;
        assert!(gate.enter(true).await.is_err(), "the line is full");
        drop(running);
        first.await.unwrap();
        second.await.unwrap();
        assert_eq!(*order.lock().unwrap(), ["confirm", "sign-in"]);
        assert_eq!(gate.lines.lock().unwrap().free, 1);
    }

    #[test]
    fn a_long_first_line_lets_the_second_go_every_third_time() {
        let line = |count| (0..count).map(|_| oneshot::channel().0).collect();
        let mut lines = Lines { free: 0, first: line(6), second: line(2), passed_over: 0 };
        let mut order = String::new();
        loop {
            let first = lines.first.len();
            if lines.next().is_none() {
                break;
            }
            order.push(if lines.first.len() < first { '1' } else { '2' });
        }
        assert_eq!(order, "11211211");
    }

    #[tokio::test]
    async fn whoever_gives_up_takes_no_permit_along() {
        let gate = Gate::new(1, 4, Duration::from_millis(5));
        let running = gate.enter(false).await.unwrap();
        assert!(gate.enter(false).await.is_err(), "nobody waits for ever");
        drop(running);
        assert_eq!(gate.lines.lock().unwrap().free, 1);
        assert!(gate.enter(false).await.is_ok());
    }
}
