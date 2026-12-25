//! Reading what a program sends. Every mistake is named: a misspelt field that is silently ignored could mean a key without
//! the limit that somebody wanted.

use std::collections::HashMap;
use std::fmt;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{FromRequestParts, Path};
use axum::http::Request;
use axum::http::request::Parts;
use blance_shapes::Code;
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use serde::Deserialize;
use serde::de::{DeserializeOwned, Deserializer, MapAccess, Visitor};
use serde_json::{Map, Value};

use crate::answer::Refusal;

/// A key with all its limits is much smaller.
pub(crate) const JSON: usize = 64 << 10;
/// A sign-in is a few short fields.
pub(crate) const FORM: usize = 16 << 10;
/// Our own proxy has the whole body before it asks us.
const PATIENCE: Duration = Duration::from_secs(30);

/// The body, when it is not larger than `most`.
pub(crate) async fn body(request: Request<Body>, most: usize) -> Result<Bytes, Refusal> {
    let read = tokio::time::timeout(PATIENCE, Limited::new(request.into_body(), most).collect());
    match read.await {
        Ok(Ok(body)) => Ok(body.to_bytes()),
        Ok(Err(error)) if error.is::<LengthLimitError>() => {
            Err(Refusal::with(Code::RequestTooLarge, format!("The request is larger than {} KB.", most >> 10)))
        }
        Ok(Err(_)) | Err(_) => Err(Refusal::new(Code::RequestTimeout)),
    }
}

/// What stands in the address in place of `{id}`. A text that is not even readable names nothing.
pub(crate) struct At<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for At<T> {
    type Rejection = Refusal;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Refusal> {
        match Path::from_request_parts(parts, state).await {
            Ok(Path(found)) => Ok(Self(found)),
            Err(wrong) if wrong.status().is_client_error() => Err(Refusal::no_such_thing()),
            Err(ours) => Err(Refusal::broken(&ours.body_text())),
        }
    }
}

/// The names and values of a JSON object as they were sent. A map would drop one of two with the same name.
struct Pairs(Vec<(String, Value)>);

impl<'de> Deserialize<'de> for Pairs {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Pairs;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Pairs, A::Error> {
                let mut pairs = Vec::new();
                while let Some(pair) = map.next_entry()? {
                    pairs.push(pair);
                }
                Ok(Pairs(pairs))
            }
        }
        from.deserialize_map(Reader)
    }
}

/// A name that came from outside, short enough to be said back.
fn shown(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(60).collect()
}

fn twice(name: &str) -> Refusal {
    let shown = shown(name);
    Refusal::field(&shown, format!("{shown} is there twice."))
}

/// A field of a JSON body, and what to say when its value has the wrong form.
pub(crate) struct Field {
    pub name: &'static str,
    /// Whether `null` means something here.
    pub null: bool,
    pub says: &'static str,
}

/// Reads a JSON object. `base` holds the fields without which `T` cannot be read.
pub(crate) fn object<T: DeserializeOwned>(body: &[u8], fields: &[Field], base: &[(&str, Value)]) -> Result<T, Refusal> {
    let wrong = |says: &str| Refusal::with(Code::InvalidRequest, says);
    let Pairs(sent) = serde_json::from_slice(body)
        .map_err(|error| wrong(if error.is_data() { "Send a JSON object." } else { "The body is not valid JSON." }))?;
    let base: Map<String, Value> = base.iter().map(|(name, value)| ((*name).to_owned(), value.clone())).collect();
    let mut all = base.clone();
    let mut seen: Vec<&str> = Vec::new();
    for (name, value) in &sent {
        let Some(field) = fields.iter().find(|field| field.name == name) else {
            let shown = shown(name);
            return Err(Refusal::field(&shown, format!("There is no field with the name {shown}.")));
        };
        if seen.contains(&field.name) {
            return Err(twice(name));
        }
        seen.push(field.name);
        let mut alone = base.clone();
        alone.insert(name.clone(), value.clone());
        if (value.is_null() && !field.null) || serde_json::from_value::<T>(Value::Object(alone)).is_err() {
            return Err(Refusal::field(name, field.says));
        }
        all.insert(name.clone(), value.clone());
    }
    serde_json::from_value(Value::Object(all)).map_err(|_| wrong("The body has not the expected form."))
}

