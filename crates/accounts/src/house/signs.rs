//! Signs that somebody else uses a key (accounts.md 15), looked for once a minute: a country the key was never used from,
//! more than twenty new networks, five countries within an hour, ten times the usual spending.
//!
//! None of them is proof, so nothing is stopped here: the customer gets a mail with the way to pause the key, the operators
//! get a notice. Only a key that was found in public is stopped by us, and its cap limits the loss in every case.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use blance_common::{Country, Id, Key, KeyId, Ms, Network, UserId, Usr};
use blance_money::{Micros, text::rupiah};
use blance_shapes::Notice;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::events::{event, kind};
use crate::Accounts;
use crate::countries;

const HOUR: Duration = Duration::from_secs(3_600);
const DAY: Duration = Duration::from_secs(24 * 3_600);
const OVERLAP: Duration = Duration::from_secs(10);
/// More networks than this that are new to a key, within an hour.
const NEW_NETWORKS: usize = 20;
/// Countries within an hour.
const COUNTRIES: usize = 5;
/// Spent within this time …
const SPELL: Duration = Duration::from_secs(10 * 60);
/// … so many times what the key spends in a usual hour …
const TIMES: i64 = 10;
/// … and not less than this, or the first real work of a small key would be a sign.
const LEAST: Micros = Micros::rupiah(50_000);
/// What is usual is known after so many hours in which the key was used, of the last thirty days.
const HOURS_KNOWN: i64 = 10;
/// Until a key has been used for a day, nobody knows where it is at home.
const SETTLED: Duration = DAY;

// Quiet limits. What they hold back is still written down for the page Account.
/// The same sign of the same key is said again after this time; a country never.
const SAID: Duration = Duration::from_secs(7 * 24 * 3_600);
/// Mails about one key in thirty days, at most one a day.
const MAILS: usize = 3;
/// Mails to one customer in a day, for all keys.
const MAILS_A_DAY: usize = 3;
/// Notices to the operators in a day.
const NOTICES_A_DAY: u32 = 10;

/// What is remembered between two looks.
const MOST_KEYS: usize = 20_000;
const MOST_PLACES: usize = 200;

/// Where keys were used in the last hour. Only the active server looks, and after a start it reads the last hour once.
#[derive(Default)]
pub(crate) struct Watch(Mutex<Watched>);

#[derive(Default)]
struct Watched {
    until: Option<Ms>,
    keys: HashMap<KeyId, Places>,
}

/// Each place with the last time it was seen.
#[derive(Default)]
struct Places {
    countries: HashMap<Country, Ms>,
    networks: HashMap<String, Ms>,
    /// The networks were compared with the past at this time.
    compared_at: Option<Ms>,
}

/// One place from which a key was used since the last look.
struct Use {
    key: KeyId,
    ip: Option<IpAddr>,
    country: Option<Country>,
    at: Ms,
}

/// Something about a key that has to be compared with its past.
#[derive(Default)]
struct Question {
    /// Countries that were not seen in the last hour.
    countries: Vec<Country>,
    /// All networks of the last hour, when there are many.
    networks: Vec<String>,
    /// Countries of the last hour, when there are many.
    in_an_hour: usize,
    spent: Option<Micros>,
}

/// What is unusual. Empty and zero: not noticed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Signs {
    new_countries: Vec<Country>,
    new_networks: usize,
    countries: usize,
    spent: Micros,
    usual: Micros,
}

impl Watch {
    /// Since when requests are read now: a little longer than since the last look, because the newest rows of that moment may
    /// not have been stored yet.
    fn since(&self, now: Ms) -> Ms {
        let until = self.0.lock().unwrap_or_else(PoisonError::into_inner).until;
        until.map_or(now.minus(HOUR), |until| until.minus(OVERLAP).max(now.minus(HOUR)))
    }

