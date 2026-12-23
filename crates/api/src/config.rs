use std::time::Duration;

use blance_common::{Env, Origin, Problem, Secret};

/// Settings of the account API and the bot's door.
#[derive(Clone, Debug)]
pub struct Config {
    /// `SITE_URL`: errors name the page where something can be confirmed.
    pub site: Origin,
    /// `OPS_URL`: the bot links to it in the group of the operators.
    pub ops: Origin,
    /// `BOT_SERVICE_TOKEN`: what the bot shows. `None`: there is no bot, and its door refuses everybody.
    pub bot_token: Option<Secret<String>>,
    pub pace: Pace,
}

/// How long things stay open. Tests make it shorter.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// A live stream says that it is there, and asks whether its token still counts.
    pub keep_alive: Duration,
    /// A live stream ends after this long; the program connects again.
    pub longest_stream: Duration,
    /// While the bot waits for notices, the database is asked this often.
    pub look: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            keep_alive: Duration::from_secs(15),
            longest_stream: Duration::from_secs(30 * 60),
            look: Duration::from_secs(1),
        }
    }
}

/// A shorter token could be guessed.
const SHORTEST: usize = 32;

impl Config {
    /// Reads `SITE_URL`, `OPS_URL` and `BOT_SERVICE_TOKEN`.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let site = read.need::<Origin>("SITE_URL");
        let ops = read.need::<Origin>("OPS_URL");
        let bot_token = read.maybe::<Secret<String>>("BOT_SERVICE_TOKEN");
        if bot_token.as_ref().is_some_and(|token| token.expose().len() < SHORTEST) {
            read.problem("BOT_SERVICE_TOKEN", "use at least 32 characters");
        }
        read.build(|| Some(Self { site: site?, ops: ops?, bot_token, pace: Pace::default() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_short_token_for_the_bot_is_refused_and_a_missing_one_means_no_bot() {
        let site = ("SITE_URL", "https://example.com");
        let ops = ("OPS_URL", "https://ops.example.ts.net:8443");
        let config = Config::from_env(&Env::from_pairs([site, ops])).unwrap();
        assert!(config.bot_token.is_none());
        let problems = Config::from_env(&Env::from_pairs([site, ops, ("BOT_SERVICE_TOKEN", "short")])).unwrap_err();
        assert_eq!(problems[0].to_string(), "BOT_SERVICE_TOKEN: use at least 32 characters");
        let long = "x".repeat(32);
        assert!(
            Config::from_env(&Env::from_pairs([site, ops, ("BOT_SERVICE_TOKEN", &long)])).unwrap().bot_token.is_some()
        );
        assert_eq!(Config::from_env(&Env::from_pairs([("A", "b")])).unwrap_err().len(), 2);
    }
}
