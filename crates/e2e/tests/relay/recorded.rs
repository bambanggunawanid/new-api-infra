//! The recorded requests of the four SDKs, Claude Code and Codex, through the finished server (E12).

use blance_e2e::{Told, with};
use blance_testkit::recorded::{CLAUDE_CODE, CODEX_ADDITIONAL_TOOLS, CODEX_TOOLS, Recorded};
use blance_testkit::{Answer, Call, OWNER_HEADERS};
use serde_json::{Value, json};

use crate::{CHAT, COUNT, MESSAGES, RESPONSES, Shop, formats};

macro_rules! sent {
    ($name:literal) => {
        include_str!(concat!("../../../wire/tests/fixtures/requests/", $name, ".json"))
    };
}

/// Path and body as the SDKs of Anthropic and OpenAI for Python and Node sent them.
const SDKS: &[(&str, &str)] = &[
    (MESSAGES, sent!("messages-node")),
    (MESSAGES, sent!("messages-python-beta")),
    (MESSAGES, sent!("messages-python-stream")),
    (COUNT, sent!("count_tokens-python")),
    ("/v1/chat/completions", sent!("chat-node")),
    ("/v1/chat/completions", sent!("chat-node-stream")),
    ("/v1/chat/completions", sent!("chat-python-stream")),
    ("/v1/responses", sent!("responses-node")),
    ("/v1/responses", sent!("responses-python")),
    ("/v1/responses", sent!("responses-python-stream")),
    ("/v1/embeddings", sent!("embeddings-node")),
    ("/v1/embeddings", sent!("embeddings-python-float")),
];

/// What the SDKs send beside the body, and what a proxy or a careless client may add.
const HEADERS: &[(&str, &str)] = &[
    ("accept", "application/json"),
    ("accept-encoding", "gzip, deflate"),
    ("x-stainless-lang", "python"),
    ("x-stainless-package-version", "2.25.0"),
    ("x-stainless-retry-count", "0"),
    ("x-stainless-read-timeout", "600"),
    ("user-agent", "Anthropic/Python 2.25.0"),
    ("anthropic-version", "2026-10-21"),
    ("sec-fetch-mode", "cors"),
    ("cookie", "a=b"),
    ("x-forwarded-for", "198.51.100.1"),
    ("openai-organization", "org-x"),
    ("anthropic-workspace-id", "wrkspc_x"),
];

/// What a provider may see of the headers.
const PASS: &[&str] = &[
    "host",
    "content-type",
    "content-length",
    "accept",
    "accept-encoding",
    "user-agent",
    "x-api-key",
    "authorization",
    "anthropic-version",
    "anthropic-beta",
    "openai-beta",
    "session-id",
    "thread-id",
    "originator",
];

/// What core may set in a body.
const SET_BY_CORE: &[&str] = &[
    "metadata",
    "max_completion_tokens",
    "max_output_tokens",
    "store",
    "service_tier",
    "stream_options",
    "safety_identifier",
    "prompt_cache_key",
    "user",
];

/// The fields at the top of a body as they were written, with every space, without what core may set.
fn rest(body: &str) -> Vec<&str> {
    let inside = body.trim().strip_prefix('{').and_then(|text| text.strip_suffix('}')).unwrap();
    let (mut depth, mut is_text, mut is_escaped, mut from, mut fields) = (0, false, false, 0, Vec::new());
    for (at, sign) in inside.char_indices() {
        match sign {
            _ if is_escaped => is_escaped = false,
            '\\' if is_text => is_escaped = true,
            '"' => is_text = !is_text,
            '{' | '[' if !is_text => depth += 1,
            '}' | ']' if !is_text => depth -= 1,
            ',' if !is_text && depth == 0 => {
                fields.push(&inside[from..at]);
                from = at + 1;
            }
            _ => {}
        }
    }
    fields.push(&inside[from..]);
    let name = |field: &str| field.trim_start().split('"').nth(1).unwrap().to_owned();
    fields.retain(|field| !SET_BY_CORE.contains(&name(field).as_str()));
    fields
}

fn is_private(shop: &Shop, call: &Call) {
    for (name, value) in &call.headers {
        let is_codex = ["x-codex-", "x-openai-internal-codex-"].iter().any(|family| name.as_str().starts_with(family));
        assert!(PASS.contains(&name.as_str()) || is_codex, "{name}: {value:?} must not reach a provider");
        assert!(
            !value.to_str().unwrap_or("").contains(shop.caller.key.secret.expose()),
            "{name} has the customer's key"
        );
    }
    assert!(call.header("user-agent").unwrap().starts_with("blance-server/"));
    assert_eq!(call.header("accept-encoding").as_deref(), Some("identity"));
    assert!(!call.text().contains("203.0.113.7") && !call.text().contains("rina"));
}