    /// Adds what was read, forgets what is older than an hour, and says what has to be compared.
    fn add(&self, uses: Vec<Use>, now: Ms) -> HashMap<KeyId, Question> {
        let mut watched = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        watched.until = Some(now);
        let old = now.minus(HOUR);
        watched.keys.retain(|_, places| {
            places.countries.retain(|_, at| *at > old);
            places.networks.retain(|_, at| *at > old);
            !(places.countries.is_empty() && places.networks.is_empty())
        });
        let mut questions: HashMap<KeyId, Question> = HashMap::new();
        for Use { key, ip, country, at } in uses {
            if watched.keys.len() >= MOST_KEYS && !watched.keys.contains_key(&key) {
                continue;
            }
            let places = watched.keys.entry(key).or_default();
            if let Some(country) = country {
                let seen = places.countries.insert(country, at);
                if seen.is_none() {
                    let question = questions.entry(key).or_default();
                    question.countries.push(country);
                    question.in_an_hour = places.countries.len();
                }
            }
            if let Some(ip) = ip
                && places.networks.len() < MOST_PLACES
            {
                places.networks.insert(Network { ip, ..Network::local() }.net(), at);
            }
            let is_due = places.compared_at.is_none_or(|at| now.since(at) >= HOUR);
            if places.networks.len() > NEW_NETWORKS && is_due {
                questions.entry(key).or_default().networks = places.networks.keys().cloned().collect();
            }
        }
        for (key, _) in questions.iter().filter(|(_, question)| !question.networks.is_empty()) {
            if let Some(places) = watched.keys.get_mut(key) {
                places.compared_at = Some(now);
            }
        }
        questions
    }
}

impl Accounts {
    /// The job. It reads on a read connection; a write happens only when there is something to say.
    pub(crate) async fn look_for_stolen_keys(&self) -> Result<(), StoreError> {
        let now = self.store.now();
        let since = self.house.watch.since(now);
        let (uses, spent) = self.store.read(move |c| Ok::<_, StoreError>((uses(c, since, now)?, spent(c)?))).await?;
        let mut questions = self.house.watch.add(uses, now);
        for (key, amount) in spent {
            questions.entry(key).or_default().spent = Some(amount);
        }
        for (key, question) in questions {
            let signs = self.store.read(move |c| compare(c, key, &question, since)).await?;
            if signs != Signs::default() {
                self.store.write(move |tx| tell(tx, key, signs)).await?;
            }
        }
        Ok(())
    }
}

