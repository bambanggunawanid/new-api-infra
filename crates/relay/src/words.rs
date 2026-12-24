//! What core tells a customer when it refuses a request: one or two plain sentences with amounts in rupiah.

use blance_common::Ms;
use blance_money::{Micros, text};
use blance_shapes::Code;
use blance_store::ledger::{Refusal, Short};
use blance_wire::error::{Amounts, ApiError};

/// An answer that core gives itself, with the numbers for the list of refused requests.
#[derive(Clone, Debug)]
pub(crate) struct Deny {
    pub error: ApiError,
    /// What the request could have cost, and what was left.
    pub needed: Option<Micros>,
    pub left: Option<Micros>,
}

impl From<ApiError> for Deny {
    fn from(error: ApiError) -> Self {
        Self { error, needed: None, left: None }
    }
}

/// An error with the usual sentence of its code.
pub(crate) fn usual(code: Code) -> ApiError {
    ApiError::new(code, code.info().says)
}

impl Deny {
    /// The usual sentence of a code.
    pub fn plain(code: Code) -> Self {
        usual(code).into()
    }

    pub fn with(code: Code, sentence: impl Into<String>) -> Self {
        ApiError::new(code, sentence).into()
    }

    #[must_use]
    pub fn after(mut self, seconds: u64) -> Self {
        self.error = self.error.after(seconds);
        self
    }

    /// Our own trouble, for example with the database. What it was stands in the log.
    pub fn internal(error: &dyn std::fmt::Display) -> Self {
        tracing::error!(%error, "a request could not be answered");
        Self::plain(Code::Internal)
    }
}

/// How long to wait while other requests hold the credit. The SDKs count their own attempts; whoever sends no number,
/// Codex for example, gives up after six and must not do that within seconds.
fn wait_for_credit(attempt: Option<u32>) -> u64 {
    match attempt {
        None => 10,
        Some(0) => 2,
        Some(1) => 15,
        Some(_) => 45,
    }
}

/// Puts a refusal of the ledger into words. `may_see_balance`: the key belongs to one of our own programs; holders of
/// other keys never learn the balance (35-security.md 5). `attempt` is the number the SDK sends along.
pub(crate) fn refused(refusal: &Refusal, may_see_balance: bool, attempt: Option<u32>, now: Ms) -> Deny {
    match refusal {
        Refusal::NotActive(code) => Deny::plain(*code),
        Refusal::GiftOnly => {
            Deny::with(Code::ModelNotAllowed, "The welcome credit does not pay for this model. Add credit to use it.")
        }
        Refusal::Switched(switch) => {
            let code = switch.target.code();
            let sentence = switch.public_text.as_deref().unwrap_or(code.info().says);
            let deny = Deny::with(code, sentence);
            match switch.until {
                Some(until) => deny.after(until.since(now).as_millis().div_ceil(1_000).try_into().unwrap_or(u64::MAX)),
                None => deny,
            }
        }
        Refusal::Short(short) => {
            let mut deny = match short.code {
                Code::CreditReserved => {
                    let mut deny = Deny::plain(short.code).after(wait_for_credit(attempt));
                    deny.error.retry = Some(true);
                    deny
                }
                _ => Deny::with(short.code, too_little(short, may_see_balance)),
            };
            (deny.needed, deny.left) = (Some(short.most), Some(short.left));
            // As in the sentence: before the body was read nothing is known about the request.
            deny.error.amounts = Some(Box::new(Amounts {
                needed: (short.most > Micros::rupiah(1)).then(|| short.most.get()),
                left: (short.code == Code::KeyCap || may_see_balance).then(|| short.left.get()),
                fits: (short.fits > 0).then_some(short.fits),
            }));
            deny
        }
    }
}

