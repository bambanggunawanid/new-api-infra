//! `/app/account`: how the account stands at a glance, and how it is shown.

use axum::http::StatusCode;
use blance_accounts::people::{Profile, ProfileError};
use blance_accounts::{Language, Theme};
use blance_common::{Ms, Zone};
use blance_store::names::Listed as _;
use serde::{Deserialize, Serialize};

use super::{Choice, HOME, country, shell};
use crate::base::{Console, F, Outcome, Sent};

/// The zones of Indonesia come first, with the names people use for them.
const NEAR: [(&str, &str); 4] = [
    ("Asia/Jakarta", "WIB, Jakarta"),
    ("Asia/Makassar", "WITA, Makassar"),
    ("Asia/Jayapura", "WIT, Jayapura"),
    ("Asia/Singapore", "Singapore"),
];

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Typed {
    display_name: String,
    zone: String,
    language: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Look {
    theme: String,
}

#[derive(Serialize)]
struct Shows {
    #[serde(flatten)]
    account: blance_views::AccountPage,
    country_name: Option<&'static str>,
    /// Support will turn the second factor off then.
    codes_end_at: Option<Ms>,
    name: F,
    zone: String,
    zone_error: Option<String>,
    zones: Vec<Choice>,
    languages: Vec<Choice>,
    chosen_language: String,
}

pub(super) async fn page(who: Console) -> Outcome {
    show(&who, None, None).await
}

async fn show(who: &Console, typed: Option<Typed>, wrong: Option<ProfileError>) -> Outcome {
    let customer = who.customer().clone();
    let read = who.web().store.read(move |c| blance_views::account(c, &customer));
    let (account, more) = tokio::try_join!(read, who.web().accounts.account(who.customer()))?;
    let typed = typed.unwrap_or_else(|| Typed {
        display_name: account.display_name.clone(),
        zone: account.time_zone.clone(),
        language: account.language.to_owned(),
    });
    let says = |is: bool| wrong.as_ref().filter(|_| is).map(ToString::to_string);
    let shows = Shows {
        country_name: country(account.country),
        codes_end_at: more.codes_end_at,
        name: F { value: typed.display_name, error: says(matches!(wrong, Some(ProfileError::DisplayName))) },
        zones: zones(&typed.zone),
        zone: typed.zone,
        zone_error: says(matches!(wrong, Some(ProfileError::Zone))),
        languages: vec![
            Choice { value: "en".into(), name: "English".into() },
            Choice { value: "id".into(), name: "Bahasa Indonesia".into() },
        ],
        chosen_language: typed.language,
        account,
    };
    let status = if wrong.is_some() { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    Ok(shell(who, "Account").status(status).show("web/account/page.html", shows).await)
}

/// Every zone that can be chosen, and the one in use even when it cannot be chosen any more.
fn zones(own: &str) -> Vec<Choice> {
    let near = NEAR.iter().map(|(value, name)| Choice { value: (*value).into(), name: (*name).into() });
    let others = Zone::choices().into_iter().filter(|name| NEAR.iter().all(|near| near.0 != name.as_str()));
    let mut out: Vec<Choice> =
        near.chain(others.map(|name| Choice { name: name.replace('_', " "), value: name })).collect();
    if !out.iter().any(|zone| zone.value == own) && Zone::parse(own).is_ok() {
        out.push(Choice { value: own.to_owned(), name: own.replace('_', " ") });
    }
    out
}

/// `POST /app/account`: name, time zone, language of the mails.
pub(super) async fn save(form: Sent<Console, Typed>) -> Outcome {
    let (who, typed) = (form.who, form.fields);
    let profile = Profile {
        display_name: typed.display_name.trim().to_owned(),
        zone: typed.zone.clone(),
        language: Language::read(&typed.language).unwrap_or(who.customer().language),
        theme: who.customer().theme,
    };
    match who.web().accounts.save_profile(who.customer(), &profile).await {
        Ok(()) => Ok(who.done(HOME, "Saved.")),
        Err(ProfileError::Store(error)) => Err(error.into()),
        Err(error) => show(&who, Some(typed), Some(error)).await,
    }
}

/// `POST /app/account/theme`: from the button, or from the script as soon as somebody chooses.
pub(super) async fn theme(form: Sent<Console, Look>) -> Outcome {
    let theme = Theme::read(&form.fields.theme).unwrap_or_default();
    form.who.web().accounts.save_theme(form.who.customer(), theme).await?;
    Ok(form.who.go(HOME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_zones_of_indonesia_come_first_and_none_comes_twice() {
        let zones = zones("Asia/Makassar");
        assert_eq!(zones[0].name, "WIB, Jakarta");
        let mut values: Vec<_> = zones.iter().map(|zone| zone.value.clone()).collect();
        values.sort_unstable();
        let all = values.len();
        values.dedup();
        assert_eq!(all, values.len());
        assert!(
            values.contains(&"Europe/Berlin".to_owned()) && !values.contains(&"Asia/Kolkata".to_owned()),
            "whole hours"
        );
    }
}
