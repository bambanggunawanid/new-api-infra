//! Programs of ours that want to sign in: `/authorize` for one on this computer, `/device` for one that showed a code.

use axum::extract::Query;
use axum::http::StatusCode;
use blance_accounts::programs::{Allow, Authorize, AuthorizeProblem, CodeAsk, CodeProblem};
use blance_accounts::{KeyError, countries};
use blance_common::Ms;
use blance_money::Micros;
use blance_money::text::{ParseAmountError, parse_rupiah, rupiah};
use blance_shapes::{CapPeriod, Scope};
use blance_store::names::ClientProgram;
use blance_ui::headers::Kind;
use serde::{Deserialize, Serialize};

use super::say::{Act, Say};
use super::second::{CodePage, Says};
use crate::base::{Console, F, Outcome, Proof, Sent, Who as _, ticked};

/// How young the confirmation has to be: a program gets a key.
const MINUTES: u64 = 15;

/// What the customer chose on both approval pages.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
struct Chosen {
    /// Whole rupiah, or `own`.
    cap: String,
    own: String,
    period: String,
    /// `allow` or `deny`
    answer: String,
    #[serde(deserialize_with = "ticked")]
    keys_write: bool,
    #[serde(deserialize_with = "ticked")]
    same_person: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Answered {
    #[serde(flatten)]
    ask: Authorize,
    #[serde(flatten)]
    chosen: Chosen,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Code {
    code: String,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Decided {
    /// The request that belongs to the code.
    id: String,
    code: String,
    #[serde(flatten)]
    chosen: Chosen,
}

/// The data of `allow.html`.
#[derive(Serialize)]
struct AllowPage {
    door: &'static str,
    action: &'static str,
    hidden: Vec<(&'static str, String)>,
    program: &'static str,
    username: String,
    device: String,
    says: Option<String>,
    by_code: bool,
    place: String,
    started_at: Option<Ms>,
    may: Vec<&'static str>,
    asks_to_write: bool,
    keys_write: F<bool>,
    elsewhere: Option<Elsewhere>,
    same_person: F<bool>,
    presets: Vec<Amount>,
    own: Own,
    periods: Vec<Period>,
    period: &'static str,
    proof: Option<Proof>,
}

#[derive(Serialize)]
struct Elsewhere {
    there: &'static str,
    here: &'static str,
}

#[derive(Serialize)]
struct Amount {
    value: i64,
    name: String,
    note: &'static str,
    chosen: bool,
}

#[derive(Default, Serialize)]
struct Own {
    value: String,
    error: Option<String>,
    chosen: bool,
}

#[derive(Serialize)]
struct Period {
    value: &'static str,
    name: &'static str,
}

/// The part of the approval page that belongs to the money.
struct Money {
    presets: Vec<Amount>,
    own: Own,
    period: CapPeriod,
}

impl Chosen {
    fn period(&self) -> CapPeriod {
        // Programs of people spend as people do: by the month.
        CapPeriod::ALL.into_iter().find(|period| period.as_str() == self.period).unwrap_or(CapPeriod::Month)
    }

    fn allow(&self) -> Result<Allow, ParseAmountError> {
        let cap = parse_rupiah(if self.cap == "own" { &self.own } else { &self.cap })?;
        let (keys_write, same_person) = (self.keys_write, self.same_person);
        Ok(Allow { cap, period: self.period(), keys_write, same_person })
    }

    fn money(&self, who: &Console) -> Money {
        let settings = who.web().store.settings();
        let usual = settings.device.cap_idr;
        let mut amounts: Vec<i64> = settings.keys.presets_idr.iter().copied().filter(|a| *a != usual).take(3).collect();
        amounts.push(usual);
        amounts.sort_unstable();
        let wish = parse_rupiah(&self.cap).ok();
        let is_own = self.cap == "own";
        let is_known = wish.is_some_and(|wish| amounts.iter().any(|a| Micros::rupiah(*a) == wish));
        let presets = amounts.into_iter().map(|value| Amount {
            value,
            name: rupiah(Micros::rupiah(value)),
            note: "",
            chosen: !is_own && if is_known { wish == Some(Micros::rupiah(value)) } else { value == usual },
        });
        let error = is_own.then(|| self.allow().err()).flatten().map(|error| error.to_string());
        let own = Own { value: self.own.clone(), error, chosen: is_own };
        Money { presets: presets.collect(), own, period: self.period() }
    }
}

const fn program(client: ClientProgram) -> &'static str {
    match client {
        ClientProgram::Cli => "the command line",
        ClientProgram::Desktop => "the desktop app",
    }
}

const fn may(scope: Scope) -> &'static str {
    match scope {
        Scope::AccountRead => "See your balance, your usage and your requests",
        Scope::KeysRead => "See the list of your keys, but never a key itself",
        Scope::KeysWrite => "Make keys within the amount below, and pause or delete any of your keys",
    }
}

fn periods() -> Vec<Period> {
    let name = |period| match period {
        CapPeriod::Total => "everything it ever spends",
        CapPeriod::Day => "per day",
        CapPeriod::Week => "per week",
        CapPeriod::Month => "per month",
    };
    CapPeriod::ALL.into_iter().map(|period| Period { value: period.as_str(), name: name(period) }).collect()
}

/// `GET /authorize`: a program on this computer opened the browser. Opening it changes nothing.
pub(super) async fn ask(who: Console, Query(ask): Query<Authorize>) -> Outcome {
    show_ask(who, ask, &Chosen::default(), None).await
}

/// `POST /authorize`: Allow or Deny. Both end at the program.
pub(super) async fn answer(form: Sent<Console, Answered>) -> Outcome {
    let (who, Answered { ask, chosen }) = (form.who, form.fields);
    if ask.check().is_err() {
        return show_ask(who, ask, &chosen, None).await;
    }
    if chosen.answer == "deny" {
        return Ok(who.go_to_program(&ask.denied()));
    }
    let Ok(allow) = chosen.allow() else { return show_ask(who, ask, &chosen, Some(String::new())).await };
    match who.web().accounts.approve_program(&who.visit, ask.clone(), allow).await {
        Ok(address) => Ok(who.go_to_program(address.expose())),
        Err(KeyError::ConfirmFirst) => show_ask(who, ask, &chosen, Some(String::new())).await,
        Err(error @ (KeyError::Wrong(_) | KeyError::TooMany(_) | KeyError::NotOffered(_))) => {
            show_ask(who, ask, &chosen, Some(error.to_string())).await
        }
        Err(error) => Err(error.into()),
    }
}

/// `wrong`: the form comes back, with this sentence above it unless it is empty.
async fn show_ask(who: Console, ask: Authorize, chosen: &Chosen, wrong: Option<String>) -> Outcome {
    let page = who.page("Sign in a program").step().kind(Kind::Authorize);
    let found = match ask.check() {
        Ok(found) => found,
        Err(AuthorizeProblem::Back(address)) => return Ok(who.go_to_program(&address)),
        Err(AuthorizeProblem::Stranger(says)) => {
            let say = Say {
                door: "out",
                head: "This program cannot sign in",
                says: vec![says.to_owned(), "Nothing was allowed.".to_owned()],
                act: Some(Act::new("/app", "Go to the console")),
                ..Say::default()
            };
            return Ok(say.show(page.status(StatusCode::BAD_REQUEST)).await);
        }
    };
    let Money { presets, own, period } = chosen.money(&who);
    let hidden = vec![
        ("client_id", ask.client_id),
        ("redirect_uri", ask.redirect_uri),
        ("response_type", ask.response_type),
        ("code_challenge", ask.code_challenge),
        ("code_challenge_method", ask.code_challenge_method),
        ("state", ask.state),
        ("scope", ask.scope),
        ("device_name", ask.device_name),
    ];
    let shown = AllowPage {
        door: "out",
        action: "/authorize",
        hidden,
        program: program(found.client),
        username: who.customer().username.clone(),
        device: found.device_name,
        says: wrong.clone().filter(|says| !says.is_empty()),
        by_code: false,
        place: String::new(),
        started_at: None,
        may: found.scopes.iter().copied().map(may).collect(),
        asks_to_write: false,
        keys_write: F::default(),
        elsewhere: None,
        same_person: F::default(),
        presets,
        own,
        periods: periods(),
        period: period.as_str(),
        proof: who.proof_if_older(MINUTES).await?,
    };
    let template = "web/auth/allow.html";
    Ok(if wrong.is_some() { page.wrong(template, shown).await } else { page.show(template, shown).await })
}

/// `GET /device`: the code is typed by hand. A code in the address is not even read, so a link alone is never enough.
pub(super) async fn device(who: Console) -> Outcome {
    show_device(who, F::default()).await
}

/// `GET /device/check` after a reload: the code has to be typed again.
pub(super) async fn back_to_device(who: Console) -> Outcome {
    Ok(who.go("/device"))
}

async fn show_device(who: Console, code: F) -> Outcome {
    let is_wrong = code.error.is_some();
    let shown = CodePage {
        door: "out",
        head: "Sign in a program",
        says: Says {
            words: "Type the code that your own terminal shows. If somebody sent you a code, do not use it.".to_owned(),
            ..Says::default()
        },
        action: "/device/check",
        label: "Code",
        kind: "letters",
        code,
        button: "Look it up",
        other: Some(Act::new("/app", "Go to the console")),
        ..CodePage::default()
    };
    let page = who.page("Sign in a program").step().secret_address();
    let template = "web/auth/code.html";
    Ok(if is_wrong { page.wrong(template, shown).await } else { page.show(template, shown).await })
}

/// `POST /device/check`: what the program says about itself, and the choice.
pub(super) async fn check(form: Sent<Console, Code>) -> Outcome {
    show_check(form.who, form.fields.code, &Chosen::default(), None, false).await
}

async fn show_check(who: Console, code: String, chosen: &Chosen, says: Option<String>, was_answered: bool) -> Outcome {
    let found = match who.web().accounts.look_up_code(&who.visit, &code).await {
        Ok(found) => found,
        Err(CodeProblem::Key(error @ KeyError::Wait(_))) => {
            return show_device(who, F::wrong(code, error.to_string())).await;
        }
        Err(CodeProblem::Key(error)) => return Err(error.into()),
        Err(error) => return show_device(who, F::wrong(code, error.to_string())).await,
    };
    let CodeAsk { id, client, device_name, network, country, is_elsewhere, started_at, scopes } = found;
    // Always once more, also in a session that is fresh: nobody approves a stranger's program with one click.
    let proof = match who.proof_if_older(MINUTES).await? {
        None if who.visit.auth_at < started_at => Some(who.ask_proof().await?),
        proof => proof,
    };
    let name = |country: Option<_>| country.map_or("an unknown country", countries::name);
    let elsewhere = is_elsewhere.then(|| Elsewhere { there: name(country), here: name(who.network().country) });
    let same_person = match (is_elsewhere && was_answered, chosen.same_person) {
        (true, false) => {
            F::wrong(false, "Tick this box if the machine is yours. If it is not, press \"This was not me\".")
        }
        (_, ticked) => F::new(ticked),
    };
    let Money { presets, own, period } = chosen.money(&who);
    let shown = AllowPage {
        door: "out",
        action: "/device/done",
        hidden: vec![("id", id), ("code", code)],
        program: program(client),
        username: who.customer().username.clone(),
        device: device_name,
        says,
        by_code: true,
        place: format!("{}, network {network}", name(country)),
        started_at: Some(started_at),
        may: scopes.iter().copied().filter(|scope| *scope != Scope::KeysWrite).map(may).collect(),
        asks_to_write: scopes.contains(&Scope::KeysWrite),
        keys_write: F::new(chosen.keys_write),
        elsewhere,
        same_person,
        presets,
        own,
        periods: periods(),
        period: period.as_str(),
        proof,
    };
    let page = who.page("Sign in a program").step().secret_address();
    let template = "web/auth/allow.html";
    Ok(if was_answered { page.wrong(template, shown).await } else { page.show(template, shown).await })
}

/// `POST /device/done`: Allow, or "This was not me".
pub(super) async fn done(form: Sent<Console, Decided>) -> Outcome {
    let (who, Decided { id, code, chosen }) = (form.who, form.fields);
    let accounts = &who.web().accounts;
    if chosen.answer == "deny" {
        return match accounts.deny_code(&who.visit, id).await {
            Ok(()) | Err(CodeProblem::Unknown) => Ok(who.go("/device/done?denied")),
            Err(CodeProblem::Key(error)) => Err(error.into()),
            Err(error) => show_check(who, code, &chosen, Some(error.to_string()), true).await,
        };
    }
    let Ok(allow) = chosen.allow() else { return show_check(who, code, &chosen, None, true).await };
    match accounts.approve_code(&who.visit, id, allow).await {
        Ok(()) => Ok(who.go("/device/done")),
        Err(CodeProblem::Unknown) => show_device(who, F::wrong(code, CodeProblem::Unknown.to_string())).await,
        Err(CodeProblem::Elsewhere | CodeProblem::Key(KeyError::ConfirmFirst)) => {
            show_check(who, code, &chosen, None, true).await
        }
        Err(CodeProblem::Key(error @ (KeyError::Wrong(_) | KeyError::TooMany(_)))) => {
            show_check(who, code, &chosen, Some(error.to_string()), true).await
        }
        Err(CodeProblem::Key(error)) => Err(error.into()),
    }
}

/// `GET /device/done`
pub(super) async fn done_page(who: Console) -> Outcome {
    let was_denied = who.address().ends_with("?denied");
    let (head, says) = if was_denied {
        (
            "Nothing was allowed",
            [
                "The program was told no.",
                "If you did not start it, somebody may have tried to trick you. Never use a code that somebody sent you.",
            ],
        )
    } else {
        (
            "The program is signed in",
            [
                "Go back to your terminal. It continues by itself within a few seconds.",
                "You can sign it out at any time, on the page Devices.",
            ],
        )
    };
    let say = Say {
        door: "out",
        head,
        says: says.map(str::to_owned).to_vec(),
        act: Some(Act::new("/app", "Go to the console")),
        other: (!was_denied).then(|| Act::new("/app/account/devices", "Your devices")),
        ..Say::default()
    };
    Ok(say.show(who.page(head).step().secret_address()).await)
}
