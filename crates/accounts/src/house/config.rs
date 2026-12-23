use blance_common::{Env, Origin, Problem};

/// Settings of this half: the addresses of our doors, and rules for the operators' network.
#[derive(Clone, Debug)]
pub struct Config {
    /// `SITE_URL`: pages for customers. Every link that leaves the house begins with it, never with a request's `Host`.
    pub site: Origin,
    /// `API_URL`: told to programs that sign in.
    pub api: Origin,
    /// `OPS_URL`: the operators' door.
    pub ops: Origin,
    /// `OPS_ALLOW_TAGGED_DEVICES`: an operator whose tailnet login is fixed may also come from a device that has a tag
    /// instead of a login.
    pub allow_tagged: bool,
    /// Providers on this machine over plain http. Only the test build of the server sets it.
    pub loopback_providers: bool,
}

impl Config {
    /// The three doors, and the strict rules for everything else.
    pub const fn new(site: Origin, api: Origin, ops: Origin) -> Self {
        Self { site, api, ops, allow_tagged: false, loopback_providers: false }
    }

    /// Reads the settings of the server and names every one that is missing or wrong.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let (site, api, ops) = (read.need("SITE_URL"), read.need("API_URL"), read.need("OPS_URL"));
        let allow_tagged = read.or("OPS_ALLOW_TAGGED_DEVICES", false);
        read.build(|| Some(Self { allow_tagged, ..Self::new(site?, api?, ops?) }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_addresses_are_needed_and_every_missing_one_is_named() {
        let good = Env::from_pairs([
            ("SITE_URL", "https://example.com"),
            ("API_URL", "https://api.example.com"),
            ("OPS_URL", "https://ops.example.ts.net:8443"),
            ("OPS_ALLOW_TAGGED_DEVICES", "true"),
        ]);
        let config = Config::from_env(&good).unwrap();
        assert!(config.allow_tagged && !config.loopback_providers);
        assert_eq!(config.site.at("/app"), "https://example.com/app");
        let problems = Config::from_env(&Env::from_pairs([("API_URL", "https://api.example.com")])).unwrap_err();
        let names: Vec<&str> = problems.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["SITE_URL", "OPS_URL"]);
    }
}
