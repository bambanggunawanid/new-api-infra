//! Forms: a handler gets one only after it was checked where it comes from and whether its token is right.

use std::time::Duration;

use axum::extract::{FromRequest, Request};
use axum::http::{HeaderMap, StatusCode, header};
use blance_common::Secret;
use blance_money::text::{ParseAmountError, parse_rupiah};
use blance_money::{AmountError, Micros};
use bytes::Bytes;
use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value};

use super::answer::Answer;
use super::front::Front;
use super::who::Who;

/// No form of ours comes near this.
pub(super) const MOST: usize = 64 * 1024;
/// Text that a script sends: a talk in the Playground.
const MOST_BY_SCRIPT: usize = 256 * 1024;
/// Fields of one form. The longest list is that of the models a key may use.
const MOST_FIELDS: usize = 2_000;
/// Our own proxy has the whole form before it asks us. Without an end, half a form would hold up a server that stops.
const PATIENCE: Duration = Duration::from_secs(30);

/// A form that was sent by one of our own pages.
///
/// `F` is a structure with the names of the fields. Give it `#[serde(default)]`: a field that somebody left out is an
/// empty text and gets its own sentence. Fields hold what was typed, so that the form can be shown again. For boxes and
/// lists there are [`ticked`] and [`many`]; `()` is a form of which only the button counts. A field that comes twice where one is expected is no form of ours: 403.
pub struct Sent<W, F> {
    pub who: W,
    pub fields: F,
    /// The value of `_once`: the same form sent twice counts once. Give it to the function that makes something.
    pub once: Option<String>,
}

/// JSON that a script of ours sent, with the token in the header `x-csrf-token`.
pub struct SentByScript<W, T> {
    pub who: W,
    pub body: T,
}

/// Arguments of a handler whose last one is a checked form. [`Pages::post`](super::Pages::post) takes no other.
pub trait TakesForm {}

macro_rules! take_form {
    ($([$($before:ident)*])*) => {$(
        impl<M, $($before,)* W, F> TakesForm for (M, $($before,)* Sent<W, F>,) {}
        impl<M, $($before,)* W, T> TakesForm for (M, $($before,)* SentByScript<W, T>,) {}
    )*};
}
take_form!([] [A] [A B] [A B C]);

impl<S, W, F> FromRequest<S> for Sent<W, F>
where
    S: Send + Sync,
    W: Who,
    F: DeserializeOwned + Send,
{
    type Rejection = Answer;

    async fn from_request(request: Request, _: &S) -> Result<Self, Answer> {
        let (front, headers, body) = open(request, MOST).await?;
        let is_form = is_kind(&headers, "application/x-www-form-urlencoded");
        let fields = is_form.then(|| read(&body)).flatten();
        let back = fields.as_ref().and_then(|fields| fields.get("return_to")).and_then(Value::as_str);
        let mut who = W::enter_to(front, back.unwrap_or_default()).await?;
        let mut fields = fields.ok_or_else(out_of_date)?;
        let mut take = |name: &str| match fields.remove(name) {
            Some(Value::String(text)) => Some(text),
            _ => None,
        };
        who.check(&take("_csrf").unwrap_or_default())?;
        let is_token = |text: &String| {
            (16..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        };
        let once = take("_once").filter(is_token);
        let proof = take("_proof").filter(|text| !text.is_empty() && text.len() <= 1_024);
        // `()` stands for a form of which only the button counts.
        let fields = serde_json::from_value(Value::Object(fields)).or_else(|_| serde_json::from_value(Value::Null));
        let fields = fields.map_err(|_| out_of_date())?;
        if let Some(proof) = proof {
            who.prove(Secret::new(proof)).await?;
        }
        Ok(Self { who, fields, once })
    }
}

impl<S, W, T> FromRequest<S> for SentByScript<W, T>
where
    S: Send + Sync,
    W: Who,
    T: DeserializeOwned + Send,
{
    type Rejection = Answer;

    async fn from_request(request: Request, _: &S) -> Result<Self, Answer> {
        let (front, headers, body) = open(request, MOST_BY_SCRIPT).await?;
        let who = W::enter(front).await?;
        who.check(headers.get("x-csrf-token").and_then(|token| token.to_str().ok()).unwrap_or_default())?;
        if !is_kind(&headers, "application/json") {
            return Err(out_of_date());
        }
        let body = serde_json::from_slice(&body).map_err(|_| Answer::bare(StatusCode::BAD_REQUEST))?;
        Ok(Self { who, body })
    }
}

fn out_of_date() -> Answer {
    Answer::bare(StatusCode::FORBIDDEN)
}

async fn open(request: Request, most: usize) -> Result<(Front, HeaderMap, Bytes), Answer> {
    let (parts, body) = request.into_parts();
    let front = parts.extensions.get::<Front>().cloned().ok_or_else(|| Answer::broken(&"a form outside of `Pages`"))?;
    let says: Option<usize> = parts.headers.get(header::CONTENT_LENGTH).and_then(|n| n.to_str().ok()?.parse().ok());
    if says.is_some_and(|length| length > most) {
        return Err(Answer::bare(StatusCode::PAYLOAD_TOO_LARGE));
    }
    let body = tokio::time::timeout(PATIENCE, axum::body::to_bytes(body, most)).await;
    let body = body.map_err(|_| Answer::bare(StatusCode::REQUEST_TIMEOUT))?;
    Ok((front, parts.headers, body.map_err(|_| Answer::bare(StatusCode::PAYLOAD_TOO_LARGE))?))
}

fn is_kind(headers: &HeaderMap, kind: &str) -> bool {
    let said = headers.get(header::CONTENT_TYPE).and_then(|said| said.to_str().ok()).unwrap_or_default();
    said.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case(kind)
}

/// The fields by name. A name that comes more than once has a list.
fn read(body: &[u8]) -> Option<Map<String, Value>> {
    let mut out = Map::new();
    for (count, (name, value)) in url::form_urlencoded::parse(body).enumerate() {
        if count >= MOST_FIELDS {
            return None;
        }
        // Browsers send the lines of a text with CR and LF.
        let value = Value::String(value.replace("\r\n", "\n"));
        match out.get_mut(name.as_ref()) {
            None => {
                out.insert(name.into_owned(), value);
            }
            Some(Value::Array(list)) => list.push(value),
            Some(first) => *first = Value::Array(vec![first.take(), value]),
        }
    }
    Some(out)
}

/// An amount in rupiah as people type it, or the sentence that stands at its field.
pub fn amount(typed: &str) -> Result<Micros, &'static str> {
    parse_rupiah(typed).map_err(|error| match error {
        ParseAmountError::Empty => "Write an amount, such as 75.000.",
        ParseAmountError::NotAnAmount => "Write whole rupiah, such as 75.000.",
        ParseAmountError::Amount(AmountError::NotPositive) => "The amount has to be above Rp\u{a0}0.",
        ParseAmountError::Amount(AmountError::TooLarge) => "Write at most Rp\u{a0}1.000.000.000.",
    })
}

