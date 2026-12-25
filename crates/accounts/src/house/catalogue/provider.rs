use blance_common::{Country, Ms, ProviderId, Secret};
use blance_store::names::{ProviderState, Wire};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::provider_key::{NewProviderKey, insert};
use super::provider_state::may_serve;
use super::{address, differences, next_version};
use crate::Accounts;
use crate::house::operators::{By, Told};
use crate::house::{Field, OpsError};

/// A provider to be added. It starts switched off (PAR-144).
#[derive(Clone, Debug, PartialEq)]
pub struct NewProvider {
    pub name: String,
    pub wire: Wire,
    /// The name of the preset it was made from, or `custom`.
    pub preset: String,
    pub base_url: String,
    /// `["*"]`: the provider has no rule. Empty: nobody is served until a list is there.
    pub countries: Vec<String>,
    /// The date of the policy that the list was copied from, `2026-12-01`.
    pub policy_date: Option<String>,
    /// Owned by the relay.
    pub options: Value,
    pub remark: String,
}

/// What can be edited without touching a key. The address has a function of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderChange {
    pub name: Option<String>,
    pub countries: Option<Vec<String>>,
    /// An empty text takes the date away.
    pub policy_date: Option<String>,
    pub options: Option<Value>,
    pub remark: Option<String>,
}

/// What the page of a provider shows beside the catalogue.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderDetail {
    pub id: ProviderId,
    pub approval_ref: Option<String>,
    pub approval_at: Option<Ms>,
    pub approval_by: Option<String>,
    pub policy_date: Option<String>,
    pub remark: String,
    pub created_at: Ms,
    /// Send it back with a change.
    pub updated_at: Ms,
    /// `(row, last time it was accepted, last error)` of every key.
    pub keys: Vec<(i64, Option<Ms>, Option<String>)>,
}

/// The row as it is, inside a change.
pub(super) struct Row {
    pub id: ProviderId,
    pub name: String,
    pub base_url: String,
    pub state: ProviderState,
    pub countries: String,
    pub policy_date: Option<String>,
    pub approval_ref: Option<String>,
    updated_at: Ms,
}

impl Row {
    pub(super) fn find(c: &Conn, id: ProviderId) -> Result<Self, OpsError> {
        let sql = "SELECT name, base_url, state, countries, policy_date, approval_ref, updated_at FROM providers
                   WHERE id = ?1 AND state <> 'deleted'";
        c.prepare_cached(sql)?
            .query_row([id], |r| {
                Ok(Self {
                    id,
                    name: r.get(0)?,
                    base_url: r.get(1)?,
                    state: r.get(2)?,
                    countries: r.get(3)?,
                    policy_date: r.get(4)?,
                    approval_ref: r.get(5)?,
                    updated_at: r.get(6)?,
                })
            })
            .optional()?
            .ok_or(OpsError::NotFound("The provider"))
    }

    pub(super) fn seen(self, seen: Ms) -> Result<Self, OpsError> {
        if self.updated_at == seen { Ok(self) } else { Err(OpsError::Changed) }
    }

    /// Counts the version up. Every change of the row or of its keys ends with this.
    pub(super) fn touch(&self, tx: &Tx) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE providers SET updated_at = ?2 WHERE id = ?1")?
            .execute((self.id, next_version(tx.now(), self.updated_at)))?;
        Ok(())
    }

    pub(super) fn target(&self) -> String {
        self.id.0.to_string()
    }

    pub(super) fn set_state(&self, tx: &Tx, state: ProviderState, reason: Option<&str>) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE providers SET state = ?2, state_reason = ?3, state_at = ?4 WHERE id = ?1")?
            .execute((self.id, state, reason, tx.now()))?;
        self.touch(tx)
    }
}

fn name(text: &str) -> Result<String, Field> {
    let name = text.trim();
    let is_right = (1..=60).contains(&name.chars().count()) && !name.chars().any(char::is_control);
    if is_right {
        Ok(name.to_owned())
    } else {
        Err(Field::new("name", "Give the provider a name of up to 60 characters."))
    }
}

/// The list as it is stored, sorted and without doubles.
fn countries(list: &[String]) -> Result<String, Field> {
    if list == ["*"] {
        return Ok(r#"["*"]"#.to_owned());
    }
    let mut codes = Vec::new();
    for text in list.iter().map(|text| text.trim().to_uppercase()).filter(|text| !text.is_empty()) {
        let country = Country::parse(&text)
            .ok_or_else(|| Field::new("countries", format!("{text} is not a country code such as ID.")))?;
        codes.push(country.to_string());
    }
    codes.sort_unstable();
    codes.dedup();
    Ok(json!(codes).to_string())
}

fn policy_date(text: Option<&str>) -> Result<Option<String>, Field> {
    let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) else { return Ok(None) };
    let is_date = text.len() == 10 && Ms::parse(&format!("{text}T00:00:00Z")).is_some();
    if is_date { Ok(Some(text.to_owned())) } else { Err(Field::new("policy_date", "Write the date as 2026-12-31.")) }
}

