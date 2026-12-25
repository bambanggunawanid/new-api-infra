use blance_common::{Country, Dev, Id, Ms, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Scope};
use blance_store::names::{ClientProgram, Flow, Word};
use blance_store::{Conn, Tx};

use super::end::EXPIRED;
use super::{DEVICE_LIFE, Ended, IDLE, LISTED, MOST, MadeKey, SEEN, made_keys, read_scopes};
use crate::house::KeyError;
use crate::house::keys::{CONFIRMED_FOR_SECRETS, check_cap};
use crate::house::standing::may_open;
use crate::{Accounts, Customer, TokenKind, Visit};

/// What the customer chose on an approval page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allow {
    /// How much this device may spend: the cap of its own key, and its allowance.
    pub cap: Micros,
    pub period: CapPeriod,
    /// Code flow: the box "may also make and change keys". It is not ticked by itself.
    pub keys_write: bool,
    /// Code flow: the box "yes, this machine is in …", shown when the program is in another country than the browser.
    pub same_person: bool,
}

/// A program that is signed in, or was until lately, for the page Devices.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceView {
    pub id: Id<Dev>,
    pub client: ClientProgram,
    pub flow: Flow,
    pub name: String,
    pub scopes: Vec<Scope>,
    pub allowance: Micros,
    pub allowance_period: CapPeriod,
    pub created_at: Ms,
    pub last_seen_at: Ms,
    /// It is signed out then at the latest, or when it is not used until then.
    pub ends_at: Ms,
    /// `None`: signed in. Ended ones are listed for 90 days.
    pub ended: Option<Ended>,
    /// What it made and what is not deleted. [`Accounts::stop_device_keys`] pauses all of them but its own.
    pub keys: Vec<MadeKey>,
}

/// A program that the customer has allowed and that has not fetched its token yet, for the page Devices.
/// [`Accounts::deny_code`] sends it away.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaitingProgram {
    pub id: String,
    pub client: ClientProgram,
    pub flow: Flow,
    /// The name the program *claims* to have.
    pub name: String,
    /// The network it asked from, and its country.
    pub network: String,
    pub country: Option<Country>,
    pub allowance: Micros,
    pub allowance_period: CapPeriod,
    /// It can come until then.
    pub expires_at: Ms,
}

/// What must hold before any program is let in. The confirmation is younger than 15 minutes.
pub(super) fn may_approve(tx: &Tx, visit: &Visit, allow: &Allow) -> Result<(), KeyError> {
    check_cap(allow.cap).map_err(|field| KeyError::Wrong(vec![field]))?;
    if count(tx, visit.customer.user)? >= MOST {
        return Err(KeyError::TooMany("This account has 50 signed-in devices. Remove one that is not used any more."));
    }
    may_open(tx, visit, CONFIRMED_FOR_SECRETS)
}

/// Devices that are signed in now.
pub(super) fn count(c: &Conn, user: UserId) -> Result<u32, KeyError> {
    let sql = format!(
        "SELECT count(*) FROM devices WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2 AND {SEEN} > ?3"
    );
    Ok(c.prepare_cached(&sql)?.query_row((user, c.now(), c.now().minus(IDLE)), |r| r.get(0))?)
}

impl Accounts {
    /// The programs that are signed in, the one used last first; then those that ended in the last 90 days.
    pub async fn devices(&self, who: &Customer) -> Result<Vec<DeviceView>, KeyError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = format!(
                    "WITH mine AS (SELECT *, {SEEN} AS seen FROM devices WHERE user_id = ?1),
                          timed AS (SELECT *, min(expires_at, seen + ?3) AS until FROM mine)
                     SELECT id, public_id, client, flow, name, scopes, allowance, allowance_period, created_at, seen, until,
                            coalesce(ended_at, iif(until <= ?2, until, NULL)) AS ended,
                            coalesce(end_reason = ?5, 1)
                     FROM timed WHERE ended IS NULL OR ended > ?4
                     ORDER BY ended IS NOT NULL, ended DESC, seen DESC, id DESC LIMIT 200"
                );
                let mut keys = made_keys(c, user, TokenKind::Device)?;
                let mut statement = c.prepare_cached(&sql)?;
                let idle = i64::try_from(IDLE.as_millis()).unwrap_or(i64::MAX);
                let rows = statement.query_map((user, c.now(), idle, c.now().minus(LISTED), EXPIRED), |r| {
                    let (scopes, ended, by_time): (String, Option<Ms>, bool) = (r.get(5)?, r.get(11)?, r.get(12)?);
                    Ok(DeviceView {
                        keys: keys.remove(&r.get(0)?).unwrap_or_default(),
                        id: r.get(1)?,
                        client: r.get(2)?,
                        flow: r.get(3)?,
                        name: r.get(4)?,
                        scopes: read_scopes(&scopes),
                        allowance: r.get(6)?,
                        allowance_period: r.get::<_, Word<_>>(7)?.0,
                        created_at: r.get(8)?,
                        last_seen_at: r.get(9)?,
                        ends_at: r.get(10)?,
                        ended: ended.map(|at| Ended { at, by_time }),
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Programs that were allowed and have not come yet.
    pub async fn waiting_programs(&self, who: &Customer) -> Result<Vec<WaitingProgram>, KeyError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = "SELECT id, client, flow, device_name, ip, country, cap, cap_period, expires_at
                           FROM device_requests WHERE user_id = ?1 AND state = 'approved' AND expires_at > ?2
                           ORDER BY created_at DESC LIMIT 50";
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((user, c.now()), |r| {
                    Ok(WaitingProgram {
                        id: r.get(0)?,
                        client: r.get(1)?,
                        flow: r.get(2)?,
                        name: r.get(3)?,
                        network: r.get(4)?,
                        country: r.get(5)?,
                        allowance: r.get(6)?,
                        allowance_period: r.get::<_, Word<_>>(7)?.0,
                        expires_at: r.get(8)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }
}

/// When a device that signs in now ends for good.
pub(super) fn end_of_life(now: Ms) -> Ms {
    now.plus(DEVICE_LIFE)
}
