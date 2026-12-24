//! Everything we keep about a customer, as a zip file that is made while it is sent. Nothing is stored for it, and it
//! needs little memory however long the history is.

use std::collections::VecDeque;
use std::io::{self, Write};
use std::sync::{Arc, Mutex, PoisonError};

use blance_common::{Id, Ms, OrderId, UserId, Usr};
use blance_store::names::Subject;
use blance_store::{Conn, StoreError, places};
use blance_vault::Purpose;
use bytes::Bytes;
use futures_util::Stream;
use futures_util::stream::try_unfold;
use rusqlite::params_from_iter;
use rusqlite::types::Value;
use serde_json::json;
use zip::write::{SimpleFileOptions, StreamWriter};
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::events::{self, kind};
use super::factor::{self, CONFIRMED_MINUTES};
use super::password::email_of;
use super::throttle;
use crate::house::operators::{By, Told, needed_note};
use crate::house::{OpsError, customers};
use crate::{Accounts, Visit};

/// Rows that are read at once.
const PORTION: usize = 500;

/// Why there is no file.
#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    /// Show the field for the password or a code, call [`Accounts::confirm`], and try again.
    #[error("Confirm it's you first.")]
    ConfirmFirst,
    #[error("You have just exported your data several times. Try again in an hour.")]
    TooMany,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

const README: &str = "This file holds what is stored about your account.

account.json          your account and your settings
keys.csv              your API keys, without the keys themselves
requests.csv          your requests to models, up to 13 months back
usage_by_hour.csv     totals of each hour, model and key since the beginning
refused_requests.csv  requests that were refused, 90 days back
credit.csv            every change of your balance
payments.csv          your payments
sessions.csv          browsers that were signed in, 90 days back
security_events.csv   sign-ins and changes, 90 days back
devices.csv           programs that were connected
tokens.csv            personal tokens, without the tokens themselves
telegram.csv          linked Telegram accounts
mails.csv             messages sent to you, 30 days back, without their text
privacy_requests.csv  your requests about your data

The text of your prompts and of the answers is not in here, because it is never stored.
Times are in UTC. Amounts are in rupiah.
";

/// One table of the file. The first columns of the question are the place to go on from, and are not written.
struct Part {
    file: &'static str,
    places: usize,
    /// `?1` is the customer, then the places, then the size of a portion.
    sql: &'static str,
}

