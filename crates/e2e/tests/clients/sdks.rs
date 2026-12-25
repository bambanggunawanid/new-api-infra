//! The four official SDKs: answers, streams, tools over several turns, long answers, counting, lists, and leaving.

use std::time::Duration;

use blance_money::Usage;
use blance_testkit::{Answer, ApiError, End, Gate, eventually};
use serde_json::{Value, json};

use crate::common::{CLAUDE, Client, EMBEDDING, GPT, GPT_MINI, HAIKU, PATIENCE, Sdk, Shop, calls_once, chat, hi};

impl Shop {
    fn sdk(&self, sdk: Sdk) -> Client {
        sdk.start(&self.front.url(), self.key.secret.expose())
    }

    fn all(&self) -> Vec<Client> {
        Sdk::ALL.map(|sdk| self.sdk(sdk)).into()
    }
}

fn respond(model: &str, input: &Value) -> Value {
    json!({"model": model, "max_output_tokens": 1000, "input": input})
}

/// One tool in the form of each format.
fn with_tool(mut params: Value) -> Value {
    let schema = json!({"type": "object", "properties": {"city": {"type": "string"}, "at": {"type": "string"}},
        "required": ["city"], "additionalProperties": false});
    let tool = if params.get("input").is_some() {
        json!({"type": "function", "name": "get_weather", "parameters": schema, "strict": false})
    } else if params.get("max_completion_tokens").is_some() {
        json!({"type": "function", "function": {"name": "get_weather", "parameters": schema}})
    } else {
        json!({"name": "get_weather", "input_schema": schema})
    };
    params["tools"] = json!([tool]);
    params
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e12_the_four_sdks_get_the_answers_as_the_maker_gave_them() {
    let shop = Shop::open().await;
    shop.model().always(Answer::text("Halo dari Jakarta. Ünïcödé 🌧").think(30));
    let words = "Halo dari Jakarta. Ünïcödé 🌧";
    for client in shop.all() {
        if client.sdk.is_anthropic() {
            for model in [CLAUDE, GPT_MINI] {
                let one = client.good("create", json!({"params": hi(model)})).await;
                let text = one["message"]["content"].as_array().unwrap().iter().find(|block| block["type"] == "text");
                assert_eq!(text.unwrap()["text"], words, "{one}");
                assert_eq!(one["message"]["stop_reason"], "end_turn");
                assert!(one["headers"]["request-id"].as_str().unwrap().starts_with("req_"), "{one}");
                let many = client.good("stream", json!({"params": hi(model)})).await;
                assert_eq!((many["text"].as_str(), &many["message"]["stop_reason"]), (Some(words), &json!("end_turn")));
                assert_eq!(many["message"]["usage"]["output_tokens"], one["message"]["usage"]["output_tokens"]);
            }
            // Beta features and what their types do not know yet arrive too.
            let ask = json!({"params": hi(CLAUDE), "headers": {"anthropic-beta": "new-thing-2027-01-01,context-1m-2026-08-07"}});
            client.good("create", ask).await;
            let beta = shop.paid().last().unwrap().header("anthropic-beta").unwrap().to_owned();
            assert!(beta.starts_with("new-thing-2027-01-01,context-1m-2026-08-07"), "{beta}");
        } else {
            for model in [GPT, CLAUDE] {
                let one = client.good("chat", json!({"params": chat(model)})).await;
                assert_eq!(one["message"]["choices"][0]["message"]["content"], words, "{one}");
                assert!(one["headers"]["x-request-id"].as_str().unwrap().starts_with("req_"));
                let mut params = chat(model);
                assert_eq!(client.good("chat_stream", json!({"params": params})).await["usage"], Value::Null);
                params["stream_options"] = json!({"include_usage": true});
                let many = client.good("chat_stream", json!({"params": params})).await;
                assert_eq!((many["text"].as_str(), many["finish"].as_str()), (Some(words), Some("stop")), "{many}");
                assert_eq!(many["usage"]["total_tokens"], one["message"]["usage"]["total_tokens"], "{many}");
            }
            let one = client.good("respond", json!({"params": respond(GPT, &json!("Halo"))})).await;
            assert_eq!(one["message"]["status"], "completed");
            let many = client.good("respond_stream", json!({"params": respond(GPT, &json!("Halo"))})).await;
            assert_eq!((many["text"].as_str(), &many["message"]["status"]), (Some(words), &json!("completed")));
            assert_eq!(many["message"]["usage"], one["message"]["usage"]);
            let params = json!({"model": EMBEDDING, "input": ["satu", "dua", "tiga"], "dimensions": 16});
            let vectors = client.good("embed", json!({"params": params})).await["vectors"].clone();
            let lengths: Vec<usize> = vectors.as_array().unwrap().iter().map(|v| v.as_array().unwrap().len()).collect();
            assert_eq!(
                (lengths, vectors[1][1].as_f64()),
                (vec![16; 3], Some(1.0)),
                "in the encoding the SDK likes best"
            );
        }
    }
    // Messages: 3 native calls of 5; OpenAI: 3 chat of 6, 2 responses, 1 embeddings.
    assert_eq!(shop.is_honest(), 2 * 3 + 2 * 6);
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e18_the_four_sdks_read_the_list_of_models_with_an_empty_account_and_count_for_nothing() {
    let shop = Shop::open().await;
    let empty = shop.customer("ben", 0, 1_000).await;
    for client in shop.all() {
        // The ways to write the base address wrong, and the right one.
        let bases: &[&str] = if client.sdk.is_anthropic() { &["", "/v1"] } else { &["", "/v1", "/v1/v1"] };
        for base in bases {
            let base = format!("{}{base}", shop.front.url());
            let ask = json!({"key": empty.secret.expose(), "base": base});
            let ids = client.good("models", ask.clone()).await["ids"].clone();
            assert_eq!(ids.as_array().unwrap().len(), 15, "{base}: {ids}");
            let mut one = ask.clone();
            one["id"] = HAIKU.into();
            let model = client.good("model", one).await["model"].clone();
            assert_eq!((model["id"].as_str(), &model["max_tokens"]), (Some(HAIKU), &json!(128_000)), "{model}");
            let mut none = ask;
            none["id"] = "claude-nothing-9".into();
            let no = client.ask("model", none).await;
            assert_eq!((no["status"].as_u64(), no["code"].as_str()), (Some(404), Some("model_not_found")), "{no}");
            let say = client.question(json!({"base": base})).await;
            assert_eq!(say["ok"], true, "{base}: {say}");
        }
        if client.sdk.is_anthropic() {
            let mut params = with_tool(hi(CLAUDE));
            params.as_object_mut().unwrap().shift_remove("max_tokens");
            shop.model().next_for(blance_testkit::Endpoint::CountTokens, Answer::count(1_234));
            assert_eq!(client.good("count", json!({"params": params})).await["tokens"], 1_234);
            let no = client.ask("count", json!({"params": {"model": GPT, "messages": params["messages"]}})).await;
            assert_eq!(no["status"], 400, "{no}");
        }
    }
    assert_eq!(
        shop.stack.db.one::<i64>("SELECT count(*) FROM requests").await,
        10,
        "lists and counts are not requests"
    );
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e12_tools_and_several_turns_with_thinking_work_in_every_format() {
    let shop = Shop::open().await;
    // The order of the names is the one of the maker; no conversion may sort them.
    shop.model().when(calls_once("get_weather", r#"{"city":"Jakarta","at":"now"}"#, "31 degrees and sunny."));
    let plan = |params: Value| json!({"params": params, "result": "31C", "then": ["Thank you", "Bye"]});
    // Models write in the order of the schema, so a converted request has it as it came: 20-relay.md 5.2.
    let in_order = |path: &str| {
        let last = shop.paid().into_iter().rfind(|one| one.bare_path() == path).unwrap().json();
        let tool = &last["tools"][0];
        let schema = if tool["input_schema"].is_object() { &tool["input_schema"] } else { &tool["parameters"] };
        let ours = r#"{"type":"object","properties":{"city":{"type":"string"},"at":{"type":"string"}},"required":["city"],"additionalProperties":false}"#;
        assert_eq!(schema.to_string(), ours, "{path}");
        let turns = if last["input"].is_array() { &last["input"] } else { &last["messages"] }.to_string();
        let (one, other) = (r#"{"city":"Jakarta","at":"now"}"#, r#"{\"city\":\"Jakarta\",\"at\":\"now\"}"#);
        assert!(
            turns.contains(one) || turns.contains(other),
            "{path}: what the model wrote goes back as it was: {turns}"
        );
    };
    for client in shop.all() {
        shop.maker.forget();
        shop.front.forget();
        if client.sdk.is_anthropic() {
            for model in [CLAUDE, GPT] {
                let done = client.good("tools", plan(with_tool(hi(model)))).await;
                assert_eq!(done["stops"][0], "tool_use", "{model}: {done}");
                assert!(done["stops"].as_array().unwrap().len() >= 4, "{done}");
                in_order(if model == GPT { "/v1/responses" } else { "/v1/messages" });
            }
            let last = shop.paid().iter().rfind(|one| one.path.starts_with("/v1/messages")).unwrap().json();
            let turns = last["messages"].to_string();
            assert!(turns.contains("\"signature\":\"") && turns.contains("tool_result"), "thinking goes back: {turns}");
        } else {
            let done = client
                .good(
                    "tools",
                    plan(with_tool(json!({"model": CLAUDE, "max_completion_tokens": 1000,
                "messages": [{"role": "system", "content": "Be short."}, {"role": "user", "content": "Weather?"}]}))),
                )
                .await;
            assert_eq!(done["stops"][0], "tool_calls", "{done}");
            in_order("/v1/messages");
            // OpenAI's own models take tools only in their newer format.
            let mut params = with_tool(respond(GPT, &json!([{"role": "user", "content": "Weather?"}])));
            params["include"] = json!(["reasoning.encrypted_content"]);
            let done = client.good("respond_tools", plan(params)).await;
            assert!(done["turns"].as_u64().unwrap() >= 4, "{done}");
            let last = shop.paid().iter().rfind(|one| one.path == "/v1/responses").unwrap().json();
            assert!(last["input"].to_string().contains("encrypted_content"), "the reasoning goes back");
        }
        assert!(shop.is_honest() >= 4, "{:?}", client.sdk);
    }
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e12_long_answers_arrive_whole() {
    let shop = Shop::open().await;
    let many = 40_000;
    for client in shop.all() {
        for (stream, tokens) in [(true, many), (false, 16_000)] {
            shop.model().next(Answer::long(tokens));
            let model = if client.sdk.is_anthropic() { CLAUDE } else { GPT };
            let mut params = if client.sdk.is_anthropic() { hi(model) } else { chat(model) };
            params[if client.sdk.is_anthropic() { "max_tokens" } else { "max_completion_tokens" }] = json!(tokens + 1);
            let what = match (client.sdk.is_anthropic(), stream) {
                (true, true) => "stream",
                (true, false) => "create",
                (false, true) => "chat_stream",
                (false, false) => "chat",
            };
            let got = client.good(what, json!({"params": params})).await;
            let text = [
                &got["text"],
                &got["message"]["content"][0]["text"],
                &got["message"]["choices"][0]["message"]["content"],
            ]
            .into_iter()
            .find_map(Value::as_str)
            .unwrap();
            assert_eq!(text.len(), "word ".len() * tokens, "{:?} {what}", client.sdk);
        }
    }
    assert_eq!(shop.is_honest(), 8);
    let output = "SELECT sum(tokens_out) FROM requests";
    shop.is_clean().await;
    assert_eq!(
        shop.stack.db.one::<i64>(output).await,
        4 * (i64::try_from(many).unwrap() + 16_000),
        "all of it is paid"
    );
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_6_whoever_leaves_a_stream_stops_the_maker_too() {
    let shop = Shop::open().await;
    for client in shop.all() {
        let gate = Gate::new();
        // After some words the model waits as long as somebody listens.
        let begun =
            Answer::long(5_000).usage(Usage { input: 25, output: 5_000, ..Usage::default() }).gate_after(8, &gate);
        shop.model().next(begun);
        let family = client.sdk.is_anthropic();
        let params = if family { hi(CLAUDE) } else { chat(GPT) };
        client.good("leave", json!({"params": params})).await;
        let call = shop.model().last();
        if family {
            assert_eq!(call.ended_within(Duration::from_secs(5)).await, End::ClientLeft, "{:?}", client.sdk);
        }
        // OpenAI tells what it has used only at the end: core reads on for it, without the customer.
        gate.open();
        shop.is_clean().await;
        let state = "SELECT state || ' ' || (cost > 0) FROM requests ORDER BY id DESC LIMIT 1";
        assert_eq!(shop.stack.db.one::<String>(state).await, "left 1", "{:?}", client.sdk);
    }
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_6_a_stream_that_breaks_is_an_error_in_every_sdk() {
    let shop = Shop::open().await;
    for client in shop.all() {
        let asks: &[(&str, Value)] = &if client.sdk.is_anthropic() {
            vec![("stream", hi(CLAUDE)), ("raw_stream", hi(CLAUDE)), ("stream", hi(GPT))]
        } else {
            vec![
                ("chat_stream", chat(GPT)),
                ("chat_stream", chat(CLAUDE)),
                ("respond_stream", respond(GPT, &json!("Halo"))),
            ]
        };
        for (what, params) in asks {
            for broken in [
                Answer::text("satu dua tiga empat lima enam").error_after(7, ApiError::overloaded()),
                Answer::text("satu dua tiga empat lima enam").cut_after(7),
            ] {
                shop.front.forget();
                shop.model().next(broken);
                let got = client.ask(what, json!({"params": params})).await;
                assert_eq!(got["ok"], false, "{:?} {what} {}: {got}", client.sdk, params["model"]);
                assert!(!got["message"].as_str().unwrap().is_empty(), "{got}");
                assert_eq!(shop.front.seen().len(), 1, "what has begun is not sent again: {got}");
            }
        }
    }
    shop.is_clean().await;
}

#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e08_too_little_money_is_told_once_and_held_money_is_waited_for() {
    let shop = Shop::open().await;
    for client in shop.all() {
        let name = format!("{:?}", client.sdk).to_lowercase();
        let (family, limit) =
            if client.sdk.is_anthropic() { ("create", "max_tokens") } else { ("chat", "max_completion_tokens") };
        let question = if client.sdk.is_anthropic() { hi(CLAUDE) } else { chat(GPT) };
        let with = move |key: &str, tokens: u64| {
            let mut params = question.clone();
            params[limit] = tokens.into();
            json!({"params": params, "key": key, "client": {"timeout": 500}})
        };

        // Lowered and reported; cut; then one refusal.
        let key = shop.customer(&name, 61_000, 60_000).await;
        shop.model().next(Answer::long(64_000));
        let cut = client.good(family, with(key.secret.expose(), 21_000)).await;
        let lowered: u64 = cut["headers"]["x-blance-max-tokens"].as_str().unwrap().parse().unwrap();
        assert!((4_096..21_000).contains(&lowered), "{lowered}");
        shop.front.forget();
        let no = client.ask(family, with(key.secret.expose(), 21_000)).await;
        assert_eq!((no["status"].as_u64(), shop.front.seen().len()), (Some(402), 1), "{no}");
        assert!(no["message"].as_str().unwrap().contains("Your last answer was cut at"), "{no}");

        // Below the floor: one request, with the sentence and the code.
        let key = shop.customer(&format!("{name}-2"), 500, 60_000).await;
        shop.front.forget();
        let no = client.ask(family, with(key.secret.expose(), 21_000)).await;
        assert_eq!((no["status"].as_u64(), no["code"].as_str()), (Some(402), Some("credit_balance_exhausted")), "{no}");
        assert_eq!(shop.front.seen().len(), 1);

        // Another request holds the money: the SDK waits as long as it is told, then it has its answer.
        let key = shop.customer(&format!("{name}-3"), 60_000, 9_000).await;
        let gate = Gate::new();
        shop.model().next(Answer::text("satu").status_at(&gate));
        let other = client.sdk.start(&shop.front.url(), key.secret.expose());
        // A program needs its time to start; the gate does not wait for that.
        other.good("models", json!({})).await;
        let question = with(key.secret.expose(), 6_000);
        let first = tokio::spawn(async move { other.ask(family, question).await });
        gate.reached().await;
        shop.front.forget();
        let waiting = client.ask(family, with(key.secret.expose(), 6_000));
        let opener = async {
            eventually(PATIENCE, async || shop.front.seen().iter().any(|one| one.status.is_some_and(|s| s == 429)))
                .await;
            gate.open();
        };
        let (second, ()) = tokio::join!(waiting, opener);
        assert_eq!(second["ok"], true, "{second}");
        assert!(second["seconds"].as_f64().unwrap() >= 1.9, "retry-after says 2: {second}");
        assert_eq!(first.await.unwrap()["ok"], true);
        assert_eq!(shop.front.seen().len(), 2, "one refusal, one success");
    }
    shop.is_clean().await;
}

/// What the page "SDKs and compatibility" says about the SDKs themselves.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_the_sdks_behave_as_the_page_about_them_says() {
    let shop = Shop::open().await;
    for client in shop.all() {
        shop.front.forget();
        client.question(json!({})).await;
        let sent = shop.front.seen().remove(0);
        assert_eq!(
            sent.header("authorization"),
            Some(shop.key.bearer().as_str()),
            "{:?}: the form of the key",
            client.sdk
        );
        // Both numbers of tries: two more after a fault that passes, none when the customer wants none.
        shop.model().always(Answer::error(ApiError::overloaded()));
        for (ask, count) in [(json!({}), 3), (json!({"client": {"max_retries": 0}}), 1)] {
            shop.front.forget();
            assert_eq!(client.question(ask).await["ok"], false);
            assert_eq!(shop.front.seen().len(), count, "{:?}", client.sdk);
        }
        shop.model().reset();
        if client.sdk.is_anthropic() {
            shop.front.forget();
            let mut params = hi(CLAUDE);
            params["max_tokens"] = json!(30_000);
            let no = client.ask("create", json!({"params": params})).await;
            let message = no["message"].as_str().unwrap();
            assert!(
                message.contains("Streaming is required for operations that may take longer than 10 minutes"),
                "{no}"
            );
            assert_eq!(shop.front.seen().len(), 0, "the SDK itself refuses");
        }
    }
    shop.is_clean().await;
}

/// "Cost with the answer" and `x-blance-ignored` on the same page.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn e35_the_cost_comes_with_the_answer_when_an_sdk_asks_for_it() {
    let shop = Shop::open().await;
    let page = crate::docs::Page::read(&shop, "sdks").await;
    let part = page.text.split("## Cost with the answer").nth(1).unwrap().split("\n## ").next().unwrap();
    let names: Vec<&str> = part.lines().filter_map(|line| line.strip_prefix("| `")?.split('`').next()).collect();
    assert_eq!(names.len(), 4, "{part}");
    let answer = Answer::text("satu dua").usage(Usage { input: 25, output: 100, ..Usage::default() });
    shop.model().always(answer);
    for client in shop.all() {
        let headers = json!({"headers": {"x-blance-receipt": "1"}});
        let got = client.question(headers.clone()).await["headers"].clone();
        let numbers: Vec<i64> = names
            .iter()
            .map(|name| got[name].as_str().unwrap_or_else(|| panic!("{name}: {got}")).parse().unwrap())
            .collect();
        let paid = "SELECT cost FROM requests ORDER BY id DESC LIMIT 1";
        assert_eq!(numbers[0], shop.stack.db.one::<i64>(paid).await, "{names:?}");
        assert!(numbers[1] > 0 && numbers[2..] == [25, 100], "{names:?}: {numbers:?}");
        assert!(!got.to_string().contains("balance"), "whoever holds the key must not read the balance: {got}");
        // The event at the end of a stream does not confuse an SDK.
        let family = client.sdk.is_anthropic();
        let mut ask = json!({"params": if family { hi(CLAUDE) } else { chat(GPT) }});
        ask["headers"] = headers["headers"].clone();
        let many = client.good(if family { "stream" } else { "chat_stream" }, ask).await;
        assert_eq!(many["text"], "satu dua", "{many}");
        if !family {
            let mut params = chat(CLAUDE);
            params["prompt_cache_key"] = json!("mine");
            let got = client.good("chat", json!({"params": params})).await;
            assert_eq!(got["headers"]["x-blance-ignored"], "prompt_cache_key", "{got}");
        }
    }
    // The event itself is the last one. The OpenAI SDKs have hung up before: they read only up to `[DONE]`.
    for (path, mut body, end) in [
        ("/v1/messages", hi(CLAUDE), "event: message_stop\n"),
        ("/v1/chat/completions", chat(GPT), "data: [DONE]\n"),
        ("/v1/responses", respond(GPT, &json!("Halo")), "event: response.completed\n"),
    ] {
        body["stream"] = json!(true);
        let ask = blance_testkit::plain_client().post(format!("{}{path}", shop.front.url()));
        let ask = ask.header("authorization", shop.key.bearer()).header("x-blance-receipt", "1");
        let text = ask.body(body.to_string()).send().await.unwrap().text().await.unwrap();
        let receipt = text.split_once(end).unwrap().1.split_once("event: blance_receipt\ndata: ");
        let receipt = receipt.unwrap_or_else(|| panic!("{path}: {text}")).1;
        let facts: Value = serde_json::from_str(receipt.trim()).unwrap_or_else(|error| panic!("{error}: {receipt}"));
        assert!(facts["cost_idr_micro"].as_i64().unwrap() > 0 && facts["output_tokens"] == 100, "{path}: {facts}");
    }
    shop.is_clean().await;
}

/// "The SDKs ignore both", says the page about streams: our `ping` event, and the comment in the other formats.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_6_a_sign_of_life_in_a_silent_stream_does_not_disturb_an_sdk() {
    let shop = Shop::open().await;
    shop.model().always(Answer::text("satu dua tiga empat").pause_after(6, Duration::from_secs(17)));
    let all = Sdk::ALL.map(async |sdk| {
        let asks = if sdk.is_anthropic() {
            vec![("stream", hi(CLAUDE)), ("stream", hi(GPT))]
        } else {
            vec![("chat_stream", chat(GPT)), ("respond_stream", respond(GPT, &json!("Halo")))]
        };
        let asks = asks.into_iter().map(async |(what, params)| {
            let got = shop.sdk(sdk).good(what, json!({"params": params})).await;
            assert_eq!(got["text"], "satu dua tiga empat", "{sdk:?} {what}: {got}");
            assert!(got["seconds"].as_f64().unwrap() > 16.0, "{got}");
        });
        futures_util::future::join_all(asks).await;
    });
    futures_util::future::join_all(all).await;
    // The stand-in sends some of its own. Each of the eight answers has at least one more.
    let signs = |all: Vec<blance_e2e::Exchange>| -> usize {
        let count = |text: String| text.matches("event: ping\n").count() + text.matches(": ping\n\n").count();
        all.iter().map(|one| count(one.answer_text())).sum()
    };
    let (ours, makers) = (signs(shop.front.seen()), signs(shop.maker.seen()));
    assert!(ours >= makers + 8, "{ours} signs of life for the customers, {makers} from the makers");
    shop.is_clean().await;
}

/// After 90 seconds of silence core sends the status and spaces, so that no proxy cuts the connection. This needs the real
/// time, because the SDKs have no clock of ours.
#[tokio::test]
#[ignore = "needs the programs of others: crates/e2e/clients/run.sh"]
async fn relay_5_6_the_sdks_read_an_answer_that_takes_longer_than_90_seconds() {
    let shop = Shop::open().await;
    shop.model().when(|ask| {
        let slow = Duration::from_secs(107);
        let fails = ask.body.to_string().contains("please fail");
        Some(if fails { Answer::lost() } else { Answer::text("At last.") }.status_after(slow))
    });
    let ask = async |sdk: Sdk, words: &str| {
        let more = json!({"params": {"messages": [{"role": "user", "content": words}]}, "client": {"max_retries": 0}});
        shop.sdk(sdk).question(more).await
    };
    let all = Sdk::ALL.map(async |sdk| {
        let (good, bad) = tokio::join!(ask(sdk, "Halo"), ask(sdk, "please fail"));
        assert!(good["ok"] == true && good.to_string().contains("At last."), "{sdk:?}: {good}");
        assert!(good["seconds"].as_f64().unwrap() > 100.0, "{good}");
        assert_eq!((bad["ok"].as_bool(), &bad["status"]), (Some(false), &Value::Null), "{sdk:?}: {bad}");
        // Node.js reports a connection that breaks inside the body by itself, and some SDKs pass that on.
        let is_plain = bad["class"] == "TypeError" && bad["message"] == "terminated";
        assert!(bad["class"].as_str().unwrap().contains("Connection") || is_plain, "{sdk:?}: {bad}");
        println!("{sdk:?}: {} {}", bad["class"], bad["message"]);
    });
    futures_util::future::join_all(all).await;
    assert!(shop.front.seen().iter().filter(|one| one.answer.starts_with(b" ")).count() == 8);
    shop.is_clean().await;
    let failed = "SELECT count(*) FROM requests WHERE state = 'failed' AND cost = 0";
    assert_eq!(shop.stack.db.one::<i64>(failed).await, 4, "whoever got nothing pays nothing");
}
