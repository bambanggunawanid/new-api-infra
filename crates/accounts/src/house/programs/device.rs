use blance_common::{Country, Dev, Id, Key, Ms, UserId};
use blance_money::Micros;
use blance_shapes::{CapPeriod, Scope};
use blance_store::names::{ClientProgram, Flow, Word};
use blance_store::{Conn, Tx};

use super::{DEVICE_LIFE, IDLE, MOST, SEEN, read_scopes};
use crate::house::KeyError;
use crate::house::keys::{CONFIRMED_FOR_SECRETS, check_cap};
use crate::house::standing::may_open;
use crate::{Accounts, Customer, Visit};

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

/// A signed-in program, for the page Devices.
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
    /// It is signed out then at the latest.
    pub ends_at: Ms,
    /// The key it spends with, unless that was deleted.
    pub key: Option<Id<Key>>,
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
    /// The programs that are signed in, the one used last first.
    pub async fn devices(&self, who: &Customer) -> Result<Vec<DeviceView>, KeyError> {
        let user = who.user;
        self.store()
            .read(move |c| {
                let sql = format!(
                    "SELECT public_id, client, flow, name, scopes, allowance, allowance_period, created_at, {SEEN},
                            expires_at,
                            (SELECT k.public_id FROM api_keys k
                             WHERE k.device_id = devices.id AND k.kind = 'device' AND k.state <> 'deleted' LIMIT 1)
                     FROM devices WHERE user_id = ?1 AND ended_at IS NULL AND expires_at > ?2 AND {SEEN} > ?3
                     ORDER BY 9 DESC, id DESC"
                );
                let mut statement = c.prepare_cached(&sql)?;
                let rows = statement.query_map((user, c.now(), c.now().minus(IDLE)), |r| {
                    let (scopes, seen, end): (String, Ms, Ms) = (r.get(4)?, r.get(8)?, r.get(9)?);
                    Ok(DeviceView {
                        id: r.get(0)?,
                        client: r.get(1)?,
                        flow: r.get(2)?,
                        name: r.get(3)?,
                        scopes: read_scopes(&scopes),
                        allowance: r.get(5)?,
                        allowance_period: r.get::<_, Word<_>>(6)?.0,
                        created_at: r.get(7)?,
                        last_seen_at: seen,
                        ends_at: end.min(seen.plus(IDLE)),
                        key: r.get(10)?,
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
