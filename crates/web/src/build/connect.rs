//! `/app/build`: the two lines to change, and the proof that the program has arrived (PAR-103).

use std::cmp::Reverse;
use std::time::Duration;

use axum::extract::Query;
use axum::http::StatusCode;
use blance_accounts::KeyError;
use blance_common::{Id, Key};
use blance_money::Micros;
use blance_shapes::{Endpoint, KeyKind, KeyState, Price, RequestState};
use blance_store::StoreError;
use blance_ui::Section;
use blance_views::{Entry, KeyFilter, KeyRow};
use serde::{Deserialize, Serialize};

use super::samples::{Example, LIMIT, Language, Line, languages};
use super::{Choice, Sold, held, menu, sold};
use crate::base::{Answer, Broken, Console, Outcome, Proof, Sent, Who as _};
use crate::live::{self, View};

const HERE: &str = "/app/build";
/// Stands in the code where the key belongs. A shortened key would be copied, and refused.
const PLACEHOLDER: &str = "YOUR_KEY";
/// Keys that stand side by side. With more of them there is a menu.
const SHOWN: usize = 5;
/// An older request says nothing about the program that somebody connects now.
const RECENT: Duration = Duration::from_secs(15 * 60);

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    key: String,
    model: String,
    lang: String,
}

/// The data of `build/connect.html`.
#[derive(Serialize)]
struct Shows {
    tab: &'static str,
    usable: Vec<KeyRow>,
    /// Every key that works, when there are too many to show them.
    all_keys: Vec<Choice>,
    hidden_words: String,
    key: Option<KeyRow>,
    model: String,
    model_options: Vec<Choice>,
    /// Without a model there is nothing to connect to.
    price: Option<Price>,
    hold_idr_micro: Micros,
    lang: &'static str,
    langs: Vec<Language>,
    sample: Vec<Line>,
    /// The whole key stands in the code. Otherwise a word stands there that plainly is none.
    key_shown: bool,
    /// Showing it needs the password first.
    proof: Option<Proof>,
    env: Vec<Line>,
    call: Call,
    here: String,
    broken: Broken,
}

/// What the key was last heard to do.
#[derive(Serialize)]
#[serde(tag = "is", rename_all = "snake_case")]
enum Call {
    /// There is no key yet.
    NoKey,
    /// Its requests are refused before they begin.
    Resting,
    /// The key could, but there is no credit.
    NoCredit,
    Waiting,
    Running {
        model: String,
        held_idr_micro: Micros,
    },
    /// `state` is `ok`, or how an answer ended early.
    Worked {
        id: String,
        state: RequestState,
        model: String,
        cost_idr_micro: Micros,
        held_idr_micro: Micros,
        output_tokens: u64,
        total_ms: i64,
    },
    Refused {
        id: String,
        code: String,
        left_idr_micro: Micros,
        times: u64,
    },
}

pub(super) async fn page(who: Console, Query(asked): Query<Asked>) -> Outcome {
    show(&who, asked, None).await
}

/// `POST /app/build/reveal`: the whole key in the code, for ten minutes and in this browser. It is remembered like every
/// other look at a key.
pub(super) async fn reveal(form: Sent<Console, Asked>) -> Outcome {
    let (who, asked) = (form.who, form.fields);
    let id: Id<Key> = asked.key.parse().map_err(|_| Answer::not_found())?;
    let here = address(&asked.key, &asked.model, &asked.lang);
    match who.web().accounts.reveal_key(&who.visit, id).await {
        Ok(secret) => {
            who.web().revealed.keep(who.visit.session.as_str(), id, secret, who.web().store.now());
            Ok(who.done(&here, "The whole key stands in the code now, for ten minutes."))
        }
        Err(KeyError::ConfirmFirst) => show(&who, asked, Some(who.ask_proof().await?)).await,
        Err(error @ KeyError::Wait(_)) => Ok(who.sorry(&here, &error.to_string())),
        Err(error) => Err(error.into()),
    }
}

/// This page with everything that was chosen on it.
fn address(key: &str, model: &str, lang: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(
            [("key", key), ("model", model), ("lang", lang)].into_iter().filter(|(_, value)| !value.is_empty()),
        )
        .finish();
    if query.is_empty() { HERE.to_owned() } else { format!("{HERE}?{query}") }
}

