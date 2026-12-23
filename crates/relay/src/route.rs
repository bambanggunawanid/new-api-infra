//! Which provider serves a request (20-relay.md 5.5).

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Ms, ProviderId, UserId};
use blance_shapes::Code;
use blance_store::catalogue::{Catalogue, Model, PriceRow, Provider, Route};
use blance_store::names::{ModelKind, ModelState, ProviderState, Wire};
use blance_wire::{Endpoint, error::ApiError};
use tokio::time::Instant;

use crate::admit::Caller;
use crate::provider::{Closed, Options, Providers, Upstream};
use crate::words::Deny;

/// Seconds that a client can be asked to wait. Some SDKs would obey a longer time to the letter.
const LONGEST_WAIT: u64 = 60;

/// How a request reaches a provider.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// In the provider's own format, byte for byte.
    Native,
    /// Chat Completions for a model that speaks Anthropic's format.
    ChatToMessages,
    /// Messages for a model that speaks OpenAI's Responses.
    MessagesToResponses,
}

/// A provider that can serve the request.
#[derive(Clone)]
pub(crate) struct Choice {
    /// Row number in `routes`.
    pub route: i64,
    pub provider: ProviderId,
    /// What the model is called there.
    pub model: String,
    pub upstream: Arc<Upstream>,
    pub options: Options,
}

/// Where a request can go, the best place first.
pub(crate) struct Choices {
    pub way: Way,
    pub list: Vec<Choice>,
}

/// The model a customer named, with the price that counts now.
pub(crate) fn model<'c>(
    catalogue: &'c Catalogue,
    caller: &Caller,
    name: &str,
    now: Ms,
) -> Result<(&'c Model, &'c PriceRow), Deny> {
    let model = catalogue.model(name).filter(|model| model.state != ModelState::Off);
    let Some((model, price)) = model.and_then(|model| Some((model, model.price_at(now)?))) else {
        let shown: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
        let text = format!("The model '{shown}' does not exist here. The list of models has the right names.");
        return Err(ApiError::new(Code::ModelNotFound, text).at("model").into());
    };
    if !caller.may_use(&model.slug) {
        return Err(ApiError::new(Code::ModelNotAllowed, Code::ModelNotAllowed.info().says).at("model").into());
    }
    Ok((model, price))
}

/// Whether a provider may serve this customer at all: it is on, allowed to be resold, and open for the country.
pub(crate) fn may_serve(provider: &Provider, caller: &Caller) -> bool {
    provider.state == ProviderState::On && is_approved(provider, caller) && caller.may_be_served_by(provider)
}

/// Without the provider's word that we may resell it, only the owner's own accounts are served.
fn is_approved(provider: &Provider, caller: &Caller) -> bool {
    provider.approval_ref.is_some() || caller.is_internal
}

fn way(endpoint: Endpoint, wire: Wire, options: &Options) -> Option<Way> {
    match (endpoint, wire) {
        _ if options.has(endpoint, wire) => Some(Way::Native),
        (Endpoint::Chat, Wire::Anthropic) => Some(Way::ChatToMessages),
        (Endpoint::Messages, Wire::OpenAi) if options.responses => Some(Way::MessagesToResponses),
        _ => None,
    }
}

/// Finds the providers for a request. `tied`: the conversation carries thinking that only its own provider can read, so it
/// never goes to another one.
pub(crate) fn choose(
    catalogue: &Catalogue,
    providers: &Providers,
    caller: &Caller,
    model: &Model,
    endpoint: Endpoint,
    tied: bool,
    now: Instant,
) -> Result<Choices, Deny> {
    if (model.kind == ModelKind::Embedding) != (endpoint == Endpoint::Embeddings) {
        return Err(wrong_endpoint(catalogue, model));
    }
    let (mut found, mut wrong_country, mut wrong_format) = (Vec::new(), false, false);
    for route in model.routes.iter().filter(|route| route.enabled) {
        let provider = catalogue.provider(route.provider);
        // A conversation that belongs to a provider waits for it, also while its keys do not work.
        let is_there = |p: &&Provider| p.state == ProviderState::On || (tied && p.state == ProviderState::Tripped);
        let Some(provider) = provider.filter(is_there) else { continue };
        if !is_approved(provider, caller) {
            continue;
        }
        let options = Options::of(provider);
        let Some(way) = way(endpoint, provider.wire, &options) else {
            wrong_format = true;
            continue;
        };
        if !caller.may_be_served_by(provider) {
            wrong_country = true;
            continue;
        }
        found.push((way, route, provider, options));
    }
    // A request in a provider's own format is never converted, so conversion is the last choice whatever the priority.
    if found.iter().any(|(way, ..)| *way == Way::Native) {
        found.retain(|(way, ..)| *way == Way::Native);
    }
    let Some(&(way, ..)) = found.first() else {
        return Err(match (wrong_country, wrong_format) {
            (true, _) => Deny::plain(Code::CountryNotSupported),
            (false, true) => wrong_endpoint(catalogue, model),
            (false, false) => unavailable(None),
        });
    };
    found.retain(|(other, ..)| *other == way);
    found.sort_by(|(_, a, ..), (_, b, ..)| {
        let by_share = share(caller.user, b).total_cmp(&share(caller.user, a));
        a.priority.cmp(&b.priority).then(by_share).then(a.id.cmp(&b.id))
    });
    if tied {
        found.truncate(1);
    }
    let (mut list, mut rest): (Vec<Choice>, Option<Closed>) = (Vec::new(), None);
    for (_, route, provider, options) in found {
        if provider.state == ProviderState::Tripped {
            return Err(wait_for_it(LONGEST_WAIT));
        }
        let upstream = providers.get(provider).map_err(|error| Deny::internal(&error))?;
        if let Some(closed) = upstream.health.closed(now) {
            rest = Some(rest.filter(|r| r.time() <= closed.time()).unwrap_or(closed));
            continue;
        }
        if !upstream.health.is_skipped(route.id, now) {
            list.push(Choice {
                route: route.id,
                provider: provider.id,
                model: route.upstream_model.clone(),
                upstream,
                options,
            });
        }
    }
    match (list.is_empty(), rest) {
        (false, _) => Ok(Choices { way, list }),
        // The conversation can only go on there, and it will soon.
        (true, Some(closed)) if tied => Err(wait_for_it(seconds(closed.time()))),
        (true, rest) => Err(unavailable(rest)),
    }
}

