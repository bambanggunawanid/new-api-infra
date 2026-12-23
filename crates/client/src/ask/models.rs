use blance_common::{Origin, Secret};
use blance_shapes::ModelCard;
use blance_wire::Endpoint;
use blance_wire::bound::{ModelSize, from_bytes, from_count};
use blance_wire::scan::scan;
use reqwest::Method;
use reqwest::header::{HeaderName, HeaderValue};
use serde::Deserialize;
use tokio::time::{Instant, timeout_at};

use super::{Answer, Lost, Preview, Question, Why};
use crate::http::{Again, Base, Body, Call, Caller, not_sent, trouble};
use crate::live::is_event_stream;
use crate::pause::growing;
use crate::{Error, Http};

const VERSION: (&str, &str) = ("anthropic-version", "2023-06-01");
/// How often a question is sent at most. It is sent again only after an answer that says "not charged, try again", or
/// when no connection stood.
const ATTEMPTS: u32 = 3;
/// The most one image can cost, for the estimate when nobody can count.
const IMAGE_TOKENS: u64 = 4_784;
/// The slowest upload that the server accepts, a second for this many bytes (35-security.md 3).
const SLOWEST_UPLOAD: u64 = 256 * 1024;

/// The model API, `/v1/…`, with one key.
#[derive(Clone)]
pub struct Models {
    caller: Caller,
}

/// A model as an ordinary key sees it. Prices need a sign-in: [`crate::Account::models`].
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ModelName {
    pub id: String,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub owned_by: String,
    #[serde(default, rename = "max_input_tokens")]
    pub context_tokens: u64,
    #[serde(default, rename = "max_tokens")]
    pub max_output_tokens: u64,
}

impl Models {
    /// Requests that this key pays for. `api` comes from [`crate::Site`] or from the stored sign-in.
    pub fn new(http: &Http, site: &Origin, api: &Origin, key: Secret<String>) -> Self {
        Self::over(Caller::new(http, Base::door(api, site), Some(key)))
    }

    /// On the internal listener, for a Telegram user.
    pub(crate) fn for_telegram(caller: &Caller, telegram_user: i64) -> Self {
        let mut models = Self::over(caller.clone());
        let name = HeaderName::from_static("x-blance-telegram-user");
        models.caller.extra.push((name, HeaderValue::from(telegram_user)));
        models
    }

    fn over(mut caller: Caller) -> Self {
        caller.extra.push((HeaderName::from_static(VERSION.0), HeaderValue::from_static(VERSION.1)));
        Self { caller }
    }

    /// Asks. The answer arrives piece by piece; dropping it stops the model, and the server charges what was written.
    ///
    /// A refusal that costs nothing and passes by itself is waited out, twice at most and never longer than 15 seconds.
    ///
    /// # Errors
    /// [`Lost`] says whether the question may have been charged. If it may, it was not sent again.
    pub async fn ask(&self, question: &Question) -> Result<Answer, Box<Lost>> {
        let sent_at = self.caller.http.now();
        let lost = |why: Why| Box::new(Lost::new(question.model.clone(), sent_at, None, why));
        let body = question.body().map_err(|error| lost(Why::NotSent(error)))?;
        let call = Call {
            method: Method::POST,
            path: "/v1/messages".to_owned(),
            headers: Vec::new(),
            body: Body::Json(body),
            again: Again::OnlyIfNotSent,
        }
        .header("x-blance-receipt", "1");
        let mut attempt = 0;
        loop {
            attempt += 1;
            let why = match self.open(&call, question).await {
                Ok(answer) => return Ok(answer),
                Err(why) => why,
            };
            let Some(wait) = why.wait_before_again(attempt, ATTEMPTS) else { return Err(lost(why)) };
            self.caller.http.pause(wait).await;
        }
    }

