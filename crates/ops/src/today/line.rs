//! The first line of Today: whether customers can use what is on sale, in one sentence.

use blance_money::text;
use blance_store::catalogue::Catalogue;
use blance_store::names::{ProviderState, Scope};
use blance_views::ops::{Serving, SwitchRow, Task};

/// Level and words. `stopped_by` names whoever has set the stop for everything: `you`, `ayu`.
pub(super) fn service(
    serving: &Serving,
    tasks: &[Task],
    catalogue: &Catalogue,
    stopped_by: impl Fn(&SwitchRow) -> String,
) -> (&'static str, String) {
    let all = tasks.iter().find_map(|task| match task {
        Task::SwitchSet { switch, .. } if switch.scope == Scope::All => Some(switch),
        _ => None,
    });
    let failing = tasks.iter().find_map(|task| match task {
        Task::ProviderFailing { name, failed, requests, .. } => Some((name, failed, requests)),
        _ => None,
    });
    let names = |state: ProviderState| {
        let of = catalogue.providers.iter().filter(|p| p.state == state).map(|p| p.name.as_str());
        of.collect::<Vec<_>>().join(" and ")
    };
    let (on_sale, silent) = (serving.on_sale, serving.silent.len());
    if let Some(switch) = all {
        return ("stopped", format!("All model requests are stopped by {}.", stopped_by(switch)));
    }
    if tasks.iter().any(|task| matches!(task, Task::NoProvider { .. })) {
        return ("stopped", "No provider is on, so no request can be answered.".to_owned());
    }
    if on_sale == 0 {
        return ("stopped", "No model is on sale, so every request is refused.".to_owned());
    }
    if silent == on_sale {
        return ("stopped", "No model can be answered.".to_owned());
    }
    if let Some((name, failed, requests)) = failing {
        let requests = text::plural(*requests, "request", "requests");
        return ("stopped", format!("{name} is failing: {} of {requests} in 15 minutes.", text::count(*failed)));
    }
    if silent > 0 {
        return (
            "near",
            format!("{silent} of {} cannot be answered.", text::plural(on_sale as u64, "model", "models")),
        );
    }
    let tripped = names(ProviderState::Tripped);
    if !tripped.is_empty() {
        return ("near", format!("Working without {tripped}."));
    }
    ("working", "Working.".to_owned())
}