/// For a conversation that carries thinking only its own provider can read. That provider will be back.
pub(crate) fn wait_for_it(seconds: u64) -> Deny {
    Deny::plain(Code::ProviderBusy).after(seconds.min(LONGEST_WAIT))
}

fn unavailable(rest: Option<Closed>) -> Deny {
    let deny = Deny::plain(Code::ModelUnavailable);
    match rest {
        Some(closed @ Closed::Unreachable(_)) => deny.after(seconds(closed.time()).min(LONGEST_WAIT)),
        // The owner's account is the matter. Trying again by itself does not help.
        Some(Closed::Account(_)) => Deny { error: deny.error.never_again(), ..deny },
        None => deny,
    }
}

fn seconds(time: Duration) -> u64 {
    time.as_secs().max(1)
}

/// Says where this model can be used instead.
fn wrong_endpoint(catalogue: &Catalogue, model: &Model) -> Deny {
    let mut paths: Vec<&str> = Vec::new();
    for route in model.routes.iter().filter(|route| route.enabled) {
        let Some(provider) = catalogue.provider(route.provider).filter(|p| p.state == ProviderState::On) else {
            continue;
        };
        let options = Options::of(provider);
        for endpoint in [Endpoint::Messages, Endpoint::Chat, Endpoint::Responses, Endpoint::Embeddings] {
            let fits = (endpoint == Endpoint::Embeddings) == (model.kind == ModelKind::Embedding);
            if fits && way(endpoint, provider.wire, &options).is_some() && !paths.contains(&endpoint.path()) {
                paths.push(endpoint.path());
            }
        }
    }
    if paths.is_empty() {
        return unavailable(None);
    }
    let text = format!("The model '{}' cannot be used here. Use it with {}.", model.slug, paths.join(" or "));
    ApiError::new(Code::FeatureNotOffered, text).at("model").into()
}

/// How strongly an account belongs to a route among those of the same priority (weighted rendezvous hashing). It is the
/// same on every server and changes only for the accounts of a route that comes or goes, so prompt caches keep paying
/// off (PAR-154, PAR-300).
fn share(user: UserId, route: &Route) -> f64 {
    let hash = mix(user.0.cast_unsigned() ^ mix(route.provider.0.cast_unsigned()));
    // 52 bits fit exactly into the fraction. Never 0, so the logarithm exists.
    #[expect(clippy::cast_precision_loss, reason = "the number has 52 bits")]
    let even = ((hash >> 12) as f64 + 0.5) / (1u64 << 52) as f64;
    -f64::from(route.weight) / even.ln()
}

/// SplitMix64: every bit of the input changes half of the output.
const fn mix(value: u64) -> u64 {
    let value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    value ^ (value >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(provider: i64, weight: u32) -> Route {
        Route {
            id: provider,
            provider: ProviderId(provider),
            upstream_model: String::new(),
            priority: 1,
            weight,
            enabled: true,
            cost: None,
        }
    }

    fn winner(user: i64, routes: &[Route]) -> i64 {
        let best = routes.iter().max_by(|a, b| share(UserId(user), a).total_cmp(&share(UserId(user), b)));
        best.unwrap().provider.0
    }

    #[test]
    fn relay_5_5_accounts_spread_by_weight_and_stay_where_they_are() {
        let routes = [route(1, 1), route(2, 3)];
        let count = (1..=10_000).filter(|user| winner(*user, &routes) == 2).count();
        assert!((7_300..7_700).contains(&count), "three of four go to the one with weight 3: {count}");
        // A third provider takes accounts from both and moves nobody between the two.
        let more = [route(1, 1), route(2, 3), route(3, 1)];
        for user in 1..=2_000 {
            let (before, after) = (winner(user, &routes), winner(user, &more));
            assert!(after == before || after == 3, "account {user}");
        }
        assert_eq!(winner(7, &routes), winner(7, &routes));
    }
}
