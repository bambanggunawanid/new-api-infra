//! Which payment providers are connected and how (80-server.md 1).

use blance_common::{Country, Env, Origin, Problem, Reader, Secret};
use blance_store::names::{PayMode, PayProvider};
use url::Url;

/// Tripay's channels that we offer: QRIS, virtual accounts, e-wallets. Never cards or pay-later (PAR-225).
pub const TRIPAY_CHANNELS: [&str; 10] =
    ["QRIS", "QRIS2", "BRIVA", "BNIVA", "MANDIRIVA", "BCAVA", "PERMATAVA", "OVO", "DANA", "SHOPEEPAY"];

/// The settings of this crate.
#[derive(Clone, Debug)]
pub struct Config {
    /// Where customers and providers find us.
    pub(crate) site: Origin,
    /// Takes new payments by bank, QRIS and e-wallet. `None`: switched off.
    pub(crate) bank: Option<PayProvider>,
    /// Takes new payments in crypto.
    pub(crate) crypto: bool,
    /// Every provider whose keys are here finishes the payments it has begun, also when it takes no new ones (PAR-230).
    pub(crate) tripay: Option<TripayConfig>,
    pub(crate) duitku: Option<DuitkuConfig>,
    pub(crate) oxapay: Option<OxapayConfig>,
    pub(crate) blocked: Vec<Country>,
    pub(crate) allow_unknown_country: bool,
    warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct TripayConfig {
    pub mode: PayMode,
    pub merchant_code: String,
    pub api_key: Secret<String>,
    pub private_key: Secret<String>,
    pub channels: Vec<String>,
    /// Instead of the provider's own address, in tests.
    pub base: Option<Url>,
}

#[derive(Clone, Debug)]
pub(crate) struct DuitkuConfig {
    pub mode: PayMode,
    pub merchant_code: String,
    pub api_key: Secret<String>,
    pub version: i64,
    pub base: Option<Url>,
}

#[derive(Clone, Debug)]
pub(crate) struct OxapayConfig {
    pub mode: PayMode,
    pub merchant_key: Secret<String>,
    pub base: Option<Url>,
}

impl Config {
    /// Reads the settings. Every mistake is reported, wrong combinations too, with what to write instead.
    pub fn from_env(env: &Env) -> Result<Self, Vec<Problem>> {
        let mut read = env.reader();
        let site = read.need::<Origin>("SITE_URL");
        let bank = match read.or("PAY_PROVIDER", "none".to_owned()).to_ascii_lowercase().as_str() {
            "none" => None,
            "tripay" => Some(PayProvider::Tripay),
            "duitku" => Some(PayProvider::Duitku),
            _ => {
                read.problem("PAY_PROVIDER", "write none, tripay or duitku");
                None
            }
        };
        let crypto = read.or("CRYPTO_ENABLED", false);
        let bases = test_bases(&mut read);
        let base = |provider: PayProvider| bases.iter().find(|(p, _)| *p == provider).map(|(_, url)| url.clone());
        let tripay = tripay(env, &mut read, bank == Some(PayProvider::Tripay), base(PayProvider::Tripay));
        let duitku = duitku(env, &mut read, bank == Some(PayProvider::Duitku), base(PayProvider::Duitku));
        let oxapay = oxapay(env, &mut read, crypto, base(PayProvider::Oxapay));
        let blocked = countries(&mut read);
        let allow_unknown_country = read.or("CRYPTO_ALLOW_UNKNOWN_COUNTRY", false);

        let modes = [
            tripay.as_ref().map(|c| ("TRIPAY_MODE", c.mode)),
            duitku.as_ref().map(|c| ("DUITKU_MODE", c.mode)),
            oxapay.as_ref().map(|c| ("OXAPAY_MODE", c.mode)),
        ];
        let live: Vec<&str> = modes.iter().flatten().filter(|m| m.1 == PayMode::Production).map(|m| m.0).collect();
        // Real keys must never go to a stand-in, and a stand-in must never add real credit (PAR-232).
        if let (false, Some(name)) = (bases.is_empty(), live.first()) {
            let text = format!("is only for tests, but {name} is production. Remove it, or set {name}=sandbox");
            read.problem("PAY_TEST_BASE_URLS", &text);
        }
        if let (Some(site), Some(name)) = (&site, live.first())
            && !site.is_https()
        {
            read.problem("SITE_URL", &format!("must begin with https:// while {name} is production"));
        }
        let warnings = warnings(site.as_ref(), bank, crypto, &modes);
        read.build(|| {
            Some(Self { site: site?, bank, crypto, tripay, duitku, oxapay, blocked, allow_unknown_country, warnings })
        })
    }

