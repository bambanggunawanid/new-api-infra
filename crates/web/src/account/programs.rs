//! `/app/account/devices`: the command line and the desktop app on each computer, what they may do, and the keys they
//! made (35-security.md 5).

use axum::extract::Path;
use blance_accounts::KeyError;
use blance_accounts::programs::{CodeProblem, DeviceView, Ended, MadeKey, WaitingProgram};
use blance_common::{Dev, Id, Ms};
use blance_money::Micros;
use blance_money::text::plural;
use blance_shapes::{CapPeriod, Scope};
use blance_store::names::{ClientProgram, Flow, KeyStatus};
use serde::Serialize;

use super::{country, courses, shell};
use crate::auth::programs::program;
use crate::base::{Answer, Console, Outcome, Sent};
use crate::spend::may;

const HERE: &str = "/app/account/devices";

/// The data of `account/programs.html`, for devices and for personal tokens.
#[derive(Serialize)]
struct Shows {
    live: Vec<Program>,
    ended: Vec<Program>,
    waiting: Vec<Waiting>,
}

/// A device or a token in a list.
#[derive(Serialize)]
pub(super) struct Program {
    pub id: String,
    pub name: String,
    /// "The command line, signed in with the browser", or the last characters of a token.
    pub what: String,
    pub since: Ms,
    pub used_at: Option<Ms>,
    pub ends_at: Ms,
    pub ended_at: Option<Ms>,
    /// Its time was over. Otherwise somebody ended it.
    pub by_time: bool,
    pub may: Vec<&'static str>,
    pub allowance_idr_micro: Micros,
    pub allowance_period: CapPeriod,
    pub keys: Vec<Made>,
    /// Keys that still take requests.
    pub working: usize,
}

#[derive(Serialize)]
pub(super) struct Made {
    id: String,
    name: String,
    word: &'static str,
}

#[derive(Serialize)]
struct Waiting {
    id: String,
    name: String,
    what: String,
    place: String,
    expires_at: Ms,
}

/// The data of `account/remove.html`: a question before something ends.
#[derive(Serialize)]
pub(super) struct Question {
    pub head: String,
    pub says: Vec<String>,
    pub action: String,
    pub button: &'static str,
    pub keep: &'static str,
    pub slot: Option<u32>,
}

pub(super) async fn page(who: Console) -> Outcome {
    let accounts = &who.web().accounts;
    let (all, waiting) = tokio::try_join!(accounts.devices(who.customer()), accounts.waiting_programs(who.customer()))?;
    let (live, ended) = all.into_iter().map(Program::from).partition(|device: &Program| device.ended_at.is_none());
    let shows = Shows { live, ended, waiting: waiting.into_iter().map(Waiting::from).collect() };
    Ok(shell(&who, "Programs").show("web/account/programs.html", shows).await)
}

fn id(text: &str) -> Result<Id<Dev>, Answer> {
    text.parse().map_err(|_| Answer::not_found())
}

pub(super) async fn ask(who: Console, Path(text): Path<String>) -> Outcome {
    let id = id(&text)?;
    let all = who.web().accounts.devices(who.customer()).await?;
    let device = all.into_iter().find(|device| device.id == id && device.ended.is_none());
    let device = device.ok_or_else(Answer::not_found)?;
    let own = device.keys.iter().find(|key| key.is_own).map(|key| key.id);
    let device = Program::from(device);
    let question = Question {
        head: format!("Sign out {}?", device.name),
        says: vec!["It loses access at once, and requests that it sends are refused.".to_owned(), what_stops(&device)],
        action: format!("{HERE}/{id}/remove"),
        button: "Sign it out",
        keep: HERE,
        slot: courses::pattern_of(&who, own).await?,
    };
    Ok(shell(&who, "Sign out a program").show("web/account/remove.html", question).await)
}

