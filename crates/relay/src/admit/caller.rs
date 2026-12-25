//! Who is asking, and whether they may ask anything at all: everything that can be refused before a byte of the body is
//! read, answered by one visit to the database on a read connection (20-relay.md 5.3, step 2).

use std::net::IpAddr;

use blance_accounts::key_hashes;
use blance_common::{Country, Id, Key, KeyId, ModelId, Network, Secret, UserId, Usr};
use blance_money::Micros;
use blance_shapes::{Code, KeyKind};
use blance_store::catalogue::{Catalogue, Provider};
use blance_store::ledger::{self, Refusal};
use blance_store::names::{ProviderState, Word};
use blance_store::switches::{self, Asking};
use blance_store::{Conn, StoreError};
use blance_vault::Domain;
use data_encoding::HEXLOWER;
use ipnet::IpNet;
use rusqlite::types::ToSql;
use rusqlite::{OptionalExtension as _, Row};

/// The customer behind a request, with what the next steps need to know. Money is only a hint here: the reservation reads
/// everything again.
#[derive(Clone, Debug)]
pub(crate) struct Caller {
    pub key: KeyId,
    pub key_id: Id<Key>,
    pub kind: KeyKind,
    pub user: UserId,
    pub user_id: Id<Usr>,
    /// The owner's own account: served also before the provider's approval is recorded.
    pub is_internal: bool,
    /// Where the account says it is.
    pub home: Option<Country>,
    /// The customer has said that nobody in a restricted country owns the account.
    pub is_unrestricted: bool,
    /// Other credit than the welcome gift has come in.
    pub has_paid: bool,
    /// An earlier request cost more than was reserved: the provider counts first.
    pub is_strict: bool,
    pub balance: Micros,
    /// What balance and cap still allowed a moment ago.
    pub left: Micros,
    pub max_per_minute: Option<u32>,
    pub max_running: Option<u32>,
    /// `None`: every model.
    models: Option<Vec<String>>,
    networks: Option<Vec<IpNet>>,
    /// Where the request comes from now.
    pub visitor: Option<Country>,
    /// The account's name at the providers: opaque, and the same for ever.
    pub end_user: String,
}

/// How the key is known.
#[derive(Clone, Debug)]
pub(crate) enum Known {
    /// It was sent along.
    Secret(Secret<String>),
    /// The page "Try" or the bot, which act for a customer that was checked before.
    Row(KeyId),
}

/// What the lookup says.
#[derive(Debug)]
pub(crate) enum Found {
    Caller(Box<Caller>),
    /// The key is known, and the request is refused. Everything but the reason is in the caller.
    Refused(Box<Caller>, Refusal),
    /// The key does not take requests from this address.
    WrongAddress(Box<Caller>),
    /// No provider serves this country, or this account.
    WrongCountry(Box<Caller>),
    /// There is no such key.
    Unknown,
}

const COLUMNS: &str = "SELECT k.id, k.public_id, k.kind, u.id, u.public_id, u.internal, u.country,
            u.restricted_owner, w.paid, w.strict_bound, w.balance, w.balance - w.held, u.max_per_minute, u.max_running,
            k.models, k.ip_nets
     FROM api_keys k JOIN users u ON u.id = k.user_id JOIN wallets w ON w.user_id = k.user_id";

impl Caller {
    fn read(c: &Conn, by: &str, value: impl ToSql) -> Result<Option<Self>, StoreError> {
        let mut statement = c.prepare_cached(&format!("{COLUMNS} WHERE {by} = ?1"))?;
        Ok(statement.query_row([value], Self::from_row).optional()?)
    }

    fn from_row(row: &Row<'_>) -> rusqlite::Result<Self> {
        let list = |column: usize| -> rusqlite::Result<Option<Vec<String>>> {
            let json: Option<String> = row.get(column)?;
            // A list that cannot be read allows nothing. It must never open what a customer has closed.
            Ok(json.map(|json| serde_json::from_str(&json).unwrap_or_default()))
        };
        let networks = list(15)?.map(|nets| nets.iter().filter_map(|net| net.parse().ok()).collect());
        Ok(Self {
            key: row.get(0)?,
            key_id: row.get(1)?,
            kind: row.get::<_, Word<KeyKind>>(2)?.0,
            user: row.get(3)?,
            user_id: row.get(4)?,
            is_internal: row.get(5)?,
            home: row.get(6)?,
            is_unrestricted: row.get::<_, Option<bool>>(7)? == Some(false),
            has_paid: row.get(8)?,
            is_strict: row.get(9)?,
            balance: row.get(10)?,
            left: row.get(11)?,
            max_per_minute: row.get(12)?,
            max_running: row.get(13)?,
            models: list(14)?,
            networks,
            visitor: None,
            end_user: String::new(),
        })
    }

