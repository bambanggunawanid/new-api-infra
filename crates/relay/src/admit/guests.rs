//! What each account did in the last minute, what it runs now, and which networks try wrong keys. In memory only: two
//! servers that overlap in a deploy count apart, which is good enough for limits. Money is never decided here.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use blance_common::{Ms, ProviderId, UserId};
use blance_store::settings::Limits as Settings;
use tokio::sync::Semaphore;

use super::Caller;
use super::budget::{Room, Used};
use super::minute::Minute;
use crate::provider::Options;
use crate::words::{self, Deny};

/// Networks with wrong keys that are remembered.
const MOST_NETWORKS: usize = 100_000;
/// How long a network with too many wrong keys is told to wait.
const BLOCKED: i64 = 60_000;
/// One account may use one part in this many of what a provider allows all customers in a minute.
const SHARE: u64 = 4;

/// One account.
#[derive(Debug)]
pub(crate) struct Guest {
    counts: Mutex<Counts>,
    running: AtomicU32,
    memory: Arc<Used>,
    /// Large bodies are read one after the other.
    pub reading: Semaphore,
    seen: AtomicI64,
}

#[derive(Debug, Default)]
struct Counts {
    requests: Minute,
    token_counts: Minute,
    /// Input and output at each provider.
    tokens: HashMap<ProviderId, (Minute, Minute)>,
    /// Calls of each provider's token counter, those that core makes by itself included.
    counters: HashMap<ProviderId, Minute>,
}

/// A provider's token counter cannot be asked now. The number is the seconds until it can.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CounterFull {
    /// This account has used its share.
    ForAccount(u64),
    /// All customers together have used theirs.
    ForAll(u64),
}

impl Default for Guest {
    fn default() -> Self {
        Self {
            counts: Mutex::default(),
            running: AtomicU32::new(0),
            memory: Arc::default(),
            reading: Semaphore::new(1),
            seen: AtomicI64::new(0),
        }
    }
}

/// One of the requests that an account may run at the same time.
#[derive(Debug)]
pub(crate) struct Turn(pub Arc<Guest>);

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.running.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Tokens that an account is expected to use at a provider, until the real number is known.
#[derive(Debug)]
pub(crate) struct Booked {
    guest: Arc<Guest>,
    provider: ProviderId,
    part: i64,
    bound: u64,
    at: Ms,
    is_open: bool,
}

impl Booked {
    /// The provider has counted. Input that came from its cache does not count towards its limits.
    pub fn report(mut self, now: Ms, uncached_input: u64, output: u64) {
        self.close(now, uncached_input, output);
    }

    fn close(&mut self, now: Ms, input: u64, output: u64) {
        self.is_open = false;
        let mut counts = self.guest.counts();
        let (inputs, outputs) = counts.tokens.entry(self.provider).or_default();
        inputs.correct(now, self.part, self.bound, input);
        outputs.add(now, output);
    }
}

impl Drop for Booked {
    /// Without a report nothing was used.
    fn drop(&mut self) {
        if self.is_open {
            self.close(self.at, 0, 0);
        }
    }
}

impl Guest {
    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Books the most input a request can have at a provider. An account that uses nothing else may always send one
    /// request, however large: otherwise a long prompt could never pass.
    pub fn book(
        self: &Arc<Self>,
        provider: ProviderId,
        options: &Options,
        bound: u64,
        now: Ms,
    ) -> Result<Booked, Deny> {
        let mut counts = self.counts();
        let (inputs, outputs) = counts.tokens.entry(provider).or_default();
        if let Some(most) = options.input_per_min.map(|all| all / SHARE) {
            let used = inputs.sum(now);
            if used > 0 && used.saturating_add(bound) > most {
                return Err(words::too_many_tokens(inputs.wait_for(now, most.saturating_sub(bound))));
            }
        }
        if let Some(most) = options.output_per_min.map(|all| all / SHARE)
            && outputs.sum(now) >= most
        {
            return Err(words::too_many_tokens(outputs.wait_for(now, most.saturating_sub(1))));
        }
        let part = inputs.add(now, bound);
        Ok(Booked { guest: self.clone(), provider, part, bound, at: now, is_open: true })
    }
}

#[derive(Debug, Default)]
struct WrongKeys {
    count: Minute,
    blocked_until: i64,
    last: i64,
}

