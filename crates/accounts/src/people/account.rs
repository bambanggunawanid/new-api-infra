//! The page "Account" (PAR-104, PAR-105): what is stored, how it is shown, which notices come, and where the account is signed in.

use std::collections::BTreeMap;

use blance_common::{Country, Ms, Secret, Zone};
use blance_money::Micros;
use blance_shapes::{NoticeKind, Sender};
use blance_store::names::{AccountKind, SignInMethod, Subject};
use blance_store::{StoreError, ledger};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::events::{self, kind};
use super::factor;
use super::password::email_of;
use super::session::{self, EndReason};
use super::sign_up::SignUpError;
use super::waiting::Answers;
use super::{browser, rules};
use crate::house::programs;
use crate::{Accounts, Customer, Language, Theme, Visit};

/// Everything the page shows.
#[derive(Clone, Debug)]
pub struct AccountPage {
    pub username: String,
    pub display_name: String,
    /// `None`: an imported customer who has not given one yet.
    pub email: Option<Secret<String>>,
    pub zone: Zone,
    pub language: Language,
    pub theme: Theme,
    pub country: Option<Country>,
    pub account_kind: Option<AccountKind>,
    pub created_at: Ms,
    pub password_changed_at: Option<Ms>,
    pub terms_version: Option<String>,
    pub terms_at: Option<Ms>,
    pub privacy_version: Option<String>,
    pub has_codes: bool,
    pub recovery_codes_left: u32,
    /// Support was asked to turn two-factor sign-in off, and will do it then.
    pub codes_end_at: Option<Ms>,
    pub sessions: u32,
    pub notices: Notices,
    /// Below this balance the customer is told. 0: never.
    pub low_below: Micros,
    /// Country, kind and terms are known. Not so for a customer who was imported or made by an operator: ask once, with
    /// [`Accounts::answer_questions`]. Models with a list of countries wait for it.
    pub is_complete: bool,
}

/// What a sign-up asks and an import cannot know.
#[derive(Clone, Debug, Default)]
pub struct Questions {
    /// Two letters from [`COUNTRIES`](crate::countries::COUNTRIES).
    pub country: String,
    /// `person` or `company`
    pub account_kind: String,
    /// `yes` or `no`
    pub restricted_owner: String,
    pub accepts: bool,
}

/// Why a setting was not saved.
#[derive(Debug, thiserror::Error)]
pub enum ProfileError {
    #[error("Use at most 60 characters.")]
    DisplayName,
    #[error("Choose a time zone from the list.")]
    Zone,
    #[error("Write an amount from Rp 0 to Rp 1.000.000.000.")]
    Level,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

/// How the account is shown.
#[derive(Clone, Debug)]
pub struct Profile {
    pub display_name: String,
    /// A name from [`Zone::choices`].
    pub zone: String,
    pub language: Language,
    pub theme: Theme,
}

/// Where a notice goes that the customer may switch off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ways {
    pub mail: bool,
    pub telegram: bool,
}

impl Default for Ways {
    fn default() -> Self {
        Self { mail: true, telegram: true }
    }
}

/// The choices of a customer, one for every notice that can be switched off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notices(pub Vec<(NoticeKind, Ways)>);

impl Notices {
    /// The notices that can be chosen, in the order of the page.
    pub fn choices() -> impl Iterator<Item = NoticeKind> {
        NoticeKind::ALL.iter().copied().filter(|kind| kind.sender() == Sender::CustomerChoice)
    }

    fn read(text: &str) -> Self {
        let chosen: BTreeMap<String, Ways> = serde_json::from_str(text).unwrap_or_default();
        Self(Self::choices().map(|kind| (kind, chosen.get(kind.as_str()).copied().unwrap_or_default())).collect())
    }

    /// Unknown kinds and those that are always sent are left out.
    fn write(&self) -> String {
        let can_choose = |kind: &NoticeKind| kind.sender() == Sender::CustomerChoice;
        let chosen: BTreeMap<&str, Ways> =
            self.0.iter().filter(|(kind, _)| can_choose(kind)).map(|(kind, ways)| (kind.as_str(), *ways)).collect();
        serde_json::to_string(&chosen).unwrap_or_else(|_| "{}".to_owned())
    }
}

