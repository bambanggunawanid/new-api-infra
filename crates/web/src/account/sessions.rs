//! `/app/account/sessions`: the browsers that are signed in, and what happened to the account lately.

use axum::extract::Path;
use blance_accounts::people::{SecurityEvent, SessionView};
use blance_common::Ms;
use blance_money::text::plural;
use blance_store::names::SignInMethod;
use serde::{Deserialize, Serialize};

use super::{country, shell};
use crate::base::{Console, Outcome, Sent, ticked};

const HERE: &str = "/app/account/sessions";
/// Events on the page.
const EVENTS: u32 = 30;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Others {
    #[serde(deserialize_with = "ticked")]
    programs: bool,
}

#[derive(Serialize)]
struct Shows {
    sessions: Vec<Session>,
    events: Vec<Event>,
}

#[derive(Serialize)]
struct Session {
    id: String,
    browser: String,
    /// `Indonesia, 203.0.113.7`
    place: String,
    how: &'static str,
    since: Ms,
    seen_at: Ms,
    is_this: bool,
}

#[derive(Serialize)]
struct Event {
    at: Ms,
    words: String,
    browser: String,
    place: String,
}

pub(super) async fn page(who: Console) -> Outcome {
    let accounts = &who.web().accounts;
    let (sessions, events) =
        tokio::try_join!(accounts.sessions(&who.visit), accounts.security_events(who.customer(), EVENTS))?;
    let shows = Shows {
        sessions: sessions.into_iter().map(Session::from).collect(),
        events: events.into_iter().map(Event::from).collect(),
    };
    Ok(shell(&who, "Browsers").show("web/account/sessions.html", shows).await)
}

pub(super) async fn end(Path(id): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let who = form.who;
    if who.web().accounts.end_session(&who.visit, &id).await? {
        Ok(who.done(HERE, "That browser is signed out."))
    } else {
        Ok(who.sorry(HERE, "That browser was signed out already."))
    }
}

pub(super) async fn end_others(form: Sent<Console, Others>) -> Outcome {
    let (who, programs) = (form.who, form.fields.programs);
    let ended = who.web().accounts.end_other_sessions(&who.visit, programs).await?;
    let mut says = match ended {
        0 => "No other browser was signed in".to_owned(),
        n => format!("{} signed out", plural(n.into(), "other browser is", "other browsers are")),
    };
    says.push_str(if programs { ", and so is every program." } else { "." });
    Ok(who.done(HERE, &says))
}

fn place(at: Option<blance_common::Country>, ip: Option<String>) -> String {
    let parts = [country(at).map(str::to_owned), ip];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

impl From<SessionView> for Session {
    fn from(session: SessionView) -> Self {
        Self {
            id: session.id,
            browser: session.browser,
            place: place(session.country, session.ip),
            how: match session.method {
                SignInMethod::Password => "with the password",
                SignInMethod::PasswordTotp => "with password and code",
                SignInMethod::PasswordRecovery => "with a recovery code",
                SignInMethod::Signup => "at sign-up",
            },
            since: session.since,
            seen_at: session.last_seen_at,
            is_this: session.is_this,
        }
    }
}

impl From<SecurityEvent> for Event {
    fn from(event: SecurityEvent) -> Self {
        let place = place(event.country, event.ip);
        // Without a browser it was a program, or we did it ourselves because a time was over.
        let (browser, place) = match (place.is_empty(), event.by) {
            (false, _) => (event.browser, place),
            (true, Some(by)) => (format!("by {by}"), String::new()),
            (true, None) if event.kind == "device_added" => ("by the program".to_owned(), String::new()),
            (true, None) => ("by itself".to_owned(), String::new()),
        };
        Self { at: event.at, words: event.words, browser, place }
    }
}
