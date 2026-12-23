//! `providers.options`: what one provider can do and allows, where it differs from its preset.

use blance_store::catalogue::Provider;
use blance_store::names::Wire;
use blance_wire::Endpoint;
use blance_wire::ending::FREE_REFUSALS;
use blance_wire::splice::Preset;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::presets;

/// Whether requests carry the customer's own profile at the provider.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Profiles {
    #[default]
    Off,
    /// Where a customer has one, it is sent.
    On,
    /// No request leaves before the customer has one.
    Required,
}

/// The JSON as an operator can write it. What is missing comes from the preset.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Written {
    endpoints: Option<Vec<String>>,
    input_per_min: Option<u64>,
    output_per_min: Option<u64>,
    count_per_min: Option<u64>,
    counter: Option<bool>,
    thinking_count: Option<bool>,
    profiles: Option<Profiles>,
    profile_key: Option<i64>,
    profile_access: Option<String>,
    free_refusals: Option<Vec<String>>,
}

impl Written {
    /// Reads every option on its own: a mistake in one of them does not take the others out of force. The console checks
    /// them before they are stored, and a job looks again.
    fn read(options: &Value) -> Self {
        fn one<T: DeserializeOwned>(options: &Value, name: &str) -> Option<T> {
            T::deserialize(options.get(name)?).ok()
        }
        Self {
            endpoints: one(options, "endpoints"),
            input_per_min: one(options, "input_per_min"),
            output_per_min: one(options, "output_per_min"),
            count_per_min: one(options, "count_per_min"),
            counter: one(options, "counter"),
            thinking_count: one(options, "thinking_count"),
            // This one protects the owner's account, so a word that nobody knows is taken for the strictest.
            profiles: options
                .get("profiles")
                .filter(|value| !value.is_null())
                .map(|value| Profiles::deserialize(value).unwrap_or(Profiles::Required)),
            profile_key: one(options, "profile_key"),
            profile_access: one(options, "profile_access"),
            free_refusals: one(options, "free_refusals"),
        }
    }
}

/// The options of a provider with what they mean, for the operators' console.
pub const PROVIDER_OPTIONS: &[(&str, &str)] = &[
    ("endpoints", "Which of messages, chat, responses and embeddings it has. Without this: what its preset says."),
    ("input_per_min", "Input tokens a minute that the provider allows us. One account may use a quarter."),
    ("output_per_min", "Output tokens a minute that the provider allows us. One account may use a quarter."),
    ("count_per_min", "Calls of its token counter a minute that the provider allows us. Customers may use half."),
    ("counter", "Whether it has a free token counter: true or false."),
    ("thinking_count", "Whether to ask it how much it thought without showing it: true or false."),
    ("profiles", "Whether customers have profiles of their own there: off, on or required."),
    ("profile_key", "Number of the key that may make profiles. That key is used for nothing else."),
    ("profile_access", "What the provider has agreed our customers are: application or passthrough."),
    ("free_refusals", "Categories of refusals that the provider does not bill when they come before any output."),
];

/// Checks options before they are stored. The error is a sentence for the operator.
pub fn check_options(options: &Value) -> Result<(), String> {
    let fields = options.as_object().ok_or("The options must be a JSON object.")?;
    let is_known = |name: &str| PROVIDER_OPTIONS.iter().any(|(known, _)| *known == name);
    if let Some(name) = fields.keys().find(|name| !is_known(name)) {
        return Err(format!("There is no option '{name}'."));
    }
    let written = Written::deserialize(options).map_err(|error| format!("The options cannot be read: {error}."))?;
    let endpoints = ["messages", "chat", "responses", "embeddings"];
    if let Some(wrong) = written.endpoints.iter().flatten().find(|name| !endpoints.contains(&name.as_str())) {
        return Err(format!("There is no endpoint '{wrong}'. Use {}.", endpoints.join(", ")));
    }
    if written.profile_access.is_some_and(|access| !["application", "passthrough"].contains(&access.as_str())) {
        return Err("The option 'profile_access' is application or passthrough.".to_owned());
    }
    Ok(())
}

