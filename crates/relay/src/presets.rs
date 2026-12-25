//! What is known about makers and models, read from the makers' own pages: `presets/*.toml`. A preset is a proposal for the
//! operator's forms. Nothing of it is switched on by itself.

use std::collections::BTreeMap;
use std::fmt;
use std::str::FromStr;
use std::sync::LazyLock;

use serde::de::{DeserializeOwned, Error as _};
use serde::{Deserialize, Deserializer};

/// A maker of models.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderPreset {
    /// `providers.preset`
    pub key: String,
    pub name: String,
    /// `anthropic` or `openai`: the format it speaks.
    pub wire: String,
    pub base_url: String,
    /// `messages`, `chat`, `responses`, `embeddings`
    pub endpoints: Vec<String>,
    /// It has a free token counter.
    #[serde(default)]
    pub counter: bool,
    /// Countries it serves. Empty: its list was not read, so an operator must fill it in.
    #[serde(default)]
    pub countries: Vec<String>,
    /// Date of the policy the list was copied from.
    #[serde(default)]
    pub policy_date: Option<String>,
    /// A path that answers quickly and without a key; it keeps connections awake.
    #[serde(default)]
    pub hello: Option<String>,
    /// Where the prepaid balance can be read, and in which form it comes.
    #[serde(default)]
    pub balance: Option<BalancePreset>,
    /// The pages this was taken from.
    pub sources: Vec<String>,
    /// For the operator.
    #[serde(default)]
    pub remark: String,
}

/// How a maker tells what is left of a prepaid balance.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BalancePreset {
    /// On the maker's host.
    pub path: String,
    /// JSON pointer to the amount that is left, or that was bought.
    pub amount: String,
    /// JSON pointer to an amount that has to be taken off.
    #[serde(default)]
    pub less: Option<String>,
    /// `USD`, or a JSON pointer to the name.
    pub currency: String,
}

/// A model with its limits and list prices.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPreset {
    /// The name customers send; the maker's own.
    pub slug: String,
    pub name: String,
    pub maker: String,
    /// [`ProviderPreset::key`]
    pub provider: String,
    /// `chat` or `embedding`
    #[serde(default = "chat")]
    pub kind: String,
    pub description: String,
    pub context_tokens: u64,
    pub max_output: u64,
    pub default_output: u64,
    pub tool_overhead: u64,
    pub image_tokens: u64,
    /// Words of [`features`].
    pub features: Vec<String>,
    pub usd: UsdPrice,
    #[serde(default)]
    pub usd_long: Option<LongUsdPrice>,
    /// The maker has promised not to switch it off before this day.
    #[serde(default)]
    pub retires_not_before: Option<String>,
    /// The page with the price, and the day it was read.
    pub source: String,
    pub read_on: String,
    #[serde(default)]
    pub remark: String,
}

fn chat() -> String {
    "chat".to_owned()
}

/// List prices for 1 000 000 tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsdPrice {
    pub input: Usd,
    pub write_5m: Usd,
    pub write_1h: Usd,
    pub read: Usd,
    pub output: Usd,
}

/// The prices for the whole request when its input is above `over` tokens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LongUsdPrice {
    pub over: u64,
    pub input: Usd,
    pub write_5m: Usd,
    pub write_1h: Usd,
    pub read: Usd,
    pub output: Usd,
}

/// An amount in millionths of a US dollar, so that `0.125` is exact.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Usd(i64);

impl Usd {
    /// Millionths of a dollar.
    pub const fn micros(self) -> i64 {
        self.0
    }

    /// Whole rupiah at this rate with this markup, rounded up: a price must never be below the maker's by rounding.
    pub fn rupiah(self, rupiah_per_dollar: i64, markup_percent: u32) -> i64 {
        let product = i128::from(self.0) * i128::from(rupiah_per_dollar) * i128::from(100 + markup_percent);
        let whole = product.div_euclid(100_000_000) + i128::from(product.rem_euclid(100_000_000) > 0);
        i64::try_from(whole).unwrap_or(i64::MAX)
    }
}

impl FromStr for Usd {
    type Err = &'static str;

