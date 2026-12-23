//! What an operator can ask a provider, and how the model API is doing.

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Ms, ProviderId, Secret};
use blance_store::catalogue::Provider;
use blance_store::names::{ModelKind, ProviderKeyState, ProviderState, Wire};
use http::{HeaderMap, Method};
use serde_json::{Value, json};

use crate::headers::{self, Extra};
use crate::numbers::Speed;
use crate::presets::{self, BalancePreset};
use crate::provider::{Closed, Options, Profiles, Upstream};
use crate::relay::Relay;
use crate::route::Way;
use crate::trouble::{Said, first_words};

/// What a small question to a provider has shown (PAR-147).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Probe {
    pub ok: bool,
    pub status: Option<u16>,
    pub took: Duration,
    /// The provider's own words, or ours when it was not reached. Only for operators.
    pub says: String,
}

/// A model as its provider lists it (PAR-148).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RemoteModel {
    pub id: String,
    pub name: Option<String>,
    pub context_tokens: Option<u64>,
    pub max_output: Option<u64>,
    pub retires_at: Option<Ms>,
}

/// What is left of a prepaid balance at a provider (PAR-149).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoteBalance {
    /// With two decimals, in the provider's currency.
    pub amount: String,
    pub currency: String,
}

/// Why a provider could not be asked. The text is for operators.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AskError {
    #[error("This provider does not exist.")]
    Unknown,
    #[error("This provider has no key that opens. Type it again.")]
    NoKey,
    #[error("This provider does not say what is left of a balance.")]
    NoBalance,
    #[error("The address of this provider cannot be used: {0}.")]
    Address(String),
    #[error("The provider was not reached: {0}.")]
    Unreachable(String),
    #[error("The provider answered {status}: {says}")]
    Refused { status: u16, says: String },
    #[error("The provider's answer could not be read.")]
    Unreadable,
}

/// How the model API is doing now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Health {
    pub in_flight: usize,
    /// Memory for bodies, in bytes.
    pub body_bytes: u64,
    /// The last full minute.
    pub speed: Speed,
    pub providers: Vec<ProviderHealth>,
}

/// One provider in [`Health`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderHealth {
    pub id: ProviderId,
    pub name: String,
    /// Why it is not asked now, although it is on.
    pub closed: Option<Closed>,
    /// Connections that are kept warm; 0 without HTTP/2.
    pub connections: usize,
    pub is_http1: bool,
    /// Connections ever opened by this server.
    pub dials: u64,
    pub last_ok: Option<Ms>,
    pub last_error: Option<(Ms, String)>,
    /// `not set up`, `on` or `required`: whether customers have profiles of their own there.
    pub profiles: &'static str,
}

/// Everything needed to ask a provider something, whether it is on or not.
struct Desk {
    upstream: Arc<Upstream>,
    options: Options,
    preset: String,
    key: Secret<String>,
}

impl Relay {
    fn desk(&self, id: ProviderId) -> Result<Desk, AskError> {
        let catalogue = self.store.catalogue();
        let provider = catalogue.provider(id).filter(|p| p.state != ProviderState::Deleted).ok_or(AskError::Unknown)?;
        let options = Options::of(provider);
        let upstream = self.providers.get(provider).map_err(|error| AskError::Address(error.to_string()))?;
        let key = first_key(provider, &options).ok_or(AskError::NoKey)?;
        Ok(Desk { upstream, options, preset: provider.preset.clone(), key })
    }

    async fn question(&self, desk: &Desk, method: Method, path: &str, body: Option<Value>) -> Result<Said, AskError> {
        let extra = Extra { version: None, count_thinking: false, profile: None };
        let head = headers::outgoing(&HeaderMap::new(), Way::Native, desk.upstream.wire(), &extra);
        let body = body.map(|body| body.to_string().into()).unwrap_or_default();
        let said = self.ask(&desk.upstream, (method, path), head, Some(desk.key.expose()), body).await;
        said.map_err(|error| AskError::Unreachable(error.to_string()))
    }

    /// Sends one small request to a provider, also to one that is off. `model` is the name the provider knows. It costs the
    /// house a few tokens.
    pub async fn probe(&self, provider: ProviderId, model: &str) -> Result<Probe, AskError> {
        let desk = self.desk(provider)?;
        let is_embedding = self.store.catalogue().models.iter().any(|m| {
            let is_this = m.routes.iter().any(|route| route.provider == provider && route.upstream_model == model);
            is_this && m.kind == ModelKind::Embedding
        });
        let says = "Answer with the word OK.";
        let (path, body) = if desk.upstream.wire() == Wire::Anthropic {
            let turn = json!([{"role": "user", "content": says}]);
            ("/v1/messages", json!({"model": model, "max_tokens": 16, "messages": turn}))
        } else if is_embedding {
            ("/v1/embeddings", json!({"model": model, "input": "OK"}))
        } else if desk.options.responses {
            ("/v1/responses", json!({"model": model, "max_output_tokens": 16, "store": false, "input": says}))
        } else {
            let turn = json!([{"role": "user", "content": says}]);
            ("/v1/chat/completions", json!({"model": model, "max_tokens": 16, "messages": turn}))
        };
        let began = self.timer.now();
        let said = self.question(&desk, Method::POST, path, Some(body)).await;
        let took = self.timer.now().saturating_duration_since(began);
        Ok(match said {
            Ok(said) => {
                let ok = said.status.is_success();
                let says = if ok { "The model answered.".to_owned() } else { first_words(&said.body) };
                Probe { ok, status: Some(said.status.as_u16()), took, says }
            }
            Err(error) => Probe { ok: false, status: None, took, says: error.to_string() },
        })
    }

