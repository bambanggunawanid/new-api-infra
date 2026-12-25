use blance_common::{ModelId, Ms};
use blance_store::names::{ModelKind, ModelState};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::{differences, next_version};
use crate::Accounts;
use crate::house::operators::{By, Told};
use crate::house::{Field, OpsError};

/// A model to be sold. It starts switched off and needs a price and a route before it can be served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewModel {
    /// The name customers send. It never changes: keys that are limited to models name it.
    pub slug: String,
    pub kind: ModelKind,
    pub facts: ModelChange,
}

/// Everything about a model that can change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelChange {
    pub name: String,
    pub maker: String,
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
    /// `vision`, `pdf`, `tools`, `json`, `thinking`, `sampling`, `auto_cache`, `gift` …
    pub features: Vec<String>,
    /// When the maker switches the model off.
    pub retires_at: Option<Ms>,
    pub sort: i64,
}

impl Default for ModelChange {
    fn default() -> Self {
        Self {
            name: String::new(),
            maker: String::new(),
            description: String::new(),
            context_tokens: 200_000,
            max_output: 64_000,
            default_output: 32_000,
            tool_overhead: 1_000,
            image_tokens: 4_784,
            min_tokens_per_s: 30,
            features: Vec::new(),
            retires_at: None,
            sort: 100,
        }
    }
}

/// More tokens than any model has: a number above this is a typing error.
const MOST_TOKENS: u64 = 100_000_000;

impl ModelChange {
    fn check(&self, kind: ModelKind) -> Result<(), OpsError> {
        let mut wrong = Vec::new();
        let mut say = |name: &'static str, says: &str| wrong.push(Field::new(name, says));
        let is_text = |text: &str, most: usize| {
            let text = text.trim();
            !text.is_empty() && text.chars().count() <= most && !text.chars().any(char::is_control)
        };
        if !is_text(&self.name, 80) {
            say("name", "Give the model a name of up to 80 characters.");
        }
        if !is_text(&self.maker, 60) {
            say("maker", "Write who makes the model, up to 60 characters.");
        }
        if self.description.chars().count() > 500 {
            say("description", "Use at most 500 characters.");
        }
        if !(1..=MOST_TOKENS).contains(&self.context_tokens) {
            say("context_tokens", "Write how many tokens the model can read.");
        }
        if self.max_output > self.context_tokens || (self.max_output == 0 && kind == ModelKind::Chat) {
            say("max_output", "The longest answer is above 0 and not larger than what the model can read.");
        }
        if self.default_output > self.max_output || (self.default_output == 0 && kind == ModelKind::Chat) {
            say("default_output", "The usual limit is above 0 and not larger than the longest answer.");
        }
        if self.tool_overhead > MOST_TOKENS || self.image_tokens > MOST_TOKENS || self.min_tokens_per_s > 100_000 {
            say("image_tokens", "One of the numbers for tools, images or speed is too large.");
        }
        let is_feature = |text: &String| {
            (1..=30).contains(&text.len())
                && text.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        if self.features.len() > 40 || !self.features.iter().all(is_feature) {
            say("features", "Features are single words such as vision or auto_cache.");
        }
        if wrong.is_empty() { Ok(()) } else { Err(OpsError::Wrong(wrong)) }
    }

    fn write(&self, tx: &Tx, id: ModelId, version: Ms) -> Result<(), StoreError> {
        let number = |count: u64| i64::try_from(count).unwrap_or(i64::MAX);
        let mut features = self.features.clone();
        features.sort_unstable();
        features.dedup();
        tx.prepare_cached(
            "UPDATE models SET name = ?2, maker = ?3, description = ?4, context_tokens = ?5, max_output = ?6,
                    default_output = ?7, tool_overhead = ?8, image_tokens = ?9, min_tokens_per_s = ?10, features = ?11,
                    retires_at = ?12, sort = ?13, updated_at = ?14 WHERE id = ?1",
        )?
        .execute(rusqlite::params![
            id,
            self.name.trim(),
            self.maker.trim(),
            self.description.trim(),
            number(self.context_tokens),
            number(self.max_output),
            number(self.default_output),
            number(self.tool_overhead),
            number(self.image_tokens),
            number(self.min_tokens_per_s),
            json!(features).to_string(),
            self.retires_at,
            self.sort,
            version,
        ])?;
        Ok(())
    }

    /// The facts in the table now.
    fn read(c: &Conn, id: ModelId) -> Result<Self, StoreError> {
        let sql = "SELECT name, maker, description, context_tokens, max_output, default_output, tool_overhead,
                          image_tokens, min_tokens_per_s, features, retires_at, sort FROM models WHERE id = ?1";
        let count =
            |r: &rusqlite::Row<'_>, at: usize| Ok::<_, rusqlite::Error>(r.get::<_, i64>(at)?.max(0).unsigned_abs());
        Ok(c.prepare_cached(sql)?.query_row([id], |r| {
            Ok(Self {
                name: r.get(0)?,
                maker: r.get(1)?,
                description: r.get(2)?,
                context_tokens: count(r, 3)?,
                max_output: count(r, 4)?,
                default_output: count(r, 5)?,
                tool_overhead: count(r, 6)?,
                image_tokens: count(r, 7)?,
                min_tokens_per_s: count(r, 8)?,
                features: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
                retires_at: r.get(10)?,
                sort: r.get(11)?,
            })
        })?)
    }

    /// Every field, so that the log misses none.
    fn show(&self) -> Value {
        let mut features = self.features.clone();
        features.sort_unstable();
        json!({
            "name": self.name.trim(),
            "maker": self.maker.trim(),
            "description": self.description.trim(),
            "context_tokens": self.context_tokens,
            "max_output": self.max_output,
            "default_output": self.default_output,
            "tool_overhead": self.tool_overhead,
            "image_tokens": self.image_tokens,
            "min_tokens_per_s": self.min_tokens_per_s,
            "features": features,
            "retires_at": self.retires_at,
            "sort": self.sort,
        })
    }
}

/// The row as it is, inside a change.
pub(super) struct Row {
    pub id: ModelId,
    pub slug: String,
    kind: ModelKind,
    state: ModelState,
    updated_at: Ms,
}

impl Row {
    pub(super) fn find(c: &Conn, id: ModelId) -> Result<Self, OpsError> {
        let sql = "SELECT slug, kind, state, updated_at FROM models WHERE id = ?1";
        c.prepare_cached(sql)?
            .query_row([id], |r| {
                Ok(Self { id, slug: r.get(0)?, kind: r.get(1)?, state: r.get(2)?, updated_at: r.get(3)? })
            })
            .optional()?
            .ok_or(OpsError::NotFound("The model"))
    }

