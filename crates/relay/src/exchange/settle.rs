//! The end of a request: what it used, what it costs, and the one line that stays in the log.

use std::time::Duration;

use blance_money::Usage;
use blance_shapes::{Code, Notice, StreamReceipt};
use blance_store::ledger::{Bill, Ending as Closing, Settle, Settled};
use blance_wire::Dialect;
use blance_wire::ending::{Doubt, Ending, Facts, State, Verdict, settle};
use blance_wire::error::ApiError;
use bytes::Bytes;
use http::HeaderMap;

use super::{Broken, Exchange};
use crate::headers;
use crate::numbers::micros;
use crate::words::usual;

/// A settlement takes milliseconds. A customer does not wait longer than this for a receipt when the database is in trouble.
const RECEIPT: Duration = Duration::from_secs(10);

/// What a customer is told instead of an answer.
pub(super) struct Refusal {
    pub error: ApiError,
    /// The provider's own words about a wrong request: status, body, `x-should-retry`.
    pub passed: Option<(u16, Bytes, Option<bool>)>,
}

impl Refusal {
    fn status(&self, dialect: Dialect) -> u16 {
        self.passed.as_ref().map_or_else(|| self.error.status(dialect), |(status, ..)| *status)
    }
}

impl From<ApiError> for Refusal {
    fn from(error: ApiError) -> Self {
        Self { error, passed: None }
    }
}

/// What was handed to the ledger.
pub(super) struct Outcome {
    state: State,
    usage: Usage,
    error_code: Option<Code>,
}

const fn closing(state: State) -> Closing {
    match state {
        State::Ok => Closing::Ok,
        State::Left => Closing::Left,
        State::Stopped => Closing::Stopped,
        State::Cut => Closing::Cut,
        // `Lost` is written by the next server, never by the one that runs.
        State::Failed | State::Lost => Closing::Failed,
    }
}

impl Exchange {
    /// What the request has used if it ended like this.
    pub(super) fn verdict(&self, ending: Ending) -> Verdict {
        let model = self.plan.model();
        let free: Vec<&str> = self.choice().options.free_refusals.iter().map(String::as_str).collect();
        settle(&Facts {
            ending,
            sent: self.is_sent(),
            seen: self.eyes.seen(),
            reported: self.eyes.used(),
            own_input: self.own_input,
            may_think: self.may_think,
            seconds: self.relay.timer.now().saturating_duration_since(self.sent_at).as_secs(),
            min_tokens_per_s: model.map_or(0, |m| m.min_tokens_per_s),
            context_tokens: model.map_or(u64::MAX, |m| m.context_tokens),
            limit_sent: self.reserved.limit,
            free_refusals: &free,
        })
    }

    /// Hands the numbers to the ledger, without waiting. Only the first call counts. `refusal` is what the customer is told
    /// instead of an answer, if he was not told before.
    pub(super) fn settle(&mut self, ending: Ending, refusal: Option<&Refusal>) {
        let Some(hold) = self.hold.take() else { return };
        let verdict = self.verdict(ending);
        let used = if verdict.free_refusal {
            // A refusal that the provider does not bill keeps its numbers, so that the receipt can show them.
            self.eyes.used().unwrap_or_default()
        } else if verdict.state == State::Failed && self.eyes.seen().written.any() {
            // The customer got nothing of it and pays nothing. For the provider it is work like any other: our cost.
            self.verdict(Ending::Stopped).used
        } else {
            verdict.used
        };
        let choice = &self.choices[self.chosen];
        // Once something was sent, its status stands, whatever comes after it.
        let status = match (self.http_status, refusal) {
            (0, Some(refusal)) => refusal.status(self.dialect),
            (0, None) => 200,
            (sent, _) => sent,
        };
        let error_code = refusal.map(|refusal| refusal.error.code).or(self.told);
        let settle = Settle {
            usage: used.usage,
            parts: used.parts,
            estimated: verdict.estimated,
            bill: if verdict.free_refusal { Bill::Nobody } else { Bill::Customer },
            provider: Some(choice.provider),
            route: Some(choice.route),
            http_status: Some(status),
            error_code: error_code.map(|code| code.as_str().to_owned()),
            stop_reason: self.eyes.seen().stop_reason.clone(),
            first_byte_at: self.first_byte.map(|(_, at)| at),
            core_us: i64::try_from(micros(self.times.own)).ok(),
            upstream_id: self.upstream_id.clone(),
            ..Settle::new(self.reserved.request, closing(verdict.state))
        };
        self.settling = Some(hold.settle(settle));
        if let Some(booked) = self.booked.take() {
            let uncached = used.usage.total_input().saturating_sub(used.usage.read);
            booked.report(self.relay.store.now(), uncached, used.usage.output);
        }
        if let Some(doubt) = verdict.doubt {
            self.tell_doubt(doubt);
        }
        self.outcome = Some(Outcome { state: verdict.state, usage: used.usage, error_code });
    }

