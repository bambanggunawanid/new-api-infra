use std::collections::BTreeSet;

use blance_common::{Id, Key as KeyRef, Ms, Origin, Req, Secret, Zone, ip_range, random_base62};
use blance_shapes::{
    Balance, Code, Floor, Key, KeyChange, KeyCreated, KeySwitch, Me, ModelCard, NewKey, Page, Receipt, RequestRow,
    UsageReport,
};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::Method;
use serde::de::DeserializeOwned;

use crate::http::{Again, Base, Call, Caller, decode};
use crate::{Error, Http, LiveStream};

/// Everything but the characters that never need it.
const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');
/// Lists are read to their end, but a server that never ends one is not followed for ever.
const MOST_PAGES: usize = 50;
/// A change whose answer was lost goes out at most so often.
const TRIES: u32 = 3;
/// All pages of one list together. A few thousand keys with all their limits fit.
const LARGEST_LIST: usize = 16 * 1024 * 1024;

/// The account of whoever signed in: `/api/v1` of the site.
#[derive(Clone)]
pub struct Account {
    caller: Caller,
}

/// How [`Account::usage`] adds up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    #[default]
    Day,
    Model,
    Key,
}

impl By {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Day => "day",
            Self::Model => "model",
            Self::Key => "key",
        }
    }
}

/// Which days. The day `to` is not included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UsageQuery {
    /// `2026-12-23` in the zone of the account.
    pub from: String,
    pub to: String,
    pub by: By,
}

impl UsageQuery {
    /// Today and the days before it, `days` in all.
    pub fn last_days(days: u16, by: By, zone: &Zone, now: Ms) -> Self {
        let date = |ahead: i32| date(zone, zone.day_start_plus(now, ahead));
        Self { from: date(1 - i32::from(days.max(1))), to: date(1), by }
    }

    /// The month up to today.
    pub fn this_month(by: By, zone: &Zone, now: Ms) -> Self {
        let today = zone.civil(now);
        let to = date(zone, zone.day_start_plus(now, 1));
        Self { from: format!("{:04}-{:02}-01", today.year, today.month), to, by }
    }

    pub(crate) fn path(&self, path: &str) -> String {
        let fields = [("from", Some(&*self.from)), ("to", Some(&*self.to)), ("group_by", Some(self.by.as_str()))];
        with_query(path, &fields)
    }
}

fn date(zone: &Zone, at: Ms) -> String {
    let day = zone.civil(at);
    format!("{:04}-{:02}-{:02}", day.year, day.month, day.day)
}

/// Which requests, newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RequestQuery {
    /// Missing: as many as the server likes.
    pub limit: Option<u16>,
    pub cursor: Option<String>,
    pub only_failed: bool,
}

/// All keys, and whether the list ended.
#[derive(Clone, Debug)]
pub struct KeysPage {
    pub keys: Vec<Key>,
    /// `false`: there were more than this program reads.
    pub complete: bool,
}

/// Builds `?a=b&c=d` with everything escaped that needs it.
fn with_query(path: &str, fields: &[(&str, Option<&str>)]) -> String {
    let mut out = path.to_owned();
    for (name, value) in fields.iter().filter_map(|(name, value)| value.map(|v| (name, v))) {
        out.push(if out.len() == path.len() { '?' } else { '&' });
        out.push_str(name);
        out.push('=');
        out.extend(utf8_percent_encode(value, QUERY));
    }
    out
}

impl Account {
    /// The account behind a token, `blc_at_…` or `blc_pt_…`.
    pub fn new(http: &Http, site: &Origin, token: Secret<String>) -> Self {
        Self { caller: Caller::new(http, Base::door(site, site), Some(token)) }
    }

    async fn get<T: DeserializeOwned>(&self, path: String) -> Result<T, Error> {
        self.caller.typed(&Call::get(path)).await
    }

    /// Who is signed in, and what this token may do.
    pub async fn me(&self) -> Result<Me, Error> {
        self.get("/api/v1/me".to_owned()).await
    }

    pub async fn balance(&self) -> Result<Balance, Error> {
        self.get("/api/v1/balance".to_owned()).await
    }

