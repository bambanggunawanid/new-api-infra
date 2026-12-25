//! The output limit in every form a client could write it: refused, or sent exactly as it was reserved. Everything else
//! would be a way to more output than is held for (10-money.md 3.2, 35-security.md 4).

use std::time::Duration;

use serde_json::Value;

use crate::world::{RP, Told, formats, shop_for};

/// Ways to write one limit under a name.
fn written(name: &str) -> Vec<String> {
    let numbers = [
        "0",
        "null",
        "64000",
        " 64000 ",
        "064000",
        "0x10",
        "1e3",
        "1E400",
        "-1",
        "100.0",
        "64000.0",
        "\"100\"",
        "\"64000\"",
        "true",
        "[64000]",
        "{}",
        "18446744073709551615",
        "18446744073709551616",
        "99999999999999999999999999",
    ];
    let mut all: Vec<String> = numbers.iter().map(|number| format!(r#""{name}":{number}"#)).collect();
    let (shouted, escaped) = (name.to_uppercase(), name.replace('t', "\\u0074"));
    all.extend([
        format!(r#""{name}":10,"{name}":64000"#),
        format!(r#""{name}":null,"{name}":64000"#),
        format!(r#""{shouted}":64000"#),
        format!(r#""{shouted}":10,"{name}":64000"#),
        format!(r#""{escaped}":64000"#),
        format!(r#""{escaped}":10,"{name}":64000"#),
    ]);
    all
}

// PAR-281, PAR-290
#[tokio::test]
async fn money_3_2_an_output_limit_in_any_form_is_refused_or_sent_as_it_was_reserved() {
    for (path, usual) in formats() {
        let shop = shop_for(path).await;
        let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(20_000)).await;
        let own: &[&str] = match path {
            "/v1/messages" => &["max_tokens"],
            "/v1/responses" => &["max_output_tokens"],
            _ => &["max_completion_tokens", "max_tokens"],
        };
        let mut odd: Vec<String> = own.iter().flat_map(|name| written(name)).collect();
        if own.len() == 2 {
            let pairs = [("64000", "64000"), ("null", "64000"), ("64000", "null"), ("10", "64000"), ("64000", "10")];
            odd.extend(pairs.map(|(a, b)| format!(r#""max_tokens":{a},"max_completion_tokens":{b}"#)));
        }
        // Names of other makers, and other ways to more output.
        for (name, value) in [
            ("max_output_tokens", "64000"),
            ("max_completion_tokens", "64000"),
            ("max_tokens", "64000"),
            ("n", "5"),
            ("best_of", "5"),
            ("num_predict", "9999"),
            ("max_new_tokens", "64000"),
            ("prediction", r#"{"type":"content","content":"x"}"#),
            ("max_tool_calls", "100"),
        ] {
            if !own.contains(&name) {
                let limit = if path == "/v1/messages" { r#","max_tokens":10"# } else { "" };
                odd.push(format!(r#""{name}":{value}{limit}"#));
            }
        }
        let rest = if path == "/v1/responses" { "input" } else { "messages" };
        let (mut sent, mut refused) = (0, 0);
        for extra in odd {
            let body = format!(r#"{{"model":"m-1","{rest}":{},{extra}}}"#, usual[rest]);
            let calls = shop.maker.paid_calls();
            let request = shop.world.http.post(shop.world.url(path)).header("authorization", key.bearer()).body(body);
            let told = Told::read(request.send().await.unwrap()).await;
            if shop.maker.seen().is_empty() || shop.maker.paid_calls() == calls {
                assert!((400..500).contains(&told.status), "{path} {extra}: {}", told.text);
                refused += 1;
                continue;
            }
            sent += 1;
            let (row, body) = (shop.world.row(told.id).await, shop.maker.last().json());
            let names = ["max_tokens", "max_completion_tokens", "max_output_tokens"];
            let limits: Vec<&Value> = names.iter().filter_map(|name| body.get(*name)).collect();
            let limit = row.limit_sent.unwrap_or(0);
            assert_eq!(limits, [&Value::from(limit)], "{path} {extra}: {body}");
            assert!(row.hold_first >= RP(limit) && row.hold_first <= RP(20_000), "{path} {extra}: {row:?}");
            for other in ["n", "best_of", "num_predict", "max_new_tokens", "prediction", "max_tool_calls"] {
                assert!(path == "/v1/messages" || body.get(other).is_none(), "{path} {extra}: {body}");
            }
            // The next one is not refused because this answer was cut.
            shop.world.db.later(Duration::from_secs(121));
        }
        assert!(sent >= 4 && refused >= 15, "{path}: {sent} sent, {refused} refused");
        shop.world.is_clean().await;
    }
}
