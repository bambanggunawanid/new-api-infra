use blance_common::{Id, KeyId, Ms, Tgl, UserId, random_base62};
use blance_money::Micros;
use blance_shapes::{CapPeriod, KeyKind, LinkClaim, LinkOffer, Live, Notice, TelegramUser};
use blance_store::names::{Language, LinkState, Word};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx, places, settings};
use blance_vault::{Domain, Purpose};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use super::{BOT_NAME, MOST, PATIENCE, end, guest, is_linked, links};
use crate::house::KeyError;
use crate::house::events::{event, kind};
use crate::house::keys::{CONFIRMED_FOR_SECRETS, Recipe, check_cap, make};
use crate::house::standing::may_open;
use crate::text::one_line;
use crate::{Accounts, Customer, Visit};

/// Pressing Allow may come this much later than the confirmation: the offer needed a fresh one, and then the customer was
/// in Telegram for a while.
const CONFIRMED_FOR_ALLOW: u64 = CONFIRMED_FOR_SECRETS + 20;
const OFF: &str = "Telegram is not switched on here at the moment.";

/// A new offer. The address opens the bot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub id: Id<Tgl>,
    /// `https://t.me/<bot>?start=<code>`: shown once, only the hash of the code is kept.
    pub address: blance_shapes::Private,
    pub expires_at: Ms,
}

/// A link on the page Telegram.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkView {
    pub id: Id<Tgl>,
    pub state: LinkState,
    /// Who wants to connect. Only while the state is `claimed`.
    pub name: Option<String>,
    /// The same person's user name, without the @. `None` in a claimed link: they have none.
    pub username: Option<String>,
    pub cap: Micros,
    pub cap_period: CapPeriod,
    pub key: Option<Id<blance_common::Key>>,
    pub linked_at: Option<Ms>,
    /// The person has blocked the bot: nothing is sent.
    pub is_blocked: bool,
}

/// Why the bot cannot use a code.
#[derive(Clone, Debug, thiserror::Error)]
pub enum LinkError {
    /// Unknown, used or too old.
    #[error("This link is not valid any more. Make a new one on the website.")]
    Unknown,
    /// This Telegram user may not be linked.
    #[error("This Telegram account cannot be connected. Contact support.")]
    Barred,
    #[error("Something went wrong on our side. Try again.")]
    Store(#[from] StoreError),
}

impl From<rusqlite::Error> for LinkError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Store(error.into())
    }
}

/// The offer that a code belongs to.
struct Offered {
    row: i64,
    /// The person who asks has claimed it already, and it waits for Allow.
    is_claimed: bool,
    user: UserId,
    cap: Micros,
    period: CapPeriod,
}

impl Offered {
    /// `person`: who asks. To the one who has claimed it the code stays known until the website has answered: they press
    /// twice, or the first answer was lost. For everybody else it is used up.
    fn find(c: &Conn, code: &str, person: i64) -> Result<Self, LinkError> {
        let sql = "SELECT l.id, l.user_id, l.cap, l.cap_period, l.state = 'claimed'
                   FROM telegram_links l JOIN users u ON u.id = l.user_id
                   WHERE l.code_hash = ?1 AND (l.state = 'offered' OR (l.state = 'claimed' AND l.telegram_user_id = ?3))
                         AND l.code_expires_at > ?2 AND u.state = 'active'";
        for hash in c.vault().macs(Domain::OneTimeCode, code.as_bytes()) {
            let read = |r: &rusqlite::Row<'_>| {
                let period = r.get::<_, Word<_>>(3)?.0;
                Ok(Self { row: r.get(0)?, user: r.get(1)?, cap: r.get(2)?, period, is_claimed: r.get(4)? })
            };
            if let Some(offer) = c.prepare_cached(sql)?.query_row((hash, c.now(), person), read).optional()? {
                return Ok(offer);
            }
        }
        Err(LinkError::Unknown)
    }

    fn show(&self, c: &Conn) -> Result<LinkOffer, LinkError> {
        Ok(LinkOffer { email_masked: masked_address(c, self.user)?, cap_idr_micro: self.cap, cap_period: self.period })
    }
}