    async fn open(&self, call: &Call, question: &Question) -> Result<Answer, Why> {
        let (base, limits) = (&self.caller.base, *self.caller.http.limits());
        let size = if let Body::Json(body) = &call.body { body.len() as u64 } else { 0 };
        let upload = std::time::Duration::from_secs(size / SLOWEST_UPLOAD);
        let sent_at = self.caller.http.now();
        let until = Instant::now() + limits.first_byte + upload;
        let response = match timeout_at(until, self.caller.request(call).send()).await {
            Ok(Ok(response)) => response,
            Ok(Err(error)) if not_sent(&error) => return Err(Why::NotSent(trouble(&error, base))),
            Ok(Err(error)) => return Err(Why::Broken(trouble(&error, base))),
            // Nobody knows how far it came.
            Err(_) => return Err(Why::Broken(Error::Timeout(base.host().to_owned()))),
        };
        // An error of our server means that the request was not charged (20-relay 5.7); a page of a proxy does not.
        let response = self.caller.good(response, until).await.map_err(|error| match error.refused() {
            Some(refused) if !refused.nothing_was_done() => Why::Broken(error),
            _ => Why::Refused(error),
        })?;
        if !is_event_stream(&response) {
            // For example the sign-in page of a hotel. Our server never answers a stream with anything else.
            let error = Error::Unexpected { host: base.host().to_owned(), what: "it is not a model's answer" };
            return Err(Why::Broken(error));
        }
        Ok(Answer::new(response, self.caller.clone(), limits, question, sent_at))
    }

    /// How many tokens the question has, counted by the model's maker. Free. Only Claude models can count.
    pub async fn count(&self, question: &Question) -> Result<u64, Error> {
        #[derive(Deserialize)]
        struct Counted {
            input_tokens: u64,
        }
        let call = Call {
            method: Method::POST,
            path: "/v1/messages/count_tokens".to_owned(),
            headers: Vec::new(),
            body: Body::Json(question.body_to_count()?),
            again: Again::Yes,
        };
        Ok(self.caller.typed::<Counted>(&call).await?.input_tokens)
    }

    /// The most the question can cost. It asks the maker for the size; where that is not possible it takes a bound from
    /// the bytes, which is higher than the truth and never lower.
    pub async fn preview(&self, question: &Question, card: &ModelCard) -> Result<Preview, Error> {
        match self.count(question).await {
            Ok(count) => {
                let size = size_of(card);
                Ok(Preview::new(card, from_count(count, &size), Some(count), question.longest))
            }
            // 400: this model cannot be counted. Anything else is a real problem that sending would meet too.
            Err(error) if error.refused().is_some_and(|r| matches!(r.status, 400 | 404)) => {
                Self::preview_offline(question, card)
            }
            Err(error) => Err(error),
        }
    }

    /// [`Models::preview`] without asking anybody.
    pub fn preview_offline(question: &Question, card: &ModelCard) -> Result<Preview, Error> {
        let body = question.body()?;
        let size = size_of(card);
        let scan = scan(Endpoint::Messages, &body).map_err(|error| Error::Wrong(error.message))?;
        // Only the maker knows how long a PDF is.
        let bound =
            if scan.media.files > 0 { size.context_tokens } else { from_bytes(&scan, body.len() as u64, &size) };
        Ok(Preview::new(card, bound, None, question.longest))
    }

    /// The models that this key may use.
    pub async fn list(&self) -> Result<Vec<ModelName>, Error> {
        #[derive(Deserialize)]
        struct List {
            data: Vec<ModelName>,
        }
        Ok(self.caller.typed::<List>(&Call::get("/v1/models")).await?.data)
    }
}

const fn size_of(card: &ModelCard) -> ModelSize {
    ModelSize { context_tokens: card.context_tokens, image_tokens: IMAGE_TOKENS, tool_overhead: 0 }
}

impl Why {
    /// How long to wait before the same question may go out again; `None`: never again by itself.
    fn wait_before_again(&self, attempt: u32, most: u32) -> Option<std::time::Duration> {
        use std::time::Duration;
        const LONGEST: Duration = Duration::from_secs(15);
        if attempt >= most {
            return None;
        }
        let backoff = growing(Duration::from_millis(500), attempt - 1, LONGEST);
        match self {
            Self::NotSent(Error::Unreachable(_)) => Some(backoff),
            Self::Refused(Error::Refused(refused)) if refused.can_retry() => match refused.retry_after {
                Some(seconds) => Some(Duration::from_secs(seconds)).filter(|wait| *wait <= LONGEST),
                None => Some(backoff),
            },
            _ => None,
        }
    }
}