    /// The mode of a provider; `None`: it is not connected.
    pub fn mode(&self, provider: PayProvider) -> Option<PayMode> {
        match provider {
            PayProvider::Tripay => self.tripay.as_ref().map(|c| c.mode),
            PayProvider::Duitku => self.duitku.as_ref().map(|c| c.mode),
            PayProvider::Oxapay => self.oxapay.as_ref().map(|c| c.mode),
        }
    }

    /// Who takes new payments by bank, QRIS and e-wallet.
    pub const fn bank(&self) -> Option<PayProvider> {
        self.bank
    }

    /// Whether crypto is offered, in the countries where it is allowed.
    pub const fn is_crypto_on(&self) -> bool {
        self.crypto
    }

    /// Where a provider reports payments (PAR-228).
    pub(crate) fn callback_url(&self, provider: PayProvider) -> String {
        self.site.at(&format!("/api/pay/webhook/{provider}"))
    }
}

/// `sandbox` until somebody writes `production`.
fn mode(read: &mut Reader<'_>, name: &'static str) -> PayMode {
    let text = read.or(name, "sandbox".to_owned()).to_ascii_lowercase();
    PayMode::parse(&text).unwrap_or_else(|| {
        read.problem(name, "write sandbox or production");
        PayMode::Sandbox
    })
}

/// Reads settings that only make sense together. `None`: none of them is there, or something is wrong, which is reported.
fn together<const N: usize>(
    env: &Env,
    read: &mut Reader<'_>,
    names: [&'static str; N],
    needed_by: Option<&str>,
) -> Option<[Secret<String>; N]> {
    let missing: Vec<&str> = names.iter().copied().filter(|name| !env.has(name)).collect();
    let values = names.map(|name| read.maybe::<Secret<String>>(name));
    let why = match needed_by {
        Some(reason) => format!("is missing: {reason} needs it"),
        None if missing.len() == N => return None,
        None => format!("is missing: {} belong together. Write all of them or none", names.join(", ")),
    };
    for name in &missing {
        read.problem(name, &why);
    }
    let values: Vec<Secret<String>> = values.into_iter().flatten().collect();
    values.try_into().ok()
}

fn tripay(env: &Env, read: &mut Reader<'_>, is_chosen: bool, base: Option<Url>) -> Option<TripayConfig> {
    let mode = mode(read, "TRIPAY_MODE");
    let channels = read.or("TRIPAY_CHANNELS", TRIPAY_CHANNELS.join(","));
    let channels: Vec<String> =
        channels.split(',').map(|c| c.trim().to_ascii_uppercase()).filter(|c| !c.is_empty()).collect();
    if channels.is_empty() || channels.iter().any(|c| !TRIPAY_CHANNELS.contains(&c.as_str())) {
        read.problem("TRIPAY_CHANNELS", &format!("write one or more of {}", TRIPAY_CHANNELS.join(",")));
    }
    let names = ["TRIPAY_MERCHANT_CODE", "TRIPAY_API_KEY", "TRIPAY_PRIVATE_KEY"];
    let [code, api_key, private_key] = together(env, read, names, is_chosen.then_some("PAY_PROVIDER=tripay"))?;
    Some(TripayConfig { mode, merchant_code: code.expose().clone(), api_key, private_key, channels, base })
}

fn duitku(env: &Env, read: &mut Reader<'_>, is_chosen: bool, base: Option<Url>) -> Option<DuitkuConfig> {
    let mode = mode(read, "DUITKU_MODE");
    let version = read.or("DUITKU_SIGNATURE_VERSION", 1i64);
    if !(1..=2).contains(&version) {
        read.problem("DUITKU_SIGNATURE_VERSION", "write 1, or 2 after a payment in the sandbox has worked with it");
    }
    let names = ["DUITKU_MERCHANT_CODE", "DUITKU_API_KEY"];
    let [code, api_key] = together(env, read, names, is_chosen.then_some("PAY_PROVIDER=duitku"))?;
    Some(DuitkuConfig { mode, merchant_code: code.expose().clone(), api_key, version, base })
}

fn oxapay(env: &Env, read: &mut Reader<'_>, is_chosen: bool, base: Option<Url>) -> Option<OxapayConfig> {
    let mode = mode(read, "OXAPAY_MODE");
    let [merchant_key] = together(env, read, ["OXAPAY_MERCHANT_KEY"], is_chosen.then_some("CRYPTO_ENABLED=true"))?;
    Some(OxapayConfig { mode, merchant_key, base })
}

fn countries(read: &mut Reader<'_>) -> Vec<Country> {
    let text = read.or("CRYPTO_BLOCK_COUNTRIES", "ID".to_owned()).to_ascii_uppercase();
    let codes: Vec<&str> = text.split(',').map(str::trim).filter(|c| !c.is_empty()).collect();
    let countries: Vec<Country> = codes.iter().filter_map(|code| Country::parse(code)).collect();
    if countries.len() != codes.len() {
        read.problem(
            "CRYPTO_BLOCK_COUNTRIES",
            "write countries as two letters with commas between them, such as ID,SG",
        );
    }
    countries
}

/// `PAY_TEST_BASE_URLS={"tripay":"http://127.0.0.1:8099/api-sandbox"}`
fn test_bases(read: &mut Reader<'_>) -> Vec<(PayProvider, Url)> {
    let Some(text) = read.maybe::<String>("PAY_TEST_BASE_URLS") else { return Vec::new() };
    let named: Option<Vec<(PayProvider, Url)>> =
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&text).ok().and_then(|map| {
            let pair = |(name, url): (&String, &serde_json::Value)| {
                let url = Url::parse(url.as_str()?).ok()?;
                let is_web = matches!(url.scheme(), "http" | "https") && url.has_host();
                Some((PayProvider::parse(name)?, is_web.then_some(url)?))
            };
            map.iter().map(pair).collect()
        });
    named.unwrap_or_else(|| {
        read.problem(
            "PAY_TEST_BASE_URLS",
            "write JSON with addresses for tripay, duitku or oxapay, such as {\"tripay\":\"http://127.0.0.1:8099/api-sandbox\"}",
        );
        Vec::new()
    })
}

fn warnings(
    site: Option<&Origin>,
    bank: Option<PayProvider>,
    crypto: bool,
    modes: &[Option<(&str, PayMode)>; 3],
) -> Vec<String> {
    let mut warnings = Vec::new();
    let mode = |provider: Option<PayProvider>| {
        let at = PayProvider::ALL.iter().position(|p| Some(*p) == provider)?;
        modes[at].map(|m| m.1)
    };
    let (bank_mode, crypto_mode) = (mode(bank), crypto.then(|| mode(Some(PayProvider::Oxapay))).flatten());
    if site.is_some_and(|site| site.host().starts_with("www.")) && (bank.is_some() || crypto) {
        warnings.push("SITE_URL begins with www. Give the payment providers the address without it.".to_owned());
    }
    if let (Some(a), Some(b)) = (bank_mode, crypto_mode)
        && a != b
    {
        warnings.push(format!("Bank payments run in {a} mode and crypto payments in {b} mode."));
    }
    warnings
}

impl Config {
    /// What works, but is probably not what was meant. Shown on the operators' page Today.
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRIPAY: [(&str, &str); 4] = [
        ("PAY_PROVIDER", "tripay"),
        ("TRIPAY_MERCHANT_CODE", "T0001"),
        ("TRIPAY_API_KEY", "api-secret"),
        ("TRIPAY_PRIVATE_KEY", "private-secret"),
    ];

