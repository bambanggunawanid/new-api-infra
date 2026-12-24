//! What is sold and who serves it: models, prices, routes, providers with their opened keys, and the switches, as one
//! snapshot that is at most a second old.

use std::collections::HashMap;

use blance_common::{Country, ModelId, Ms, PriceId, ProviderId, Secret};
use blance_money::Price;
use blance_vault::{Purpose, Vault};
use rusqlite::Connection;
use serde_json::Value;

use crate::names::{ModelKind, ModelState, ProviderKeyState, ProviderState, Wire};
use crate::rows::{self, PRICE, count};
use crate::switches::{self, Switch, Target};
use crate::{StoreError, places};

/// The snapshot. Get it from [`Store::catalogue`](crate::Store::catalogue) and keep the `Arc` as long as a request runs.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// Every model, also those that are switched off, in the order of the page.
    pub models: Vec<Model>,
    /// Every provider, also deleted ones: old requests still name them.
    pub providers: Vec<Provider>,
    /// For pages. Whether a request may run is decided by [`switches::standing`].
    pub switches: Vec<Switch>,
    by_slug: HashMap<String, usize>,
    by_id: HashMap<ModelId, usize>,
}

#[derive(Debug)]
pub struct Model {
    pub id: ModelId,
    /// The name customers send.
    pub slug: String,
    pub name: String,
    pub maker: String,
    pub kind: ModelKind,
    pub description: String,
    pub context_tokens: u64,
    pub max_output: u64,
    /// The output limit for a request that names none.
    pub default_output: u64,
    /// Tokens the maker adds when tools are sent.
    pub tool_overhead: u64,
    /// The most one image can cost.
    pub image_tokens: u64,
    pub min_tokens_per_s: u64,
    pub features: Vec<String>,
    pub state: ModelState,
    pub retires_at: Option<Ms>,
    pub created_at: Ms,
    pub sort: i64,
    /// Oldest first; the last ones may not have started yet.
    pub prices: Vec<PriceRow>,
    /// Lowest `priority` first. Also those that are switched off.
    pub routes: Vec<Route>,
}

/// A row of `prices`. A request keeps the row it started with.
#[derive(Clone, Debug, PartialEq)]
pub struct PriceRow {
    pub id: PriceId,
    pub starts_at: Ms,
    pub price: Price,
    /// What the provider charges us, when it is known.
    pub cost: Option<Price>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    /// Row number in `routes`.
    pub id: i64,
    pub provider: ProviderId,
    /// What the model is called there.
    pub upstream_model: String,
    pub priority: i64,
    pub weight: u32,
    pub enabled: bool,
    /// Replaces [`PriceRow::cost`] when this provider charges something else.
    pub cost: Option<Price>,
}

#[derive(Debug)]
pub struct Provider {
    pub id: ProviderId,
    pub name: String,
    pub wire: Wire,
    pub preset: String,
    pub base_url: String,
    pub state: ProviderState,
    pub state_reason: Option<String>,
    /// Where the provider allowed resale. `None`: only internal accounts are served.
    pub approval_ref: Option<String>,
    pub countries: Countries,
    /// Owned by the relay: limits, endpoints, profile rules.
    pub options: Value,
    pub keys: Vec<ProviderKey>,
}

#[derive(Debug)]
pub struct ProviderKey {
    /// Row number in `provider_keys`.
    pub id: i64,
    pub label: String,
    /// `None`: it does not open, because the provider's address has changed since. It must be typed again.
    pub secret: Option<Secret<String>>,
    pub last4: String,
    pub state: ProviderKeyState,
}

/// Which countries a provider serves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Countries {
    /// The provider has no rule: `["*"]`.
    Everywhere,
    /// Only these. An empty list serves nobody.
    Only(Vec<Country>),
}

impl Countries {
    /// An unknown country passes only where there is no rule (35-security.md 2).
    pub fn serve(&self, country: Option<Country>) -> bool {
        match self {
            Self::Everywhere => true,
            Self::Only(list) => country.is_some_and(|c| list.contains(&c)),
        }
    }