async fn show(who: &Console, asked: Asked, proof: Option<Proof>) -> Outcome {
    let (mut broken, live) = (Broken::new(who), live::address(who, View::Parts));
    let (web, customer) = (who.web(), who.customer().clone());
    let read = web.store.read(move |c| {
        let all = blance_views::keys(c, &customer, &KeyFilter { per_page: 1_000, ..KeyFilter::default() })?;
        let normal = all.rows.into_iter().filter(|row| row.key.kind == KeyKind::Normal);
        Ok::<Vec<KeyRow>, StoreError>(normal.collect())
    });
    let keys = read.await?;
    let (mut usable, resting): (Vec<_>, Vec<_>) = keys.iter().cloned().partition(KeyRow::works);
    // The newest one that was never used is the one that somebody wants to connect; then those in use.
    usable.sort_by_key(|row| {
        (row.key.state != KeyState::Unused, Reverse(row.key.last_used_at), Reverse(row.key.created_at))
    });
    let wish = asked.key.parse::<Id<Key>>().ok();
    let key = wish.and_then(|id| keys.iter().find(|row| row.key.id == id)).or(usable.first()).cloned();
    let all_keys = if usable.len() > SHOWN + 1 {
        usable.iter().map(|row| Choice::new(row.key.id.to_string(), &row.key.name)).collect()
    } else {
        Vec::new()
    };
    if !all_keys.is_empty() {
        usable.truncate(SHOWN);
    }
    if let Some(key) = &key
        && !usable.iter().any(|row| row.key.id == key.key.id)
    {
        usable.insert(0, key.clone());
    }

    let models = models_for(sold(who).await?, key.as_ref());
    let model = models.iter().find(|model| model.card.id == asked.model).or(models.first()).cloned();
    let langs = model.as_ref().map(|model| languages(&model.card)).unwrap_or_default();
    let lang = langs.iter().find(|lang| lang.id == asked.lang).or(langs.first()).copied();
    let secret = match &key {
        Some(key) => match web.revealed.get(who.visit.session.as_str(), key.key.id, web.store.now()) {
            Some(secret) => Some(secret),
            None => broken.or("secret", web.accounts.fresh_key(&who.visit, key.key.id).await).flatten(),
        },
        None => None,
    };
    let shown_key = secret.as_ref().map_or_else(|| PLACEHOLDER.to_owned(), |secret| secret.expose().clone());
    let slug = model.as_ref().map(|model| model.card.id.clone()).unwrap_or_default();
    let api = who.web().config.api.to_string();
    let example = Example {
        api: &api,
        key: &shown_key,
        model: &slug,
        embeds: model.as_ref().is_some_and(|model| embeds(&model.card.endpoints)),
    };
    let sample = lang.map(|lang| example.code(lang)).unwrap_or_default();
    let env = example.variables();
    let bytes: u64 = sample.len() as u64 * 16;
    let lang = lang.map_or("", |lang| lang.id);
    let here = key.as_ref().map_or_else(|| HERE.to_owned(), |key| address(&key.key.id.to_string(), &slug, lang));
    let status = if proof.is_some() { StatusCode::UNPROCESSABLE_ENTITY } else { StatusCode::OK };
    let shows = Shows {
        tab: "connect",
        hidden_words: hidden_words(&resting, key.as_ref()),
        usable,
        all_keys,
        call: call(who, key.as_ref()).await?,
        key,
        model_options: menu(&models),
        price: model.as_ref().map(|model| model.card.price),
        hold_idr_micro: model.as_ref().map(|model| held(&model.price, bytes, LIMIT)).unwrap_or_default(),
        model: slug,
        lang,
        langs,
        sample,
        key_shown: secret.is_some(),
        proof,
        env,
        here,
        broken,
    };
    let page = who.page("Connect").section(Section::Build).live(live).status(status);
    Ok(page.show("web/build/connect.html", shows).await)
}

fn embeds(endpoints: &[Endpoint]) -> bool {
    endpoints == [Endpoint::Embeddings]
}

/// What this key may use, and what there is an example for.
fn models_for(models: Vec<Sold>, key: Option<&KeyRow>) -> Vec<Sold> {
    let limits = key.and_then(|key| key.key.models.as_ref());
    let may = |model: &Sold| limits.is_none_or(|limits| limits.contains(&model.card.id));
    models.into_iter().filter(|model| may(model) && !languages(&model.card).is_empty()).collect()
}

/// Why some keys are missing in the list.
fn hidden_words(resting: &[KeyRow], shown: Option<&KeyRow>) -> String {
    let why = |row: &KeyRow| match row.key.state {
        KeyState::AtCap => "at its cap",
        KeyState::Paused => "paused",
        KeyState::Expired => "expired",
        _ => "stopped by us",
    };
    let missing: Vec<&KeyRow> = resting.iter().filter(|row| shown.is_none_or(|s| s.key.id != row.key.id)).collect();
    match missing.as_slice() {
        [] => String::new(),
        [one] => format!("{} is {}, so it is not listed.", one.key.name, why(one)),
        [one, two] => {
            format!("{} is {} and {} is {}, so they are not listed.", one.key.name, why(one), two.key.name, why(two))
        }
        many => format!("{} keys are stopped, paused or expired, so they are not listed.", many.len()),
    }
}

async fn call(who: &Console, key: Option<&KeyRow>) -> Result<Call, StoreError> {
    let Some(key) = key else { return Ok(Call::NoKey) };
    let (customer, id) = (who.customer().clone(), key.key.id);
    let latest = who.web().store.read(move |c| {
        let newest = blance_views::key(c, &customer, id, 7)?.latest.into_iter().next();
        let newest = newest.filter(|entry| c.now().since(entry.at()) < RECENT || is_running(entry));
        Ok::<_, StoreError>((newest, blance_views::frame(c, &customer)?.balance.free_idr_micro))
    });
    let (latest, free) = latest.await?;
    Ok(match latest {
        Some(Entry::Request(line)) => {
            let row = line.request;
            let (id, model) = (row.id.to_string(), row.model);
            match row.state {
                RequestState::Running => Call::Running { model, held_idr_micro: row.held_idr_micro },
                RequestState::Failed | RequestState::Lost => Call::Refused {
                    id,
                    code: row.error_code.unwrap_or_else(|| "internal_error".to_owned()),
                    left_idr_micro: Micros::ZERO,
                    times: 1,
                },
                state => Call::Worked {
                    id,
                    state,
                    model,
                    cost_idr_micro: row.cost_idr_micro,
                    held_idr_micro: row.held_idr_micro,
                    output_tokens: row.output_tokens,
                    total_ms: row.total_ms.unwrap_or_default(),
                },
            }
        }
        Some(Entry::Refused(group)) => Call::Refused {
            id: group.id.to_string(),
            code: group.code,
            left_idr_micro: group.left_idr_micro.unwrap_or_default(),
            times: group.times,
        },
        None if !key.works() => Call::Resting,
        None if !free.is_positive() => Call::NoCredit,
        None => Call::Waiting,
    })
}

fn is_running(entry: &Entry) -> bool {
    matches!(entry, Entry::Request(line) if line.request.state == RequestState::Running)
}
