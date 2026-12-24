//! What operators did, as sentences. `{}` stands for the thing, whose name is a link.

use blance_money::Micros;
use blance_store::catalogue::Catalogue;
use blance_store::names::{PrivacyKind, Scope};
use blance_store::switches::Target;
use blance_views::ops::AuditRow;
use serde_json::Value;

use crate::act::rp;
use crate::words;

/// The sentence, and the names of the values that it has told already.
pub(super) struct Told {
    pub says: String,
    pub used: &'static [&'static str],
}

/// Sentences that say the same whatever has changed.
const PLAIN: &[(&str, &str)] = &[
    ("customer.viewed", "Opened the page of {}."),
    ("customer.created", "Made the customer {}."),
    ("customer.changed", "Changed the facts about {}."),
    ("customer.limited", "Changed the limits of {}."),
    ("customer.password_link", "Made a link for the first password of {}."),
    ("customer.totp_removal_started", "Started to remove the second factor of {}."),
    ("customer.totp_removal_stopped", "Kept the second factor of {}."),
    ("customer.barred", "Keeps the address of {} from coming back."),
    ("customer.exported", "Downloaded the data of {}."),
    ("order.asked", "Asked the provider about the payment {}."),
    ("order.assigned", "Gave the payment {} to a customer."),
    ("order.alert_cleared", "Cleared the alert of the payment {}."),
    ("order.closed", "Closed the payment {} without credit."),
    ("payments.compared", "Compared the payments with the providers."),
    ("payments.not_compared", "Let new payments begin without the comparison."),
    ("unknown_payment.settled", "Took the payment {} off the list of unknown ones."),
    ("codes.created", "Made top-up codes."),
    ("code.off", "Switched the top-up code {} off."),
    ("code.on", "Switched the top-up code {} on again."),
    ("code.deleted", "Deleted the top-up code {}."),
    ("model.added", "Added the model {}."),
    ("model.changed", "Changed the model {}."),
    ("price.set", "Set a new price for {}."),
    ("price.withdrawn", "Took the planned price of {} back."),
    ("route.added", "Let another provider answer for {}."),
    ("route.changed", "Changed how a provider answers for {}."),
    ("route.removed", "Took a provider away from {}."),
    ("provider.added", "Added the provider {}."),
    ("provider.approval", "Changed the approval of {}."),
    ("provider.changed", "Changed {}."),
    ("provider.deleted", "Deleted the provider {}."),
    ("provider.moved", "Moved {} to another address."),
    ("provider_key.added", "Gave {} a key."),
    ("provider_key.removed", "Wiped a key of {}."),
    ("provider_key.switched", "Changed which keys of {} are used."),
    ("provider_key.tested", "Tested a key of {}."),
    ("privacy.answered", "Answered a privacy request of {}."),
    ("setting.changed", "Changed the setting “{}”."),
    ("operator.invited", "Invited {}."),
    ("operator.login_changed", "Changed the network login of {}."),
    ("operator.others_signed_out", "Signed out their other sessions."),
    ("operator.password_changed", "Changed their password."),
    ("operator.recovery_codes_made", "Made new recovery codes."),
    ("operator.refused", "Somebody could not sign in as {}."),
    ("operator.second_factor_removed", "Removed the second factor of {}."),
    ("operator.second_factor_set", "Set up their second factor."),
    ("operator.session_ended", "A session of {} was ended."),
    ("operator.signed_in", "Signed in."),
    ("vault.copy_confirmed", "Compared the paper copy of the master key."),
    ("vault.rewrapped", "Sealed the data keys anew."),
    ("vault.rotated", "Made a new data key."),
    ("service.restored", "Put a backup in the place of the database."),
    ("import.done", "Brought in the accounts of the old gateway."),
];

fn text<'v>(value: Option<&'v Value>, name: &str) -> &'v str {
    value.and_then(|value| value[name].as_str()).unwrap_or_default()
}