/// `b***i@example.com`, or the masked user name of an account without an address.
fn masked_address(c: &Conn, user: UserId) -> Result<String, StoreError> {
    let sql = "SELECT username, email_enc FROM users WHERE id = ?1";
    let (name, sealed): (String, Option<Vec<u8>>) =
        c.prepare_cached(sql)?.query_row([user], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let Some(sealed) = sealed else { return Ok(masked(&name)) };
    let address = c.open_sealed_text(Purpose::Customer, &places::user_email(user), &sealed)?;
    let (name, host) = address.expose().split_once('@').unwrap_or((address.expose(), ""));
    Ok(format!("{}@{host}", masked(name)))
}

fn masked(name: &str) -> String {
    let mut letters = name.chars();
    match (letters.next(), letters.next_back()) {
        (Some(first), Some(last)) => format!("{first}***{last}"),
        _ => "***".to_owned(),
    }
}

impl Accounts {
    /// The bot tells its own user name at every start; the links of the website need it.
    pub async fn remember_bot(&self, name: String) -> Result<(), StoreError> {
        let good = (3..=64).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !good {
            return Err(StoreError::Refused("this is not the user name of a bot"));
        }
        self.store()
            .write(move |tx| {
                if settings::recall(tx, BOT_NAME)?.as_ref().and_then(Value::as_str) == Some(&name) {
                    return Ok(());
                }
                Self::remember(tx, BOT_NAME, &json!(name))
            })
            .await
    }

    /// Whether a bot has ever told its name here. Without one there is nothing to connect to.
    pub async fn has_bot(&self) -> Result<bool, StoreError> {
        self.store().read(|c| Ok(settings::recall(c, BOT_NAME)?.is_some())).await
    }

    /// Makes a link for the bot (step 1). Needs a confirmation younger than 15 minutes. An older offer that nobody has
    /// answered ends.
    pub async fn offer_telegram(&self, visit: &Visit, cap: Micros, period: CapPeriod) -> Result<Offer, KeyError> {
        check_cap(cap).map_err(|field| KeyError::Wrong(vec![field]))?;
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                let bot = settings::recall(tx, BOT_NAME)?;
                let bot = bot.as_ref().and_then(Value::as_str).ok_or(KeyError::NotOffered(OFF))?;
                may_open(tx, &visit, CONFIRMED_FOR_SECRETS)?;
                room(tx, user)?;
                for old in links(tx, "l.user_id = ?1 AND l.state IN ('offered', 'claimed')", user.0)? {
                    withdraw(tx, old.row)?;
                }
                let (id, code) = (Id::<Tgl>::random(), random_base62(22));
                let expires_at = tx.now().plus(PATIENCE);
                tx.prepare_cached(
                    "INSERT INTO telegram_links (public_id, user_id, code_hash, code_expires_at, cap, cap_period, state,
                                                 created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'offered', ?7)",
                )?
                .execute((
                    id,
                    user,
                    tx.vault().mac(Domain::OneTimeCode, code.as_bytes()),
                    expires_at,
                    cap,
                    Word(period),
                    tx.now(),
                ))?;
                let address = blance_shapes::Private(format!("https://t.me/{bot}?start={code}"));
                Ok(Offer { id, address, expires_at })
            })
            .await
    }

    /// The bot asks for `person` whose code this is, before anybody presses Connect. The code stays good.
    pub async fn check_telegram(&self, code: &str, person: i64) -> Result<LinkOffer, LinkError> {
        let code = blance_common::Secret::new(code.to_owned());
        self.store().read(move |c| Offered::find(c, code.expose(), person)?.show(c)).await
    }

    /// The person pressed Connect in the bot (step 2). Uses the code up. Nothing works yet: the customer has to press Allow
    /// on the website. Returns how this new link stands, also when the person is still linked to another account. The same
    /// person may ask again and gets the same answer.
    pub async fn claim_telegram(&self, claim: LinkClaim) -> Result<TelegramUser, LinkError> {
        self.store()
            .write(move |tx| {
                let offer = Offered::find(tx, &claim.code, claim.telegram_user_id)?;
                let person = tx.vault().mac(Domain::Barred, format!("telegram|{}", claim.telegram_user_id).as_bytes());
                let sql = "SELECT EXISTS (SELECT 1 FROM barred WHERE value_hash = ?1 AND delete_after > ?2)";
                if tx.prepare_cached(sql)?.query_row((person, tx.now()), |r| r.get(0))? {
                    return Err(LinkError::Barred);
                }
                if !offer.is_claimed {
                    let name = one_line(&claim.name, 64);
                    let username = claim.username.as_deref().and_then(username);
                    let language = Language::parse(&claim.language).unwrap_or_default();
                    tx.prepare_cached(
                        "UPDATE telegram_links SET state = 'claimed', telegram_user_id = ?2, claimed_name = ?3,
                                claimed_username = ?4, language = ?5, code_expires_at = ?6 WHERE id = ?1",
                    )?
                    .execute((
                        offer.row,
                        claim.telegram_user_id,
                        name,
                        username,
                        language,
                        tx.now().plus(PATIENCE),
                    ))?;
                    // The page Telegram is open and waits for this: it loads itself again and shows Allow and Refuse.
                    tx.emit(offer.user, Live::Resync);
                }
                let user = guest::describe(tx, claim.telegram_user_id, Some(offer.row))?;
                Ok(user.ok_or(StoreError::NotFound("the link"))?)
            })
            .await
    }

    /// The links of an account that are not ended: linked ones, and one that waits.
    pub async fn telegram_links(&self, who: &Customer) -> Result<Vec<LinkView>, KeyError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = "SELECT l.public_id, l.state, l.claimed_name, l.cap, l.cap_period, k.public_id, l.linked_at,
                                  l.blocked_at IS NOT NULL, l.claimed_username
                           FROM telegram_links l
                           LEFT JOIN api_keys k ON k.id = l.api_key_id AND k.state <> 'deleted'
                           WHERE l.user_id = ?1 AND (l.state = 'linked'
                                 OR (l.state IN ('offered', 'claimed') AND l.code_expires_at > ?2))
                           ORDER BY l.id DESC";
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((user, c.now()), |r| {
                    Ok(LinkView {
                        id: r.get(0)?,
                        state: r.get(1)?,
                        name: r.get(2)?,
                        cap: r.get(3)?,
                        cap_period: r.get::<_, Word<_>>(4)?.0,
                        key: r.get(5)?,
                        linked_at: r.get(6)?,
                        is_blocked: r.get(7)?,
                        username: r.get(8)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// The customer read the Telegram name on the website and pressed Allow (step 3): now the key is made, and a mail goes
    /// out. A Telegram user who was linked to another account moves over.
    pub async fn allow_telegram(&self, visit: &Visit, id: Id<Tgl>) -> Result<(), KeyError> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let user = visit.customer.user;
                may_open(tx, &visit, CONFIRMED_FOR_ALLOW)?;
                let (row, person, cap, period) = claimed(tx, user, id)?;
                for old in links(tx, "l.telegram_user_id = ?1 AND l.state = 'linked'", person)? {
                    end(tx, &old, "linked_again", None)?;
                }
                room(tx, user)?;
                let recipe = Recipe::new(user, KeyKind::Telegram, key_name(tx, user)?, cap, period);
                let (key, _) = make(tx, recipe, Id::random())?;
                link(tx, row, key, &visit)?;
                event(tx, user, kind::TELEGRAM_LINKED, Some(&visit.network), &json!({"id": id}))?;
                let notice = Notice::TelegramLinked { at: tx.now(), cap_idr_micro: cap, cap_period: period };
                outbox::push(tx, To::Customer(user), &notice, &format!("telegram:{id}"))?;
                Ok(())
            })
            .await
    }

    /// Whether this link was ever one of this account. A page tells "that was too late" only then; for everybody else there
    /// is no such link.
    pub async fn had_telegram(&self, who: &Customer, id: Id<Tgl>) -> Result<bool, StoreError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = "SELECT EXISTS (SELECT 1 FROM telegram_links WHERE public_id = ?1 AND user_id = ?2)";
                Ok(c.prepare_cached(sql)?.query_row((id, user), |r| r.get(0))?)
            })
            .await
    }

    /// Refuses a claimed link, takes back an offer, or disconnects a linked one with its key.
    pub async fn end_telegram(&self, visit: &Visit, id: Id<Tgl>) -> Result<(), KeyError> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let all = links(tx, "l.user_id = ?1 AND l.state <> 'ended'", visit.customer.user.0)?;
                let link = all.iter().find(|link| link.id == id).ok_or(KeyError::NotFound)?;
                if link.key.is_none() && !is_linked(tx, link.row)? {
                    return Ok(withdraw(tx, link.row)?);
                }
                Ok(end(tx, link, "removed", Some(&visit.network))?)
            })
            .await
    }
}