/// `#[serde(deserialize_with = "many")]` for a field that can come any number of times: boxes with one name.
pub fn many<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<String>, D::Error> {
    match Value::deserialize(from)? {
        Value::String(one) => Ok(vec![one]),
        Value::Array(list) => list
            .into_iter()
            .map(|value| match value {
                Value::String(text) => Ok(text),
                _ => Err(D::Error::custom("not a text")),
            })
            .collect(),
        _ => Err(D::Error::custom("not a text")),
    }
}

/// `#[serde(deserialize_with = "ticked")]` for one box: it comes with any value, or not at all.
pub fn ticked<'de, D: Deserializer<'de>>(from: D) -> Result<bool, D::Error> {
    String::deserialize(from).map(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Default, PartialEq, Deserialize)]
    #[serde(default)]
    struct Fields {
        name: String,
        #[serde(deserialize_with = "many")]
        models: Vec<String>,
        #[serde(deserialize_with = "ticked")]
        terms: bool,
    }

    fn fields(body: &str) -> Option<Fields> {
        serde_json::from_value(Value::Object(read(body.as_bytes())?)).ok()
    }

    #[test]
    fn a_form_holds_what_was_typed() {
        let form = fields("name=a+%26+b%0D%0Ac&models=x&models=y&terms=yes&other=1").unwrap();
        assert_eq!((form.name.as_str(), form.terms), ("a & b\nc", true));
        assert_eq!(form.models, ["x", "y"]);
        assert_eq!(fields("models=x").unwrap().models, ["x"]);
        assert_eq!(fields(""), Some(Fields::default()));
    }

    #[test]
    fn a_wrong_amount_is_answered_with_what_to_write() {
        for (typed, says) in [
            ("", "Write an amount, such as 75.000."),
            ("0", "The amount has to be above Rp\u{a0}0."),
            ("abc", "Write whole rupiah, such as 75.000."),
            ("-5", "Write whole rupiah, such as 75.000."),
            ("2.000.000.000", "Write at most Rp\u{a0}1.000.000.000."),
            ("999.999.999.999.999.999.999", "Write at most Rp\u{a0}1.000.000.000."),
        ] {
            assert_eq!(amount(typed), Err(says), "{typed}");
        }
        assert_eq!(amount("Rp 75.000"), Ok(Micros::rupiah(75_000)));
    }

    #[test]
    fn a_field_that_comes_twice_or_a_thousand_fields_are_no_form_of_ours() {
        assert_eq!(fields("name=a&name=b"), None);
        assert_eq!(fields(&"a=1&".repeat(MOST_FIELDS + 1)), None);
    }
}