fn too_little(short: &Short, may_see_balance: bool) -> String {
    let is_key = short.code == Code::KeyCap;
    let left = text::rupiah(short.left);
    let what_is_left = if is_key {
        Some(format!("this key has {left} left"))
    } else {
        may_see_balance.then(|| format!("this account has {left} left"))
    };
    let repair = if is_key { "Raise the cap" } else { "Add credit" };
    if let Some(cut) = short.cut_at {
        let why = what_is_left.unwrap_or_else(|| "this account has little credit left".to_owned());
        let repair = if is_key { "Raise the cap or add credit" } else { "Add credit" };
        return format!("Your last answer was cut at {} tokens, because {why}. {repair} to go on.", text::count(cut));
    }
    // Before the body was read nothing is known about the request.
    let most = (short.most > Micros::rupiah(1)).then(|| text::rupiah(short.most));
    let Some(why) = what_is_left else {
        let cost = most.map(|most| format!(" It could cost up to {most}.")).unwrap_or_default();
        return format!("This account does not have enough credit for this request.{cost}");
    };
    let mut sentence = format!("{}{}", why[..1].to_uppercase(), &why[1..]);
    if let Some(most) = most {
        sentence.push_str(&format!(", and this request could cost up to {most}"));
    }
    sentence.push_str(". ");
    sentence.push_str(repair);
    if short.fits > 0 {
        sentence.push_str(&format!(", or ask for at most {} output tokens", text::count(short.fits)));
    } else if short.most > Micros::rupiah(1) {
        sentence.push_str(", or send less input");
    }
    sentence.push('.');
    sentence
}

/// A name that is not in the catalogue, or not for this key.
pub(crate) fn unknown_model(name: &str) -> Deny {
    let shown: String = name.chars().filter(|c| !c.is_control()).take(100).collect();
    let sentence = format!("The model '{shown}' does not exist here. The list of models has the right names.");
    ApiError::new(Code::ModelNotFound, sentence).at("model").into()
}

pub(crate) fn too_many_requests(per_minute: u32, wait: u64) -> Deny {
    let sentence =
        format!("This account may send {} requests a minute. Try again in {wait} s.", text::count(per_minute.into()));
    Deny::with(Code::RateLimited, sentence).after(wait)
}

pub(crate) fn too_many_counts(per_minute: u32, wait: u64) -> Deny {
    let sentence = format!(
        "This account may count tokens {} times a minute. Try again in {wait} s.",
        text::count(per_minute.into())
    );
    Deny::with(Code::RateLimited, sentence).after(wait)
}

pub(crate) fn too_many_tokens(wait: u64) -> Deny {
    let sentence = format!("This account has used its share of tokens for this minute. Try again in {wait} s.");
    Deny::with(Code::RateLimited, sentence).after(wait)
}

pub(crate) fn too_much_counting(wait: u64) -> Deny {
    let sentence =
        format!("This account has used its share of the token counter for this minute. Try again in {wait} s.");
    Deny::with(Code::RateLimited, sentence).after(wait)
}

pub(crate) fn too_many_running(most: u32) -> Deny {
    let sentence = format!(
        "This account runs {} requests at once already. Wait until some of them are done.",
        text::count(most.into())
    );
    Deny::with(Code::TooManyRunning, sentence).after(5)
}

pub(crate) fn too_many_wrong_keys(wait: u64) -> Deny {
    let sentence = format!("Too many wrong API keys came from this address. Try again in {wait} s.");
    Deny::with(Code::RateLimited, sentence).after(wait)
}

#[cfg(test)]
mod tests {
    use blance_store::switches::{Switch, Target};

    use super::*;

    const NOW: Ms = Ms::new(1_798_009_200_000);

    fn short(code: Code, fits: u64, cut_at: Option<u64>) -> Refusal {
        let (left, least, most) = (Micros::rupiah(4_240), Micros::rupiah(5_000), Micros::rupiah(12_776));
        Refusal::Short(Short { code, left, least, most, fits, cut_at })
    }

    fn says(refusal: &Refusal, sees: bool) -> String {
        refused(refusal, sees, None, NOW).error.message
    }