/// Everybody who called lately.
#[derive(Debug, Default)]
pub(crate) struct Guests {
    accounts: Mutex<HashMap<UserId, Arc<Guest>>>,
    networks: Mutex<HashMap<String, WrongKeys>>,
    /// Memory for bodies, all accounts together.
    pub memory: Arc<Used>,
    /// Calls of token counters, all accounts together, for each provider.
    counters: Mutex<HashMap<ProviderId, Minute>>,
}

impl Guests {
    pub fn get(&self, user: UserId, now: Ms) -> Arc<Guest> {
        let mut accounts = self.accounts.lock().unwrap_or_else(PoisonError::into_inner);
        let guest = accounts.entry(user).or_default();
        guest.seen.store(now.get(), Ordering::Relaxed);
        guest.clone()
    }

    /// Begins a request: counts it, and refuses it when the account asks too often or runs too many.
    pub fn enter(&self, caller: &Caller, limits: &Settings, now: Ms) -> Result<Turn, Deny> {
        let guest = self.get(caller.user, now);
        let (usual_rate, usual_running) = if caller.has_paid {
            (limits.per_minute, limits.running)
        } else {
            (limits.new_per_minute, limits.new_running)
        };
        let running = caller.max_running.unwrap_or(usual_running);
        let begun = guest.running.fetch_add(1, Ordering::Relaxed);
        // From here on the place is given back whatever happens.
        let turn = Turn(guest);
        if begun >= running {
            return Err(words::too_many_running(running));
        }
        let per_minute = caller.max_per_minute.unwrap_or(usual_rate);
        let mut counts = turn.0.counts();
        if counts.requests.sum(now) >= u64::from(per_minute) {
            let wait = counts.requests.wait_for(now, u64::from(per_minute).saturating_sub(1));
            return Err(words::too_many_requests(per_minute, wait));
        }
        counts.requests.add(now, 1);
        drop(counts);
        Ok(turn)
    }

    /// A call of the free token counter.
    pub fn count_tokens(&self, user: UserId, per_minute: u32, now: Ms) -> Result<(), Deny> {
        let guest = self.get(user, now);
        let mut counts = guest.counts();
        if counts.token_counts.sum(now) >= u64::from(per_minute) {
            let wait = counts.token_counts.wait_for(now, u64::from(per_minute).saturating_sub(1));
            return Err(words::too_many_counts(per_minute, wait));
        }
        counts.token_counts.add(now, 1);
        Ok(())
    }

    /// Counts one more call of a provider's token counter, if it fits. All customers together may use half of the
    /// provider's limit, and one account a quarter of that: counting is free, so nobody would stop by himself.
    pub fn may_count_at(
        &self,
        guest: &Guest,
        provider: ProviderId,
        options: &Options,
        now: Ms,
    ) -> Result<(), CounterFull> {
        let Some(most) = options.count_per_min.map(|all| all / 2) else { return Ok(()) };
        let mut counts = guest.counts();
        let own = counts.counters.entry(provider).or_default();
        let share = most.div_ceil(SHARE);
        if own.sum(now) >= share {
            return Err(CounterFull::ForAccount(own.wait_for(now, share.saturating_sub(1))));
        }
        let mut counters = self.counters.lock().unwrap_or_else(PoisonError::into_inner);
        let all = counters.entry(provider).or_default();
        if all.sum(now) >= most {
            return Err(CounterFull::ForAll(all.wait_for(now, most.saturating_sub(1))));
        }
        own.add(now, 1);
        all.add(now, 1);
        Ok(())
    }

    /// Notes a wrong key. `Some`: there were too many from this network, and it has to wait so many seconds. A right key
    /// from the same network is always served: this is only asked after a lookup has found nothing.
    pub fn wrong_key(&self, network: &str, per_minute: u32, now: Ms) -> Option<u64> {
        let mut networks = self.networks.lock().unwrap_or_else(PoisonError::into_inner);
        if networks.len() >= MOST_NETWORKS && !networks.contains_key(network) {
            networks.retain(|_, wrong| now.get() - wrong.last < BLOCKED || wrong.blocked_until > now.get());
            if networks.len() >= MOST_NETWORKS {
                return None;
            }
        }
        let wrong = networks.entry(network.to_owned()).or_default();
        wrong.last = now.get();
        if wrong.blocked_until <= now.get() {
            if wrong.count.sum(now) < u64::from(per_minute) {
                wrong.count.add(now, 1);
                return None;
            }
            wrong.blocked_until = now.get() + BLOCKED;
        }
        let wait = u64::try_from(wrong.blocked_until - now.get()).unwrap_or(0);
        Some(wait.div_ceil(1_000).max(1))
    }