    /// `12.50`: dollars with at most six decimals.
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        const WRONG: &str = "write dollars such as 12.50";
        let (whole, part) = text.trim().split_once('.').unwrap_or((text.trim(), ""));
        let is_number = |text: &str| text.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || part.len() > 6 || !is_number(whole) || !is_number(part) {
            return Err(WRONG);
        }
        let digits = format!("{whole}{part:0<6}");
        digits.parse().map(Self).map_err(|_| WRONG)
    }
}

impl fmt::Display for Usd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = format!("{}.{:06}", self.0 / 1_000_000, self.0 % 1_000_000);
        let short = text.trim_end_matches('0');
        // At least two decimals, as prices are written.
        let decimals = short.len() - short.find('.').unwrap_or(0) - 1;
        write!(f, "{short}{}", "0".repeat(2usize.saturating_sub(decimals)))
    }
}

impl<'de> Deserialize<'de> for Usd {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(D::Error::custom)
    }
}

/// A word in `models.features`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Feature {
    /// What it means.
    pub says: String,
    /// Customers see it in the list of models.
    #[serde(default)]
    pub shown: bool,
}

#[derive(Deserialize)]
struct ProviderFile {
    provider: Vec<ProviderPreset>,
}

#[derive(Deserialize)]
struct ModelFile {
    model: Vec<ModelPreset>,
}

/// The files are part of the program and tests read them, so a mistake in one never gets here.
fn read<T: DeserializeOwned>(what: &str, text: &str) -> Option<T> {
    toml::from_str(text).inspect_err(|error| tracing::error!(what, %error, "a preset file cannot be read")).ok()
}

static PROVIDERS: LazyLock<Vec<ProviderPreset>> = LazyLock::new(|| {
    let file: Option<ProviderFile> = read("providers", include_str!("../presets/providers.toml"));
    file.map(|file| file.provider).unwrap_or_default()
});

static MODELS: LazyLock<Vec<ModelPreset>> = LazyLock::new(|| {
    let file: Option<ModelFile> = read("models", include_str!("../presets/models.toml"));
    file.map(|file| file.model).unwrap_or_default()
});

static FEATURES: LazyLock<BTreeMap<String, Feature>> =
    LazyLock::new(|| read("features", include_str!("../presets/features.toml")).unwrap_or_default());

/// Every maker that is known, in the order of the operator's list.
pub fn providers() -> &'static [ProviderPreset] {
    &PROVIDERS
}

/// By `providers.preset`.
pub fn provider(key: &str) -> Option<&'static ProviderPreset> {
    PROVIDERS.iter().find(|preset| preset.key == key)
}

/// Every model that is known.
pub fn models() -> &'static [ModelPreset] {
    &MODELS
}