/// The fields behind `?`, or of a form. A name that comes twice is refused: two readers could take different ones.
pub(crate) struct Fields(HashMap<String, String>);

impl Fields {
    /// Of an address. Names that this address does not know are refused.
    pub fn of_query(query: Option<&str>, known: &[&str]) -> Result<Self, Refusal> {
        let fields = Self::read(query.unwrap_or_default().as_bytes())?;
        match fields.0.keys().find(|name| !known.contains(&name.as_str())) {
            Some(name) => {
                let shown = shown(name);
                let known = if known.is_empty() { "nothing".to_owned() } else { known.join(", ") };
                Err(Refusal::field(&shown, format!("This address takes {known} behind the question mark.")))
            }
            None => Ok(fields),
        }
    }

    /// Of a form. RFC 6749 wants unknown names to be passed over.
    pub fn of_form(body: &[u8]) -> Result<Self, Refusal> {
        Self::read(body)
    }

    fn read(text: &[u8]) -> Result<Self, Refusal> {
        let mut fields = HashMap::new();
        for (name, value) in url::form_urlencoded::parse(text).take(50) {
            if fields.insert(name.to_string(), value.into_owned()).is_some() {
                return Err(twice(&name));
            }
        }
        Ok(Self(fields))
    }

    /// A value that is not empty.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str).filter(|value| !value.is_empty())
    }

    /// The same, taken out. Empty when it is missing.
    pub fn take(&mut self, name: &str) -> String {
        self.0.remove(name).unwrap_or_default()
    }

    /// A whole number in a range, or `usual` when it is missing.
    pub fn number(&self, name: &str, range: std::ops::RangeInclusive<u32>, usual: u32) -> Result<u32, Refusal> {
        let Some(text) = self.get(name) else { return Ok(usual) };
        let number = text.parse().ok().filter(|n| range.contains(n));
        number.ok_or_else(|| {
            Refusal::field(name, format!("{name} is a whole number from {} to {}.", range.start(), range.end()))
        })
    }
}

#[cfg(test)]
mod tests {
    use blance_shapes::KeyChange;

    use super::*;

    const FIELDS: &[Field] = &[
        Field { name: "version", null: false, says: "version is a number." },
        Field { name: "models", null: true, says: "models is a list." },
        Field { name: "name", null: false, says: "name is text." },
    ];

    fn read(body: &str) -> Result<KeyChange, (Option<String>, String)> {
        object(body.as_bytes(), FIELDS, &[]).map_err(|r| (r.error.param.clone(), r.error.message.clone()))
    }

    #[test]
    fn the_field_that_is_wrong_is_named() {
        let field = |name: &str, says: &str| Err((Some(name.to_owned()), says.to_owned()));
        assert_eq!(read(r#"{"version":"4"}"#), field("version", "version is a number."));
        assert_eq!(read(r#"{"version":4,"modles":[]}"#), field("modles", "There is no field with the name modles."));
        assert_eq!(read(r#"{"name":null}"#), field("name", "name is text."));
        assert_eq!(read(r#"{"version":4,"name":"a","name":"b"}"#), field("name", "name is there twice."));
        assert_eq!(read(r#"{"version":4} {}"#), Err((None, "The body is not valid JSON.".to_owned())));
        assert_eq!(read("[1]"), Err((None, "Send a JSON object.".to_owned())));
        assert_eq!(read("{"), Err((None, "The body is not valid JSON.".to_owned())));
        let change = read(r#"{"version":4,"models":null}"#).unwrap();
        assert_eq!((change.version, change.models), (4, Some(None)), "null removes a limit");
    }

    #[test]
    fn a_name_that_comes_twice_or_is_unknown_is_refused() {
        let query = |text: &str| Fields::of_query(Some(text), &["from", "to"]).map(|_| ()).map_err(|r| r.error.message);
        assert_eq!(query("from=1&to=2"), Ok(()));
        assert_eq!(query("from=1&from=2").unwrap_err(), "from is there twice.");
        assert_eq!(query("form=1").unwrap_err(), "This address takes from, to behind the question mark.");
        assert!(Fields::of_form(b"grant_type=a&strange=b").is_ok());
        assert!(Fields::of_form(b"code=a&code=b").is_err());
    }
}
