//! What a visitor can choose from before a payment begins.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use blance_accounts::Customer;
use blance_common::{Country, Ms, Network};
use blance_store::names::{PayMethod, PayProvider};
use tokio::sync::oneshot;

use crate::adapter::{Adapters, Channel};
use crate::limits::lock;
use crate::{Pay, PayError, begin, reconcile};
use blance_shapes::Code;

/// The notice before a payment in crypto, word for word (PAR-239). A new text needs a new `crypto.notice_version`.
pub const CRYPTO_NOTICE: &str = "Crypto payments are handled by OxaPay, a company outside Indonesia. Pay the exact \
amount shown, on the network you choose, within the time limit. A payment on the wrong network, after the time limit or \
for a different amount may be lost or added only in part. Crypto payments cannot be refunded in crypto; mistakes are \
settled as account credit. Credit is added after the network confirms the payment. Crypto payment is not available to \
customers in Indonesia.";

/// Who looks at the page: somebody signed in, or anybody.
#[derive(Clone, Copy, Debug)]
pub struct Visitor<'a> {
    pub network: &'a Network,
    pub customer: Option<&'a Customer>,
}

/// One way to pay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MethodOption {
    pub method: PayMethod,
    pub provider: PayProvider,
    /// The customer chooses a channel here: show [`Pay::channels`]. Otherwise the provider's page asks.
    pub picks_channel: bool,
    /// The least and the most, whole rupiah.
    pub least: i64,
    pub most: i64,
}

/// Everything the form needs. All amounts are whole rupiah.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PayOptions {
    /// Empty: credit is bought by writing to us (PAR-094).
    pub methods: Vec<MethodOption>,
    pub packs: Vec<i64>,
    pub least: i64,
    pub most: i64,
    /// The most in any 24 hours.
    pub daily: i64,
    /// What this customer can still add now. `None`: nobody is signed in.
    pub left: Option<i64>,
    /// When the least amount can be added again, while the limit of the day leaves less than that.
    pub again_at: Option<Ms>,
    /// Payments of this customer that wait for money, and how many may.
    pub open: u32,
    pub most_open: u32,
    pub minutes: u32,
    /// The operators' own words for this page; empty: none.
    pub note: String,
    /// The version of [`CRYPTO_NOTICE`] that the customer accepts.
    pub notice_version: String,
    /// After a restore payments are compared first; new ones begin a few minutes later.
    pub is_paused: bool,
}

impl PayOptions {
    /// Whether credit can be bought at all.
    pub fn is_open(&self) -> bool {
        !self.methods.is_empty()
    }

    /// The offer for this way to pay. `None`: not offered here.
    pub fn method(&self, method: PayMethod) -> Option<&MethodOption> {
        self.methods.iter().find(|m| m.method == method)
    }
}

impl Pay {
    /// What this visitor is offered. Crypto is not even mentioned where it is not allowed (PAR-240).
    pub async fn options(&self, who: &Visitor<'_>) -> Result<PayOptions, PayError> {
        let settings = self.store.settings();
        let user = who.customer.map(|c| c.user);
        let pay = &settings.pay;
        let room = pay.daily_idr - pay.min_idr;
        let (used, open, again_at, is_paused) = self
            .store
            .read(move |c| {
                let (used, open, again_at) = match user {
                    Some(user) => {
                        let used = begin::used_today(c, user)?;
                        let again_at = if used > room { begin::falls_to(c, user, room)? } else { None };
                        (used, begin::open_orders(c, user)?, again_at)
                    }
                    None => (0, 0, None),
                };
                Ok::<_, PayError>((used, open, again_at, reconcile::is_waiting_for_reconcile(c)?))
            })
            .await?;
        let methods =
            [PayMethod::Bank, PayMethod::Crypto].into_iter().filter_map(|m| self.offer(m, who.network.country));
        Ok(PayOptions {
            methods: methods.collect(),
            packs: pay.packs_idr.iter().copied().filter(|p| (pay.min_idr..=pay.max_idr).contains(p)).collect(),
            least: pay.min_idr,
            most: pay.max_idr,
            daily: pay.daily_idr,
            left: user.map(|_| (pay.daily_idr - used).max(0)),
            again_at,
            open,
            most_open: pay.open_orders,
            minutes: pay.minutes,
            note: pay.note.clone(),
            notice_version: settings.crypto.notice_version.clone(),
            is_paused,
        })
    }

