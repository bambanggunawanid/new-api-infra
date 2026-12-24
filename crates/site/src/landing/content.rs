//! `content/landing.toml` for one visitor: variants laid over the texts, names filled in.

use serde_json::{Value, json};

use crate::facts::{Facts, Released};
use crate::texts::{TextError, amounts, engine, fill};

const FILE: &str = include_str!("../../content/landing.toml");

/// What decides which words a visitor reads.
#[derive(Clone, Debug, Default)]
pub(super) struct Standing {
    pub signed_in: bool,
    /// Nobody can make an account by themselves.
    pub closed: bool,
    /// How this visitor can pay online.
    pub bank: bool,
    pub crypto: bool,
    pub has_models: bool,
    /// Programs that exist.
    pub released: Released,
    /// Where "Contact us" leads.
    pub contact: String,
}

impl Standing {
    pub const fn can_pay(&self) -> bool {
        self.bank || self.crypto
    }

    /// Later ones win, as the header of the file says.
    fn variants(&self) -> impl Iterator<Item = &'static str> {
        [
            (self.closed, "signup_closed"),
            (self.signed_in, "signed_in"),
            (!self.has_models, "no_models"),
            (!self.can_pay(), "payments_off"),
        ]
        .into_iter()
        .filter_map(|(on, name)| on.then_some(name))
    }
}

/// The words of the page. Names that belong to one line of a calculation still stand in braces.
#[derive(Debug)]
pub(super) struct Content(Value);

/// Names that a line of a calculation fills later.
const LATER: [&str; 4] = ["each", "times", "price", "tokens"];

impl Content {
    pub fn new(facts: &Facts, standing: &Standing) -> Result<Self, TextError> {
        let wrong = |error: &dyn std::fmt::Display| TextError::Landing(error.to_string());
        let table: toml::Table = toml::from_str(FILE).map_err(|error| wrong(&error))?;
        let mut page = serde_json::to_value(table).map_err(|error| wrong(&error))?;
        let variants = page.as_object_mut().and_then(|p| p.remove("variants")).unwrap_or_default();
        for name in standing.variants() {
            let variant =
                variants.get(name).ok_or_else(|| TextError::Landing(format!("there is no variant {name}")))?;
            lay_over(&mut page, variant)
                .map_err(|at| TextError::Landing(format!("{name} names {at}, which is not there")))?;
        }
        let ways = match (standing.bank, standing.crypto) {
            (true, true) => "bank_and_crypto",
            (false, true) => "crypto",
            _ => "bank",
        };
        let ways = page.pointer(&format!("/credit/ways/{ways}")).cloned().unwrap_or_default();
        let mut names = serde_json::to_value(facts).map_err(|error| wrong(&error))?;
        names["ways"] = ways;
        names["can_pay"] = json!(standing.can_pay());
        // Somebody who can pay only with crypto begins at its smallest amount.
        if standing.crypto && !standing.bank {
            names["pay"]["min"] = json!(facts.pay.crypto_min);
        }
        for name in LATER {
            names[name] = json!(format!("{{{{ {name} }}}}"));
        }
        let env = engine();
        each_text(&mut page, &mut |text| {
            if text.contains("{{") || text.contains("{%") {
                *text = fill(&env, "landing.toml", text, &names)?;
            }
            // None of the samples of code on this page has an amount in it.
            *text = amounts(text);
            Ok(())
        })?;
        if !(standing.bank && standing.crypto) {
            page["credit"]["amounts_crypto"] = json!("");
        }
        Ok(Self(page))
    }

    /// A text by its place: `/receipt/input_line`.
    pub fn text(&self, place: &str) -> Result<&str, TextError> {
        self.0.pointer(place).and_then(Value::as_str).ok_or_else(|| TextError::Landing(format!("{place} is no text")))
    }

    pub fn number(&self, place: &str) -> u64 {
        self.0.pointer(place).and_then(Value::as_u64).unwrap_or(0)
    }

    pub fn list(&self, place: &str) -> &[Value] {
        self.0.pointer(place).and_then(Value::as_array).map_or(&[], Vec::as_slice)
    }

    pub fn into_value(self) -> Value {
        self.0
    }
}