    /// Whether the key may use this model.
    pub fn may_use(&self, slug: &str) -> bool {
        self.models.as_ref().is_none_or(|models| models.iter().any(|m| m == slug))
    }

    fn may_come_from(&self, ip: IpAddr) -> bool {
        let ip = ip.to_canonical();
        self.networks.as_ref().is_none_or(|nets| nets.iter().any(|net| net.contains(&ip)))
    }

    /// Whether a provider's rules let it serve this customer from where they are (35-security.md 2). A country that is
    /// not known passes only where the provider has no rule.
    pub fn may_be_served_by(&self, provider: &Provider) -> bool {
        if provider.countries == blance_store::catalogue::Countries::Everywhere {
            return true;
        }
        provider.countries.serve(self.visitor) && provider.countries.serve(self.home) && self.is_unrestricted
    }

    /// The balance may be told to whoever holds this key: only our own programs have such keys (35-security.md 5).
    pub const fn may_see_balance(&self) -> bool {
        !matches!(self.kind, KeyKind::Normal)
    }

    /// The name of the customer's prompt cache at a provider. Nobody can make another customer's name, so nobody can find
    /// out what others have sent.
    pub fn cache_key(&self, c: &blance_vault::Vault, asked: Option<&str>) -> String {
        let text = format!("cache|{}|{}", self.user_id, asked.unwrap_or_default());
        HEXLOWER.encode(&c.mac(Domain::EndUser, text.as_bytes())[..16])
    }
}

/// Reads who is asking. With `is_free` neither credit nor cap are asked for: the list of models works with an empty
/// balance.
pub(crate) fn find(c: &Conn, by: &Known, network: &Network, is_free: bool) -> Result<Found, StoreError> {
    let caller = match by {
        Known::Row(key) => Caller::read(c, "k.id", *key)?,
        Known::Secret(key) => {
            let vault = c.vault();
            let mut caller = by_hash(c, &key_hashes(&vault, key))?;
            // Another server may have made a new lookup key in the last second.
            if caller.is_none()
                && let Some(newer) = c.newer_vault(&vault)?
            {
                caller = by_hash(c, &key_hashes(&newer, key))?;
            }
            caller
        }
    };
    let Some(mut caller) = caller else { return Ok(Found::Unknown) };
    let now = c.now();
    caller.visitor = network.country;
    // Before a deploy our own program asks from inside the container (`blance-server probe stream`). No edge stands in front of
    // it that could know a country, so the owner's account is where it says it is. The edge gives this address to nobody.
    if caller.is_internal && network.country.is_none() && network.ip.to_canonical().is_loopback() {
        caller.visitor = caller.home;
    }
    let name = c.vault().mac(Domain::EndUser, caller.user_id.to_string().as_bytes());
    caller.end_user = HEXLOWER.encode(&name[..16]);
    let mut caller = Box::new(caller);
    match ledger::can_start(c, caller.key)? {
        Some(Refusal::NotActive(Code::InvalidApiKey)) => return Ok(Found::Unknown),
        Some(Refusal::Short(_)) if is_free => {}
        Some(refusal) => return Ok(Found::Refused(caller, refusal)),
        None => {}
    }
    if !caller.may_come_from(network.ip) {
        return Ok(Found::WrongAddress(caller));
    }
    // The model is not known yet: number 0 is nobody's.
    let asking =
        Asking { user: caller.user_id, key: caller.key_id, model: ModelId(0), provider: None, country: caller.visitor };
    if let Some(switch) = switches::standing(c, &asking)? {
        return Ok(Found::Refused(caller, Refusal::Switched(switch)));
    }
    if !is_served_anywhere(&caller, &c.catalogue()) {
        return Ok(Found::WrongCountry(caller));
    }
    caller.left = caller.left.min(ledger::key_money(c, caller.key, now)?.left);
    Ok(Found::Caller(caller))
}

fn by_hash(c: &Conn, hashes: &[[u8; 32]]) -> Result<Option<Caller>, StoreError> {
    for hash in hashes {
        if let Some(caller) = Caller::read(c, "k.lookup_hash", hash)? {
            return Ok(Some(caller));
        }
    }
    Ok(None)
}

/// While no provider is on, that is said later and in other words.
fn is_served_anywhere(caller: &Caller, catalogue: &Catalogue) -> bool {
    let mut on = catalogue.providers.iter().filter(|p| p.state == ProviderState::On).peekable();
    on.peek().is_none() || on.any(|provider| caller.may_be_served_by(provider))
}