/// Where keys were used after `since`. The bot and the page Playground have addresses of our own machines.
fn uses(c: &Conn, since: Ms, now: Ms) -> Result<Vec<Use>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT r.key_id, r.ip, r.country, max(r.started_at) FROM requests r JOIN api_keys k ON k.id = r.key_id
         WHERE r.started_at > ?1 AND r.started_at <= ?2 AND k.kind IN ('normal', 'device') AND k.state = 'active'
         GROUP BY r.key_id, r.ip, r.country",
    )?;
    let rows = statement.query_map((since, now), |r| {
        let (ip, country): (Option<String>, Option<String>) = (r.get(1)?, r.get(2)?);
        Ok(Use {
            key: r.get(0)?,
            ip: ip.and_then(|ip| ip.parse().ok()),
            country: country.and_then(|country| Country::parse(&country)),
            at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Keys that have spent a lot in the last ten minutes.
fn spent(c: &Conn) -> Result<Vec<(KeyId, Micros)>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT r.key_id, sum(r.cost) FROM requests r JOIN api_keys k ON k.id = r.key_id
         WHERE r.started_at > ?1 AND k.kind IN ('normal', 'device') AND k.state = 'active'
         GROUP BY r.key_id HAVING sum(r.cost) >= ?2",
    )?;
    let rows = statement.query_map((c.now().minus(SPELL), LEAST), |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Compares with everything the key did until `before`, as far back as addresses are kept.
fn compare(c: &Conn, key: KeyId, question: &Question, before: Ms) -> Result<Signs, StoreError> {
    let mut signs = Signs::default();
    if question.in_an_hour >= COUNTRIES {
        signs.countries = question.in_an_hour;
    }
    if let Some(spent) = question.spent {
        let usual = usual_hour(c, key)?;
        if let Some(usual) = usual.filter(|usual| spent.get() / TIMES > usual.get()) {
            (signs.spent, signs.usual) = (spent, usual);
        }
    }
    let sql = "SELECT started_at FROM requests WHERE key_id = ?1 ORDER BY started_at LIMIT 1";
    let first: Option<Ms> = c.prepare_cached(sql)?.query_row([key], |r| r.get(0)).optional()?;
    if first.is_none_or(|first| c.now().since(first) < SETTLED) {
        return Ok(signs);
    }
    let sql = "SELECT EXISTS (SELECT 1 FROM requests WHERE key_id = ?1 AND started_at <= ?2 AND country = ?3)";
    let mut knows = c.prepare_cached(sql)?;
    for country in &question.countries {
        if !knows.query_row((key, before, country), |r| r.get::<_, bool>(0))? {
            signs.new_countries.push(*country);
        }
    }
    if !question.networks.is_empty() {
        let mut new: HashSet<&str> = question.networks.iter().map(String::as_str).collect();
        let sql = "SELECT DISTINCT ip FROM requests WHERE key_id = ?1 AND started_at <= ?2 AND ip IS NOT NULL";
        let mut statement = c.prepare_cached(sql)?;
        let mut rows = statement.query((key, c.now().minus(HOUR)))?;
        while let Some(row) = rows.next()? {
            if let Ok(ip) = row.get::<_, String>(0)?.parse() {
                new.remove(Network { ip, ..Network::local() }.net().as_str());
            }
        }
        if new.len() > NEW_NETWORKS {
            signs.new_networks = new.len();
        }
    }
    Ok(signs)
}

/// What the key spends in an hour in which it is used. `None`: it is not known yet.
fn usual_hour(c: &Conn, key: KeyId) -> Result<Option<Micros>, StoreError> {
    let sql = "SELECT count(DISTINCT hour), coalesce(sum(cost), 0) FROM usage_hours
               WHERE user_id = (SELECT user_id FROM api_keys WHERE id = ?1) AND key_id = ?1 AND cost > 0
               AND hour BETWEEN ?2 AND ?3";
    // The hour that begins before the spell may hold a part of it.
    let (from, to) = (c.now().minus(30 * DAY), c.now().minus(HOUR + SPELL));
    let (hours, spent): (i64, Micros) =
        c.prepare_cached(sql)?.query_row((key, from, to), |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok((hours >= HOURS_KNOWN).then(|| Micros::new(spent.get() / hours)))
}

/// What was said about a key or a customer before.
struct Said {
    at: Ms,
    key: String,
    signs: Value,
    by_mail: bool,
}

/// Writes the event, and unless a quiet limit speaks against it, the mail and the notice to the operators.
fn tell(tx: &Tx, key: KeyId, mut signs: Signs) -> Result<(), StoreError> {
    let sql = "SELECT u.id, u.public_id, k.public_id, k.name FROM api_keys k JOIN users u ON u.id = k.user_id
               WHERE k.id = ?1 AND k.state = 'active' AND u.state = 'active'";
    let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?));
    let found: Option<(UserId, Id<Usr>, Id<Key>, String)> =
        tx.prepare_cached(sql)?.query_row([key], read).optional()?;
    let Some((user, customer, id, name)) = found else { return Ok(()) };
    let now = tx.now();
    let all = said(tx, user)?;
    let own: Vec<&Said> = all.iter().filter(|said| said.key == id.to_string()).collect();
    let lately = |sign: &str| own.iter().any(|said| now.since(said.at) < SAID && said.signs[sign].as_i64() > Some(0));
    let told: BTreeSet<&str> = own
        .iter()
        .filter_map(|said| said.signs["new_countries"].as_array())
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    signs.new_countries.retain(|country| !told.contains(country.as_str()));
    if lately("new_networks") {
        signs.new_networks = 0;
    }
    if lately("countries") {
        signs.countries = 0;
    }
    if lately("spent") {
        (signs.spent, signs.usual) = (Micros::ZERO, Micros::ZERO);
    }
    if signs == Signs::default() {
        return Ok(());
    }
    let today = |said: &&Said| said.by_mail && now.since(said.at) < DAY;
    let by_mail = !own.iter().any(&today)
        && own.iter().filter(|said| said.by_mail && now.since(said.at) < 30 * DAY).count() < MAILS
        && all.iter().filter(today).count() < MAILS_A_DAY;
    let detail = json!({
        "key_id": id, "key_name": name, "by_mail": by_mail,
        "signs": {
            "new_countries": signs.new_countries, "new_networks": signs.new_networks, "countries": signs.countries,
            "spent": signs.spent, "usual": signs.usual,
        },
    });
    event(tx, user, kind::KEY_UNUSUAL, None, &detail)?;
    if !by_mail {
        return Ok(());
    }
    let what =
        format!("The key {id} of {customer} is used in an unusual way: {}. The customer was told.", words(&signs));
    let count = |count: usize| u32::try_from(count).unwrap_or(u32::MAX);
    let notice = Notice::KeyUnusual {
        key_id: id,
        key_name: name,
        new_countries: signs.new_countries.iter().map(|country| place(*country).to_owned()).collect(),
        new_networks: count(signs.new_networks),
        countries: count(signs.countries),
        spent_idr_micro: signs.spent,
        usual_idr_micro: signs.usual,
    };
    outbox::push(tx, To::Customer(user), &notice, &format!("key_unusual:{id}:{}", now.get()))?;
    let sql = "SELECT count(*) FROM outbox WHERE kind = 'oddity' AND dedupe_key LIKE 'key\\_unusual:%' ESCAPE '\\'
               AND created_at > ?1";
    let notices: u32 = tx.prepare_cached(sql)?.query_row([now.minus(DAY)], |r| r.get(0))?;
    if notices < NOTICES_A_DAY {
        outbox::push(tx, To::Operators, &Notice::Oddity { what }, &format!("key_unusual:{id}:{}:ops", now.get()))?;
    }
    Ok(())
}

/// Every such event of a customer in the last 90 days.
fn said(c: &Conn, user: UserId) -> Result<Vec<Said>, StoreError> {
    let sql = "SELECT at, detail FROM security_events WHERE user_id = ?1 AND at > ?2 AND kind = ?3";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((user, c.now().minus(90 * DAY), kind::KEY_UNUSUAL), |r| {
        let detail: Value = serde_json::from_str(&r.get::<_, String>(1)?).unwrap_or_default();
        Ok(Said {
            at: r.get(0)?,
            key: detail["key_id"].as_str().unwrap_or_default().to_owned(),
            by_mail: detail["by_mail"] == true,
            signs: detail["signs"].clone(),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// `T1` stands for the network Tor, which hides where somebody is.
fn place(country: Country) -> &'static str {
    if country.as_str() == "T1" { "the Tor network" } else { countries::name(country) }
}

/// For the operators.
fn words(signs: &Signs) -> String {
    let mut words = Vec::new();
    if !signs.new_countries.is_empty() {
        let names: Vec<&str> = signs.new_countries.iter().map(|country| place(*country)).collect();
        words.push(format!("new country {}", names.join(", ")));
    }
    if signs.new_networks > 0 {
        words.push(format!("{} new networks in an hour", signs.new_networks));
    }
    if signs.countries > 0 {
        words.push(format!("{} countries in an hour", signs.countries));
    }
    if signs.spent.is_positive() {
        words.push(format!("{} in 10 minutes, usual are {} an hour", rupiah(signs.spent), rupiah(signs.usual)));
    }
    words.join("; ")
}
