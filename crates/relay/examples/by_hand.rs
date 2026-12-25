//! The model API with stand-ins for the makers, for trying real programs by hand: SDKs, coding tools, a browser.
//!
//! ```text
//! cargo run -p blance-relay --example by_hand
//! ```
//!
//! It prints the address and a key with much credit, one with little, one with a small cap and one that is paused. What the
//! stand-ins say is decided by an order in the prompt: `[[text:halo]]` answers with that word, `[[long:200]]` with so many,
//! `[[think:500]]` thinks before, `[[slow:5000]]` waits for so many milliseconds, `[[cut:10]]` breaks off after so many
//! events, `[[late:10]]` sends an error there, `[[tool:get_weather]]` calls a tool, `[[error:429]]` refuses with that status.
#![allow(clippy::unwrap_used, clippy::panic, reason = "a tool for developers")]
#![allow(clippy::print_stdout, reason = "the addresses are the result")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use blance_common::{Country, Network};
use blance_money::Micros;
use blance_relay::listen::{Limits, Listening};
use blance_relay::{Config, Relay, routes};
use blance_testkit::{Answer, ApiError, Ask, MockModel, TestDb};
use tokio::net::TcpListener;

/// The answer that an order in the prompt asks for.
fn ordered(ask: &Ask) -> Option<Answer> {
    let text = ask.call.text();
    let known = ["text", "long", "think", "slow", "cut", "late", "tool", "error"];
    // Programs have double brackets in their own texts too.
    let from = known.iter().filter_map(|name| text.rfind(&format!("[[{name}:"))).max()? + 2;
    let order = &text[from..from + text[from..].find("]]")?];
    let (name, value) = order.split_once(':')?;
    let number: u64 = value.parse().unwrap_or(0);
    let events = usize::try_from(number).ok()?;
    let is_result = text.contains("tool_result") || text.contains("function_call_output") || text.contains("\"tool\"");
    Some(match name {
        "text" => Answer::text(value),
        "long" => Answer::long(events).gap(Duration::from_millis(10)),
        "think" => Answer::text("I have thought about it.").think(number),
        "slow" => Answer::text("late").status_after(Duration::from_millis(number)),
        "cut" => Answer::long(40).cut_after(events),
        "late" => Answer::long(40).error_after(events, ApiError::overloaded()),
        "tool" if is_result => Answer::text("The tool has answered."),
        "tool" => Answer::text("Let me look.").and_tool(value, r#"{"city":"Jakarta"}"#),
        _ => Answer::error(match number {
            400 => ApiError::prompt_too_long(),
            401 => ApiError::bad_key(),
            402 => ApiError::balance_too_low(),
            403 => ApiError::content_refused(),
            404 => ApiError::model_not_found(&ask.model),
            413 => ApiError::too_large(),
            429 => ApiError::rate_limited(3),
            529 => ApiError::overloaded(),
            _ => ApiError::internal(),
        }),
    })
}

#[tokio::main]
async fn main() {
    let db = TestDb::new();
    // The clock of the database goes with the real one.
    let clock = db.clock.clone();
    tokio::spawn(async move {
        let mut last = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(10)).await;
            let passed = Duration::from_millis(u64::try_from(last.elapsed().as_millis()).unwrap());
            clock.advance(passed);
            last += passed;
        }
    });
    let mut makers = Vec::new();
    for (wire, models) in [
        ("anthropic", ["claude-opus-5-6", "claude-sonnet-5-6", "claude-haiku-5-5"]),
        ("openai", ["gpt-6.2-sol", "gpt-5.4-mini", "text-embedding-3-small"]),
    ] {
        let maker = MockModel::start().await;
        maker.when(ordered);
        let (url, secret) = (maker.url(), maker.key().to_owned());
        let provider = db.provider_with(wire, |new| {
            (new.wire, new.preset, new.base_url, new.secret) = (wire, wire.to_owned(), url, secret);
        });
        let provider = provider.await;
        for slug in models {
            let new = db.model_with(slug, provider, |new| {
                new.features = ["tools", "vision", "pdf", "thinking"].map(str::to_owned).to_vec();
                (new.context_tokens, new.embedding) = (1_000_000, slug.contains("embedding"));
            });
            new.await;
        }
        makers.push(maker);
    }

    let relay = Relay::new(Config::default().trusting_this_machine(), db.store.clone()).unwrap();
    relay.start().await.unwrap();
    let router = routes(relay.clone()).layer(from_fn(async |mut request: Request, next: Next| {
        let agent = request.headers().get("user-agent").and_then(|agent| agent.to_str().ok()).unwrap_or_default();
        let network = Network { country: Country::parse("ID"), user_agent: agent.to_owned(), ..Network::local() };
        request.extensions_mut().insert(network);
        next.run(request).await
    }));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let door = Arc::new(Listening::start(listener, router, Limits::default()).unwrap());
    println!("http://{}   (Anthropic: this address; OpenAI: with /v1 behind it)", door.addr());
    for (name, credit, cap) in [
        ("much credit", 900_000_000, 900_000_000),
        ("little credit", 1_500, 900_000),
        ("small cap", 900_000, 1_500),
        ("paused", 900_000, 900_000),
    ] {
        let short = name.replace(' ', "-");
        let buyer = db.customer_with(&short, |new| new.credit = Micros::rupiah(credit)).await;
        let key = db.key_with(&buyer, |key| key.cap = Micros::rupiah(cap)).await;
        if name == "paused" {
            db.sql(format!("UPDATE api_keys SET state = 'paused' WHERE id = {}", key.row.0)).await;
        }
        println!("{name:<14} {}", key.secret.expose());
    }
    // One line for every request, until somebody ends the program.
    let mut seen = 0;
    loop {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let sql =
            "SELECT id, public_id || ' ' || endpoint || ' ' || state || ' ' || coalesce(http_status, '') || ' ' ||
                          coalesce(error_code, '') || ' ' || tokens_plain || ' in ' || tokens_out || ' out Rp ' ||
                          cost / 1000000 || ' ' || coalesce(client, '')
                   FROM requests WHERE id > ?1 AND state <> 'running' ORDER BY id";
        let rows = db.read(move |c| {
            let rows = c.prepare(sql)?.query_map([seen], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?;
            Ok::<Vec<(i64, String)>, _>(rows)
        });
        for (id, line) in rows.await {
            println!("{line}");
            seen = id;
        }
    }
}
