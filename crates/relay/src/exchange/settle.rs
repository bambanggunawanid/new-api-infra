//! The end of a request: what it used, what it costs, and the one line that stays in the log.

use blance_money::Usage;
use blance_shapes::{Code, Notice, StreamReceipt};
use blance_store::ledger::{self, Bill, Ending as Closing, Refusal as Refused, Settle, Settled};
use blance_store::signals::Stop;
use blance_wire::Dialect;
use blance_wire::ending::{Ending, Facts, State, Verdict, settle};
use blance_wire::error::ApiError;
use bytes::Bytes;
use http::HeaderMap;

use super::{Broken, Exchange};
use crate::headers;
use crate::numbers::micros;
use crate::running::Why;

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
    /// instead of an answer.
    pub(super) fn settle(&mut self, ending: Ending, refusal: Option<&Refusal>) {
        let Some(hold) = self.hold.take() else { return };
        let verdict = self.verdict(ending);
        // A refusal that the provider does not bill keeps its numbers, so that the receipt can show them.
        let used = if verdict.free_refusal { self.eyes.used().unwrap_or_default() } else { verdict.used };
        let choice = &self.choices[self.chosen];
        // With the head the status 200 is out, whatever comes after it.
        let refusal = refusal.map(|refusal| (refusal.status(self.dialect), refusal.error.code));
        let status = refusal.filter(|_| self.outlet.is_waiting()).map_or(200, |(status, _)| status);
        let settle = Settle {
            usage: used.usage,
            parts: used.parts,
            estimated: verdict.estimated,
            bill: if verdict.free_refusal { Bill::Nobody } else { Bill::Customer },
            provider: Some(choice.provider),
            route: Some(choice.route),
            http_status: Some(status),
            error_code: refusal.map(|(_, code)| code.as_str().to_owned()),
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
        if verdict.alert {
            self.tell_missing_usage();
        }
        self.outcome =
            Some(Outcome { state: verdict.state, usage: used.usage, error_code: refusal.map(|(_, code)| code) });
    }

    /// A complete answer without numbers: the customer paid what we counted, and somebody should look (PAR-283).
    fn tell_missing_usage(&self) {
        let (provider, model) = (&self.choice().upstream.name, self.plan.slug());
        let what =
            format!("{provider} finished an answer of {model} without saying what it used. Our own count was charged.");
        let day = self.relay.store.now().get() / 86_400_000;
        self.relay.tell_operators(Notice::Oddity { what }, format!("no-usage:{provider}:{model}:{day}"));
    }

    /// Settles what has not been settled yet, and says what the customer still has to hear.
    pub(super) async fn settle_result(&mut self, result: Result<(), Broken>) -> Option<Refusal> {
        let (ending, refusal): (Ending, Refusal) = match result {
            Ok(()) => return None,
            Err(Broken::Left) => {
                self.settle(Ending::CustomerLeft, None);
                return None;
            }
            Err(Broken::TooExpensive(error)) => {
                // It was settled together with the refused raise. The hold is gone, so this changes nothing.
                drop(self.hold.take());
                let usage = self.eyes.used().map(|used| used.usage).unwrap_or_default();
                self.outcome = Some(Outcome { state: State::Stopped, usage, error_code: Some(error.code) });
                return Some(error.into());
            }
            Err(Broken::Stopped(why)) => {
                // The flag stays up. What is still to be said must not be stopped by it again.
                self.stop = tokio::sync::watch::channel(None).1;
                (Ending::Stopped, self.why_stopped(&why).await.into())
            }
            Err(Broken::TooLong) => {
                let text = "A request may run for 60 minutes. What had arrived until then is charged.";
                (Ending::Stopped, ApiError::new(Code::ProviderTimeout, text).never_again().into())
            }
            Err(Broken::TooSlow) => {
                (Ending::ProviderFailed, ApiError::new(Code::ProviderTimeout, Code::ProviderTimeout.info().says).into())
            }
            Err(Broken::Failed(error)) => (Ending::ProviderFailed, error.into()),
            Err(Broken::Refused { status, body, retry, error }) => {
                (Ending::ProviderFailed, Refusal { error, passed: Some((status, body, retry)) })
            }
        };
        let mut refusal = refusal;
        if self.eyes.seen().delivered() && matches!(ending, Ending::ProviderFailed) && refusal.passed.is_none() {
            refusal.error = in_the_middle(refusal.error, self.eyes.seen().error.is_some());
        }
        self.settle(ending, Some(&refusal));
        Some(refusal)
    }

    /// Finds the reason a customer can understand: a paused key, a stopped model, an account on hold.
    async fn why_stopped(&self, why: &Why) -> ApiError {
        let usual = |code: Code| ApiError::new(code, code.info().says);
        let asked = "This request was stopped. What had arrived until then is charged.";
        match why {
            Why::Shutdown => {
                let text = "The server had to restart before this answer was complete. What had arrived until then is charged.";
                ApiError::new(Code::ServicePaused, text).after(5)
            }
            Why::Signal(Stop::Model(_)) => usual(Code::ModelPaused),
            Why::Signal(Stop::Provider(_) | Stop::CustomerProvider(..)) => usual(Code::ModelUnavailable),
            Why::Signal(Stop::Country(_)) => usual(Code::CountryNotSupported),
            Why::Signal(Stop::All) => usual(Code::ServicePaused),
            Why::Signal(_) => {
                // The key or the account has changed: what it says now is the reason.
                let key = self.caller.key;
                match self.relay.store.read(move |c| ledger::can_start(c, key)).await {
                    Ok(Some(Refused::NotActive(code))) => usual(code),
                    _ => ApiError::new(Code::ServicePaused, asked),
                }
            }
        }
    }

    /// What the settlement has made of it. `None`: the store was closed first.
    async fn settled(&mut self) -> Option<Settled> {
        self.settling.take()?.await
    }

    /// The last event for our own programs: what the request cost, and what is left.
    pub(super) async fn receipt(&mut self) -> Bytes {
        let Some(settled) = self.settled().await else { return Bytes::new() };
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
        let Some(settled) = self.settled().await else { return };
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
        let total = std::time::Duration::from_micros(since(now));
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
