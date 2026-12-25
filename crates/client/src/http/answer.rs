use std::time::Duration;

use blance_common::{Id, Req};
use blance_shapes::{Code, ErrorDetail};
use bytes::{Bytes, BytesMut};
use reqwest::Response;
use reqwest::header::HeaderMap;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::time::Instant;

use super::{Base, trouble};
use crate::text::{clean_value, short_line};
use crate::{Error, Refused};

/// Longer sentences are not ours.
const LONGEST_MESSAGE: usize = 600;

/// Reads a body up to `most` bytes, all of it before `until`.
pub(crate) async fn read_all(mut response: Response, base: &Base, most: usize, until: Instant) -> Result<Bytes, Error> {
    let too_large = || Error::TooLarge(base.host().to_owned());
    if response.content_length().is_some_and(|length| length > most as u64) {
        return Err(too_large());
    }
    let mut body = BytesMut::new();
    loop {
        let piece = tokio::time::timeout_at(until, response.chunk())
            .await
            .map_err(|_| Error::Timeout(base.host().to_owned()))?
            .map_err(|error| trouble(&error, base))?;
        let Some(piece) = piece else { return Ok(body.freeze()) };
        if body.len() + piece.len() > most {
            return Err(too_large());
        }
        body.extend_from_slice(&piece);
    }
}

/// Reads a typed answer. Every text in it is made safe first.
pub(crate) fn decode<T: DeserializeOwned>(body: &[u8], base: &Base) -> Result<T, Error> {
    let not = |what| Error::Unexpected { host: base.host().to_owned(), what };
    let mut value: Value = serde_json::from_slice(body).map_err(|_| not("it is not JSON"))?;
    clean_value(&mut value);
    T::deserialize(value).map_err(|_| not("a field is missing or has another form"))
}

/// What an error answer says. It understands our own form, Anthropic's, and OAuth's; anything else becomes a plain
/// sentence, so that nobody sees the HTML page of a proxy.
pub(crate) fn refusal(status: u16, headers: &HeaderMap, body: &[u8], base: &Base) -> Refused {
    let mut value: Value = serde_json::from_slice(body).unwrap_or_default();
    clean_value(&mut value);
    let error = &value["error"];
    let details = &error["details"];
    let text = |place: &Value| place.as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    let code = text(&details["error_code"])
        .or_else(|| text(&error["code"]))
        .or_else(|| text(error))
        .or_else(|| text(&error["type"]))
        .unwrap_or_else(|| format!("http_{status}"));
    let message = text(&error["message"])
        .or_else(|| text(&value["error_description"]))
        .or_else(|| Code::parse(&code).map(|known| known.info().says.to_owned()))
        .unwrap_or_else(|| plain_sentence(status, base.host()));
    let mut detail = ErrorDetail::deserialize_or_default(details);
    detail.url = detail.url.and_then(|url| base.own_page(&url));
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    let from_header = header("x-request-id").or_else(|| header("request-id")).and_then(parse_id);
    Refused {
        status,
        code: short_line(&code, 80),
        message: short_line(&message, LONGEST_MESSAGE),
        param: text(&details["param"]).or_else(|| text(&error["param"])).map(|p| short_line(&p, 200)),
        detail,
        retry_after: header("retry-after").and_then(|v| v.trim().parse().ok()),
        should_retry: header("x-should-retry").and_then(|v| v.trim().parse().ok()),
        request_id: text(&value["request_id"]).as_deref().and_then(parse_id).or(from_header),
    }
}

fn parse_id(text: &str) -> Option<Id<Req>> {
    text.parse().ok()
}

fn plain_sentence(status: u16, host: &str) -> String {
    match status {
        413 => "The request is too large.".to_owned(),
        429 => "Too many requests in a short time.".to_owned(),
        500.. => format!("{host} cannot answer at the moment (HTTP {status})."),
        _ => format!("{host} refused the request (HTTP {status})."),
    }
}

trait OrDefault: Sized {
    fn deserialize_or_default(value: &Value) -> Self;
}

impl OrDefault for ErrorDetail {
    fn deserialize_or_default(value: &Value) -> Self {
        // Another server's details must not hide its message.
        serde_json::from_value(value.clone()).unwrap_or_default()
    }
}

/// Seconds from `retry-after`, when waiting that long is reasonable for a person who looks at the screen.
pub(crate) fn short_wait(refused: &Refused, most: Duration) -> Option<Duration> {
    let wait = Duration::from_secs(refused.retry_after?);
    (wait <= most).then_some(wait)
}

#[cfg(test)]
mod tests {
    use blance_common::Origin;
    use blance_money::Micros;

    use super::*;

    fn base() -> Base {
        Base::door(&Origin::parse("https://api.example.com").unwrap(), &Origin::parse("https://example.com").unwrap())
    }

    #[test]
    fn three_forms_of_errors_are_understood() {
        let own = br#"{"error":{"code":"confirm_in_browser","message":"Confirm \u001b[31mit.","details":{"url":"https://example.com/app/keys","left_idr_micro":5000000}},"request_id":"req_0a1B2c3D4e5F6g7H"}"#;
        let found = refusal(403, &HeaderMap::new(), own, &base());
        assert_eq!(found.known(), Some(Code::ConfirmInBrowser));
        assert_eq!(found.message, "Confirm it.");
        assert_eq!(found.detail.left_idr_micro, Some(Micros::rupiah(5)));
        assert_eq!(found.detail.url.as_deref(), Some("https://example.com/app/keys"));
        assert_eq!(found.request_id.unwrap().to_string(), "req_0a1B2c3D4e5F6g7H");

        let anthropic = br#"{"type":"error","error":{"type":"billing_error","message":"No credit.","details":{"error_code":"credit_balance_exhausted","param":"max_tokens"}},"request_id":"edge_1"}"#;
        let found = refusal(402, &HeaderMap::new(), anthropic, &base());
        assert_eq!((found.known(), found.param.as_deref()), (Some(Code::BalanceExhausted), Some("max_tokens")));
        assert_eq!(found.request_id, None);

        let oauth = br#"{"error":"slow_down"}"#;
        assert_eq!(refusal(400, &HeaderMap::new(), oauth, &base()).code, "slow_down");
    }

    #[test]
    fn a_page_of_a_proxy_becomes_a_sentence() {
        let found = refusal(503, &HeaderMap::new(), b"<html>\x1b]0;x\x07 busy</html>", &base());
        assert_eq!(found.message, "api.example.com cannot answer at the moment (HTTP 503).");
        assert_eq!(found.code, "http_503");
        assert!(found.can_retry());
        assert!(!refusal(400, &HeaderMap::new(), b"", &base()).can_retry());
    }

    #[test]
    fn a_link_to_another_site_is_dropped() {
        let body = br#"{"error":{"code":"confirm_in_browser","message":"x","details":{"url":"https://evil.net/app"}}}"#;
        assert_eq!(refusal(403, &HeaderMap::new(), body, &base()).detail.url, None);
    }
}