/// A browser in which the account is signed in.
#[derive(Clone, Debug)]
pub struct SessionView {
    pub id: String,
    /// `Firefox on Windows`
    pub browser: String,
    pub country: Option<Country>,
    pub ip: Option<String>,
    pub since: Ms,
    /// Exact to a minute.
    pub last_seen_at: Ms,
    pub method: SignInMethod,
    pub is_this: bool,
}

impl Accounts {
    /// Everything about an account for its page.
    pub async fn account(&self, customer: &Customer) -> Result<AccountPage, StoreError> {
        let customer = customer.clone();
        self.store
            .read(move |c| {
                let user = customer.user;
                let (email, wallet) = (email_of(c, user)?, ledger::wallet(c, user)?);
                let codes_end_at = {
                    let sql = "SELECT max(reset_after) FROM totp WHERE subject = 'user' AND subject_id = ?1";
                    c.prepare_cached(sql)?.query_row([user], |r| r.get(0))?
                };
                let page = c
                    .prepare_cached(
                        "SELECT username, display_name, country, account_kind, created_at, password_changed_at,
                                terms_version, terms_at, privacy_version, notices,
                                country IS NOT NULL AND account_kind IS NOT NULL AND restricted_owner IS NOT NULL
                                AND terms_version IS NOT NULL,
                                (SELECT count(*) FROM sessions WHERE user_id = users.id AND ended_at IS NULL
                                 AND expires_at > ?2 AND last_seen_at > ?3)
                         FROM users WHERE id = ?1",
                    )?
                    .query_row((user, c.now(), c.now().minus(session::IDLE)), |r| {
                        Ok(AccountPage {
                            username: r.get(0)?,
                            display_name: r.get(1)?,
                            country: r.get(2)?,
                            account_kind: r.get(3)?,
                            created_at: r.get(4)?,
                            password_changed_at: r.get(5)?,
                            terms_version: r.get(6)?,
                            terms_at: r.get(7)?,
                            privacy_version: r.get(8)?,
                            notices: Notices::read(&r.get::<_, String>(9)?),
                            is_complete: r.get(10)?,
                            sessions: r.get(11)?,
                            email,
                            zone: customer.zone,
                            language: customer.language,
                            theme: customer.theme,
                            has_codes: false,
                            recovery_codes_left: 0,
                            codes_end_at,
                            low_below: wallet.low_below,
                        })
                    })?;
                Ok(AccountPage {
                    has_codes: factor::is_on(c, Subject::User, user.0)?,
                    recovery_codes_left: factor::recovery_codes_left(c, Subject::User, user.0)?,
                    ..page
                })
            })
            .await
    }

