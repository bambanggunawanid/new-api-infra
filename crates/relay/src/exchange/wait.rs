//! Waiting for a provider or a customer, while the customer may leave (PAR-275), somebody may stop the request, and time
//! passes.
//!
//! When nobody takes the answer any more, the customer hears that at once. The provider may be kept a little longer: what
//! it has done so far is on its bill, and the charge follows its own numbers wherever they can be had (10-money.md 3.3).
//! Leaving, stopping and running for too long are the same here, so none of them is a way to pay less.

use std::pin::Pin;
use std::time::Duration;

use blance_shapes::Code;
use blance_store::ledger::{self, Refusal as Refused};
use blance_store::signals::Stop;
use blance_wire::ending::Ending;
use blance_wire::error::ApiError;
use tokio::sync::watch;
use tokio::time::Instant;

use super::customer::SIGN_OF_LIFE;
use super::outlet::Outlet;
use super::{Broken, Exchange};
use crate::running::{Why, stopped};
use crate::words::usual;

/// How long the numbers are waited for when not even the size of the input is known.
const READ_ON: Duration = Duration::from_secs(60);
/// When the input is known, the final numbers may still be on their way: makers send them right behind the last word.
/// Whoever leaves at the last word would else pay by our estimate and not what the answer has cost.
const LAST_NUMBERS: Duration = Duration::from_millis(500);
/// The same as [`READ_ON`] when the server ends, which gives everything 20 seconds ([`crate::Relay::drain`]).
const LAST_CALL: Duration = Duration::from_secs(15);

/// Nobody takes the answer any more.
#[derive(Clone, Copy, Debug)]
pub(super) struct Over {
    /// `CustomerLeft` or `Stopped`.
    ending: Ending,
    since: Instant,
    /// Nobody waits longer than this.
    until: Instant,
}

impl Exchange {
    /// Waits for something that still matters when nobody takes the answer any more. The work stays where it is: moving it
    /// in would keep room for it twice.
    pub(super) async fn wait<F: Future>(&mut self, until: Instant, mut work: Pin<&mut F>) -> Result<F::Output, Broken> {
        loop {
            if let Some(value) = self.wait_a_little(until, work.as_mut()).await? {
                return Ok(value);
            }
        }
    }

    /// The same, but it also returns when something else has happened. `None`: look whether the work still matters.
    pub(super) async fn wait_a_little<F: Future>(
        &mut self,
        until: Instant,
        mut work: Pin<&mut F>,
    ) -> Result<Option<F::Output>, Broken> {
        if self.outlet.is_gone() && self.over.is_none() {
            self.has_left();
        }
        if self.enough_at().is_some_and(|at| self.relay.timer.now() >= at) {
            return Err(Broken::Over);
        }
        self.alarm.not_after(self.next_alarm(until));
        // Once it is settled, only the last bytes are still on their way to the customer: nobody can stop that.
        let (is_over, is_settled) = (self.over.is_some(), self.hold.is_none());
        tokio::select! {
            biased;
            why = stopped(&mut self.stop, is_over), if !is_settled => self.end_because(why).await,
            value = &mut work => return Ok(Some(value)),
            () = self.outlet.left() => {
                self.outlet = Outlet::Gone;
                self.has_left();
            }
            () = &mut self.alarm => {
                let now = self.relay.timer.now();
                if now >= self.end && !is_over && !is_settled {
                    self.end_because(Why::TooLong).await;
                } else if now >= until {
                    // A provider that has fallen silent says no numbers either.
                    return Err(if is_over { Broken::Over } else { Broken::TooSlow });
                }
                self.sign_of_life(now);
                let next = self.next_alarm(until);
                self.alarm.set(next);
            }
        }
        Ok(None)
    }

    /// The next moment at which something has to be done if nothing happens.
    fn next_alarm(&self, until: Instant) -> Instant {
        let sign = match &self.outlet {
            Outlet::Waiting(_) => self.begin_at,
            Outlet::Open(_) => self.last_out + SIGN_OF_LIFE,
            Outlet::Gone | Outlet::Done => until,
        };
        until.min(sign).min(self.enough_at().unwrap_or(self.end))
    }

    /// When nothing more has to be waited for. `None`: somebody takes the answer.
    fn enough_at(&self) -> Option<Instant> {
        let over = self.over?;
        Some(if !self.is_sent() {
            over.since
        } else if self.eyes.seen().input_reported() {
            over.until.min(over.since + LAST_NUMBERS)
        } else {
            over.until
        })
    }

    /// How the request has ended once the provider's answer is complete.
    pub(super) fn ending(&self) -> Ending {
        match self.over {
            Some(over) => over.ending,
            None if self.outlet.is_gone() => Ending::CustomerLeft,
            None => Ending::Complete,
        }
    }

    fn has_left(&mut self) {
        let since = self.relay.timer.now();
        self.over = Some(Over { ending: Ending::CustomerLeft, since, until: since + READ_ON });
    }

    /// Ends the request and tells the customer why.
    async fn end_because(&mut self, why: Why) {
        let is_shutdown = why == Why::Shutdown;
        if is_shutdown {
            // This was the last word that can come.
            self.stop = watch::channel(None).1;
        }
        let since = self.relay.timer.now();
        let until = since + if is_shutdown { LAST_CALL } else { READ_ON };
        if let Some(over) = &mut self.over {
            over.until = over.until.min(until);
            return;
        }
        let error = self.why_stopped(&why).await;
        self.over = Some(Over { ending: Ending::Stopped, since, until });
        self.tell(error.into());
    }

    /// Finds the reason a customer can understand: a paused key, a stopped model, an account on hold.
    async fn why_stopped(&self, why: &Why) -> ApiError {
        match why {
            Why::Shutdown => {
                let text = "The server had to restart before this answer was complete. What had arrived until then is charged.";
                ApiError::new(Code::ServicePaused, text).after(5)
            }
            Why::TooLong => {
                let text = "A request may run for 60 minutes. What had arrived until then is charged.";
                ApiError::new(Code::ProviderTimeout, text).never_again()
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
                    _ => {
                        let text = "This request was stopped. What had arrived until then is charged.";
                        ApiError::new(Code::ServicePaused, text)
                    }
                }
            }
        }
    }
}
