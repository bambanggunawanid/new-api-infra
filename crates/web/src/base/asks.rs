//! What an address asks for: `?days=30&key=…`.

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

/// Names that are read. The longest address of ours has eleven.
const MOST: usize = 50;

/// The query of a page as a structure of texts. An old or an odd address still shows the page: a name that comes twice has
/// its last value, and what cannot be read at all asks for nothing.
pub struct Asks<T>(pub T);

impl<S, T> FromRequestParts<S> for Asks<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Default,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self(read(parts.uri.query().unwrap_or_default())))
    }
}

fn read<T: DeserializeOwned + Default>(query: &str) -> T {
    let pairs = url::form_urlencoded::parse(query.as_bytes()).take(MOST);
    let asked: Map<String, Value> =
        pairs.map(|(name, value)| (name.into_owned(), Value::String(value.into_owned()))).collect();
    serde_json::from_value(Value::Object(asked)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(default)]
    struct Asked {
        days: String,
        key: Option<String>,
    }

    #[test]
    fn a_name_that_comes_twice_has_its_last_value() {
        let asked = |days: &str, key: Option<&str>| Asked { days: days.into(), key: key.map(Into::into) };
        assert_eq!(read::<Asked>("days=30&days=7&other=%FF"), asked("7", None));
        assert_eq!(read::<Asked>("key="), asked("", Some("")));
        assert_eq!(read::<Asked>("a+b=%zz&&=&days=1%201"), asked("1 1", None));
        assert_eq!(read::<Asked>(""), Asked::default());
    }
}