fn is_private_for_the_owner(told: &Told) {
    for (name, value) in OWNER_HEADERS {
        assert!(!told.headers.contains_key(*name), "{name}: {value}");
    }
}

/// A shop with the models of the recordings under their own names.
async fn shop() -> Shop {
    const NAMES: [&str; 6] = [
        "claude-opus-5-6",
        "claude-sonnet-5-6",
        "gpt-5.4-mini",
        "gpt-6.1-sol",
        "gpt-6.2-sol",
        "text-embedding-3-small",
    ];
    let prepare = async |stack: &blance_e2e::Stack, openai| {
        let anthropic = stack.model.as_ref().unwrap().0;
        for slug in NAMES {
            let new = stack.db.model_with(slug, if slug.starts_with("claude") { anthropic } else { openai }, |new| {
                (new.max_output, new.embedding) = (128_000, slug.starts_with("text-embedding"));
                if new.embedding {
                    (new.max_output, new.default_output) = (0, 0);
                }
                new.features.extend(["forced_tools", "mid_system", "json"].map(str::to_owned));
            });
            new.await;
        }
    };
    Shop::with(prepare).await
}

#[tokio::test]
async fn e12_what_the_four_sdks_send_reaches_the_provider_byte_for_byte() {
    let shop = shop().await;
    for (path, text) in SDKS {
        let mut request = shop.caller.send(path, (*text).to_owned());
        for (name, value) in HEADERS {
            request = request.header(*name, *value);
        }
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!((told.status, told.broken), (200, false), "{path} {text}: {}", told.text);
        is_private_for_the_owner(&told);
        let call = shop.maker().last();
        is_private(&shop, &call);
        assert_eq!(call.path, *path);
        // Of what a client says about the format, nothing is lost and nothing goes to the wrong family.
        let version = path.starts_with(MESSAGES).then_some("2026-10-21");
        assert_eq!(call.header("anthropic-version").as_deref(), version, "{path}");
        assert_eq!(call.header("accept").as_deref(), Some("application/json"), "{path}");
        assert_eq!(told.text.len() as u64, call.bytes_sent(), "{path}: the answer passes as it is");
        let body: Value = serde_json::from_str(text).unwrap();
        if *path == COUNT {
            assert_eq!(call.text(), *text, "a count is passed on as it is");
            continue;
        }
        assert_eq!(rest(&call.text()), rest(text), "{path}");
        if *path == MESSAGES && body.get("metadata").is_none() {
            // Our own name for the customer stands in front. Every other byte is the customer's.
            let sent = call.text();
            let added = sent.find(r#""metadata""#).unwrap();
            let end = added + sent[added..].find('}').unwrap() + 2;
            assert_eq!(format!("{}{}", &sent[..added], &sent[end..]), *text);
        }
        assert_eq!(shop.row(told.id()).await.state, "ok");
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e12_claude_code_in_auto_mode_and_codex_pass_unchanged_and_so_do_their_answers() {
    let shop = shop().await;
    for text in [CLAUDE_CODE, CODEX_TOOLS, CODEX_ADDITIONAL_TOOLS] {
        let said = Recorded::read(text);
        shop.maker().next(Answer::text("satu dua").think(40));
        let mut request = shop.caller.post(&said.path, &said.body);
        for (name, value) in said.own_headers() {
            request = request.header(name, value);
        }
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
        is_private_for_the_owner(&told);
        let call = shop.maker().last();
        is_private(&shop, &call);
        assert_eq!(rest(&call.text()), rest(&said.body.to_string()));
        assert_eq!(told.text.len() as u64, call.bytes_sent(), "the answer passes as it is");
        assert_eq!(
            shop.sums(&told).await,
            ("ok".to_owned(), 25, 42, 67),
            "thinking is paid where it is not shown, too"
        );
        if said.path.starts_with(MESSAGES) {
            assert_eq!(call.query, "beta=true");
            let own = said.own_headers().into_iter().find(|(name, _)| name == "anthropic-beta").unwrap().1;
            let betas = call.header("anthropic-beta").unwrap();
            assert!(betas.starts_with(&own) && betas.contains("thinking-token-count-2026-05-13"), "{betas}");
        }
    }
    shop.is_clean().await;
}

#[tokio::test]
async fn e12_a_body_in_an_unusual_spelling_is_not_written_anew_and_only_the_name_of_the_model_changes() {
    let shop = Shop::with(async |stack, _| {
        stack.db.sql("UPDATE routes SET upstream_model = 'name-at-the-maker'").await;
    })
    .await;
    // Spaces, line ends, 1.00 and 1e0, escapes that nobody needs, a key twice in a tool's own data, empty lists.
    let messages = r#"[ {"role":"user",  "content":"\u0068alo \ud83d\ude00 \/ 1.00"} ]"#;
    let bodies = [
        (
            MESSAGES,
            format!(
                "{{ \"model\" :\"small-1\",\n\t\"max_tokens\":  50 , \"messages\":{messages},\"temperature\": 1.00}}\n"
            ),
        ),
        (
            CHAT,
            format!(
                "{{\"messages\" : {messages} ,\r\n \"model\": \"gpt-1\", \"temperature\":1.00,\"stop\":[ ] ,\"seed\":7 }}"
            ),
        ),
        (
            RESPONSES,
            format!(
                "{{ \"input\":{messages}, \"top_p\" :1.00,\n\"model\":\"gpt-1\",\"metadata\": {{ \"a\" : \"b\" }} }}"
            ),
        ),
    ];
    for (path, text) in bodies {
        let told = Told::read(shop.caller.send(path, text.clone()).send().await.unwrap()).await;
        assert_eq!(told.status, 200, "{path}: {}", told.text);
        let call = shop.maker().last();
        assert_eq!(call.json()["model"], "name-at-the-maker", "{path}");
        let renamed =
            text.replace("\"small-1\"", "\"name-at-the-maker\"").replace("\"gpt-1\"", "\"name-at-the-maker\"");
        assert_eq!(rest(&call.text()), rest(&renamed), "{path}");
        if path == MESSAGES {
            let front = call.text().split_once(r#"{"metadata":{"user_id":""#).map(|(before, _)| before.to_owned());
            assert_eq!(
                front.as_deref(),
                Some(""),
                "our name for the customer stands directly behind the first bracket"
            );
        }
        shop.row(told.id()).await;
    }
    shop.is_clean().await;
}

macro_rules! answered {
    ($name:literal) => {
        include_str!(concat!("../../../wire/tests/fixtures/answers/", $name))
    };
}

#[tokio::test]
async fn e12_recorded_answers_with_comments_other_line_ends_and_unknown_events_pass_byte_for_byte() {
    let shop = Shop::open().await;
    let unknown = "event: something_new\ndata: {\"type\":\"something_new\", \"a\" : 1.00}\n\n";
    let with_unknown = answered!("msgstream.sse").replacen(
        "event: content_block_start",
        &format!("{unknown}event: content_block_start"),
        1,
    );
    let chat = with(formats()[1].1.clone(), "stream_options", json!({"include_usage": true}));
    let [(_, messages), _, (_, responses)] = formats();
    for (path, body, answers) in [
        (
            MESSAGES,
            messages,
            vec![
                answered!("msg.json"),
                answered!("msgws.json"),
                answered!("msgstream.sse"),
                answered!("msgstreamcomment.sse"),
                answered!("msgstreamcrlf.sse"),
                answered!("msgtext.sse"),
                with_unknown.as_str(),
            ],
        ),
        (
            CHAT,
            chat,
            vec![
                answered!("chat.json"),
                answered!("chatws.json"),
                answered!("chatstream.sse"),
                answered!("chatstreamcrlf.sse"),
                answered!("chatstreamping.sse"),
                answered!("chatstreamtools.sse"),
            ],
        ),
        (RESPONSES, responses, vec![answered!("responses.json"), answered!("respstream.sse")]),
    ] {
        for answer in answers {
            let stream = !answer.trim_start().starts_with('{');
            let kind = if stream { "text/event-stream" } else { "application/json" };
            shop.maker().next(Answer::raw(200, kind, answer.to_owned()));
            let mut body = with(body.clone(), "stream", stream);
            if !stream {
                body.as_object_mut().unwrap().shift_remove("stream_options");
            }
            let told = shop.ask(path, &body).await;
            assert_eq!((told.status, told.broken), (200, false), "{path}: {}", told.text);
            assert_eq!(told.text, answer, "{path}");
            assert_eq!(shop.row(told.id()).await.state, "ok", "{path}: {answer}");
        }
    }
    shop.is_clean().await;
}