    /// The facts behind the floor of tiles, of the account or of one key.
    pub async fn floor(&self, key: Option<Id<KeyRef>>) -> Result<Floor, Error> {
        let key = key.map(|k| k.to_string());
        self.get(with_query("/api/v1/floor", &[("key", key.as_deref())])).await
    }

    /// Every model with its prices.
    pub async fn models(&self) -> Result<Vec<ModelCard>, Error> {
        Ok(self.all("/api/v1/models").await?.0)
    }

    pub async fn usage(&self, query: &UsageQuery) -> Result<UsageReport, Error> {
        self.get(query.path("/api/v1/usage")).await
    }

    /// One part of the list of requests.
    pub async fn requests(&self, query: &RequestQuery) -> Result<Page<RequestRow>, Error> {
        let limit = query.limit.map(|l| l.to_string());
        let fields = [
            ("limit", limit.as_deref()),
            ("cursor", query.cursor.as_deref()),
            ("failed", query.only_failed.then_some("1")),
        ];
        self.get(with_query("/api/v1/requests", &fields)).await
    }

    /// One request with its arithmetic.
    pub async fn receipt(&self, id: Id<Req>) -> Result<Receipt, Error> {
        self.get(format!("/api/v1/requests/{id}")).await
    }

    pub async fn keys(&self) -> Result<KeysPage, Error> {
        let (keys, complete) = self.all("/api/v1/keys").await?;
        Ok(KeysPage { keys, complete })
    }

    pub async fn key(&self, id: Id<KeyRef>) -> Result<Key, Error> {
        self.get(format!("/api/v1/keys/{id}")).await
    }

    /// Makes a key. A lost answer is asked for again with the same `Idempotency-Key`, so there is never a second key.
    pub async fn create_key(&self, new: &NewKey) -> Result<KeyCreated, Error> {
        let once = random_base62(32);
        let call = Call::json(Method::POST, "/api/v1/keys", new, Again::Yes)?.header("idempotency-key", &once);
        self.caller.typed(&call).await
    }

    /// Changes a key. `change.version` must be the version that was read last; if somebody else was faster the answer is
    /// `version_conflict`.
    ///
    /// When the answer is lost, the key is read again. If its version moved by one and the change is in it, it was ours. If
    /// it did not move, the change goes out once more: with the same version it cannot be done twice.
    pub async fn change_key(&self, id: Id<KeyRef>, change: &KeyChange) -> Result<Key, Error> {
        let path = format!("/api/v1/keys/{id}");
        let call = Call::json(Method::PATCH, path, change, Again::OnlyIfNotDone)?;
        let mut first = None;
        for _ in 0..TRIES {
            let error = match self.caller.typed(&call).await {
                Err(error @ (Error::Timeout(_) | Error::Broken(_))) => error,
                // The one before may have arrived after all.
                Err(error) if first.is_some() && error.is(Code::VersionConflict) => error,
                answer => return answer,
            };
            let lost = first.take().unwrap_or(error);
            match self.key(id).await {
                Ok(key) if key.version == change.version + 1 && is_in(change, &key) => return Ok(key),
                Ok(key) if key.version == change.version => first = Some(lost),
                _ => return Err(lost),
            }
        }
        Err(first.unwrap_or_else(|| Error::Broken(self.caller.base.host().to_owned())))
    }

    /// Pauses a key, or lets it run again. It reads the version by itself, because nothing is written over by it.
    pub async fn switch_key(&self, id: Id<KeyRef>, switch: KeySwitch) -> Result<Key, Error> {
        let mut key = self.key(id).await?;
        for _ in 0..3 {
            let change = KeyChange { version: key.version, switch: Some(switch), ..KeyChange::default() };
            match self.change_key(id, &change).await {
                Err(error) if error.is(Code::VersionConflict) => key = self.key(id).await?,
                answer => return answer,
            }
        }
        Err(Error::Wrong("The key is being changed by somebody else. Try again.".to_owned()))
    }

