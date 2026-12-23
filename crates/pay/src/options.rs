//! What a visitor can choose from before a payment begins.

use std::time::Duration;

use blance_accounts::Customer;
use blance_common::{Country, Ms, Network};
use blance_store::names::{PayMethod, PayProvider};

use crate::adapter::Channel;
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
        let (used, open, is_paused) = self
            .store
            .read(move |c| {
                let (used, open) = match user {
                    Some(user) => (begin::used_today(c, user)?, begin::open_orders(c, user)?),
                    None => (0, 0),
                };
                Ok::<_, PayError>((used, open, reconcile::is_waiting_for_reconcile(c)?))
            })
            .await?;
        let pay = &settings.pay;
        let methods =
            [PayMethod::Bank, PayMethod::Crypto].into_iter().filter_map(|m| self.offer(m, who.network.country));
        Ok(PayOptions {
            methods: methods.collect(),
            packs: pay.packs_idr.iter().copied().filter(|p| (pay.min_idr..=pay.max_idr).contains(p)).collect(),
            least: pay.min_idr,
            most: pay.max_idr,
            daily: pay.daily_idr,
            left: user.map(|_| (pay.daily_idr - used).max(0)),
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
    pub async fn channels(&self, amount: i64) -> Result<Vec<Channel>, PayError> {
        let Some(adapter) = self.config.bank.and_then(|p| self.adapter(p)).filter(|a| a.picks_channel()) else {
            return Ok(Vec::new());
        };
        let now = self.store.now();
        let all = {
            // Whoever comes first asks; the others wait for the same answer.
            let mut cache = self.channels.0.lock().await;
            if !cache.is_fresh(now) {
                cache.tried_at = Some(now);
                match adapter.channels().await {
                    Ok(list) => (cache.list, cache.read_at) = (list, Some(now)),
                    Err(error) => {
                        tracing::warn!(provider = %adapter.name(), %error, "the list of channels could not be loaded");
                        self.note_trouble(adapter.name(), &error).await;
                    }
                }
            }
            if !cache.is_usable(now) {
                return Err(Code::PaymentUnavailable.into());
            }
            cache.list.clone()
        };
        Ok(all.into_iter().filter(|c| amount >= c.least && (c.most == 0 || amount <= c.most)).collect())
    }
}

/// Tripay's list of channels (PAR-225).
#[derive(Default)]
pub(crate) struct ChannelCache(tokio::sync::Mutex<Cache>);

#[derive(Default)]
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