/// What removing it does to its keys.
pub(super) fn what_stops(program: &Program) -> String {
    match program.working {
        0 if program.keys.is_empty() => "It has made no keys.".to_owned(),
        0 => "None of its keys works any more.".to_owned(),
        n => format!(
            "{} it made {} too.",
            plural(n as u64, "key that", "keys that"),
            if n == 1 { "stops" } else { "stop" }
        ),
    }
}

pub(super) async fn remove(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    who.web().accounts.remove_device(&who.visit, id).await?;
    Ok(who.done(HERE, "The program is signed out, and its keys are stopped."))
}

/// The keys of a device that ended by time go on until somebody presses this.
pub(super) async fn stop_keys(Path(text): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let (who, id) = (form.who, id(&text)?);
    let stopped = who.web().accounts.stop_device_keys(&who.visit, id).await?;
    Ok(who.done(HERE, &stopped_words(stopped)))
}

pub(super) fn stopped_words(stopped: u32) -> String {
    match stopped {
        0 => "No key of it was working any more.".to_owned(),
        n => format!("{} paused.", plural(n.into(), "key is", "keys are")),
    }
}

/// Takes back an approval that the program has not used yet.
pub(super) async fn deny(Path(id): Path<String>, form: Sent<Console, ()>) -> Outcome {
    let who = form.who;
    match who.web().accounts.deny_code(&who.visit, id.clone()).await {
        Ok(()) => Ok(who.done(HERE, "The program cannot sign in any more.")),
        Err(CodeProblem::Key(KeyError::NotFound) | CodeProblem::Unknown) => {
            if !who.web().accounts.had_program(who.customer(), id).await? {
                return Err(Answer::not_found());
            }
            Ok(who.sorry(HERE, "That program is not waiting any more."))
        }
        Err(CodeProblem::Key(error)) => Err(error.into()),
        Err(error) => Ok(who.sorry(HERE, &error.to_string())),
    }
}

fn sentence(client: ClientProgram, flow: Flow) -> String {
    let how = if flow == Flow::Code { "signed in with a code" } else { "signed in with the browser" };
    let mut words = format!("{}, {how}", program(client));
    if let Some(first) = words.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    words
}

impl Program {
    /// The facts that devices and tokens share.
    pub fn new(name: String, keys: Vec<MadeKey>, ended: Option<Ended>, scopes: &[Scope]) -> Self {
        let working = keys.iter().filter(|key| key.status == KeyStatus::Active).count();
        Self {
            id: String::new(),
            name,
            what: String::new(),
            since: Ms::new(0),
            used_at: None,
            ends_at: Ms::new(0),
            ended_at: ended.map(|ended| ended.at),
            by_time: ended.is_some_and(|ended| ended.by_time),
            may: scopes.iter().copied().map(may).collect(),
            allowance_idr_micro: Micros::ZERO,
            allowance_period: CapPeriod::Month,
            keys: keys.into_iter().map(Made::from).collect(),
            working,
        }
    }
}

impl From<DeviceView> for Program {
    fn from(device: DeviceView) -> Self {
        Self {
            id: device.id.to_string(),
            what: sentence(device.client, device.flow),
            since: device.created_at,
            used_at: Some(device.last_seen_at),
            ends_at: device.ends_at,
            allowance_idr_micro: device.allowance,
            allowance_period: device.allowance_period,
            ..Self::new(device.name, device.keys, device.ended, &device.scopes)
        }
    }
}

impl From<MadeKey> for Made {
    fn from(key: MadeKey) -> Self {
        let word = match key.status {
            KeyStatus::Active => "",
            KeyStatus::Paused => "paused",
            KeyStatus::Blocked => "stopped by us",
            KeyStatus::Deleted => "deleted",
        };
        Self { id: key.id.to_string(), name: key.name, word }
    }
}

impl From<WaitingProgram> for Waiting {
    fn from(program: WaitingProgram) -> Self {
        let place = country(program.country).unwrap_or("an unknown country");
        Self {
            id: program.id,
            name: program.name,
            what: sentence(program.client, program.flow),
            place: format!("{place}, network {}", program.network),
            expires_at: program.expires_at,
        }
    }
}