    /// Somebody should look at the numbers of this provider (PAR-283). Once a day for every model.
    fn tell_doubt(&self, doubt: Doubt) {
        let (provider, model) = (&self.choice().upstream.name, self.plan.slug());
        let told = self.eyes.used().map(|used| used.usage).unwrap_or_default();
        let (input, output) = (told.total_input(), told.output);
        let (kind, what) = match doubt {
            Doubt::Missing => (
                "no-usage",
                format!(
                    "{provider} finished an answer of {model} without saying what it used. Our own count was charged."
                ),
            ),
            Doubt::Nothing => (
                "zero-usage",
                format!(
                    "{provider} says that an answer of {model} which was not empty used {input} input and {output} output \
                     tokens. That is what was charged."
                ),
            ),
            Doubt::TooMuch => (
                "much-usage",
                format!(
                    "{provider} says that a request to {model} used {input} input and {output} output tokens. The limit for \
                     its output was {}. What the model cannot have used was not charged, and is not in our cost either.",
                    self.reserved.limit
                ),
            ),
        };
        let dedupe = format!("{kind}:{provider}:{model}:{}", self.relay.today());
        self.relay.tell_operators(Notice::Oddity { what }, dedupe);
    }

    /// Settles what has not been settled yet, and says what the customer still has to hear.
    pub(super) fn settle_result(&mut self, result: Result<(), Broken>) -> Option<Refusal> {
        let mut refusal: Refusal = match result {
            Ok(()) => return None,
            Err(Broken::TooExpensive(error)) => {
                // It was settled together with the refused raise. The hold is gone, so this changes nothing.
                drop(self.hold.take());
                let usage = self.eyes.used().map(|used| used.usage).unwrap_or_default();
                self.outcome = Some(Outcome { state: State::Stopped, usage, error_code: Some(error.code) });
                return Some(error.into());
            }
            Err(Broken::Over) => {
                self.settle(self.ending(), None);
                return None;
            }
            // The answer is complete and paid. What fails now is only the way of its last bytes to the customer.
            Err(_) if self.hold.is_none() => return None,
            Err(Broken::TooSlow) => usual(Code::ProviderTimeout).into(),
            Err(Broken::Failed(error)) => error.into(),
            Err(Broken::Refused { status, body, retry, error }) => {
                Refusal { error, passed: Some((status, body, retry)) }
            }
        };
        if self.eyes.seen().delivered() && refusal.passed.is_none() {
            refusal.error = in_the_middle(refusal.error, self.eyes.seen().error.is_some());
        }
        self.settle(Ending::ProviderFailed, Some(&refusal));
        Some(refusal)
    }

    /// What the settlement has made of it. `None`: the store was closed first.
    async fn settled(&mut self) -> Option<Settled> {
        self.settling.take()?.await
    }

    /// The same for a customer who waits for the end of the answer. `None`: it takes too long, the answer goes out without a
    /// receipt.
    async fn settled_soon(&mut self) -> Option<Settled> {
        let settled = self.relay.timer.within(RECEIPT, self.settling.as_mut()?).await?;
        self.settling = None;
        settled
    }

