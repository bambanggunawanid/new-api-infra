//! Who asked for what: requests by key and by model, for drawings in the colours of the keys.

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap};

use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId, Ms};
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use rusqlite::params_from_iter;
use serde::Serialize;

use crate::names::Names;
use crate::sql::{count, sum};
use crate::{Bar, RequestFilter};

/// What one key asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeyUse {
    pub id: Id<Key>,
    pub name: String,
    pub tile: u32,
    /// Refused ones are among them.
    pub requests: u64,
}

/// The requests of a period by key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct KeysUsed {
    /// Those with the most requests, the largest first.
    pub keys: Vec<KeyUse>,
    /// For each bar of the list the requests of these keys, in the same order. What is missing belongs to other keys.
    pub bars: Vec<Vec<u64>>,
}

/// What one model was used for, and by which keys.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelUse {
    /// Its id, `claude-sonnet-5-6`.
    pub name: String,
    pub requests: u64,
    pub amount_idr_micro: Micros,
    /// The largest amount first.
    pub by: Vec<ModelPart>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct ModelPart {
    pub tile: u32,
    pub requests: u64,
    pub amount_idr_micro: Micros,
}

/// Who sent the requests of the bars of [`requests`](crate::requests), which are for key and model of the filter
/// whatever state or cause it names. At most `most` keys by name.
pub fn keys_used(
    c: &Conn,
    who: &Customer,
    filter: &RequestFilter,
    bars: &[Bar],
    most: usize,
) -> Result<KeysUsed, StoreError> {
    let filter = RequestFilter { state: None, cause: None, ..filter.clone() };
    let query = filter.query(c, who)?;
    let mut all: HashMap<KeyId, (u64, BTreeMap<Ms, u64>)> = HashMap::new();
    let (hours, refusals) = (query.of_hours(), query.of_refusals());
    for (sql, conditions) in [
        (
            format!("SELECT h.hour, h.key_id, sum(h.requests) FROM {} {} GROUP BY 1, 2", query.hours(), hours.text()),
            hours,
        ),
        (format!("SELECT f.hour, f.key_id, sum(f.count) FROM refusals f {} GROUP BY 1, 2", refusals.text()), refusals),
    ] {
        let mut statement = c.prepare_cached(&sql)?;
        let mut rows = statement.query(params_from_iter(conditions.values()))?;
        while let Some(row) = rows.next()? {
            let (key, requests) = all.entry(row.get(1)?).or_default();
            let times = count(row, 2)?;
            *key += times;
            *requests.entry(row.get(0)?).or_default() += times;
        }
    }
    // The counts of an hour in which too many causes came belong to no key.
    all.remove(&KeyId(0));
    let mut all: Vec<_> = all.into_iter().filter(|(_, (requests, _))| *requests > 0).collect();
    all.sort_by_key(|(key, (requests, _))| (Reverse(*requests), *key));
    all.truncate(most);
    let mut names = Names::read(c, who.user, all.iter().map(|(key, _)| *key))?;
    let mut used = KeysUsed { keys: Vec::new(), bars: vec![Vec::new(); bars.len()] };
    for (key, (requests, hours)) in all {
        let Some(name) = names.take(key) else { continue };
        let mut of_bars = vec![0; bars.len()];
        for (hour, times) in hours {
            let place = bars.partition_point(|bar| bar.at <= hour).checked_sub(1);
            if let Some(bar) = place.and_then(|at| of_bars.get_mut(at)) {
                *bar += times;
            }
        }
        used.bars.iter_mut().zip(of_bars).for_each(|(bar, times)| bar.push(times));
        used.keys.push(KeyUse { id: name.id, name: name.name, tile: name.tile, requests });
    }
    Ok(used)
}

/// Requests that ended and what they cost, by model and key, the dearest model first. For period, key and model of the
/// filter; it has no state.
pub fn models_used(c: &Conn, who: &Customer, filter: &RequestFilter) -> Result<Vec<ModelUse>, StoreError> {
    let query = filter.query(c, who)?;
    let conditions = query.of_hours();
    let sql = format!(
        "SELECT h.model_id, h.key_id, sum(h.requests), sum(h.cost) FROM {} {} GROUP BY 1, 2",
        query.hours(),
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows: Vec<(blance_common::ModelId, KeyId, u64, Micros)> = statement
        .query_map(params_from_iter(conditions.values()), |r| Ok((r.get(0)?, r.get(1)?, count(r, 2)?, sum(r, 3)?)))?
        .collect::<Result<_, _>>()?;
    let names = Names::read(c, who.user, rows.iter().map(|row| row.1))?;
    let catalogue = c.catalogue();
    let mut models: BTreeMap<_, ModelUse> = BTreeMap::new();
    for (model, key, requests, amount) in rows {
        let of = models.entry(model).or_insert_with(|| ModelUse {
            name: catalogue.model_by_id(model).map_or_else(String::new, |model| model.slug.clone()),
            requests: 0,
            amount_idr_micro: Micros::ZERO,
            by: Vec::new(),
        });
        of.requests += requests;
        of.amount_idr_micro = of.amount_idr_micro.saturating_add(amount);
        let tile = names.of(key).map_or(0, |name| name.tile);
        of.by.push(ModelPart { tile, requests, amount_idr_micro: amount });
    }
    let mut models: Vec<ModelUse> = models.into_values().filter(|model| model.requests > 0).collect();
    for model in &mut models {
        model.by.sort_by_key(|part| (Reverse(part.amount_idr_micro), Reverse(part.requests), part.tile));
    }
    models.sort_by(|a, b| (b.amount_idr_micro, b.requests, &a.name).cmp(&(a.amount_idr_micro, a.requests, &b.name)));
    Ok(models)
}
