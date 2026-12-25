//! A sign-up on its way: the checked form, and the row that waits for its code.

use blance_common::{Country, Ms, Secret};
use blance_shapes::{Notice, Private};
use blance_store::names::AccountKind;
use blance_store::outbox::{self, To};
use blance_store::settings::{Disposable, Settings};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose, same};
use data_encoding::HEXLOWER;

use super::hashing::Typed;
use super::lookup::For;
use super::mail_code;
use super::newcomer::{is_barred, is_disposable, is_email_taken};
use super::rules::{self, PASSWORD_LEAST};
use super::sign_up::{ROW, SignUp, SignUpField};
use crate::countries;

/// A form without mistakes.
pub(super) struct Wish {
    pub username: String,
    pub email: String,
    pub answers: Answers,
    pub terms: String,
    pub privacy: String,
}

/// The answers that the rules of model makers need.
pub(super) struct Answers {
    pub country: Country,
    pub account_kind: AccountKind,
    pub restricted_owner: bool,
}

impl Answers {
    /// Adds everything that is missing to `wrong`.
    pub(super) fn read(
        country: &str,
        account_kind: &str,
        restricted_owner: &str,
        accepts: bool,
        wrong: &mut Vec<(SignUpField, String)>,
    ) -> Option<Self> {
        let mut note = |field, text: &str| wrong.push((field, text.to_owned()));
        let country = countries::choice(country);
        if country.is_none() {
            note(SignUpField::Country, "Choose your country.");
        }
        let account_kind = AccountKind::parse(account_kind);
        if account_kind.is_none() {
            note(SignUpField::AccountKind, "Choose person or company.");
        }
        let restricted_owner = match restricted_owner {
            "yes" => Some(true),
            "no" => Some(false),
            _ => None,
        };
        if restricted_owner.is_none() {
            note(SignUpField::RestrictedOwner, "Answer this question.");
        }
        if !accepts {
            note(SignUpField::Accepts, "Accept the terms to continue.");
        }
        Some(Self { country: country?, account_kind: account_kind?, restricted_owner: restricted_owner? })
    }
}

impl Wish {
    pub fn read(form: &SignUp, settings: &Settings) -> Result<Self, Vec<(SignUpField, String)>> {
        let mut wrong = Vec::new();
        let mut note = |field, text: &str| wrong.push((field, text.to_owned()));
        let username = rules::username(&form.username, &settings.brand.name);
        if let Err(problem) = username {
            note(SignUpField::Username, &problem.to_string());
        }
        let email = rules::email(&form.email);
        match &email {
            None => note(SignUpField::Email, "Enter a full e-mail address, such as name@example.com."),
            Some(email) if settings.signup.disposable == Disposable::Refuse && is_disposable(email) => {
                note(SignUpField::Email, "Use an address you will still have next month.");
            }
            Some(_) => {}
        }
        let typed = Typed::new(form.password.expose());
        let (name, address) = (form.username.trim(), email.as_deref().unwrap_or_default());
        if let Err(problem) = rules::password(&typed, PASSWORD_LEAST, name, address, &settings.brand.name) {
            note(SignUpField::Password, &problem.to_string());
        }
        let answers =
            Answers::read(&form.country, &form.account_kind, &form.restricted_owner, form.accepts, &mut wrong);
        match (username, email, answers) {
            (Ok(username), Some(email), Some(answers)) if wrong.is_empty() => Ok(Self {
                username,
                email,
                answers,
                terms: settings.terms.version.clone(),
                privacy: settings.privacy.version.clone(),
            }),
            _ => Err(wrong),
        }
    }

    /// Writes the row and queues the mail: the same work for every address.
    pub fn keep(&self, tx: &Tx, secret: &Secret<String>, hash: &Secret<String>, ip: &str) -> Result<(), StoreError> {
        // A hash of the browser's secret: whoever reads the database cannot finish a sign-up with it.
        let id = HEXLOWER.encode(&For::SignUp.hash(tx, secret));
        let code = mail_code::new();
        let email = self.email.as_bytes();
        tx.prepare_cached(
            "INSERT INTO signups (id, username, email_enc, email_key, password_enc, country, account_kind,
                                  restricted_owner, terms_version, privacy_version, email_taken, code_hash, code_sent_at,
                                  ip, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?13, ?15)",
        )?
        .execute(rusqlite::params![
            id,
            self.username,
            tx.seal(Purpose::Customer, &places::signup_email(&id), email)?,
            tx.vault().mac(Domain::Email, email),
            tx.seal(Purpose::Customer, &places::signup_password(&id), hash.expose().as_bytes())?,
            self.answers.country,
            self.answers.account_kind,
            self.answers.restricted_owner,
            self.terms,
            self.privacy,
            is_email_taken(tx, &self.email)?,
            code_hash(tx, &id, &code),
            tx.now(),
            ip,
            tx.now().plus(ROW),
        ])?;
        let row = Row::by_id(tx, &id)?.ok_or(StoreError::NotFound("the sign-up"))?;
        row.send(tx, &code)
    }
}

