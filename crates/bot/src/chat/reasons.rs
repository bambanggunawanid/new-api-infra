//! Why there is no answer, in words that say what to do. Whether something was paid is never guessed: the server is asked.

use std::time::Duration;

use blance_client::Error;
use blance_client::ask::{Lost, Why};
use blance_common::{Id, Req};
use blance_money::Micros;
use blance_shapes::{BotFacts, Code, ErrorDetail, RequestState, TelegramUser};

use super::Ask;
use crate::words::{self, Lang};

/// Questions for the cost of an answer that broke. The server settles within a second, and within a minute when it still
/// waits for the numbers of the model's maker.
const LOOKS: u32 = 7;
/// Whoever pressed Stop waits for the word. The number of the maker is there within a second or not for a minute.
pub(super) const AFTER_STOP: u32 = 3;
/// The program is about to end.
pub(super) const AT_THE_END: u32 = 2;

impl Ask {
    /// The sentence for a question that was refused or lost.
    pub(super) async fn why(&self, lost: &Lost, has_text: bool) -> String {
        if !lost.may_be_charged() {
            return match &lost.why {
                Why::NotSent(error) | Why::Refused(error) | Why::Broken(error) => {
                    refusal(self.lang, &self.user, &self.chat.home.facts(), error)
                }
                Why::Stopped(refused) => words::refused(self.lang, &refused.code, None),
            };
        }
        let paid = self.paid(lost.request_id(), LOOKS).await;
        if has_text { words::cut_off(self.lang, paid) } else { words::no_answer(self.lang, paid) }
    }

    /// What a request cost, once it is settled. `None`: it is not settled yet, or nobody knows its number.
    pub(super) async fn paid(&self, request: Option<Id<Req>>, looks: u32) -> Option<Micros> {
        let (home, person, request) = (&self.chat.home, self.person, request?);
        for look in 0..looks {
            let wait = home.times.cost.saturating_mul(look).max(home.times.cost / 4);
            tokio::time::sleep(wait.min(Duration::from_secs(20))).await;
            let answer = home.server.ask(|server| async move { server.receipt(person, request).await }).await;
            if let Ok(receipt) = answer
                && receipt.request.state != RequestState::Running
            {
                return Some(receipt.request.cost_idr_micro);
            }
            if home.stop.is_stopping() && look > 0 {
                break;
            }
        }
        None
    }
}