fn options(value: &Value) -> Result<String, Field> {
    let text = value.to_string();
    if value.is_object() && text.len() <= 8_192 {
        return Ok(text);
    }
    Err(Field::new("options", "The options must be a JSON object of at most 8 KB."))
}

fn taken(error: StoreError) -> OpsError {
    if error.is_duplicate("providers.name") {
        OpsError::wrong("name", "Another provider has this name.")
    } else {
        OpsError::Store(error)
    }
}

impl Accounts {
    /// Adds a provider, switched off. Its keys need a fresh code.
    pub async fn add_provider(
        &self,
        by: By,
        new: NewProvider,
        keys: Vec<NewProviderKey>,
    ) -> Result<ProviderId, OpsError> {
        let loopback = self.config.testing.may_be_local;
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let mut wrong = Vec::new();
            let mut say = |field: Field| wrong.push(field);
            let name = name(&new.name).map_err(&mut say).unwrap_or_default();
            let base_url = address::check(&new.base_url, loopback).map_err(&mut say).unwrap_or_default();
            let countries = countries(&new.countries).map_err(&mut say).unwrap_or_default();
            let date = policy_date(new.policy_date.as_deref()).map_err(&mut say).unwrap_or_default();
            let options = options(&new.options).map_err(&mut say).unwrap_or_default();
            if !wrong.is_empty() {
                return Err(OpsError::Wrong(wrong));
            }
            if !keys.is_empty() {
                acting.stepped()?;
            }
            let id = tx
                .prepare_cached(
                    "INSERT INTO providers (name, wire, preset, base_url, countries, policy_date, options, remark,
                                            created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9)",
                )?
                .insert(rusqlite::params![
                    name,
                    new.wire,
                    new.preset,
                    base_url,
                    countries,
                    date,
                    options,
                    new.remark,
                    tx.now()
                ])
                .map_err(|error| taken(error.into()))?;
            let id = ProviderId(id);
            for key in &keys {
                insert(tx, id, &base_url, key)?;
            }
            let after = json!({"name": name, "wire": new.wire, "base_url": base_url, "keys": keys.len()});
            acting.log(tx, "provider.added", ("provider", &id.0.to_string()), Told::new(after))?;
            Ok(id)
        })
        .await
    }

    /// Changes name, countries, options or remark.
    pub async fn change_provider(
        &self,
        by: By,
        id: ProviderId,
        seen: Ms,
        change: ProviderChange,
    ) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?.seen(seen)?;
            let mut wrong = Vec::new();
            let mut say = |field: Field| wrong.push(field);
            let name = change.name.as_deref().map(name).transpose().map_err(&mut say).unwrap_or_default();
            let list = change.countries.as_deref().map(countries).transpose().map_err(&mut say).unwrap_or_default();
            let date = policy_date(change.policy_date.as_deref()).map_err(&mut say).unwrap_or_default();
            let options = change.options.as_ref().map(options).transpose().map_err(&mut say).unwrap_or_default();
            if !wrong.is_empty() {
                return Err(OpsError::Wrong(wrong));
            }
            if list.is_some() {
                // More countries can mean customers the provider forbids (35-security.md 2).
                acting.stepped()?;
            }
            let serves = matches!(row.state, ProviderState::On);
            let old = facts(tx, id)?;
            tx.prepare_cached(
                "UPDATE providers SET name = coalesce(?2, name), countries = coalesce(?3, countries),
                        policy_date = CASE WHEN ?7 THEN ?4 ELSE policy_date END, options = coalesce(?5, options),
                        remark = coalesce(?6, remark) WHERE id = ?1",
            )?
            .execute((id, &name, &list, &date, &options, &change.remark, change.policy_date.is_some()))
            .map_err(|error| match StoreError::from(error) {
                // The table itself refuses a provider that is on and has no rule.
                error if error.constraint().is_some_and(|text| text.contains("CHECK")) => {
                    OpsError::refused("A provider that is on needs countries and the date of its policy.")
                }
                error => taken(error),
            })?;
            if serves {
                may_serve(tx, id)?;
            }
            row.touch(tx)?;
            let (before, after) = differences(old, facts(tx, id)?);
            acting.log(tx, "provider.changed", ("provider", &row.target()), Told::change(before, after))
        })
        .await
    }

    /// Moves a provider to another address. All its keys are wiped, because a key belongs to the address it was typed for:
    /// a stolen session could otherwise send it elsewhere. The new key comes with the same form.
    ///
    /// Another host is another company, or may be one: the provider is switched off, its approval and the date of its policy
    /// go, and the answer is `true`. The list of countries stays as a proposal, unless it said that there is no rule.
    pub async fn move_provider(
        &self,
        by: By,
        id: ProviderId,
        seen: Ms,
        base_url: String,
        key: NewProviderKey,
    ) -> Result<bool, OpsError> {
        let loopback = self.config.testing.may_be_local;
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?.seen(seen)?;
            let base_url = address::check(&base_url, loopback).map_err(|field| OpsError::Wrong(vec![field]))?;
            acting.stepped()?;
            tx.prepare_cached("DELETE FROM provider_keys WHERE provider_id = ?1")?.execute([id])?;
            tx.prepare_cached("UPDATE providers SET base_url = ?2 WHERE id = ?1")?.execute((id, &base_url))?;
            insert(tx, id, &base_url, &key)?;
            let is_other = !address::is_same_host(&row.base_url, &base_url);
            if is_other {
                tx.prepare_cached(
                    "UPDATE providers SET state = 'off', state_reason = 'it was moved to another host', state_at = ?2,
                            approval_ref = NULL, approval_at = NULL, approval_by = NULL, policy_date = NULL,
                            countries = CASE countries WHEN '[\"*\"]' THEN '[]' ELSE countries END WHERE id = ?1",
                )?
                .execute((id, tx.now()))?;
            }
            row.touch(tx)?;
            let before = json!({"base_url": row.base_url, "state": row.state, "approval": row.approval_ref});
            let new = Row::find(tx, id)?;
            let after =
                json!({"base_url": base_url, "key": "changed", "state": new.state, "approval": new.approval_ref});
            acting.log(tx, "provider.moved", ("provider", &row.target()), Told::change(before, after))?;
            Ok(is_other)
        })
        .await
    }

    /// The facts of a provider that the catalogue does not carry.
    pub async fn provider_detail(&self, id: ProviderId) -> Result<ProviderDetail, OpsError> {
        self.store()
            .read(move |c| {
                let sql = "SELECT id, last_ok_at, last_error FROM provider_keys WHERE provider_id = ?1 ORDER BY id";
                let mut statement = c.prepare_cached(sql)?;
                let keys = statement.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                let keys = keys.collect::<Result<Vec<_>, _>>()?;
                let sql = "SELECT approval_ref, approval_at, approval_by, policy_date, remark, created_at, updated_at
                           FROM providers WHERE id = ?1 AND state <> 'deleted'";
                c.prepare_cached(sql)?
                    .query_row([id], |r| {
                        Ok(ProviderDetail {
                            id,
                            approval_ref: r.get(0)?,
                            approval_at: r.get(1)?,
                            approval_by: r.get(2)?,
                            policy_date: r.get(3)?,
                            remark: r.get(4)?,
                            created_at: r.get(5)?,
                            updated_at: r.get(6)?,
                            keys,
                        })
                    })
                    .optional()?
                    .ok_or(OpsError::NotFound("The provider"))
            })
            .await
    }
}