/// What counts for a request.
#[derive(Clone, Debug)]
pub(crate) struct Options {
    /// Which fields it knows.
    pub preset: Preset,
    pub chat: bool,
    pub responses: bool,
    pub embeddings: bool,
    /// Tokens a minute that the maker allows us for all customers together. One account may use a quarter.
    pub input_per_min: Option<u64>,
    pub output_per_min: Option<u64>,
    /// Calls of the token counter a minute that the maker allows us. Customers may use half.
    pub count_per_min: Option<u64>,
    /// It has a free token counter.
    pub counter: bool,
    /// Ask it to report how much it thought without showing it.
    pub thinking_count: bool,
    pub profiles: Profiles,
    /// Row in `provider_keys` of the credential that may make profiles. It is never used for model requests.
    pub profile_key: Option<i64>,
    /// `application` or `passthrough`: what the provider has agreed the customers are.
    pub profile_access: String,
    /// Categories of refusals that the provider does not bill when they come before any output.
    pub free_refusals: Vec<String>,
}

impl Options {
    pub fn of(provider: &Provider) -> Self {
        let written = Written::read(&provider.options);
        let preset = presets::provider(&provider.preset);
        let is_openai = provider.wire == Wire::OpenAi;
        let usual: Vec<String> = match preset {
            Some(preset) => preset.endpoints.clone(),
            None if is_openai => vec!["chat".to_owned(), "embeddings".to_owned()],
            None => vec!["messages".to_owned()],
        };
        let endpoints = written.endpoints.unwrap_or(usual);
        let has = |name: &str| is_openai && endpoints.iter().any(|e| e == name);
        Self {
            preset: if provider.preset == "openai" { Preset::OpenAi } else { Preset::Compatible },
            chat: has("chat"),
            responses: has("responses"),
            embeddings: has("embeddings"),
            input_per_min: written.input_per_min.filter(|n| *n > 0),
            output_per_min: written.output_per_min.filter(|n| *n > 0),
            count_per_min: written.count_per_min,
            counter: written.counter.unwrap_or_else(|| preset.map_or(!is_openai, |p| p.counter)),
            thinking_count: written.thinking_count.unwrap_or(true) && !is_openai,
            // Without the credential nobody has a profile, so none is asked for.
            profiles: written.profiles.unwrap_or(if written.profile_key.is_some() {
                Profiles::On
            } else {
                Profiles::Off
            }),
            profile_key: written.profile_key,
            profile_access: written.profile_access.unwrap_or_else(|| "passthrough".to_owned()),
            free_refusals: written
                .free_refusals
                .unwrap_or_else(|| FREE_REFUSALS.iter().map(|&category| category.to_owned()).collect()),
        }
    }

    /// Whether it answers at this endpoint in its own format.
    pub const fn has(&self, endpoint: Endpoint, wire: Wire) -> bool {
        match (endpoint, wire) {
            (Endpoint::Messages | Endpoint::CountTokens, Wire::Anthropic) => true,
            (Endpoint::Chat, Wire::OpenAi) => self.chat,
            (Endpoint::Responses, Wire::OpenAi) => self.responses,
            (Endpoint::Embeddings, Wire::OpenAi) => self.embeddings,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_mistake_in_one_option_does_not_take_the_others_out_of_force() {
        let written = Written::read(&json!({"profiles": "required", "input_per_min": "many", "count_per_min": 60}));
        assert_eq!((written.profiles, written.input_per_min), (Some(Profiles::Required), None));
        assert_eq!(written.count_per_min, Some(60));
        assert_eq!(Written::read(&json!({"profiles": "requird"})).profiles, Some(Profiles::Required));
        assert_eq!(Written::read(&json!({"profiles": null})).profiles, None);
        assert_eq!(Written::read(&json!("nonsense")).counter, None);
    }

    #[test]
    fn options_are_checked_before_they_are_stored() {
        let all = json!({
            "endpoints": ["chat"], "input_per_min": 1, "output_per_min": 1, "count_per_min": 1, "counter": true,
            "thinking_count": false, "profiles": "required", "profile_key": 2, "profile_access": "application",
            "free_refusals": ["cyber"],
        });
        assert_eq!(check_options(&all), Ok(()));
        assert_eq!(all.as_object().unwrap().len(), PROVIDER_OPTIONS.len(), "every option has its meaning");
        assert_eq!(check_options(&json!({})), Ok(()));
        for (wrong, says) in [
            (json!([]), "JSON object"),
            (json!({"input_per_minute": 1}), "There is no option 'input_per_minute'."),
            (json!({"input_per_min": "many"}), "cannot be read"),
            (json!({"endpoints": ["images"]}), "There is no endpoint 'images'."),
            (json!({"profiles": "perhaps"}), "cannot be read"),
            (json!({"profile_access": "x"}), "application or passthrough"),
        ] {
            let told = check_options(&wrong).unwrap_err();
            assert!(told.contains(says), "{told}");
        }
    }
}
