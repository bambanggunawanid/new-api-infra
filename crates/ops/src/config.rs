use std::net::IpAddr;

use blance_common::{Env, Origin, Problem};

/// Settings of the operators' door.
#[derive(Clone, Debug)]
pub struct Config {
    /// `OPS_URL`: requests for another host are refused.
    pub ops: Origin,
    pub site: Origin,
    pub api: Origin,
    /// `BLANCE_OPS_PROXY`: the only peer that may knock here.
    pub proxy: IpAddr,
    /// Whether sign-up asks for a bot check (`TURNSTILE_SITE_KEY`).
    pub bot_check: bool,
    /// Things in the settings file that work, but are probably not what was meant. Today shows them beside those of the
    /// payments; the server may add its own.
    pub warnings: Vec<String>,
}

impl Config {
    /// Reads the settings, or says everything that is wrong with them.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let (ops, site, api) = (read.need("OPS_URL"), read.need("SITE_URL"), read.need("API_URL"));
        let proxy = read.need("BLANCE_OPS_PROXY");
        let bot_check = env.has("TURNSTILE_SITE_KEY");
        read.build(|| Some(Self { ops: ops?, site: site?, api: api?, proxy: proxy?, bot_check, warnings: Vec::new() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_missing_setting_is_named() {
        let problems = Config::from_env(&Env::from_pairs([("OPS_URL", "https://ops.example.com:8443")])).unwrap_err();
        let names: Vec<&str> = problems.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["SITE_URL", "API_URL", "BLANCE_OPS_PROXY"]);
        let good = Env::from_pairs([
            ("OPS_URL", "https://ops.example.com:8443"),
            ("SITE_URL", "https://example.com"),
            ("API_URL", "https://api.example.com"),
            ("BLANCE_OPS_PROXY", "172.30.3.2"),
        ]);
        let config = Config::from_env(&good).unwrap();
        assert!(!config.bot_check && config.ops.authority() == "ops.example.com:8443");
    }
}