/// Takes a provider over from the old gateway: switched off, without countries. The error is a sentence for the report.
pub(crate) fn take_over(
    tx: &Tx,
    title: &str,
    wire: Wire,
    base_url: &str,
    keys: &[Secret<String>],
    loopback: bool,
) -> Result<ProviderId, String> {
    let inside = |tx: &Tx| -> Result<ProviderId, OpsError> {
        let title = name(title).map_err(|field| OpsError::Wrong(vec![field]))?;
        let base_url = address::check(base_url, loopback).map_err(|field| OpsError::Wrong(vec![field]))?;
        let sql = "INSERT INTO providers (name, wire, base_url, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)";
        let id = tx.prepare_cached(sql)?.insert((title, wire, &base_url, tx.now()));
        let id = ProviderId(id.map_err(|error| taken(error.into()))?);
        for secret in keys {
            insert(tx, id, &base_url, &NewProviderKey { label: "imported".to_owned(), secret: secret.clone() })?;
        }
        Ok(id)
    };
    inside(tx).map_err(|error| error.to_string())
}

/// What can be edited, for the log.
fn facts(c: &Conn, id: ProviderId) -> Result<Value, StoreError> {
    let sql = "SELECT name, countries, policy_date, options, remark FROM providers WHERE id = ?1";
    Ok(c.prepare_cached(sql)?.query_row([id], |r| {
        let options: Value = serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or_default();
        Ok(json!({
            "name": r.get::<_, String>(0)?,
            "countries": short(&r.get::<_, String>(1)?),
            "policy_date": r.get::<_, Option<String>>(2)?,
            "options": options,
            "remark": r.get::<_, String>(4)?,
        }))
    })?)
}

/// A list of countries for the log: the whole one would be 200 codes.
fn short(json: &str) -> Value {
    let list: Vec<String> = serde_json::from_str(json).unwrap_or_default();
    if list.len() > 20 { json!(format!("{} countries", list.len())) } else { json!(list) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countries_are_codes_or_a_star_alone() {
        let read = |list: &[&str]| countries(&list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
        assert_eq!(read(&["sg", " id", "ID", ""]).unwrap(), r#"["ID","SG"]"#);
        assert_eq!((read(&["*"]).unwrap(), read(&[]).unwrap()), (r#"["*"]"#.to_owned(), "[]".to_owned()));
        for wrong in [&["*", "ID"][..], &["XX"], &["Indonesia"]] {
            assert!(read(wrong).is_err(), "{wrong:?}");
        }
        assert_eq!(policy_date(Some("2026-12-01")).unwrap().as_deref(), Some("2026-12-01"));
        assert!(policy_date(Some("1 December")).is_err() && policy_date(Some(" ")).unwrap().is_none());
        assert_eq!(short(&countries(&["ID".to_owned()]).unwrap()), json!(["ID"]));
    }
}