    fn read(pairs: &[(&str, &str)]) -> Result<Config, Vec<String>> {
        let site = [("SITE_URL", "https://example.com")];
        let all = site.iter().filter(|s| !pairs.iter().any(|p| p.0 == s.0)).chain(pairs).copied();
        let problems = |list: Vec<Problem>| list.iter().map(ToString::to_string).collect();
        Config::from_env(&Env::from_pairs(all)).map_err(problems)
    }

    fn with(pairs: &[(&'static str, &'static str)]) -> Result<Config, Vec<String>> {
        read(&[&TRIPAY, pairs].concat())
    }

    #[test]
    fn par_237_without_settings_everything_is_off() {
        let config = read(&[]).unwrap();
        assert!(config.bank.is_none() && !config.crypto && config.warnings().is_empty());
        assert_eq!(config.blocked, [Country::parse("ID").unwrap()]);
        assert!(PayProvider::ALL.iter().all(|p| config.mode(*p).is_none()));
    }

    #[test]
    fn par_230_a_provider_with_keys_stays_connected_when_another_one_takes_new_payments() {
        let duitku = [("PAY_PROVIDER", "duitku"), ("DUITKU_MERCHANT_CODE", "D1"), ("DUITKU_API_KEY", "k")];
        let config = read(&[&TRIPAY[1..], &duitku].concat()).unwrap();
        assert_eq!(config.bank, Some(PayProvider::Duitku));
        assert_eq!(config.mode(PayProvider::Tripay), Some(PayMode::Sandbox));
        assert_eq!(config.callback_url(PayProvider::Tripay), "https://example.com/api/pay/webhook/tripay");
    }