/// `None`: an action that has no sentence yet. The page then shows its name in words.
pub(super) fn told(row: &AuditRow) -> Option<Told> {
    let after = row.after.as_ref();
    let amount = row.amount_idr_micro.map(|amount| rp(if amount.is_negative() { -amount } else { amount }));
    let money = amount.unwrap_or_default();
    let balance = after.and_then(|after| after["balance_idr_micro"].as_i64()).map(Micros::new);
    let balance = balance.map(|left| format!(" The balance became {}.", rp(left))).unwrap_or_default();
    let is_on = after.is_some_and(|after| after["internal"] == true);
    let state: &[&str] = &["state"];
    let (says, used) = match row.action.as_str() {
        "credit.added" => (format!("Added {money} to {{}}.{balance}"), &["balance_idr_micro"][..]),
        "credit.taken" => (format!("Took {money} from {{}}.{balance}"), &["balance_idr_micro"][..]),
        "order.credited" => (format!("Added {money} for the payment {{}}."), state),
        "order.reversed" => (format!("Took {money} of the payment {{}} back."), state),
        "customer.frozen" => ("Put {} on hold.".to_owned(), state),
        "customer.unfrozen" => ("Ended the hold of {}.".to_owned(), state),
        "customer.closed" => ("Closed the account of {}.".to_owned(), state),
        "customer.reopened" => ("Opened the account of {} again.".to_owned(), state),
        "customer.internal" if is_on => ("Made {} an internal account.".to_owned(), &["internal"][..]),
        "customer.internal" => ("Ended {} as an internal account.".to_owned(), &["internal"][..]),
        "key.blocked" => ("Stopped the key {}.".to_owned(), state),
        "key.allowed" => ("Let the key {} work again.".to_owned(), state),
        "privacy.noted" => {
            let kind = PrivacyKind::parse(text(after, "kind")).map_or("something about their data", words::privacy);
            (format!("Wrote down that {{}} asks for {kind}."), &["kind"][..])
        }
        "model.switched" => {
            let says = match text(after, "state") {
                "on" => "Put {} on sale.",
                "hidden" => "Serves {} without listing it.",
                _ => "Switched {} off.",
            };
            (says.to_owned(), state)
        }
        "provider.on" => ("Switched {} on.".to_owned(), state),
        "provider.off" => ("Switched {} off.".to_owned(), state),
        "operator.off" => ("Switched {} off.".to_owned(), state),
        "operator.role_changed" => {
            let role = if text(after, "role") == "owner" { "an owner" } else { "staff" };
            (format!("Made {{}} {role}."), &["role"][..])
        }
        "switch.set" => ("Stopped {}.".to_owned(), &["set_by"][..]),
        "switch.lifted" => ("Lifted the stop for {}.".to_owned(), &["set_by"][..]),
        action => {
            let (_, says) = PLAIN.iter().find(|(name, _)| *name == action)?;
            // An amount that the sentence does not tell stands beside it.
            ((*says).to_owned(), &[][..])
        }
    };
    Some(Told { says, used })
}

/// What stands for `{}`: the name of the thing, or its id when it has none any more.
pub(super) fn name(row: &AuditRow, catalogue: &Catalogue) -> String {
    if row.target_kind == "switch" {
        return switch(&row.target_id, row.target_name.as_deref(), catalogue);
    }
    row.target_name.clone().unwrap_or_else(|| row.target_id.clone())
}

/// `provider|1` as the name of the provider.
fn switch(id: &str, customer: Option<&str>, catalogue: &Catalogue) -> String {
    let (scope, target) = id.split_once('|').unwrap_or((id, ""));
    let Some(scope) = Scope::parse(scope) else { return id.to_owned() };
    match Target::parse(scope, target) {
        Some(Target::Provider(id)) => catalogue.provider(id).map_or_else(|| target.to_owned(), |p| p.name.clone()),
        Some(Target::Model(id)) => catalogue.model_by_id(id).map_or_else(|| target.to_owned(), |m| m.slug.clone()),
        Some(Target::Country(country)) => blance_accounts::countries::name(country).to_owned(),
        Some(Target::Customer(_) | Target::CustomerProvider(..) | Target::Key(_)) => {
            customer.unwrap_or(target).to_owned()
        }
        _ => words::scope(scope).to_lowercase(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn row(action: &str, after: Value) -> AuditRow {
        AuditRow {
            id: 1,
            at: blance_common::Ms::new(0),
            actor_kind: "operator".to_owned(),
            actor_name: "ayu".to_owned(),
            tailnet_ip: None,
            tailnet_login: None,
            action: action.to_owned(),
            target_kind: "customer".to_owned(),
            target_id: "usr_1".to_owned(),
            target_name: None,
            target_customer: None,
            before: None,
            after: Some(after),
            amount_idr_micro: Some(Micros::rupiah(25_000)),
            note: None,
        }
    }

    #[test]
    fn an_action_reads_as_a_sentence() {
        let says = |action: &str, after| told(&row(action, after)).map(|told| told.says).unwrap_or_default();
        assert_eq!(
            says("credit.added", json!({"balance_idr_micro": 227_268_000_000_i64})),
            "Added Rp\u{a0}25.000 to {}. The balance became Rp\u{a0}227.268."
        );
        assert_eq!(
            says("privacy.noted", json!({"kind": "export"})),
            "Wrote down that {} asks for a copy of their data."
        );
        assert_eq!(says("operator.role_changed", json!({"role": "staff"})), "Made {} staff.");
        assert_eq!(says("customer.internal", json!({"internal": false})), "Ended {} as an internal account.");
        assert_eq!(says("something.new", json!({})), "");
    }
}