    fn read(json: &str) -> Self {
        let list: Vec<String> = serde_json::from_str(json).unwrap_or_default();
        if list == ["*"] {
            return Self::Everywhere;
        }
        Self::Only(list.iter().filter_map(|c| Country::parse(c)).collect())
    }
}

impl Model {
    /// The price in force at a moment. `None`: its first price has not started, so the model does not exist yet.
    pub fn price_at(&self, at: Ms) -> Option<&PriceRow> {
        self.prices.iter().rev().find(|price| price.starts_at <= at)
    }

    /// `vision`, `pdf`, `tools`, `json`, `thinking`, `sampling`, `auto_cache`, `gift` …
    pub fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }
}

impl Catalogue {
    /// By the name a customer sends.
    pub fn model(&self, slug: &str) -> Option<&Model> {
        self.by_slug.get(slug).and_then(|at| self.models.get(*at))
    }

    pub fn model_by_id(&self, id: ModelId) -> Option<&Model> {
        self.by_id.get(&id).and_then(|at| self.models.get(*at))
    }

    pub fn provider(&self, id: ProviderId) -> Option<&Provider> {
        self.providers.iter().find(|provider| provider.id == id)
    }

    /// Whether a stop is set, for a page. A request asks the database.
    pub fn switch(&self, target: &Target, now: Ms) -> Option<&Switch> {
        self.switches.iter().find(|s| s.target == *target && s.is_in_force(now))
    }
}

/// Changes to these rows make a new snapshot. Prices are append-only, so their newest number is enough.
pub(crate) const WATCHED: &[&str] = &[
    "SELECT * FROM models",
    "SELECT max(id) FROM prices",
    "SELECT * FROM routes",
    "SELECT * FROM providers",
    "SELECT * FROM provider_keys",
    "SELECT * FROM switches",
];

impl Catalogue {
    pub(crate) fn load(c: &Connection, vault: &Vault) -> Result<Self, StoreError> {
        let mut models = models(c)?;
        let mut prices = prices(c)?;
        let mut routes = routes(c)?;
        for model in &mut models {
            model.prices = prices.remove(&model.id).unwrap_or_default();
            model.routes = routes.remove(&model.id).unwrap_or_default();
        }
        let by_slug = models.iter().enumerate().map(|(at, m)| (m.slug.clone(), at)).collect();
        let by_id = models.iter().enumerate().map(|(at, m)| (m.id, at)).collect();
        Ok(Self { providers: providers(c, vault)?, switches: switches::all(c)?, models, by_slug, by_id })
    }
}