    /// Nothing happens when somebody has changed it since the page was made.
    pub(super) fn seen(&self, seen: Ms) -> Result<(), OpsError> {
        if self.updated_at == seen { Ok(()) } else { Err(OpsError::Changed) }
    }

    pub(super) fn touch(&self, tx: &Tx) -> Result<(), StoreError> {
        tx.prepare_cached("UPDATE models SET updated_at = ?2 WHERE id = ?1")?
            .execute((self.id, next_version(tx.now(), self.updated_at)))?;
        Ok(())
    }
}

/// Letters, digits and the few signs that makers use; at most 100 characters, as a request may name.
fn slug(text: &str) -> Result<String, OpsError> {
    let slug = text.trim();
    let is_right = (1..=100).contains(&slug.len())
        && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':' | b'/'))
        && slug.starts_with(|c: char| c.is_ascii_alphanumeric());
    if is_right {
        return Ok(slug.to_owned());
    }
    Err(OpsError::wrong("slug", "Use letters, digits and - _ . : / for the id, at most 100 characters."))
}

/// What must be there before customers can ask for a model (PAR-159).
fn may_be_served(c: &Conn, id: ModelId) -> Result<(), OpsError> {
    let has =
        |sql: &str| -> Result<bool, StoreError> { Ok(c.prepare_cached(sql)?.query_row((id, c.now()), |r| r.get(0))?) };
    if !has("SELECT EXISTS (SELECT 1 FROM prices WHERE model_id = ?1 AND starts_at <= ?2)")? {
        return Err(OpsError::refused("Set a price first. A model without a price in force cannot be served."));
    }
    if !has("SELECT EXISTS (SELECT 1 FROM routes WHERE model_id = ?1 AND enabled = 1 AND ?2 > 0)")? {
        return Err(OpsError::refused("Say which provider serves this model first."));
    }
    Ok(())
}

