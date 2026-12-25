//! Telegram's Bot API.

mod bot;
mod rules;

pub use bot::{TelegramBot, TelegramCall, TelegramTrouble};

use std::fmt;
use std::ops::Deref;

use http::Method;
use serde_json::{Value, json};

use crate::net::{Call, Options, Reply, Server, json_answer, text_answer};

const TOKEN: &str = "123456789:AAMockCustomerBotTokenForTestsOnly";
const OPS_TOKEN: &str = "987654321:AAMockOperatorBotTokenForTestsOnly";

/// Telegram's Bot API with two bots, one for customers and one for operators, on one address.
///
/// It enforces the documented rules, so a bot that breaks one fails here first: unknown fields, 4,096 characters,
/// 32,768 characters and 500 blocks in a rich message, 64 bytes on a button, one poller at a time, 401 for a wrong
/// token, "chat not found" for people who never wrote to the bot. All methods of [`TelegramBot`] act on the customer
/// bot; [`MockTelegram::ops`] is the other one. The tokens never stand in what [`Server::seen`] returns.
pub struct MockTelegram {
    server: Server,
    customers: TelegramBot,
    operators: TelegramBot,
}

impl Deref for MockTelegram {
    type Target = TelegramBot;

    fn deref(&self) -> &TelegramBot {
        &self.customers
    }
}

impl fmt::Debug for MockTelegram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MockTelegram({})", self.server.url())
    }
}

/// `/bot<token>/method` and `/file/bot<token>/path`: the token, and what follows it.
fn split(path: &str) -> Option<(&str, &str, bool)> {
    let (rest, file) = match path.strip_prefix("/file/bot") {
        Some(rest) => (rest, true),
        None => (path.strip_prefix("/bot")?, false),
    };
    rest.split_once('/').map(|(token, rest)| (token, rest, file))
}

fn hide(path: &str) -> String {
    match split(path) {
        Some((_, rest, false)) => format!("/bot[token]/{rest}"),
        Some((_, rest, true)) => format!("/file/bot[token]/{rest}"),
        None => path.to_owned(),
    }
}

impl MockTelegram {
    /// Starts it on a free port.
    pub async fn start() -> Self {
        let (customers, operators) = (TelegramBot::new(TOKEN, "mock_bot"), TelegramBot::new(OPS_TOKEN, "mock_ops_bot"));
        let bots = [customers.clone(), operators.clone()];
        let options = Options { most_body: 52 << 20, hide: Some(hide), ..Options::default() };
        let server = Server::start(options, move |call| {
            let bots = bots.clone();
            async move { answer(&bots, call).await }
        })
        .await;
        Self { server, customers, operators }
    }

    /// The bot for operators.
    pub fn ops(&self) -> &TelegramBot {
        &self.operators
    }

    /// The server under it: requests with headers, connections.
    pub fn server(&self) -> &Server {
        &self.server
    }

    /// The address to give to the bot instead of `https://api.telegram.org`.
    pub fn url(&self) -> String {
        self.server.url()
    }
}

/// The answer of a refused call.
fn refused(code: u16, description: &str, parameters: &Value) -> Value {
    let mut out = json!({"ok": false, "error_code": code, "description": description});
    if !parameters.is_null() {
        out["parameters"] = parameters.clone();
    }
    out
}

async fn answer(bots: &[TelegramBot], call: Call) -> Reply {
    let found = split(&call.path)
        .and_then(|(token, rest, file)| Some((bots.iter().find(|bot| bot.token() == token)?, rest, file)));
    let Some((bot, rest, file)) = found else {
        return Ok(json_answer(401, &refused(401, "Unauthorized", &Value::Null)).response());
    };
    if file {
        return Ok(match bot.file(rest) {
            Some(bytes) if call.method == Method::GET => text_answer(200, "application/octet-stream", bytes).response(),
            _ => json_answer(404, &refused(404, "Not Found", &Value::Null)).response(),
        });
    }
    bot.handle(rest, &call).await
}