fn models(c: &Connection) -> Result<Vec<Model>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT id, slug, name, maker, kind, description, context_tokens, max_output, default_output, tool_overhead,
                image_tokens, min_tokens_per_s, features, state, retires_at, sort, created_at
         FROM models ORDER BY sort, name, id",
    )?;
    let rows = statement.query_map((), |r| {
        let features: String = r.get(12)?;
        Ok(Model {
            id: r.get(0)?,
            slug: r.get(1)?,
            name: r.get(2)?,
            maker: r.get(3)?,
            kind: r.get(4)?,
            description: r.get(5)?,
            context_tokens: count(r, 6)?,
            max_output: count(r, 7)?,
            default_output: count(r, 8)?,
            tool_overhead: count(r, 9)?,
            image_tokens: count(r, 10)?,
            min_tokens_per_s: count(r, 11)?,
            features: serde_json::from_str(&features).unwrap_or_default(),
            state: r.get(13)?,
            retires_at: r.get(14)?,
            created_at: r.get(16)?,
            sort: r.get(15)?,
            prices: Vec::new(),
            routes: Vec::new(),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Prices of one model that begin this close to each other: the later one was written to replace the earlier one before it
/// began. Pages offer whole minutes, so nobody plans two such prices.
pub const REPLACED_WITHIN_MS: i64 = 1_000;

/// Rows of `prices` never change, so a planned price is corrected by a later row. The row that was replaced is left out here
/// and never counts.
fn prices(c: &Connection) -> Result<HashMap<ModelId, Vec<PriceRow>>, StoreError> {
    let sql = format!(
        "SELECT p.id, p.model_id, p.starts_at, p.cost, {PRICE} FROM prices p
         WHERE NOT EXISTS (SELECT 1 FROM prices n WHERE n.model_id = p.model_id AND n.id > p.id
                           AND n.starts_at > p.starts_at AND n.starts_at < p.starts_at + {REPLACED_WITHIN_MS}
                           AND n.created_at < p.starts_at)
         ORDER BY p.starts_at"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let mut rows = statement.query(())?;
    let mut prices: HashMap<ModelId, Vec<PriceRow>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let cost: String = row.get(3)?;
        prices.entry(row.get(1)?).or_default().push(PriceRow {
            id: row.get(0)?,
            starts_at: row.get(2)?,
            price: rows::price(row, 4)?,
            cost: rows::cost(&cost),
        });
    }
    Ok(prices)
}

fn routes(c: &Connection) -> Result<HashMap<ModelId, Vec<Route>>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT id, model_id, provider_id, upstream_model, priority, weight, enabled, cost FROM routes
         ORDER BY priority, id",
    )?;
    let mut rows = statement.query(())?;
    let mut routes: HashMap<ModelId, Vec<Route>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let cost: String = row.get(7)?;
        routes.entry(row.get(1)?).or_default().push(Route {
            id: row.get(0)?,
            provider: row.get(2)?,
            upstream_model: row.get(3)?,
            priority: row.get(4)?,
            weight: row.get(5)?,
            enabled: row.get(6)?,
            cost: rows::cost(&cost),
        });
    }
    Ok(routes)
}

fn providers(c: &Connection, vault: &Vault) -> Result<Vec<Provider>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT id, name, wire, preset, base_url, state, state_reason, approval_ref, countries, options FROM providers
         ORDER BY name, id",
    )?;
    let rows = statement.query_map((), |r| {
        let (countries, options): (String, String) = (r.get(8)?, r.get(9)?);
        Ok(Provider {
            id: r.get(0)?,
            name: r.get(1)?,
            wire: r.get(2)?,
            preset: r.get(3)?,
            base_url: r.get(4)?,
            state: r.get(5)?,
            state_reason: r.get(6)?,
            approval_ref: r.get(7)?,
            countries: Countries::read(&countries),
            options: serde_json::from_str(&options).unwrap_or_default(),
            keys: Vec::new(),
        })
    })?;
    let mut providers = rows.collect::<Result<Vec<Provider>, _>>()?;
    let mut statement = c.prepare_cached(
        "SELECT id, provider_id, label, secret_enc, shown_last4, state FROM provider_keys ORDER BY id",
    )?;
    let mut rows = statement.query(())?;
    while let Some(row) = rows.next()? {
        let owner: ProviderId = row.get(1)?;
        let Some(provider) = providers.iter_mut().find(|p| p.id == owner && p.state != ProviderState::Deleted) else {
            continue;
        };
        let (id, sealed): (i64, Vec<u8>) = (row.get(0)?, row.get(3)?);
        let secret = places::provider_key(id, &provider.base_url)
            .and_then(|place| Ok(vault.open_text(Purpose::Provider, &place, &sealed)?))
            .inspect_err(
                |error| tracing::warn!(provider = provider.name, key = id, %error, "a provider key does not open"),
            )
            .ok();
        provider.keys.push(ProviderKey { id, label: row.get(2)?, secret, last4: row.get(4)?, state: row.get(5)? });
    }
    Ok(providers)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn security_2_a_missing_country_passes_only_where_there_is_no_rule() {
        let id = Country::parse("ID");
        assert!(Countries::read(r#"["*"]"#).serve(None));
        assert!(!Countries::read("[]").serve(id), "an empty list serves nobody");
        let list = Countries::read(r#"["ID","SG"]"#);
        assert!(list.serve(id) && !list.serve(Country::parse("US")) && !list.serve(None));
        assert!(!Countries::read("nonsense").serve(id));
    }
}
