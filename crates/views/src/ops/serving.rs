//! Whether customers can use what is on sale: the one judgement behind the first line of Today, its tasks, and the pages
//! of providers and models.

use blance_common::{Ms, ProviderId};
use blance_store::catalogue::{Catalogue, Model, Provider};
use blance_store::names::{ModelState, ProviderKeyState, ProviderState};
use blance_store::switches::Target;
use serde::Serialize;

/// What keeps a provider from answering customers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Obstacle {
    /// It was switched off after errors.
    Tripped,
    /// It has no key that works, whether it is on or off.
    NoKey,
    /// An operator has switched it off.
    Off,
    /// It may not be sold on yet, so only internal accounts are served.
    NotApproved,
    /// An emergency stop.
    Stopped,
}

/// Why nobody can use a model that is on sale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Silence {
    /// An emergency stop for this model.
    Stopped,
    /// No provider is there for it.
    NoWay,
    /// The provider that would have to be repaired first.
    Provider { id: i64, name: String, why: Obstacle },
}

/// A model on sale that nobody can use now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Silent {
    pub model: String,
    pub why: Silence,
}

/// How much of what is on sale can be used.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Serving {
    pub on_sale: usize,
    pub silent: Vec<Silent>,
    /// An emergency stop for all model requests is set.
    pub all_stopped: bool,
}

/// What is in the way of a provider now. `None`: it can answer.
pub fn obstacle(catalogue: &Catalogue, provider: &Provider, now: Ms) -> Option<Obstacle> {
    let has_key = provider.keys.iter().any(|key| key.state == ProviderKeyState::On && key.secret.is_some());
    Some(match provider.state {
        ProviderState::Tripped => Obstacle::Tripped,
        _ if !has_key => Obstacle::NoKey,
        ProviderState::Off | ProviderState::Deleted => Obstacle::Off,
        ProviderState::On if provider.approval_ref.is_none() => Obstacle::NotApproved,
        ProviderState::On if catalogue.switch(&Target::Provider(provider.id), now).is_some() => Obstacle::Stopped,
        ProviderState::On => return None,
    })
}

/// Why nobody can use this model now. `None`: somebody answers for it. Its state is not looked at.
pub fn silence(catalogue: &Catalogue, model: &Model, now: Ms) -> Option<Silence> {
    if catalogue.switch(&Target::Model(model.id), now).is_some() {
        return Some(Silence::Stopped);
    }
    let provider = |id: ProviderId| catalogue.provider(id).filter(|p| p.state != ProviderState::Deleted);
    let mut first: Option<(u8, Silence)> = None;
    for provider in model.routes.iter().filter(|route| route.enabled).filter_map(|route| provider(route.provider)) {
        let why = obstacle(catalogue, provider, now)?;
        // What broke by itself is named before what somebody has decided.
        let rank = why as u8;
        if first.as_ref().is_none_or(|(least, _)| rank < *least) {
            first = Some((rank, Silence::Provider { id: provider.id.0, name: provider.name.clone(), why }));
        }
    }
    Some(first.map_or(Silence::NoWay, |(_, silence)| silence))
}

/// All models on sale, listed or not.
pub fn serving(catalogue: &Catalogue, now: Ms) -> Serving {
    let on_sale = || catalogue.models.iter().filter(|model| model.state != ModelState::Off);
    let silent = on_sale()
        .filter_map(|model| Some(Silent { model: model.slug.clone(), why: silence(catalogue, model, now)? }))
        .collect();
    Serving { on_sale: on_sale().count(), silent, all_stopped: catalogue.switch(&Target::All, now).is_some() }
}