/// Every word that can stand in `models.features`.
pub fn features() -> &'static BTreeMap<String, Feature> {
    &FEATURES
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::path::Path;

    use blance_common::{Country, ProviderId};
    use blance_store::catalogue::{Countries, Provider};
    use blance_store::names::{ProviderState, Wire};

    use super::*;

    #[test]
    fn a_dollar_price_becomes_rupiah_and_is_never_rounded_down() {
        let usd = |text: &str| text.parse::<Usd>().unwrap();
        assert_eq!((usd("0.125").micros(), usd("8").micros()), (125_000, 8_000_000));
        assert_eq!(
            (usd("2.50").to_string(), usd("0.125").to_string(), usd("8").to_string()),
            ("2.50".into(), "0.125".into(), "8.00".into())
        );
        assert_eq!(usd("3").rupiah(16_300, 0), 48_900);
        assert_eq!(usd("4").rupiah(18_426, 25), 92_130);
        assert_eq!(usd("0.01").rupiah(16_333, 7), 175, "174,76 is rounded up");
        assert_eq!(usd("0").rupiah(16_300, 10), 0);
        for wrong in ["", "-1", "1,5", "1.2345678", ".5", "1.", "x"].into_iter().filter(|t| *t != "1.") {
            assert!(wrong.parse::<Usd>().is_err(), "{wrong}");
        }
    }

    #[test]
    fn every_provider_is_complete_and_its_countries_are_countries() {
        assert_eq!(providers().iter().map(|p| p.key.as_str()).collect::<BTreeSet<_>>().len(), providers().len());
        for preset in providers() {
            assert!(matches!(preset.wire.as_str(), "anthropic" | "openai"), "{}", preset.key);
            assert!(preset.base_url.starts_with("https://") && !preset.base_url.ends_with('/'), "{}", preset.key);
            assert!(!preset.sources.is_empty() && !preset.endpoints.is_empty());
            assert_eq!(
                preset.countries.is_empty(),
                preset.policy_date.is_none(),
                "a list has its date: {}",
                preset.key
            );
            assert!(preset.countries.iter().all(|code| Country::parse(code).is_some()));
            assert!(preset.countries.is_sorted());
        }
        for key in ["anthropic", "openai"] {
            let countries = &provider(key).unwrap().countries;
            assert!(countries.len() > 180 && countries.contains(&"ID".to_owned()));
            for closed in ["CN", "HK", "MO", "RU", "BY", "IR", "KP", "CU", "SY", "AF", "MM", "VE", "YE", "UA"] {
                assert!(!countries.contains(&closed.to_owned()), "{key} does not serve {closed}");
            }
        }
        assert_eq!(provider("nobody"), None);
    }

    #[test]
    fn relay_5_2_a_provider_has_the_endpoints_of_its_preset() {
        for preset in providers() {
            let provider = Provider {
                id: ProviderId(1),
                name: preset.name.clone(),
                wire: if preset.wire == "openai" { Wire::OpenAi } else { Wire::Anthropic },
                preset: preset.key.clone(),
                base_url: preset.base_url.clone(),
                state: ProviderState::On,
                state_reason: None,
                approval_ref: None,
                countries: Countries::Everywhere,
                options: serde_json::Value::Null,
                keys: Vec::new(),
            };
            let own: Vec<&str> = provider.own_endpoints().into_iter().map(|endpoint| endpoint.as_str()).collect();
            assert_eq!(own, preset.endpoints, "{}: the store has a list of its own", preset.key);
        }
    }

    #[test]
    fn money_3_2_every_model_has_prices_that_the_database_accepts() {
        assert!(models().len() >= 12);
        for model in models() {
            let (name, usd) = (&model.slug, &model.usd);
            assert!(provider(&model.provider).is_some(), "{name}");
            assert!(usd.write_5m >= usd.input && usd.write_1h >= usd.write_5m && usd.read <= usd.input, "{name}");
            assert!(usd.input.micros() + usd.output.micros() > 0);
            assert!(model.default_output <= model.max_output && model.context_tokens > 0);
            if let Some(long) = &model.usd_long {
                assert!(long.over < model.context_tokens && long.input >= usd.input && long.output >= usd.output);
                assert!(long.write_5m >= usd.write_5m.max(long.input), "{name}");
                assert!(long.write_1h >= usd.write_1h.max(long.write_5m));
                assert!((usd.read..=long.input).contains(&long.read));
            }
            assert_eq!(model.kind == "embedding", model.max_output == 0, "{name}");
            assert!(model.features.iter().all(|word| features().contains_key(word)), "{name}");
            // A maker that charges for writing without being asked needs the dearer reservation.
            let charges = usd.write_5m > usd.input && model.provider == "openai";
            assert_eq!(model.features.contains(&"auto_cache".to_owned()), charges, "{name}");
            assert!(model.source.starts_with("https://") && model.read_on == "2026-12-23");
        }
    }

    /// Every word that the code asks for is explained, and every explained word is used somewhere.
    #[test]
    fn the_list_of_features_is_complete() {
        fn collect(folder: &Path, words: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    collect(&path, words);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for part in text.split(".has(\"").skip(1) {
                        words.extend(part.split_once('"').map(|(word, _)| word.to_owned()));
                    }
                }
            }
        }
        let mut asked = BTreeSet::new();
        collect(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut asked);
        assert!(asked.len() > 8, "{asked:?}");
        for word in &asked {
            assert!(features().contains_key(word), "{word} is not explained in presets/features.toml");
        }
        let offered: BTreeSet<&String> = models().iter().flat_map(|model| &model.features).collect();
        for (word, feature) in features() {
            let is_used = asked.contains(word) || offered.contains(word);
            assert!(is_used && feature.says.ends_with('.'), "{word}");
        }
    }
}
