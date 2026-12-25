//! Settings from `bot.env`, and the addresses of both servers from the container's environment.

use std::time::Duration;

use blance_client::Base;
use blance_common::{Env, Problem, Secret};

/// Where Telegram's Bot API is.
const TELEGRAM: &str = "https://api.telegram.org";

/// Everything the program is told at its start.
#[derive(Clone)]
pub struct Config {
    /// The internal listeners of both servers. One of them is active.
    pub servers: Vec<Base>,
    pub service_token: Secret<String>,
    /// The token of the customers' bot. `None`: there is none.
    pub customer_token: Option<Secret<String>>,
    /// The token of the operators' bot and their group.
    pub operators: Option<(Secret<String>, i64)>,
    /// Whether customers can ask models here. Off until the owner has decided about Telegram's rules.
    pub chat: bool,
    /// Telegram's address. Only a test build can have another one.
    pub telegram: String,
    pub times: Times,
}

/// How long things take. Tests make them shorter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Times {
    /// Between two messages to one person. Telegram wants at most one a second.
    pub person: Duration,
    /// Between two messages to a group. Telegram wants at most 20 a minute.
    pub group: Duration,
    /// Between two views of an answer that is being written.
    pub draft: Duration,
    /// Between two looks whether the customer has pressed Allow on the website.
    pub allow: Duration,
    /// Alerts of one kind within this time become one message. The server lends a notice for 60 seconds, so it stays well
    /// below that.
    pub merge: Duration,
    /// Between two greetings to our server.
    pub hello: Duration,
    /// After something did not work.
    pub pause: Duration,
    /// Between two questions for the cost of an answer that was cut off.
    pub cost: Duration,
    /// How long the bot waits for the rest of a long message. Telegram cuts it into several.
    pub next_piece: Duration,
    /// How long running answers may go on when the program stops.
    pub last_answers: Duration,
}

impl Default for Times {
    fn default() -> Self {
        Self {
            person: Duration::from_millis(1_050),
            group: Duration::from_secs(3),
            draft: Duration::from_secs(1),
            allow: Duration::from_secs(3),
            merge: Duration::from_secs(40),
            hello: Duration::from_secs(600),
            pause: Duration::from_secs(5),
            cost: Duration::from_secs(2),
            next_piece: Duration::from_secs(1),
            last_answers: Duration::from_secs(20),
        }
    }
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("servers", &self.servers.iter().map(Base::host).collect::<Vec<_>>())
            .field("customer_token", &self.customer_token)
            .field("operators", &self.operators.as_ref().map(|(token, chat)| (token, chat)))
            .field("chat", &self.chat)
            .finish_non_exhaustive()
    }
}

impl Config {
    /// Reads and checks everything, and reports every problem at once. `core_urls` is `BOT_CORE_URLS`, which Compose sets.
    pub fn from_env(env: &Env, core_urls: Option<&str>) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let service_token = read.need::<Secret<String>>("BOT_SERVICE_TOKEN");
        if service_token.as_ref().is_some_and(|token| token.expose().len() < 32) {
            read.problem("BOT_SERVICE_TOKEN", "is too short: use the output of openssl rand -hex 32");
        }
        let customer_token = read.maybe::<Secret<String>>("TG_BOT_TOKEN");
        let ops_token = read.maybe::<Secret<String>>("TG_OPS_BOT_TOKEN");
        for (name, token) in [("TG_BOT_TOKEN", &customer_token), ("TG_OPS_BOT_TOKEN", &ops_token)] {
            if token.as_ref().is_some_and(|token| !is_token(token.expose())) {
                read.problem(name, "is not a token from @BotFather: digits, a colon, then letters and digits");
            }
        }
        let group = read.maybe::<i64>("TG_OPS_CHAT_ID");
        if ops_token.is_some() != group.is_some() {
            read.problem("TG_OPS_CHAT_ID", "TG_OPS_BOT_TOKEN and TG_OPS_CHAT_ID belong together: set both or none");
        }
        if let (Some(one), Some(other)) = (&customer_token, &ops_token)
            && one.expose() == other.expose()
        {
            read.problem(
                "TG_OPS_BOT_TOKEN",
                "is the token of the customers' bot; the operators need a bot of their own",
            );
        }
        if customer_token.is_none() && ops_token.is_none() {
            read.problem("TG_BOT_TOKEN", "is missing, and TG_OPS_BOT_TOKEN too: this program has nothing to do");
        }
        let chat = read.or("BOT_CHAT", false);
        let mut servers = Vec::new();
        for text in core_urls.unwrap_or_default().split(',').map(str::trim).filter(|text| !text.is_empty()) {
            match Base::inside(text) {
                Ok(base) => servers.push(base),
                Err(error) => read.problem("BOT_CORE_URLS", &error.to_string()),
            }
        }
        if servers.is_empty() {
            read.problem("BOT_CORE_URLS", "is missing: the internal addresses of both servers, with a comma between");
        }
        read.build(|| {
            Some(Self {
                servers,
                service_token: service_token?,
                customer_token,
                operators: ops_token.zip(group),
                chat,
                telegram: TELEGRAM.to_owned(),
                times: Times::default(),
            })
        })
    }

    /// Talks to a stand-in for Telegram.
    #[must_use]
    pub fn with_telegram(mut self, address: &str) -> Self {
        address.trim_end_matches('/').clone_into(&mut self.telegram);
        self
    }

    /// Other times, for tests.
    #[must_use]
    pub const fn with_times(mut self, times: Times) -> Self {
        self.times = times;
        self
    }
}