const PARTS: &[Part] = &[
    Part {
        file: "keys.csv",
        places: 1,
        sql: "SELECT id, public_id AS key_id, name, kind, state, shown_prefix || '...' || shown_last4 AS shown, cap AS cap_idr,
                     cap_period, spent AS spent_in_period_idr, spent_ever AS spent_ever_idr, models, ip_nets AS addresses,
                     created_at, updated_at, last_used_at, revealed_at, expires_at
              FROM api_keys WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
    Part {
        file: "requests.csv",
        places: 2,
        sql: "SELECT r.started_at, r.id, r.public_id AS request_id, k.public_id AS key_id, m.slug AS model, r.endpoint,
                     r.streamed, r.started_at, r.first_byte_at, r.ended_at, r.state, r.http_status, r.error_code,
                     r.stop_reason, r.tokens_plain, r.tokens_write_5m, r.tokens_write_1h, r.tokens_read, r.tokens_out,
                     r.tokens_thinking, r.estimated, r.hold_first AS held_first_idr, r.hold_last AS held_last_idr,
                     r.cost AS cost_idr, r.client, r.ip, r.country
              FROM requests r JOIN api_keys k ON k.id = r.key_id JOIN models m ON m.id = r.model_id
              WHERE r.user_id = ?1 AND (r.started_at, r.id) > (?2, ?3) ORDER BY r.started_at, r.id LIMIT ?4",
    },
    Part {
        file: "usage_by_hour.csv",
        places: 4,
        sql: "SELECT u.hour, u.key_id, u.model_id, u.provider_id, u.hour AS hour_at, k.public_id AS key_id, m.slug AS model,
                     u.requests, u.failed, u.tokens_in, u.tokens_read, u.tokens_out, u.cost AS cost_idr
              FROM usage_hours u LEFT JOIN api_keys k ON k.id = u.key_id LEFT JOIN models m ON m.id = u.model_id
              WHERE u.user_id = ?1 AND (u.hour, u.key_id, u.model_id, u.provider_id) > (?2, ?3, ?4, ?5)
              ORDER BY u.hour, u.key_id, u.model_id, u.provider_id LIMIT ?6",
    },
    Part {
        file: "refused_requests.csv",
        places: 4,
        sql: "SELECT f.hour, f.key_id, f.code, f.model, f.hour AS hour_at, k.public_id AS key_id, f.code AS reason, f.model AS model,
                     f.count, f.first_at, f.last_at, f.http_status, f.last_request
              FROM refusals f LEFT JOIN api_keys k ON k.id = f.key_id
              WHERE f.user_id = ?1 AND (f.hour, f.key_id, f.code, f.model) > (?2, ?3, ?4, ?5)
              ORDER BY f.hour, f.key_id, f.code, f.model LIMIT ?6",
    },
    Part {
        file: "credit.csv",
        places: 2,
        sql: "SELECT at, id, at AS booked_at, kind, amount AS amount_idr, balance_after AS balance_after_idr, ref AS source
              FROM ledger WHERE user_id = ?1 AND (at, id) > (?2, ?3) ORDER BY at, id LIMIT ?4",
    },
    Part {
        file: "payments.csv",
        places: 2,
        sql: "SELECT created_at, rowid, id AS order_id, method, provider, channel, rupiah AS amount_rupiah, state,
                     provider_ref, credited AS credited_idr, taken_back AS taken_back_idr, contact_enc AS contact, country,
                     notice_version, notice_at, created_at, credited_at
              FROM orders WHERE user_id = ?1 AND (created_at, rowid) > (?2, ?3) ORDER BY created_at, rowid LIMIT ?4",
    },
    Part {
        file: "sessions.csv",
        places: 1,
        sql: "SELECT rowid, created_at, last_seen_at, ended_at, end_reason, method, ip, country, user_agent
              FROM sessions WHERE user_id = ?1 AND rowid > ?2 ORDER BY rowid LIMIT ?3",
    },
    Part {
        file: "security_events.csv",
        places: 2,
        sql: "SELECT at, id, at AS happened_at, kind, ip, country, user_agent, detail
              FROM security_events WHERE user_id = ?1 AND (at, id) > (?2, ?3) ORDER BY at, id LIMIT ?4",
    },
    Part {
        file: "devices.csv",
        places: 1,
        sql: "SELECT id, public_id AS device_id, client, name, scopes, allowance AS allowance_idr, allowance_period, created_at,
                     created_ip, last_seen_at, last_ip, expires_at, ended_at, end_reason
              FROM devices WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
    Part {
        file: "tokens.csv",
        places: 1,
        sql: "SELECT id, public_id AS token_id, name, shown_last4, scopes, allowance AS allowance_idr, allowance_period, created_at,
                     last_used_at, expires_at, ended_at
              FROM personal_tokens WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
    Part {
        file: "telegram.csv",
        places: 1,
        sql: "SELECT id, public_id AS link_id, telegram_user_id, state, language, country, created_at, linked_at, ended_at
              FROM telegram_links WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
    Part {
        file: "mails.csv",
        places: 1,
        sql: "SELECT id, kind, channel, state, created_at, sent_at FROM outbox
              WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
    Part {
        file: "privacy_requests.csv",
        places: 1,
        sql: "SELECT id, kind, received_at, due_at, state, answer, closed_at FROM privacy_requests
              WHERE user_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
    },
];

/// Where the zip writer writes to, and where the finished bytes are taken from.
#[derive(Clone, Default)]
struct Pipe(Arc<Mutex<Vec<u8>>>);

impl Pipe {
    fn take(&self) -> Bytes {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner)).into()
    }
}

impl Write for Pipe {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// How far the file is.
struct Making {
    user: UserId,
    zip: ZipWriter<StreamWriter<Pipe>>,
    pipe: Pipe,
    left: VecDeque<&'static Part>,
    /// The table that is being written, and the last row of it that was.
    open: Option<(&'static Part, Vec<Value>)>,
    has_begun: bool,
}

impl Accounts {
    /// The customer's own file, `application/zip`. An error in the middle breaks the download off, so half a file never
    /// looks like a whole one.
    pub async fn export(
        &self,
        visit: &Visit,
    ) -> Result<impl Stream<Item = Result<Bytes, StoreError>> + Send + use<>, ExportError> {
        if !visit.confirmed(self.store.now(), CONFIRMED_MINUTES) {
            return Err(ExportError::ConfirmFirst);
        }
        let (user, net) = (visit.customer.user, visit.network.clone());
        let bucket = format!("export:{}", user.0);
        if self.people.throttles.count(&bucket, throttle::EXPORTS, self.store.now()).fails > throttle::EXPORTS.most {
            return Err(ExportError::TooMany);
        }
        self.store.write(move |tx| events::event(tx, user, kind::EXPORT_MADE, Some(&net), &json!({}))).await?;
        Ok(self.export_of(user))
    }

    /// The same file for an operator who answers a request about personal data. Owners only, with a fresh code.
    pub async fn export_for(
        &self,
        by: By,
        id: Id<Usr>,
        note: String,
    ) -> Result<impl Stream<Item = Result<Bytes, StoreError>> + Send + use<>, OpsError> {
        let user = self.act(by, move |tx, acting| {
            acting.owner()?;
            let subject = customers::Subject::find(tx, id)?;
            let note = needed_note(tx, Some(subject.user), &note)?;
            acting.stepped()?;
            subject.log(tx, acting, "customer.exported", Told::default().noted(note))?;
            Ok(subject.user)
        });
        Ok(self.export_of(user.await?))
    }

    fn export_of(&self, user: UserId) -> impl Stream<Item = Result<Bytes, StoreError>> + Send + use<> {
        let pipe = Pipe::default();
        // Large, because the packer keeps what it has seen last.
        let making = Box::new(Making {
            user,
            zip: ZipWriter::new_stream(pipe.clone()),
            pipe,
            left: PARTS.iter().collect(),
            open: None,
            has_begun: false,
        });
        let store = self.store.clone();
        try_unfold(Some(making), move |making| {
            let store = store.clone();
            async move {
                let mut making = making;
                while let Some(now) = making.take() {
                    // Reading and packing are work for the blocking pool, not for the threads that serve requests.
                    let (bytes, next) = store.read(move |c| now.go_on(c)).await?;
                    if !bytes.is_empty() {
                        return Ok(Some((bytes, next)));
                    }
                    making = next;
                }
                Ok(None)
            }
        })
    }
}

fn broken(error: impl std::fmt::Display) -> StoreError {
    StoreError::Io(format!("the export could not be packed: {error}"))
}

impl Making {
    /// One portion. `None` for what is left: the file is finished.
    fn go_on(mut self: Box<Self>, c: &Conn) -> Result<(Bytes, Option<Box<Self>>), StoreError> {
        if !self.has_begun {
            self.has_begun = true;
            self.start("README.txt", c.now())?;
            self.zip.write_all(README.as_bytes())?;
            self.start("account.json", c.now())?;
            self.zip.write_all(&serde_json::to_vec_pretty(&account(c, self.user)?).map_err(broken)?)?;
        } else if let Some((part, from)) = self.open.take() {
            self.rows(c, part, from, false)?;
        } else if let Some(part) = self.left.pop_front() {
            self.start(part.file, c.now())?;
            self.rows(c, part, vec![Value::Integer(i64::MIN); part.places], true)?;
        } else {
            self.zip.finish().map_err(broken)?;
            return Ok((self.pipe.take(), None));
        }
        Ok((self.pipe.take(), Some(self)))
    }

    fn start(&mut self, file: &str, now: Ms) -> Result<(), StoreError> {
        let day = blance_common::Zone::parse("UTC").ok().map(|zone| zone.civil(now));
        let part = |number: i8| u8::try_from(number).unwrap_or(1);
        let time = day.and_then(|day| {
            let year = u16::try_from(day.year).ok()?;
            DateTime::from_date_and_time(year, part(day.month), part(day.day), part(day.hour), part(day.minute), 0).ok()
        });
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(time.unwrap_or_default())
            .large_file(true);
        self.zip.start_file(file, options).map_err(broken)
    }

    /// Writes the next rows of a table, and remembers where to go on when there may be more.
    fn rows(&mut self, c: &Conn, part: &'static Part, from: Vec<Value>, with_head: bool) -> Result<(), StoreError> {
        let mut statement = c.prepare_cached(part.sql)?;
        let columns: Vec<String> = statement.column_names().map(str::to_owned).collect();
        let mut table = csv::Writer::from_writer(Vec::new());
        if with_head {
            table.write_record(&columns[part.places..]).map_err(broken)?;
        }
        let most = Value::Integer(i64::try_from(PORTION).unwrap_or(500));
        let ask = std::iter::once(Value::Integer(self.user.0)).chain(from).chain([most]);
        let mut rows = statement.query(params_from_iter(ask))?;
        let (mut count, mut last) = (0, Vec::new());
        while let Some(row) = rows.next()? {
            count += 1;
            last = (0..part.places).map(|at| row.get::<_, Value>(at)).collect::<Result<_, _>>()?;
            let mut line = Vec::with_capacity(columns.len());
            for (at, column) in columns.iter().enumerate().skip(part.places) {
                line.push(match (column.as_str(), row.get::<_, Value>(at)?) {
                    ("contact", Value::Blob(sealed)) => contact(c, row.get("order_id")?, &sealed)?,
                    (column, value) => cell(column, value),
                });
            }
            table.write_record(&line).map_err(broken)?;
        }
        self.zip.write_all(&table.into_inner().map_err(broken)?)?;
        if count == PORTION {
            self.open = Some((part, last));
        }
        Ok(())
    }
}

fn contact(c: &Conn, order: OrderId, sealed: &[u8]) -> Result<String, StoreError> {
    let text = c.open_sealed_text(Purpose::Customer, &places::order_contact(order), sealed)?;
    Ok(cell("contact", Value::Text(text.expose().clone())))
}

/// A value as people and spreadsheets read it.
fn cell(column: &str, value: Value) -> String {
    match value {
        Value::Null | Value::Blob(_) => String::new(),
        Value::Integer(number) if column.ends_with("_at") => Ms::new(number).rfc3339(),
        Value::Integer(micros) if column.ends_with("_idr") => {
            let (whole, rest) = (micros.unsigned_abs() / 1_000_000, micros.unsigned_abs() % 1_000_000);
            format!("{}{whole}.{rest:06}", if micros < 0 { "-" } else { "" })
        }
        Value::Integer(number) => number.to_string(),
        Value::Real(number) => number.to_string(),
        // A spreadsheet would run such a text as a formula, and the name of a browser can come from a stranger.
        Value::Text(text) if text.starts_with(['=', '+', '-', '@', '\t', '\r']) => format!("'{text}"),
        Value::Text(text) => text,
    }
}

/// The row of the customer, readable.
fn account(c: &Conn, user: UserId) -> Result<serde_json::Value, StoreError> {
    let email = email_of(c, user)?.map(|email| email.expose().clone());
    let has_codes = factor::is_on(c, Subject::User, user.0)?;
    let sql = "SELECT u.public_id, username, display_name, state, country, account_kind, restricted_owner, time_zone, language,
                      theme, terms_version, terms_at, privacy_version, notices, u.created_at, last_sign_in_at,
                      password_changed_at, email_verified_at, w.balance, w.held, w.low_below
               FROM users u JOIN wallets w ON w.user_id = u.id WHERE u.id = ?1";
    let read = |r: &rusqlite::Row<'_>| {
        let text = |at: usize| r.get::<_, Option<String>>(at);
        let time = |at: usize| r.get::<_, Option<Ms>>(at);
        let rupiah = |at: usize| Ok::<_, rusqlite::Error>(cell("_idr", r.get(at)?));
        let notices = text(13)?.and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok());
        Ok(json!({
            "id": text(0)?, "username": text(1)?, "display_name": text(2)?, "email": email,
            "email_confirmed_at": time(17)?, "state": text(3)?, "country": text(4)?, "account_kind": text(5)?,
            "restricted_owner": r.get::<_, Option<bool>>(6)?, "time_zone": text(7)?, "language": text(8)?,
            "theme": text(9)?, "terms_version": text(10)?, "terms_accepted_at": time(11)?, "privacy_version": text(12)?,
            "notices": notices, "created_at": time(14)?, "last_sign_in_at": time(15)?,
            "password_changed_at": time(16)?, "two_factor_sign_in": has_codes, "balance_idr": rupiah(18)?,
            "held_idr": rupiah(19)?, "tell_below_idr": rupiah(20)?,
        }))
    };
    Ok(c.prepare_cached(sql)?.query_row([user], read)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_readable_and_never_a_formula() {
        assert_eq!(cell("cost_idr", Value::Integer(-1_500_000)), "-1.500000");
        assert_eq!(cell("created_at", Value::Integer(0)), "1970-01-01T00:00:00.000Z");
        assert_eq!(cell("name", Value::Text("=HYPERLINK(\"x\")".to_owned())), "'=HYPERLINK(\"x\")");
        assert_eq!(cell("name", Value::Text("my-app".to_owned())), "my-app");
        assert_eq!(cell("ip", Value::Null), "");
    }

    #[test]
    fn every_file_is_explained() {
        assert!(PARTS.iter().all(|part| README.contains(part.file)));
    }
}