    /// The last event for our own programs: what the request cost, and what is left.
    pub(super) async fn receipt(&mut self) -> Bytes {
        let Some(settled) = self.settled_soon().await else { return Bytes::new() };
        let usage = self.outcome.as_ref().map(|outcome| outcome.usage).unwrap_or_default();
        let receipt = StreamReceipt {
            kind: StreamReceipt::EVENT.to_owned(),
            request_id: self.id,
            cost_idr_micro: settled.cost,
            balance_idr_micro: self.caller.may_see_balance().then_some(settled.balance),
            key_left_idr_micro: settled.key_left,
            input_tokens: usage.total_input(),
            output_tokens: usage.output,
        };
        self.cost = Some(settled);
        serde_json::to_string(&receipt)
            .map(|json| Bytes::from(format!("event: {}\ndata: {json}\n\n", StreamReceipt::EVENT)))
            .unwrap_or_default()
    }

    /// The same facts as headers, for an answer in one piece.
    pub(super) async fn receipt_headers(&mut self, out: &mut HeaderMap) {
        let Some(settled) = self.settled_soon().await else { return };
        let usage = self.outcome.as_ref().map(|outcome| outcome.usage).unwrap_or_default();
        headers::set(out, "x-blance-cost-idr-micro", &settled.cost.get().to_string());
        headers::set(out, "x-blance-key-left-idr-micro", &settled.key_left.get().to_string());
        headers::set(out, "x-blance-input-tokens", &usage.total_input().to_string());
        headers::set(out, "x-blance-output-tokens", &usage.output.to_string());
        if self.caller.may_see_balance() {
            headers::set(out, "x-blance-balance-idr-micro", &settled.balance.get().to_string());
        }
        self.cost = Some(settled);
    }

    /// The one line about this request (80-server.md 6). Never keys, prompts, answers, addresses or names.
    pub(super) async fn write_down(&mut self) {
        if let Some(settled) = self.settled().await {
            self.cost = Some(settled);
        }
        let now = self.relay.timer.now();
        let since = |at: tokio::time::Instant| micros(at.saturating_duration_since(self.began));
        let Some(outcome) = &self.outcome else { return };
        let (usage, state) = (outcome.usage, outcome.state.as_str());
        let provider = &self.choice().upstream.name;
        let cost = self.cost.map_or(0, |settled| settled.cost.get());
        tracing::info!(
            target: "request",
            request_id = %self.id,
            user = %self.caller.user_id,
            key = %self.caller.key_id,
            provider,
            model = self.plan.slug(),
            status = self.http_status,
            state,
            code = outcome.error_code.map(Code::as_str),
            stream = self.wants_stream,
            input_tokens = usage.total_input(),
            output_tokens = usage.output,
            cache_read_tokens = usage.read,
            cost_micro = cost,
            auth_us = micros(self.times.auth),
            body_us = micros(self.times.body),
            reserve_us = micros(self.times.reserve),
            connect_us = self.times.connect_us,
            upstream_first_byte_us = micros(self.times.upstream),
            first_byte_us = self.first_byte.map(|(at, _)| since(at)),
            total_us = since(now),
            bytes_out = self.bytes_out,
        );
        let labels =
            [("provider", provider.clone()), ("model", self.plan.slug().to_owned()), ("state", state.to_owned())];
        metrics::counter!("requests_total", &labels).increment(1);
        // In micro-rupiah, as everywhere.
        let absorbed = self.cost.map_or(0, |settled| settled.absorbed.get());
        metrics::counter!("absorbed_total").increment(u64::try_from(absorbed).unwrap_or(0));
        let total = Duration::from_micros(since(now));
        metrics::histogram!("stage_seconds", "stage" => "total").record(total.as_secs_f64());
    }
}

/// The usual sentences say that nothing was charged. That is only true before the first content.
fn in_the_middle(error: ApiError, was_told: bool) -> ApiError {
    let text = match error.code {
        Code::ProviderTimeout => "The model stopped sending. What had arrived until then is charged.",
        Code::ProviderBusy => "The model's maker became overloaded. What had arrived until then is charged.",
        Code::ProviderUnreachable if was_told => {
            "The model's maker had a problem. What had arrived until then is charged."
        }
        Code::ProviderUnreachable => "The model's maker broke the answer off. What had arrived until then is charged.",
        _ => return error,
    };
    ApiError { message: text.to_owned(), ..error }
}
