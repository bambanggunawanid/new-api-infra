//! `providers.options`: the numbers that are typed often have fields of their own, the rest is JSON.

use blance_accounts::Field;
use blance_money::{Micros, text};
use blance_relay::{PROVIDER_OPTIONS, check_options};
use serde_json::{Map, Value};

use crate::act::{Choice, Input, Sheet, number, rp};
use crate::fields::Fields;

/// Fields of their own: name in the form, label, hint.
const NUMBERS: [(&str, &str, &str); 4] = [
    ("input_per_min", "Tokens in a minute", "What the provider allows us. One account may use a quarter."),
    ("output_per_min", "Tokens out a minute", "What the provider allows us. One account may use a quarter."),
    ("count_per_min", "Token counts a minute", "Customers may use half."),
    ("month_idr", "Our own limit a month, in rupiah", "Today tells you at 50, 75 and 90%. Nothing is stopped."),
];

const ENDPOINTS: [(&str, &str); 4] =
    [("messages", "Messages"), ("chat", "Chat completions"), ("responses", "Responses"), ("embeddings", "Embeddings")];

/// What the page of a provider says about them.
pub(super) fn shown(options: &Value) -> Vec<(String, String)> {
    let Some(map) = options.as_object() else { return Vec::new() };
    map.iter()
        .map(|(name, value)| {
            let label =
                NUMBERS.iter().find(|(n, ..)| n == name).map_or_else(|| name.replace('_', " "), |n| n.1.to_owned());
            let text = match value {
                Value::Number(n) if name == "month_idr" => rp(Micros::rupiah(n.as_i64().unwrap_or(0))),
                Value::Number(n) => n.as_u64().map_or_else(|| n.to_string(), text::count),
                Value::String(text) => text.clone(),
                Value::Array(list) => list.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                other => other.to_string(),
            };
            (label, text)
        })
        .collect()
}

/// Adds the fields to the form of a provider.
pub(super) fn ask(mut sheet: Sheet, now: &Value) -> Sheet {
    let mut rest = now.as_object().cloned().unwrap_or_default();
    let chosen: Vec<String> =
        rest.shift_remove("endpoints").and_then(|list| serde_json::from_value(list).ok()).unwrap_or_default();
    for (name, label, hint) in NUMBERS {
        let value = rest.shift_remove(name).and_then(|v| v.as_u64()).map(text::count).unwrap_or_default();
        sheet = sheet.ask(Input::number(name, label).value(value).hint(hint).optional());
    }
    let endpoints =
        ENDPOINTS.map(|(value, name)| Choice { chosen: chosen.iter().any(|c| c == value), ..Choice::new(value, name) });
    let known: Vec<&str> = PROVIDER_OPTIONS
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| *name != "endpoints" && !NUMBERS.iter().any(|(n, ..)| n == name))
        .collect();
    let rest = if rest.is_empty() { String::new() } else { Value::Object(rest).to_string() };
    sheet
        .ask(
            Input::ticks("endpoints", "Which endpoints it has", endpoints.into())
                .hint("None chosen: what its preset says."),
        )
        .ask(
            Input::area("options", "Other options")
                .value(rest)
                .optional()
                .hint(format!("A JSON object, or nothing. Known are {}.", known.join(", "))),
        )
}

/// Reads them back into one object, checked by the relay.
pub(super) fn read(form: &Fields, wrong: &mut Vec<Field>) -> Value {
    let rest = form.get("options");
    let mut out: Map<String, Value> = if rest.is_empty() {
        Map::new()
    } else if let Ok(Value::Object(map)) = serde_json::from_str(rest) {
        map
    } else {
        wrong.push(Field::new("options", "Write a JSON object, such as {\"counter\": true}, or nothing."));
        return Value::Null;
    };
    for (name, ..) in NUMBERS {
        if let Some(value) = number::<u64>(form, name, wrong) {
            out.insert(name.to_owned(), value.into());
        }
    }
    let endpoints = form.all("endpoints");
    if !endpoints.is_empty() {
        out.insert("endpoints".to_owned(), endpoints.into());
    }
    let out = Value::Object(out);
    if let Err(says) = check_options(&out) {
        wrong.push(Field::new("options", says));
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn typed_fields_and_json_become_one_object() {
        let form = Fields::of(&[
            ("input_per_min", "2.000.000"),
            ("month_idr", "5000000"),
            ("endpoints", "chat"),
            ("endpoints", "responses"),
            ("options", "{\"counter\": false}"),
        ]);
        let mut wrong = Vec::new();
        let read = read(&form, &mut wrong);
        assert!(wrong.is_empty(), "{wrong:?}");
        let want = json!({"counter": false, "input_per_min": 2_000_000, "month_idr": 5_000_000, "endpoints": ["chat", "responses"]});
        assert_eq!(read, want);
        assert_eq!(shown(&want)[2], ("Our own limit a month, in rupiah".to_owned(), "Rp\u{a0}5.000.000".to_owned()));
    }

    #[test]
    fn unknown_options_and_broken_json_are_refused_at_their_field() {
        for text in ["[1]", "{", "{\"speed\": 1}", "{\"endpoints\": [\"images\"]}"] {
            let mut wrong = Vec::new();
            read(&Fields::of(&[("options", text)]), &mut wrong);
            assert_eq!(wrong.iter().map(|f| f.name).collect::<Vec<_>>(), ["options"], "{text}");
        }
    }
}