fn refusal(lang: Lang, user: &TelegramUser, facts: &BotFacts, error: &Error) -> String {
    let Some(refused) = error.refused() else {
        return match error {
            // The question with its files is larger than any model takes.
            Error::Wrong(_) => words::too_long(lang),
            _ => words::unreachable(lang, &facts.brand),
        };
    };
    let ErrorDetail { needed_idr_micro, left_idr_micro, .. } = refused.detail;
    let Some(code) = refused.known() else {
        return words::refused(lang, &refused.code, refused.request_id.map(|id| id.to_string()));
    };
    match code {
        Code::BalanceExhausted => words::balance_too_low(lang, left_idr_micro, needed_idr_micro),
        Code::KeyCap => words::cap_reached(lang, user),
        Code::CreditReserved => words::held_by_others(lang),
        Code::RateLimited | Code::TooManyRunning => words::too_many_requests(lang),
        Code::AccountOnHold => words::on_hold(lang, &facts.support_email),
        Code::KeyPaused | Code::KeyBlocked | Code::KeyExpired => words::key_is_off(lang),
        Code::InvalidApiKey | Code::NotFound => words::key_was_deleted(lang),
        Code::CountryNotSupported => words::not_in_your_country(lang),
        Code::ModelNotFound => words::model_is_gone(lang),
        Code::ModelNotAllowed => words::model_not_allowed(lang),
        Code::InputLarger | Code::RequestTooLarge => words::too_long(lang),
        Code::ModelPaused
        | Code::ModelUnavailable
        | Code::ProviderBusy
        | Code::ProviderUnreachable
        | Code::ProviderTimeout => words::model_is_down(lang),
        Code::ServicePaused | Code::Busy | Code::Internal => words::unreachable(lang, &facts.brand),
        other => words::refused(lang, other.as_str(), refused.request_id.map(|id| id.to_string())),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::collections::HashMap;

    use blance_client::Refused;
    use blance_shapes::{CapPeriod, TelegramSettings};

    use super::*;

    pub(in crate::chat) fn user() -> TelegramUser {
        TelegramUser {
            link_id: Id::random(),
            linked: true,
            active: true,
            language: "en".into(),
            time_zone: "Asia/Jakarta".into(),
            model: Some("m-1".into()),
            key_id: None,
            cap_idr_micro: Micros::rupiah(25_000),
            cap_period: CapPeriod::Month,
            spent_idr_micro: Micros::ZERO,
            notices: TelegramSettings::default(),
            blocked: false,
            waiting: Vec::new(),
        }
    }

    fn told(lang: Lang, code: &str, detail: ErrorDetail) -> String {
        let refused = Refused {
            status: 400,
            code: code.to_owned(),
            message: "Add credit to go on.".to_owned(),
            param: None,
            detail,
            retry_after: None,
            should_retry: None,
            request_id: Some("req_0a1B2c3D4e5F6g7H".parse().unwrap()),
        };
        let facts =
            BotFacts { brand: "BlanceAI".into(), support_email: "s@example.com".into(), ops_url: String::new() };
        refusal(lang, &user(), &facts, &Error::Refused(Box::new(refused)))
    }

    #[test]
    fn e39_no_refusal_repeats_the_words_of_the_server_which_may_speak_of_buying_credit() {
        let mut words: HashMap<String, Vec<Code>> = HashMap::new();
        for code in blance_shapes::codes::ALL.iter().copied() {
            let english = told(Lang::En, code.as_str(), ErrorDetail::default());
            let indonesian = told(Lang::Id, code.as_str(), ErrorDetail::default());
            assert_ne!(english, indonesian, "{code:?}");
            for text in [&english, &indonesian] {
                assert!(!text.to_lowercase().contains("credit"), "{code:?}: {text}");
            }
            words.entry(english).or_default().push(code);
        }
        let of = |code: Code| words.iter().find(|(_, codes)| codes.contains(&code)).unwrap().1.clone();
        assert_eq!(of(Code::RateLimited), [Code::RateLimited, Code::TooManyRunning]);
        assert_eq!(of(Code::ProviderBusy).len(), 5);
        assert_eq!(of(Code::ModelNotAllowed), [Code::ModelNotAllowed]);
        assert_eq!(
            told(Lang::En, "of_a_newer_server", ErrorDetail::default()),
            "This message was refused. You were not charged. Code for our support: of_a_newer_server, req_0a1B2c3D4e5F6g7H"
        );
    }

    #[test]
    fn amounts_are_told_when_the_server_names_them() {
        let detail = ErrorDetail {
            needed_idr_micro: Some(Micros::rupiah(1_900)),
            left_idr_micro: Some(Micros::rupiah(1_200)),
            ..ErrorDetail::default()
        };
        assert_eq!(
            told(Lang::En, "credit_balance_exhausted", detail),
            "Your balance is Rp 1.200. This answer could cost up to Rp 1.900, so it was not started."
        );
        assert_eq!(
            told(Lang::Id, "api_key_spend_limit_exceeded", ErrorDetail::default()),
            "Bot ini sudah mencapai batas Rp 25.000 untuk bulan ini. Batasnya bisa diubah di situs web kami, di halaman Keys."
        );
        let facts = BotFacts::default();
        let own = |error: Error| refusal(Lang::En, &user(), &facts, &error);
        assert!(own(Error::Wrong("x".into())).starts_with("This is too long for the model."));
        assert!(own(Error::Unreachable("x".into())).starts_with("Our service is not reachable"));
    }
}