    /// The models that a provider offers to our key.
    pub async fn remote_models(&self, provider: ProviderId) -> Result<Vec<RemoteModel>, AskError> {
        let desk = self.desk(provider)?;
        let path = if desk.upstream.is_openai { "/v1/models" } else { "/v1/models?limit=1000" };
        let body = read(&self.question(&desk, Method::GET, path, None).await?)?;
        let list = body.get("data").and_then(Value::as_array).ok_or(AskError::Unreadable)?;
        let text = |model: &Value, name: &str| model.get(name).and_then(Value::as_str).map(str::to_owned);
        let number = |model: &Value, name: &str| model.get(name).and_then(Value::as_u64);
        let mut models: Vec<RemoteModel> = list
            .iter()
            .filter_map(|model| {
                Some(RemoteModel {
                    id: text(model, "id")?,
                    name: text(model, "display_name").or_else(|| text(model, "name")),
                    // Several makers of OpenAI's format add their own names for this.
                    context_tokens: number(model, "max_input_tokens").or_else(|| number(model, "context_length")),
                    max_output: number(model, "max_tokens"),
                    retires_at: text(model, "retires_at").and_then(|at| Ms::parse(&at)),
                })
            })
            .collect();
        models.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(models)
    }

    /// What is left of the balance, where the provider says it.
    pub async fn remote_balance(&self, provider: ProviderId) -> Result<RemoteBalance, AskError> {
        let desk = self.desk(provider)?;
        let preset = presets::provider(&desk.preset).and_then(|preset| preset.balance.as_ref());
        let preset = preset.ok_or(AskError::NoBalance)?;
        let scheme = if desk.upstream.target.is_https { "https" } else { "http" };
        let url = format!("{scheme}://{}{}", desk.upstream.target.authority(), preset.path);
        balance(&read(&self.question(&desk, Method::GET, &url, None).await?)?, preset).ok_or(AskError::Unreadable)
    }

    /// How the model API is doing, for the page "Service".
    pub fn health(&self) -> Health {
        let catalogue = self.store.catalogue();
        let known = self.providers.all();
        let providers = catalogue.providers.iter().filter(|p| p.state == ProviderState::On).filter_map(|provider| {
            let upstream = known.iter().find(|upstream| upstream.id == provider.id)?;
            let options = Options::of(provider);
            let (last_ok, last_error) = upstream.health.last();
            Some(ProviderHealth {
                id: provider.id,
                name: provider.name.clone(),
                closed: upstream.health.closed(self.timer.now()),
                connections: upstream.connections(),
                is_http1: upstream.is_http1(),
                dials: upstream.dials(),
                last_ok,
                last_error,
                profiles: match (options.profiles, options.profile_key) {
                    (Profiles::Required, _) => "required",
                    (Profiles::On, Some(_)) => "on",
                    _ => "not set up",
                },
            })
        });
        Health {
            in_flight: self.in_flight(),
            body_bytes: self.guests.memory.now(),
            speed: self.numbers.last(),
            providers: providers.collect(),
        }
    }
}

/// The key to ask with: one that is on, else any that opens. A provider is tested before it is switched on.
fn first_key(provider: &Provider, options: &Options) -> Option<Secret<String>> {
    let usable = provider.keys.iter().filter(|key| Some(key.id) != options.profile_key);
    let mut keys: Vec<_> = usable.filter(|key| key.secret.is_some()).collect();
    keys.sort_by_key(|key| key.state != ProviderKeyState::On);
    keys.first().and_then(|key| key.secret.clone())
}

fn read(said: &Said) -> Result<Value, AskError> {
    if !said.status.is_success() {
        return Err(AskError::Refused { status: said.status.as_u16(), says: first_words(&said.body) });
    }
    serde_json::from_slice(&said.body).map_err(|_| AskError::Unreadable)
}

fn balance(body: &Value, preset: &BalancePreset) -> Option<RemoteBalance> {
    let amount = |pointer: &str| {
        let value = body.pointer(pointer)?;
        value.as_f64().or_else(|| value.as_str()?.trim().parse().ok())
    };
    let left = amount(&preset.amount)? - preset.less.as_deref().map_or(Some(0.0), amount)?;
    let currency = match preset.currency.strip_prefix('/') {
        Some(_) => body.pointer(&preset.currency)?.as_str()?.to_owned(),
        None => preset.currency.clone(),
    };
    Some(RemoteBalance { amount: format!("{left:.2}"), currency })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_149_a_balance_is_read_where_the_maker_writes_it() {
        let preset = BalancePreset {
            path: "/x".to_owned(),
            amount: "/data/bought".to_owned(),
            less: Some("/data/used".to_owned()),
            currency: "USD".to_owned(),
        };
        let left = balance(&json!({"data": {"bought": 110.5, "used": "45.25"}}), &preset).unwrap();
        assert_eq!((left.amount.as_str(), left.currency.as_str()), ("65.25", "USD"));
        assert_eq!(balance(&json!({"data": {"bought": 1}}), &preset), None);
        let list = BalancePreset {
            amount: "/infos/0/total".to_owned(),
            less: None,
            currency: "/infos/0/currency".to_owned(),
            ..preset
        };
        let left = balance(&json!({"infos": [{"total": "9.5", "currency": "CNY"}]}), &list).unwrap();
        assert_eq!((left.amount.as_str(), left.currency.as_str()), ("9.50", "CNY"));
    }
}
