//! `/app/build/try`: a conversation with a model, paid by a key of its own (PAR-098 to PAR-102). What is said stays in the
//! browser: the server passes it on and keeps nothing of it.

use axum::extract::Query;
use blance_common::{Id, Req};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Endpoint, Key, KeyKind, RequestState};
use blance_store::StoreError;
use blance_ui::Section;
use blance_views::{KeyFilter, RequestPage};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::prices::QUESTION;
use super::{Choice, held, menu, number, sold};
use crate::base::{Answer, Console, Outcome, SentByScript, Who as _};
use crate::live::{self, View};

/// The longest answer, unless somebody chooses another one.
const LIMIT: u64 = 2_000;

/// The bytes of a short question with everything around it.
const SHORT_QUESTION: u64 = 600;
/// Answers whose costs are added up.
const MOST_ANSWERS: usize = 60;
/// To press when nothing better comes to mind.
const QUESTIONS: [&str; 3] = [
    "Write a polite reply to a customer whose parcel is two days late.",
    "Explain in three sentences what an API is.",
    "Suggest five names for a coffee shop in Bandung, as a list.",
];

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Asked {
    model: String,
    limit: String,
    /// The script asks what an answer cost when it is over.
    request: String,
    /// The answers before it in the same conversation, with a dot between them.
    before: String,
}