/// A user name as Telegram has them: letters, digits and underscores. Anything else is no user name and is not shown as one.
fn username(typed: &str) -> Option<String> {
    let name = typed.trim().trim_start_matches('@');
    let is_one = (1..=32).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    is_one.then(|| name.to_owned())
}

/// `Telegram`, then `Telegram 2`: the Telegram name is forgotten after Allow, so the keys tell the links apart.
fn key_name(tx: &Tx, user: UserId) -> Result<String, StoreError> {
    let sql = "SELECT name FROM api_keys WHERE user_id = ?1 AND kind = 'telegram' AND state <> 'deleted'";
    let mut statement = tx.prepare_cached(sql)?;
    let taken = statement.query_map([user], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
    let name = |n: usize| if n == 1 { "Telegram".to_owned() } else { format!("Telegram {n}") };
    Ok((1..=taken.len() + 1).map(name).find(|name| !taken.contains(name)).unwrap_or_else(|| name(1)))
}

fn claimed(tx: &Tx, user: UserId, id: Id<Tgl>) -> Result<(i64, i64, Micros, CapPeriod), KeyError> {
    let sql = "SELECT id, telegram_user_id, cap, cap_period FROM telegram_links
               WHERE public_id = ?1 AND user_id = ?2 AND state = 'claimed' AND code_expires_at > ?3";
    let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get::<_, Word<_>>(3)?.0));
    tx.prepare_cached(sql)?.query_row((id, user, tx.now()), read).optional()?.ok_or(KeyError::NotFound)
}