    /// A way to pay, if it is switched on and allowed there.
    pub(crate) fn offer(&self, method: PayMethod, country: Option<Country>) -> Option<MethodOption> {
        let settings = self.store.settings();
        let pay = &settings.pay;
        let (provider, least) = match method {
            PayMethod::Bank => (self.config.bank?, pay.min_idr),
            PayMethod::Crypto if !self.config.crypto || !self.is_crypto_allowed(country) => return None,
            // The larger of the two minimums (PAR-197).
            PayMethod::Crypto => (PayProvider::Oxapay, pay.crypto_min_idr.max(pay.min_idr)),
        };
        let adapter = self.adapter(provider)?;
        Some(MethodOption { method, provider, picks_channel: adapter.picks_channel(), least, most: pay.max_idr })
    }

    /// PAR-238. Unknown countries and Tor arrive here as `None`.
    pub(crate) fn is_crypto_allowed(&self, country: Option<Country>) -> bool {
        country.map_or(self.config.allow_unknown_country, |country| !self.config.blocked.contains(&country))
    }

    /// The channels for this amount, whole rupiah, when the customer chooses one on our page.
    ///
    /// A list of the last hour is given at once, and a newer one is fetched behind it. Without any list this waits for the
    /// provider, at most for `patience`.
    pub async fn channels(self: &Arc<Self>, amount: i64, patience: Duration) -> Result<Vec<Channel>, PayError> {
        if self.adapter_with_channels().is_none() {
            return Ok(Vec::new());
        }
        let known = self.channels.now();
        // With an old list one question at a time is enough, and nobody waits for it.
        let is_asked = known.is_usable(self.store.now()) && self.channels.asking.try_lock().is_err();
        if !known.is_fresh(self.store.now()) && !is_asked {
            let (done, asked) = oneshot::channel();
            let pay = Arc::clone(self);
            self.stop.spawn(async move {
                pay.ask_for_channels().await;
                let _ = done.send(());
            });
            if !known.is_usable(self.store.now()) {
                let _ = tokio::time::timeout(patience, asked).await;
            }
        }
        let known = self.channels.now();
        if !known.is_usable(self.store.now()) {
            return Err(Code::PaymentUnavailable.into());
        }
        Ok(known.list.into_iter().filter(|c| amount >= c.least && (c.most == 0 || amount <= c.most)).collect())
    }

    fn adapter_with_channels(&self) -> Option<&Adapters> {
        self.config.bank.and_then(|provider| self.adapter(provider)).filter(|adapter| adapter.picks_channel())
    }

    /// Whoever comes first asks; the others wait for the same answer.
    async fn ask_for_channels(&self) {
        let Some(adapter) = self.adapter_with_channels() else { return };
        let _turn = self.channels.asking.lock().await;
        let now = self.store.now();
        if self.channels.now().is_fresh(now) {
            return;
        }
        match adapter.channels().await {
            Ok(list) => *lock(&self.channels.known) = Cache { list, read_at: Some(now), tried_at: Some(now) },
            Err(error) => {
                tracing::warn!(provider = %adapter.name(), %error, "the list of channels could not be loaded");
                // Only now: whoever comes while the first question is open waits for its answer.
                lock(&self.channels.known).tried_at = Some(now);
                self.note_trouble(adapter.name(), &error).await;
            }
        }
    }
}

/// Tripay's list of channels (PAR-225).
#[derive(Default)]
pub(crate) struct ChannelCache {
    known: Mutex<Cache>,
    asking: tokio::sync::Mutex<()>,
}

impl ChannelCache {
    fn now(&self) -> Cache {
        lock(&self.known).clone()
    }
}

#[derive(Clone, Default)]
struct Cache {
    list: Vec<Channel>,
    read_at: Option<Ms>,
    tried_at: Option<Ms>,
}

impl Cache {
    fn is_fresh(&self, now: Ms) -> bool {
        let younger =
            |at: Option<Ms>, minutes: u64| at.is_some_and(|at| now.since(at) < Duration::from_secs(minutes * 60));
        // A provider that does not answer is asked once a minute, not by every visitor.
        younger(self.read_at, 10) || younger(self.tried_at, 1)
    }

    /// The old list is good for an hour while no new one can be had: channels change rarely.
    fn is_usable(&self, now: Ms) -> bool {
        self.read_at.is_some_and(|at| now.since(at) < Duration::from_secs(3_600))
    }
}