/// Lays a variant over the page. In a list the entry with the same `id` is meant, and `hide` takes entries away.
fn lay_over(page: &mut Value, over: &Value) -> Result<(), String> {
    for (name, new) in over.as_object().into_iter().flatten() {
        if name == "hide" {
            let ids: Vec<&str> = new.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let items = page.get_mut("items").and_then(Value::as_array_mut).ok_or("items")?;
            items.retain(|item| !ids.iter().any(|id| item["id"] == *id));
            continue;
        }
        let old = page.get_mut(name).ok_or_else(|| name.clone())?;
        match (old, new) {
            (Value::Array(items), Value::Object(entries)) => {
                for (id, entry) in entries {
                    let item = items.iter_mut().find(|item| item["id"] == id.as_str());
                    // An entry that another variant has taken away needs no other words.
                    if let Some(item) = item {
                        lay_over(item, entry)?;
                    }
                }
            }
            (old @ Value::Object(_), Value::Object(_)) => lay_over(old, new)?,
            (old, new) => *old = new.clone(),
        }
    }
    Ok(())
}

fn each_text(value: &mut Value, act: &mut impl FnMut(&mut String) -> Result<(), TextError>) -> Result<(), TextError> {
    match value {
        Value::String(text) => act(text),
        Value::Array(items) => items.iter_mut().try_for_each(|item| each_text(item, act)),
        Value::Object(map) => map.values_mut().try_for_each(|item| each_text(item, act)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::facts::From;

    fn facts() -> Facts {
        let settings = blance_store::settings::Settings::default();
        Facts::new(From {
            settings: &settings,
            site: "https://example.com".to_owned(),
            api: "https://api.example.com".to_owned(),
            listed: Vec::new(),
            open: crate::facts::Doors::default(),
            released: Released::default(),
            bot_chat: false,
            now: blance_common::Ms::new(1_798_009_200_000),
        })
    }

    fn open() -> Standing {
        Standing { bank: true, has_models: true, ..Standing::default() }
    }

    #[test]
    fn every_mix_of_variants_has_all_its_words() {
        for n in 0..64_u8 {
            let bit = |at: u8| n & (1 << at) != 0;
            let standing = Standing {
                signed_in: bit(0),
                closed: bit(1),
                bank: bit(2),
                crypto: bit(3),
                has_models: bit(4),
                ..Standing::default()
            };
            let content = Content::new(&facts(), &standing).unwrap();
            let mut left = Vec::new();
            let mut page = content.into_value();
            each_text(&mut page, &mut |text| {
                let rest = LATER.iter().fold(text.clone(), |t, name| t.replace(&format!("{{{{ {name} }}}}"), ""));
                if rest.contains("{{") {
                    left.push(text.clone());
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(left, Vec::<String>::new());
        }
    }

    #[test]
    fn par_175_a_closed_door_has_other_words() {
        let closed = Content::new(&facts(), &Standing { closed: true, ..open() }).unwrap();
        assert_eq!(closed.text("/hero/primary").unwrap(), "Sign in");
        assert_eq!(closed.list("/steps/items")[0]["title"], "Request an account");
        let both = Content::new(&facts(), &Standing { closed: true, signed_in: true, ..open() }).unwrap();
        assert_eq!(both.text("/hero/primary").unwrap(), "Create a key", "a session wins over a closed door");
        assert_eq!(both.list("/steps/items").len(), 3);
        assert!(both.text("/steps/title").unwrap().starts_with("Three"));
        assert_eq!(closed.list("/steps/items").len(), 4);
    }

    #[test]
    fn par_174_only_the_ways_that_are_open_are_named() {
        let text = |standing: &Standing| Content::new(&facts(), standing).unwrap().into_value().to_string();
        assert!(!text(&open()).contains("crypto\",") && !text(&open()).contains("With crypto the"));
        let page = Content::new(&facts(), &Standing { crypto: true, bank: false, ..open() }).unwrap();
        assert!(page.text("/credit/text").unwrap().contains("Pay with crypto (USDT or USDC)."));
        assert!(page.text("/credit/amounts").unwrap().contains("from Rp\u{a0}50.000 to"));
        let both = Content::new(&facts(), &Standing { crypto: true, ..open() }).unwrap();
        assert!(both.text("/credit/amounts_crypto").unwrap().contains("Rp\u{a0}50.000"));
        let off = Content::new(&facts(), &Standing { bank: false, ..open() }).unwrap();
        assert_eq!(off.text("/credit/title").unwrap(), "Contact us to buy credit");
        let question = off.list("/questions").iter().find(|q| q["id"] == "pay").unwrap();
        assert!(question["answer"].as_str().unwrap().contains("not available at the moment"));
    }

    #[test]
    fn a_variant_that_names_nothing_is_a_mistake() {
        let mut page = json!({"a": {"b": "1"}});
        assert_eq!(lay_over(&mut page, &json!({"a": {"c": "2"}})), Err("c".to_owned()));
    }
}