    /// Room for the body of one request.
    pub fn room(&self, guest: &Guest, budget_mb: u32) -> Room {
        Room::new(self.memory.clone(), guest.memory.clone(), u64::from(budget_mb) << 20)
    }

    /// Forgets accounts and networks that have been quiet for a minute.
    pub fn sweep(&self, now: Ms) {
        let is_old = |last: i64| now.get() - last > BLOCKED;
        self.accounts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, guest| Arc::strong_count(guest) > 1 || !is_old(guest.seen.load(Ordering::Relaxed)));
        self.networks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|_, wrong| !is_old(wrong.last) || wrong.blocked_until > now.get());
    }

    /// Accounts and networks that are remembered now.
    #[cfg(test)]
    pub fn len(&self) -> (usize, usize) {
        let accounts = self.accounts.lock().unwrap_or_else(PoisonError::into_inner).len();
        (accounts, self.networks.lock().unwrap_or_else(PoisonError::into_inner).len())
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use blance_store::catalogue::{Countries, Provider};
    use blance_store::names::{ProviderState, Wire};

    use super::*;

    fn provider_without_options() -> Provider {
        Provider {
            id: ProviderId(3),
            name: "x".to_owned(),
            wire: Wire::Anthropic,
            preset: String::new(),
            base_url: String::new(),
            state: ProviderState::On,
            state_reason: None,
            approval_ref: None,
            countries: Countries::Everywhere,
            options: serde_json::Value::Null,
            keys: Vec::new(),
        }
    }

    #[test]
    fn security_3_one_account_uses_a_quarter_of_what_all_may_count() {
        let (guests, provider, now) = (Guests::default(), ProviderId(3), Ms::new(1_798_009_200_000));
        let options = |count_per_min| Options { count_per_min, ..Options::of(&provider_without_options()) };
        let ann = Guest::default();
        let ask = |guest: &Guest, now| guests.may_count_at(guest, provider, &options(Some(80)), now);
        for _ in 0..10 {
            assert_eq!(ask(&ann, now), Ok(()));
        }
        assert_eq!(ask(&ann, now), Err(CounterFull::ForAccount(60)));
        // Three others use the rest of the half.
        for other in [Guest::default(), Guest::default(), Guest::default()] {
            assert!((0..10).all(|_| ask(&other, now).is_ok()));
        }
        assert_eq!(ask(&Guest::default(), now), Err(CounterFull::ForAll(60)));
        assert_eq!(ask(&ann, now.plus(Duration::from_secs(61))), Ok(()));
        // A limit so small that a quarter of it is less than one, none at all, and one that nobody knows.
        assert_eq!(guests.may_count_at(&ann, ProviderId(4), &options(Some(2)), now), Ok(()));
        assert_eq!(guests.may_count_at(&ann, ProviderId(5), &options(Some(0)), now), Err(CounterFull::ForAccount(1)));
        assert_eq!(guests.may_count_at(&ann, ProviderId(5), &options(None), now), Ok(()));
    }

    #[test]
    fn accounts_and_networks_are_forgotten_after_a_quiet_minute() {
        let (guests, now) = (Guests::default(), Ms::new(1_798_009_200_000));
        for user in 0..500 {
            guests.get(UserId(user), now);
            assert_eq!(guests.wrong_key(&format!("198.51.100.{user}/32"), 60, now), None);
        }
        let busy = guests.get(UserId(7), now);
        assert_eq!(guests.len(), (500, 500));
        guests.sweep(now.plus(Duration::from_secs(30)));
        assert_eq!(guests.len(), (500, 500));
        guests.sweep(now.plus(Duration::from_secs(61)));
        assert_eq!(guests.len(), (1, 0), "whoever still runs something is kept");
        drop(busy);
        guests.sweep(now.plus(Duration::from_secs(61)));
        assert_eq!(guests.len(), (0, 0));
    }
}