impl Accounts {
    /// Adds a model, switched off.
    pub async fn add_model(&self, by: By, new: NewModel) -> Result<ModelId, OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let slug = slug(&new.slug)?;
            new.facts.check(new.kind)?;
            let id = tx
                .prepare_cached(
                    "INSERT INTO models (slug, name, maker, kind, context_tokens, max_output, default_output, created_at,
                                         updated_at) VALUES (?1, '', '', ?2, 1, 0, 0, ?3, ?3)",
                )?
                .insert((&slug, new.kind, tx.now()))
                .map_err(|error| match StoreError::from(error) {
                    error if error.is_duplicate("models.slug") => {
                        OpsError::wrong("slug", "There is a model with this id already.")
                    }
                    error => error.into(),
                })?;
            let id = ModelId(id);
            new.facts.write(tx, id, tx.now())?;
            acting.log(tx, "model.added", ("model", &slug), Told::new(new.facts.show()))?;
            Ok(id)
        })
        .await
    }

    /// Changes everything about a model except its id, its state and its prices. `seen` is `updated_at` of the page.
    pub async fn change_model(&self, by: By, id: ModelId, seen: Ms, change: ModelChange) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            acting.owner()?;
            let row = Row::find(tx, id)?;
            row.seen(seen)?;
            change.check(row.kind)?;
            let before = ModelChange::read(tx, id)?;
            change.write(tx, id, next_version(tx.now(), row.updated_at))?;
            let (before, after) = differences(before.show(), change.show());
            acting.log(tx, "model.changed", ("model", &row.slug), Told::change(before, after))
        })
        .await
    }

    /// Serves a model, serves it without listing it, or switches it off. Staff can only switch off.
    pub async fn switch_model(&self, by: By, id: ModelId, state: ModelState) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let row = Row::find(tx, id)?;
            if state != ModelState::Off {
                acting.may_undo(tx, "model.switched", ("model", &row.slug), state.as_str())?;
            }
            acting.is_a_change(row.state != state)?;
            if state != ModelState::Off {
                may_be_served(tx, id)?;
            }
            tx.prepare_cached("UPDATE models SET state = ?2 WHERE id = ?1")?.execute((id, state))?;
            row.touch(tx)?;
            let told = Told::change(json!({"state": row.state}), json!({"state": state}));
            acting.log(tx, "model.switched", ("model", &row.slug), told)
        })
        .await
    }

    /// The version of a model that a page must send back with a change.
    pub async fn model_version(&self, id: ModelId) -> Result<Ms, OpsError> {
        self.store().read(move |c| Ok(Row::find(c, id)?.updated_at)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_facts_of_a_model_must_fit_together() {
        let good = ModelChange { name: "Sample".to_owned(), maker: "Maker".to_owned(), ..ModelChange::default() };
        assert!(good.check(ModelKind::Chat).is_ok());
        let wrong = |change: fn(&mut ModelChange)| {
            let mut facts = good.clone();
            change(&mut facts);
            match facts.check(ModelKind::Chat) {
                Err(OpsError::Wrong(fields)) => fields.iter().map(|f| f.name).collect::<Vec<_>>(),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(wrong(|m| m.name = " ".to_owned()), ["name"]);
        assert_eq!(wrong(|m| m.default_output = 64_001), ["default_output"]);
        assert_eq!(wrong(|m| m.max_output = 0), ["max_output", "default_output"]);
        assert_eq!(wrong(|m| m.context_tokens = 0), ["context_tokens", "max_output"]);
        assert_eq!(wrong(|m| m.features = vec!["Vision!".to_owned()]), ["features"]);
        let embedding = ModelChange { max_output: 0, default_output: 0, ..good };
        assert!(embedding.check(ModelKind::Embedding).is_ok());
    }

    #[test]
    fn the_id_of_a_model_is_what_a_request_may_name() {
        for good in ["sample-5.6", "maker/sample:free", "a"] {
            assert!(slug(good).is_ok(), "{good}");
        }
        for wrong in ["", "-a", "a b", "ä", &"x".repeat(101)] {
            assert!(slug(wrong).is_err(), "{wrong}");
        }
    }
}