/// `123456789:AA…`. Anything else would end up in an address.
fn is_token(text: &str) -> bool {
    text.split_once(':').is_some_and(|(number, secret)| {
        !number.is_empty()
            && number.bytes().all(|b| b.is_ascii_digit())
            && secret.len() >= 20
            && secret.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "123456789:AAMockCustomerBotTokenForTestsOnly";
    const OTHER: &str = "987654321:AAMockOperatorBotTokenForTestsOnly";
    const SERVICE: &str = "0123456789abcdef0123456789abcdef";
    const URLS: Option<&str> = Some("http://172.30.7.11:9091, http://172.30.7.12:9091");

    fn problems(pairs: &[(&str, &str)], urls: Option<&str>) -> String {
        let found = Config::from_env(&Env::from_pairs(pairs.to_vec()), urls).unwrap_err();
        found.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn chat_is_off_unless_it_is_switched_on() {
        let pairs = [("BOT_SERVICE_TOKEN", SERVICE), ("TG_BOT_TOKEN", TOKEN)];
        let config = Config::from_env(&Env::from_pairs(pairs), URLS).unwrap();
        assert!(!config.chat && config.operators.is_none() && config.servers.len() == 2);
        assert_eq!(config.telegram, "https://api.telegram.org");
        let all = [pairs.to_vec(), vec![("TG_OPS_BOT_TOKEN", OTHER), ("TG_OPS_CHAT_ID", "-1001"), ("BOT_CHAT", "on")]];
        let config = Config::from_env(&Env::from_pairs(all.concat()), URLS).unwrap();
        assert!(config.chat && config.operators.as_ref().unwrap().1 == -1001);
        let shown = format!("{config:?}");
        for secret in [TOKEN, OTHER, SERVICE] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn every_problem_is_told_at_once_and_none_repeats_a_secret() {
        let found = problems(
            &[
                ("BOT_SERVICE_TOKEN", "hunter2"),
                ("TG_BOT_TOKEN", "hunter2/../x"),
                ("TG_OPS_CHAT_ID", "-1"),
                ("BOT_CHAT", "x"),
            ],
            Some("core"),
        );
        for part in ["too short", "@BotFather", "belong together", "BOT_CHAT: write true or false", "http://name:port"]
        {
            assert!(found.contains(part), "{part} in {found}");
        }
        assert!(!found.contains("hunter2"));
        let found = problems(&[], None);
        assert!(found.contains("BOT_SERVICE_TOKEN: is missing") && found.contains("nothing to do"), "{found}");
        assert!(found.contains("BOT_CORE_URLS"));
        let same = [
            ("BOT_SERVICE_TOKEN", SERVICE),
            ("TG_BOT_TOKEN", TOKEN),
            ("TG_OPS_BOT_TOKEN", TOKEN),
            ("TG_OPS_CHAT_ID", "1"),
        ];
        assert!(problems(&same, URLS).contains("a bot of their own"));
    }
}