/// The data of `build/try.html`.
#[derive(Serialize)]
struct Shows {
    tab: &'static str,
    /// The line under one answer, for the script. The page itself begins empty.
    talk: Vec<Said>,
    model: String,
    model_options: Vec<Choice>,
    system: &'static str,
    limit: String,
    hold_idr_micro: Micros,
    /// What one question costs, "about Rp 5".
    question_idr_micro: Micros,
    questions: [&'static str; 3],
    key: Payer,
    /// What this conversation has cost so far.
    spent: Option<Spent>,
}

/// The cost of a conversation, drawn with the pattern of the key that paid.
#[derive(Serialize)]
struct Spent {
    amount_idr_micro: Micros,
    unit_idr_micro: Micros,
}

#[derive(Serialize)]
struct Said {
    role: &'static str,
    model: String,
    text: Vec<String>,
    running: bool,
    /// It ended early: the word for how.
    ended: Option<RequestState>,
    error: Option<&'static str>,
    cost_idr_micro: Micros,
    held_idr_micro: Micros,
    input_tokens: u64,
    output_tokens: u64,
    total_ms: i64,
    request_id: String,
}

/// The key that pays. It is made with the first message.
#[derive(Serialize)]
struct Payer {
    key: Option<Key>,
    cap_idr_micro: Micros,
    cap_period: CapPeriod,
}

/// What the script sends.
#[derive(Deserialize)]
pub(super) struct Wish {
    model: String,
    #[serde(default)]
    limit: String,
    #[serde(default)]
    system: String,
    talk: Vec<Message>,
}

#[derive(Deserialize)]
struct Message {
    role: Role,
    text: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Role {
    User,
    Assistant,
}

impl Role {
    const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }
}

pub(super) async fn page(who: Console, Query(asked): Query<Asked>) -> Outcome {
    let live = live::address(&who, View::Parts);
    let mut models = sold(&who).await?;
    models.retain(|model| model.card.endpoints.contains(&Endpoint::Chat));
    let model = models.iter().find(|m| m.card.id == asked.model).or_else(|| models.iter().find(|m| m.card.available));
    let model = model.or(models.first());
    let most = model.map_or(LIMIT, |model| model.card.max_output_tokens);
    let limit = number(&asked.limit).ok().filter(|limit| *limit > 0).unwrap_or(LIMIT).min(most);
    let (customer, request) = (who.customer().clone(), asked.request.parse::<Id<Req>>().ok());
    let before: Vec<Id<Req>> = asked.before.split('.').filter_map(|id| id.parse().ok()).take(MOST_ANSWERS).collect();
    let read = who.web().store.read(move |c| {
        let filter = KeyFilter { per_page: 1_000, ..KeyFilter::default() };
        let keys = blance_views::keys(c, &customer, &filter)?.rows;
        let key = keys.into_iter().map(|row| row.key).find(|key| key.kind == KeyKind::Playground);
        let request = match request.map(|id| blance_views::request(c, &customer, id)) {
            Some(Ok(request)) => Some(request),
            None | Some(Err(StoreError::NotFound(_))) => None,
            Some(Err(error)) => return Err(error),
        };
        let mut spent = request.as_ref().map_or(Micros::ZERO, cost_of);
        for id in before {
            match blance_views::request(c, &customer, id) {
                Ok(request) => spent = spent.saturating_add(cost_of(&request)),
                Err(StoreError::NotFound(_)) => {}
                Err(error) => return Err(error),
            }
        }
        Ok::<_, StoreError>((key, request, spent))
    });
    let (key, request, spent) = read.await?;
    let price = model.map(|model| &model.price);
    let cap = Micros::rupiah(who.web().store.settings().playground.cap_idr);
    let shows = Shows {
        tab: "try",
        talk: request.map(Said::from).into_iter().collect(),
        hold_idr_micro: price.map(|price| held(price, SHORT_QUESTION, limit)).unwrap_or_default(),
        question_idr_micro: price
            .map(|price| blance_views::estimate_with(price, 1, QUESTION.0, QUESTION.1).each_idr_micro)
            .unwrap_or_default(),
        questions: QUESTIONS,
        spent: spent.is_positive().then(|| Spent { amount_idr_micro: spent, unit_idr_micro: unit(spent) }),
        model: model.map(|model| model.card.id.clone()).unwrap_or_default(),
        model_options: menu(&models),
        system: "",
        limit: blance_money::text::count(limit),
        key: Payer {
            cap_idr_micro: key.as_ref().map_or(cap, |key| key.cap_idr_micro),
            cap_period: key.as_ref().map_or(CapPeriod::Month, |key| key.cap_period),
            key,
        },
    };
    Ok(who.page("Try").section(Section::Build).live(live).show("web/build/try.html", shows).await)
}

fn cost_of(page: &RequestPage) -> Micros {
    match page {
        RequestPage::Request(detail) => detail.receipt.request.cost_idr_micro,
        RequestPage::Refused(_) => Micros::ZERO,
    }
}

/// The smallest round amount of which at most forty tiles make the whole.
fn unit(spent: Micros) -> Micros {
    let mut unit = 1;
    while Micros::rupiah(unit * 40) < spent {
        // 1, 2, 5, 10, 20, 50 …
        unit = if unit.to_string().starts_with('2') { unit / 2 * 5 } else { unit * 2 };
    }
    Micros::rupiah(unit)
}

impl From<RequestPage> for Said {
    fn from(page: RequestPage) -> Self {
        let blank = Self {
            role: "assistant",
            model: String::new(),
            text: Vec::new(),
            running: false,
            ended: None,
            error: None,
            cost_idr_micro: Micros::ZERO,
            held_idr_micro: Micros::ZERO,
            input_tokens: 0,
            output_tokens: 0,
            total_ms: 0,
            request_id: String::new(),
        };
        match page {
            RequestPage::Request(detail) => {
                let row = detail.receipt.request;
                Self {
                    model: row.model,
                    running: row.state == RequestState::Running,
                    ended: Some(row.state).filter(|state| *state != RequestState::Ok),
                    error: detail.says.filter(|_| matches!(row.state, RequestState::Failed | RequestState::Lost)),
                    cost_idr_micro: row.cost_idr_micro,
                    held_idr_micro: row.held_idr_micro,
                    input_tokens: row.input_tokens,
                    output_tokens: row.output_tokens,
                    total_ms: row.total_ms.unwrap_or_default(),
                    request_id: row.id.to_string(),
                    ..blank
                }
            }
            RequestPage::Refused(refused) => Self {
                error: Some(refused.group.says),
                request_id: refused.group.id.to_string(),
                model: refused.group.model,
                ..blank
            },
        }
    }
}

/// `POST /app/build/try/stream`: one answer, while it is written. The relay holds the credit, streams and settles as for
/// every request of a program.
pub(super) async fn stream(sent: SentByScript<Console, Wish>) -> Answer {
    let (who, wish) = (sent.who, sent.body);
    let say = |role: &str, text: &str| json!({ "role": role, "content": text });
    let mut messages = Vec::with_capacity(wish.talk.len() + 1);
    if !wish.system.trim().is_empty() {
        messages.push(say("system", &wish.system));
    }
    messages.extend(wish.talk.iter().map(|message| say(message.role.as_str(), &message.text)));
    let limit = number(&wish.limit).ok().filter(|limit| *limit > 0).unwrap_or(LIMIT);
    let body = json!({
        "model": wish.model,
        "max_completion_tokens": limit,
        "stream": true,
        "messages": messages,
    });
    who.web().relay.playground(&who.visit, body.to_string().into()).await.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_is_drawn_with_at_most_forty_tiles() {
        for (spent, is) in [(1, 1), (40, 1), (41, 2), (81, 5), (1_000, 50), (90_000, 5_000)] {
            assert_eq!(unit(Micros::rupiah(spent)), Micros::rupiah(is), "{spent}");
        }
    }
}