/// A sign-up that waits for its code.
pub(super) struct Row {
    pub id: String,
    pub username: String,
    pub email: Secret<String>,
    pub password: Secret<String>,
    pub country: String,
    pub account_kind: AccountKind,
    pub restricted_owner: bool,
    pub terms: String,
    pub privacy: String,
    pub is_taken: bool,
    pub code_hash: Vec<u8>,
    pub code_sent_at: Ms,
    pub tries: u32,
    pub sends: u32,
    pub expires_at: Ms,
}

impl Row {
    /// The sign-up of a browser, while it is still valid.
    pub fn find(c: &Conn, secret: &Secret<String>) -> Result<Option<Self>, StoreError> {
        For::SignUp.find(c, secret, |hash| Self::by_id(c, &HEXLOWER.encode(&hash)))
    }

    pub fn by_id(c: &Conn, id: &str) -> Result<Option<Self>, StoreError> {
        let mut statement = c.prepare_cached(
            "SELECT email_enc, password_enc, username, country, account_kind, restricted_owner, terms_version,
                    privacy_version, email_taken, code_hash, code_sent_at, tries, sends, expires_at
             FROM signups WHERE id = ?1 AND expires_at > ?2",
        )?;
        let mut rows = statement.query((id, c.now()))?;
        let Some(r) = rows.next()? else { return Ok(None) };
        let open = |place: &str, column: usize| {
            let sealed: Vec<u8> = r.get(column)?;
            c.open_sealed_text(Purpose::Customer, place, &sealed)
        };
        Ok(Some(Self {
            id: id.to_owned(),
            email: open(&places::signup_email(id), 0)?,
            password: open(&places::signup_password(id), 1)?,
            username: r.get(2)?,
            country: r.get(3)?,
            account_kind: r.get(4)?,
            restricted_owner: r.get(5)?,
            terms: r.get(6)?,
            privacy: r.get(7)?,
            is_taken: r.get(8)?,
            code_hash: r.get(9)?,
            code_sent_at: r.get(10)?,
            tries: r.get(11)?,
            sends: r.get(12)?,
            expires_at: r.get(13)?,
        }))
    }

    pub fn code_until(&self) -> Ms {
        self.code_sent_at.plus(mail_code::VALID)
    }

    pub fn dedupe(&self) -> String {
        format!("sign_up:{}:{}", self.id, self.sends)
    }

    pub fn is_right(&self, c: &Conn, typed: &Secret<String>) -> bool {
        let text = code_text(&self.id, typed);
        c.vault().macs(Domain::OneTimeCode, text.expose().as_bytes()).any(|mac| same(&mac, &self.code_hash))
    }

    /// Queues the mail that belongs to this address.
    pub fn send(&self, tx: &Tx, code: &Secret<String>) -> Result<(), StoreError> {
        let email = self.email.expose();
        if is_barred(tx, email)? {
            // Nobody is written to. The page looks as if there had been a mail: see `letter_state`.
            return Ok(());
        }
        let notice = if self.is_taken {
            Notice::SignupHaveAccount {}
        } else {
            Notice::SignupCode { code: Private(code.expose().clone()), minutes: mail_code::MINUTES }
        };
        outbox::push(tx, To::Address { user: None, email }, &notice, &self.dedupe())?;
        Ok(())
    }
}

pub(super) fn code_text(id: &str, code: &Secret<String>) -> Secret<String> {
    Secret::new(format!("code|{id}|{}", code.expose()))
}

pub(super) fn code_hash(tx: &Tx, id: &str, code: &Secret<String>) -> [u8; 32] {
    tx.vault().mac(Domain::OneTimeCode, code_text(id, code).expose().as_bytes())
}

pub(super) fn is_name_taken(c: &Conn, name: &str) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM users WHERE username = ?1)";
    Ok(c.prepare_cached(sql)?.query_row([name], |r| r.get(0))?)
}