    /// Deletes a key for good. A key that is already gone is fine.
    pub async fn delete_key(&self, id: Id<KeyRef>) -> Result<(), Error> {
        let mut call = Call::get(format!("/api/v1/keys/{id}"));
        call.method = Method::DELETE;
        match self.caller.send(&call).await {
            Ok(_) => Ok(()),
            Err(error) if error.is(Code::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }

    /// What happens in the account, as it happens. The stream connects again by itself.
    pub fn live(&self) -> LiveStream {
        LiveStream::new(self.caller.clone())
    }

    pub(crate) async fn pause(&self, time: std::time::Duration) {
        self.caller.http.pause(time).await;
    }

    async fn all<T: DeserializeOwned>(&self, path: &str) -> Result<(Vec<T>, bool), Error> {
        let (mut all, mut cursor, mut bytes) = (Vec::new(), None::<String>, 0);
        for _ in 0..MOST_PAGES {
            let body = self.caller.send(&Call::get(with_query(path, &[("cursor", cursor.as_deref())]))).await?;
            bytes += body.len();
            if bytes > LARGEST_LIST {
                break;
            }
            let page: Page<T> = decode(&body, &self.caller.base)?;
            let nothing = page.data.is_empty();
            all.extend(page.data);
            if page.next_cursor.is_none() || nothing || page.next_cursor == cursor {
                return Ok((all, true));
            }
            cursor = page.next_cursor;
        }
        Ok((all, false))
    }
}

/// Whether a key looks as a change wanted it. The server writes a name, a list of models and an address in its own form.
fn is_in(change: &KeyChange, key: &Key) -> bool {
    use blance_shapes::KeyState;
    let name = |name: &str| crate::one_line(name);
    let models = |list: &Option<Vec<String>>| list.as_deref().map(|list| as_set(list, |model| Some(model.to_owned())));
    let nets = |list: &Option<Vec<String>>| list.as_deref().map(|list| as_set(list, |text| ip_range(text).ok()));
    change.name.as_ref().is_none_or(|wanted| name(wanted) == name(&key.name))
        && change.cap_idr_micro.is_none_or(|cap| cap == key.cap_idr_micro)
        && change.cap_period.is_none_or(|period| period == key.cap_period)
        && change.switch.is_none_or(|s| (s == KeySwitch::Paused) == (key.state == KeyState::Paused))
        && change.models.as_ref().is_none_or(|wanted| models(wanted) == models(&key.models))
        && change.addresses.as_ref().is_none_or(|wanted| nets(wanted) == nets(&key.addresses))
        && change.expires_at.is_none_or(|at| at == key.expires_at)
}

/// A list without order, empty lines and doubles.
fn as_set<T: Ord>(list: &[String], read: impl Fn(&str) -> Option<T>) -> BTreeSet<T> {
    list.iter().map(|text| text.trim()).filter(|text| !text.is_empty()).filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_query_cannot_break_out() {
        assert_eq!(with_query("/x", &[]), "/x");
        assert_eq!(with_query("/x", &[("a", None), ("b", Some("1&c=2 #é"))]), "/x?b=1%26c%3D2%20%23%C3%A9");
        assert_eq!(with_query("/x", &[("a", Some("1")), ("b", Some("2"))]), "/x?a=1&b=2");
    }

    #[test]
    fn days_are_days_of_the_account_and_the_last_one_is_not_included() {
        let zone = Zone::jakarta();
        // 01:00 on 1 January in Jakarta, still 31 December in UTC.
        let now = Ms::parse("2026-12-31T18:00:00Z").unwrap();
        let week = UsageQuery::last_days(7, By::Day, &zone, now);
        assert_eq!((week.from.as_str(), week.to.as_str()), ("2026-12-26", "2027-01-02"));
        let day = UsageQuery::last_days(0, By::Model, &zone, now);
        assert_eq!((day.from.as_str(), day.to.as_str()), ("2027-01-01", "2027-01-02"));
        let month = UsageQuery::this_month(By::Key, &zone, now);
        assert_eq!((month.from.as_str(), month.to.as_str()), ("2027-01-01", "2027-01-02"));
    }
}