fn link(tx: &Tx, row: i64, key: KeyId, visit: &Visit) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE telegram_links SET state = 'linked', api_key_id = ?2, linked_at = ?3, country = ?4, claimed_name = NULL,
                claimed_username = NULL, code_hash = NULL, code_expires_at = NULL WHERE id = ?1",
    )?
    .execute((row, key, tx.now(), visit.network.country))?;
    Ok(())
}

fn withdraw(tx: &Tx, row: i64) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE telegram_links SET state = 'ended', ended_at = ?2, code_hash = NULL, claimed_name = NULL,
                claimed_username = NULL WHERE id = ?1",
    )?
    .execute((row, tx.now()))?;
    Ok(())
}

/// At most three Telegram users per account.
fn room(tx: &Tx, user: UserId) -> Result<(), KeyError> {
    let sql = "SELECT count(*) FROM telegram_links WHERE user_id = ?1 AND state = 'linked'";
    let linked: u32 = tx.prepare_cached(sql)?.query_row([user], |r| r.get(0))?;
    if linked < MOST {
        return Ok(());
    }
    Err(KeyError::TooMany("This account is connected to 3 Telegram accounts. Disconnect one first."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_masked_whatever_its_length() {
        assert_eq!(masked("budi"), "b***i");
        assert_eq!(masked("bo"), "b***o");
        assert_eq!((masked("b"), masked("")), ("***".to_owned(), "***".to_owned()));
    }

    #[test]
    fn only_a_user_name_of_telegram_is_one() {
        assert_eq!((username("@rina_k"), username("rina")), (Some("rina_k".to_owned()), Some("rina".to_owned())));
        for odd in ["", "@", "a b", "rina)", "r\u{2800}", &"x".repeat(33)] {
            assert_eq!(username(odd), None, "{odd:?}");
        }
    }
}