    #[test]
    fn money_3_2_a_refusal_says_what_is_left_what_it_could_cost_and_what_would_fit() {
        assert_eq!(
            says(&short(Code::KeyCap, 4_095, None), false),
            "This key has Rp 4.240 left, and this request could cost up to Rp 12.776. Raise the cap, or ask for at most \
             4.095 output tokens."
        );
        assert_eq!(
            says(&short(Code::KeyCap, 0, None), false),
            "This key has Rp 4.240 left, and this request could cost up to Rp 12.776. Raise the cap, or send less input."
        );
        let deny = refused(&short(Code::KeyCap, 0, None), false, None, NOW);
        assert_eq!((deny.needed, deny.left), (Some(Micros::rupiah(12_776)), Some(Micros::rupiah(4_240))));
    }

    #[test]
    fn security_5_the_holder_of_a_normal_key_never_reads_the_balance() {
        let wanted = "This account does not have enough credit for this request. It could cost up to Rp 12.776.";
        assert_eq!(says(&short(Code::BalanceExhausted, 4_095, None), false), wanted);
        assert_eq!(
            says(&short(Code::BalanceExhausted, 4_095, None), true),
            "This account has Rp 4.240 left, and this request could cost up to Rp 12.776. Add credit, or ask for at most \
             4.095 output tokens."
        );
        // The same goes for the numbers that programs read.
        let numbers = |sees| refused(&short(Code::BalanceExhausted, 4_095, None), sees, None, NOW).error;
        let details = |error: &ApiError| {
            let body = error.body(blance_wire::Dialect::Messages, "req_1");
            serde_json::from_str::<serde_json::Value>(&body).unwrap()["error"]["details"].clone()
        };
        let hidden = details(&numbers(false));
        assert_eq!((hidden["needed_idr_micro"].as_i64(), hidden.get("left_idr_micro")), (Some(12_776_000_000), None));
        assert_eq!(details(&numbers(true))["left_idr_micro"], 4_240_000_000_i64);
        assert_eq!(details(&numbers(true))["fitting_max_tokens"], 4_095);
        let cut = says(&short(Code::BalanceExhausted, 10, Some(9_100)), false);
        assert!(!cut.contains("4.240") && cut.contains("9.100"), "{cut}");
    }

    #[test]
    fn money_3_2_after_a_cut_answer_the_sentence_names_the_cut() {
        assert_eq!(
            says(&short(Code::KeyCap, 10, Some(9_100)), false),
            "Your last answer was cut at 9.100 tokens, because this key has Rp 4.240 left. Raise the cap or add credit to \
             go on."
        );
    }

    #[test]
    fn money_3_2_the_wait_for_held_credit_follows_the_counter_of_the_sdk() {
        for (attempt, wait) in [(None, 10), (Some(0), 2), (Some(1), 15), (Some(2), 45), (Some(9), 45)] {
            let deny = refused(&short(Code::CreditReserved, 0, None), false, attempt, NOW);
            assert_eq!((deny.error.after, deny.error.retry), (Some(wait), Some(true)));
        }
    }

    #[test]
    fn a_switch_speaks_with_the_words_of_the_operator() {
        let mut switch = Switch {
            target: Target::All,
            reason: "secret reason".to_owned(),
            public_text: Some("Back at 15:00.".to_owned()),
            stop_running: false,
            until: Some(Ms::new(NOW.get() + 30_500)),
            set_by: "ayu".to_owned(),
            set_at: NOW,
        };
        let deny = refused(&Refusal::Switched(switch.clone()), false, None, NOW);
        assert_eq!((deny.error.message.as_str(), deny.error.after), ("Back at 15:00.", Some(31)));
        (switch.public_text, switch.until) = (None, None);
        let deny = refused(&Refusal::Switched(switch), false, None, NOW);
        assert_eq!((deny.error.message.as_str(), deny.error.after), (Code::ServicePaused.info().says, None));
    }
}