    // PAR-232
    #[test]
    fn every_wrong_combination_is_explained() {
        let sandbox = r#"{"tripay":"http://127.0.0.1:1/x"}"#;
        for (pairs, says) in [
            (vec![("PAY_PROVIDER", "midtrans")], "PAY_PROVIDER: write none, tripay or duitku"),
            (vec![("PAY_PROVIDER", "tripay")], "TRIPAY_API_KEY: is missing: PAY_PROVIDER=tripay needs it"),
            (vec![("CRYPTO_ENABLED", "true")], "OXAPAY_MERCHANT_KEY: is missing: CRYPTO_ENABLED=true needs it"),
            (
                vec![("DUITKU_API_KEY", "k")],
                "DUITKU_MERCHANT_CODE: is missing: DUITKU_MERCHANT_CODE, DUITKU_API_KEY belong together. Write all of them or none",
            ),
            ([&TRIPAY[..], &[("TRIPAY_MODE", "live")]].concat(), "TRIPAY_MODE: write sandbox or production"),
            (vec![("DUITKU_SIGNATURE_VERSION", "3")], "DUITKU_SIGNATURE_VERSION: write 1, or 2 after"),
            (vec![("TRIPAY_CHANNELS", "QRIS,KREDIVO")], "TRIPAY_CHANNELS: write one or more of QRIS,QRIS2,"),
            (
                vec![("CRYPTO_BLOCK_COUNTRIES", "ID,Indonesia")],
                "CRYPTO_BLOCK_COUNTRIES: write countries as two letters",
            ),
            (vec![("PAY_TEST_BASE_URLS", "http://x")], "PAY_TEST_BASE_URLS: write JSON"),
            (vec![("PAY_TEST_BASE_URLS", r#"{"tripay":"file:///x"}"#)], "PAY_TEST_BASE_URLS: write JSON"),
            (
                [&TRIPAY[..], &[("TRIPAY_MODE", "production"), ("PAY_TEST_BASE_URLS", sandbox)]].concat(),
                "PAY_TEST_BASE_URLS: is only for tests, but TRIPAY_MODE is production",
            ),
            (
                [&TRIPAY[..], &[("TRIPAY_MODE", "production"), ("SITE_URL", "http://localhost:80")]].concat(),
                "SITE_URL: must begin with https:// while TRIPAY_MODE is production",
            ),
        ] {
            let problems = read(&pairs).unwrap_err();
            assert!(problems.iter().any(|p| p.starts_with(says)), "{says}: {problems:?}");
        }
    }

    #[test]
    fn channels_countries_and_warnings_are_read() {
        let config = with(&[
            ("TRIPAY_MODE", "Production"),
            ("TRIPAY_CHANNELS", " qris2, BCAVA,"),
            ("CRYPTO_ENABLED", "yes"),
            ("OXAPAY_MERCHANT_KEY", "crypto-secret"),
            ("CRYPTO_BLOCK_COUNTRIES", "id, sg"),
            ("SITE_URL", "https://www.example.com"),
        ])
        .unwrap();
        assert_eq!(config.tripay.as_ref().unwrap().channels, ["QRIS2", "BCAVA"]);
        assert_eq!(config.blocked.len(), 2);
        assert_eq!(config.warnings().len(), 2, "{:?}", config.warnings());
        assert!(config.warnings()[1].contains("production mode and crypto payments in sandbox mode"));
        let printed = format!("{config:?}");
        assert!(!printed.contains("-secret"), "{printed}");
        assert_eq!(read(&[("CRYPTO_BLOCK_COUNTRIES", ",")]).unwrap().blocked, []);
    }
}