    /// Keeps the answers of a customer who never saw the sign-up page. What is known already does not change: another
    /// country is a matter for support.
    pub async fn answer_questions(&self, customer: &Customer, form: &Questions) -> Result<(), SignUpError> {
        let mut wrong = Vec::new();
        let answers =
            Answers::read(&form.country, &form.account_kind, &form.restricted_owner, form.accepts, &mut wrong);
        let Some(answers) = answers.filter(|_| wrong.is_empty()) else { return Err(SignUpError::Fields(wrong)) };
        let user = customer.user;
        self.store
            .write(move |tx| {
                let settings = tx.settings();
                tx.prepare_cached(
                    "UPDATE users SET country = coalesce(country, ?2), account_kind = coalesce(account_kind, ?3),
                            restricted_owner = coalesce(restricted_owner, ?4), terms_version = coalesce(terms_version, ?5),
                            terms_at = coalesce(terms_at, ?6), privacy_version = coalesce(privacy_version, ?7) WHERE id = ?1",
                )?
                .execute((
                    user,
                    answers.country,
                    answers.account_kind,
                    answers.restricted_owner,
                    &settings.terms.version,
                    tx.now(),
                    &settings.privacy.version,
                ))?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }

    /// Saves name, zone, language and look.
    pub async fn save_profile(&self, customer: &Customer, profile: &Profile) -> Result<(), ProfileError> {
        let name = rules::display_name(&profile.display_name).ok_or(ProfileError::DisplayName)?;
        let zone = Zone::parse(&profile.zone).map_err(|_| ProfileError::Zone)?;
        let (user, language, theme) = (customer.user, profile.language.as_str(), profile.theme.as_str());
        self.store
            .write(move |tx| {
                let sql = "UPDATE users SET display_name = ?2, time_zone = ?3, language = ?4, theme = ?5 WHERE id = ?1";
                tx.prepare_cached(sql)?.execute((user, name, zone.name(), language, theme))?;
                Ok::<_, StoreError>(())
            })
            .await?;
        Ok(())
    }

    /// Saves only the look: the switch in the footer.
    pub async fn save_theme(&self, customer: &Customer, theme: Theme) -> Result<(), StoreError> {
        let user = customer.user;
        self.store
            .write(move |tx| {
                tx.prepare_cached("UPDATE users SET theme = ?2 WHERE id = ?1")?.execute((user, theme.as_str()))?;
                Ok(())
            })
            .await
    }

    /// Saves which notices come on which way, and the balance below which the customer is told.
    pub async fn save_notices(
        &self,
        customer: &Customer,
        notices: &Notices,
        low_below: Micros,
    ) -> Result<(), ProfileError> {
        if low_below.is_negative() || low_below > blance_money::MAX_AMOUNT {
            return Err(ProfileError::Level);
        }
        let (user, notices) = (customer.user, notices.write());
        self.store
            .write(move |tx| {
                tx.prepare_cached("UPDATE users SET notices = ?2 WHERE id = ?1")?.execute((user, notices))?;
                ledger::set_low_level(tx, user, low_below)
            })
            .await?;
        Ok(())
    }

    /// The browsers in which the account is signed in, the newest first.
    pub async fn sessions(&self, visit: &Visit) -> Result<Vec<SessionView>, StoreError> {
        let (user, own) = (visit.customer.user, visit.session.0.clone());
        self.store
            .read(move |c| {
                let mut statement = c.prepare_cached(
                    "SELECT id, user_agent, country, ip, created_at, last_seen_at, method FROM sessions
                     WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2 AND last_seen_at > ?3
                     ORDER BY id = ?4 DESC, last_seen_at DESC LIMIT 50",
                )?;
                let rows = statement.query_map((user, c.now(), c.now().minus(session::IDLE), &own), |r| {
                    let id: String = r.get(0)?;
                    Ok(SessionView {
                        is_this: id == own,
                        id,
                        browser: browser::name(&r.get::<_, Option<String>>(1)?.unwrap_or_default()),
                        country: r.get(2)?,
                        ip: r.get(3)?,
                        since: r.get(4)?,
                        last_seen_at: r.get(5)?,
                        method: r.get(6)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Signs one other browser out. `false`: it was signed out already. A session of somebody else is not found.
    pub async fn end_session(&self, visit: &Visit, id: &str) -> Result<bool, StoreError> {
        let (user, id) = (visit.customer.user, id.to_owned());
        self.store
            .write(move |tx| {
                let sql = "SELECT EXISTS (SELECT 1 FROM sessions WHERE id = ?1 AND user_id = ?2)";
                let is_own: bool = tx.prepare_cached(sql)?.query_row((&id, user), |r| r.get(0))?;
                if is_own {
                    session::end(tx, &id, EndReason::SignedOut)
                } else {
                    Err(StoreError::NotFound("the session"))
                }
            })
            .await
    }

    /// Signs all other browsers out, and with `also_programs` the command line, the desktop app and personal tokens.
    /// Returns how many sessions ended.
    pub async fn end_other_sessions(&self, visit: &Visit, also_programs: bool) -> Result<u32, StoreError> {
        let visit = visit.clone();
        self.store
            .write(move |tx| {
                let user = visit.customer.user;
                let ended = session::end_all(tx, user, Some(&visit.session), EndReason::SignedOut)?;
                if also_programs {
                    programs::end_all(tx, user, "signed out everywhere")?;
                }
                events::event(tx, user, kind::SESSIONS_ENDED, Some(&visit.network), &json!({ "ended": ended }))?;
                Ok(ended)
            })
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_are_kept_as_the_outbox_reads_them() {
        let mut notices = Notices::read("{}");
        assert_eq!(notices.0.len(), 4);
        assert!(notices.0.iter().all(|(_, ways)| ways.mail && ways.telegram), "what was never chosen is on");
        notices.0[0].1 = Ways { mail: false, telegram: true };
        notices.0.push((NoticeKind::PasswordChanged, Ways { mail: false, telegram: false }));
        let text = notices.write();
        assert!(text.contains(r#""low_balance":{"mail":false,"telegram":true}"#), "{text}");
        assert!(!text.contains("password_changed"), "a warning cannot be switched off");
        assert!(!Notices::read(&text).0[0].1.mail);
        assert_eq!(Notices::read("broken"), Notices::read("{}"));
    }
}
