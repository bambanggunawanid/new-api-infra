use blance_common::{Ms, OperatorId};
use blance_store::Tx;
use blance_store::journal::ClosedKind;
use blance_store::names::{OperatorState, Subject};
use rusqlite::OptionalExtension as _;
use serde_json::json;

use super::act::{Acting, Told};
use super::{By, session};
use crate::house::OpsError;
use crate::people::factor;
use crate::{Accounts, Role};

/// An operator in the list of the page Operators.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OperatorView {
    pub name: String,
    pub role: Role,
    pub state: OperatorState,
    /// The only login of the private network they can come with. `None`: "Tailnet user not checked".
    pub tailnet_login: Option<String>,
    pub has_second_factor: bool,
    pub created_at: Ms,
    pub last_sign_in_at: Option<Ms>,
}

struct Row {
    row: OperatorId,
    role: Role,
    state: OperatorState,
    login: Option<String>,
}

fn find(tx: &Tx, name: &str) -> Result<Row, OpsError> {
    let sql = "SELECT id, role, state, tailnet_login FROM operators WHERE name = ?1";
    let read = |r: &rusqlite::Row<'_>| Ok(Row { row: r.get(0)?, role: r.get(1)?, state: r.get(2)?, login: r.get(3)? });
    tx.prepare_cached(sql)?.query_row([name], read).optional()?.ok_or(OpsError::NotFound("The operator"))
}

/// Somebody must always be able to do what only owners can. Whoever cannot do it now, such as staff or an owner who was only
/// invited, is not missed.
fn keep_an_owner(tx: &Tx, without: OperatorId) -> Result<(), OpsError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM operators WHERE role = 'owner' AND state = 'active' AND id <> ?1)
                   OR NOT EXISTS (SELECT 1 FROM operators WHERE role = 'owner' AND state = 'active' AND id = ?1)";
    if tx.prepare_cached(sql)?.query_row([without], |r| r.get(0))? {
        return Ok(());
    }
    Err(OpsError::refused("This is the last owner. Invite another one first."))
}

impl Accounts {
    /// Every operator, by name.
    pub async fn operators(&self) -> Result<Vec<OperatorView>, OpsError> {
        self.store()
            .read(|c| {
                let sql = "SELECT o.name, o.role, o.state, o.tailnet_login, t.confirmed_at IS NOT NULL, o.created_at,
                                  o.last_sign_in_at
                           FROM operators o LEFT JOIN totp t ON t.subject = 'operator' AND t.subject_id = o.id
                           ORDER BY o.name";
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((), |r| {
                    Ok(OperatorView {
                        name: r.get(0)?,
                        role: r.get(1)?,
                        state: r.get(2)?,
                        tailnet_login: r.get(3)?,
                        has_second_factor: r.get(4)?,
                        created_at: r.get(5)?,
                        last_sign_in_at: r.get(6)?,
                    })
                })?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Changes the role from the one that the page showed. Owners only, with a fresh code. Counts with the operator's next
    /// click.
    pub async fn set_operator_role(&self, by: By, name: String, seen: Role, role: Role) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let old = dangerous(tx, acting, &name)?;
            if old.role != seen {
                return Err(OpsError::Changed);
            }
            if role != Role::Owner {
                keep_an_owner(tx, old.row)?;
            }
            tx.execute("UPDATE operators SET role = ?2 WHERE id = ?1", (old.row, role))?;
            let told = Told::change(json!({"role": old.role}), json!({"role": role}));
            acting.log(tx, "operator.role_changed", ("operator", &name), told)
        })
        .await
    }

    /// Fixes the login of the private network this operator must come with, or lets any come again (`None`). For oneself
    /// only the login of this visit: a typing error there would lock its author out.
    pub async fn set_operator_login(&self, by: By, name: String, login: Option<String>) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let old = dangerous(tx, acting, &name)?;
            let login = login.map(|text| text.trim().to_lowercase()).filter(|text| !text.is_empty());
            if login.as_ref().is_some_and(|text| text.len() > 200 || text.contains(char::is_whitespace)) {
                return Err(OpsError::wrong("login", "Write the login as the private network shows it."));
            }
            if let (Some(login), Acting::Operator { visit, .. }) = (&login, acting) {
                let here = visit.tailnet_login.as_deref().map(str::to_lowercase);
                if visit.operator.row == old.row && here.as_ref() != Some(login) {
                    let here = here.map_or_else(|| "none".to_owned(), |here| format!("“{here}”"));
                    let says = format!("You are here with {here}. With another login you would be locked out.");
                    return Err(OpsError::wrong("login", says));
                }
            }
            tx.execute("UPDATE operators SET tailnet_login = ?2 WHERE id = ?1", (old.row, &login))?;
            // A login is an address of a person, so the log says only that it changed.
            let word = |login: &Option<String>| if login.is_some() { "fixed" } else { "any" };
            let told = Told::change(json!({"login": word(&old.login)}), json!({"login": word(&login)}));
            acting.log(tx, "operator.login_changed", ("operator", &name), told)
        })
        .await
    }

    /// Switches an operator off: signed out everywhere at once. An invitation switches them on again.
    pub async fn switch_operator_off(&self, by: By, name: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let old = dangerous(tx, acting, &name)?;
            keep_an_owner(tx, old.row)?;
            tx.execute(
                "UPDATE operators SET state = 'off', invite_hash = NULL, invite_expires_at = NULL WHERE id = ?1",
                [old.row],
            )?;
            session::end_all(tx, old.row, None, "off")?;
            tx.closed(ClosedKind::OperatorOff, &name);
            let told = Told::change(json!({"state": old.state}), json!({"state": "off"}));
            acting.log(tx, "operator.off", ("operator", &name), told)
        })
        .await
    }

    /// Removes a lost second factor: by another owner with a fresh code, or on the host. The next sign-in with the password
    /// begins with setting up a new one.
    pub async fn reset_operator_second_factor(&self, by: By, name: String) -> Result<(), OpsError> {
        self.act(by, move |tx, acting| {
            let old = dangerous(tx, acting, &name)?;
            if matches!(acting, Acting::Operator { visit, .. } if visit.operator.row == old.row) {
                return Err(OpsError::refused("Another owner has to do this for you, or the host command."));
            }
            factor::remove(tx, Subject::Operator, old.row.0)?;
            session::end_all(tx, old.row, None, "second_factor")?;
            acting.log(tx, "operator.second_factor_removed", ("operator", &name), Told::default())
        })
        .await
    }
}

/// After a restore: switches everybody off but one owner, whom the person at the console has named. Returns who was switched
/// off.
pub(crate) fn keep_only(tx: &Tx, name: &str) -> Result<Vec<String>, OpsError> {
    let sql = "SELECT name FROM operators WHERE role = 'owner' AND state <> 'off' ORDER BY name";
    let owners: Vec<String> =
        tx.prepare_cached(sql)?.query_map((), |r| r.get(0))?.collect::<Result<_, rusqlite::Error>>()?;
    if !owners.iter().any(|owner| owner == name) {
        let known = if owners.is_empty() { "nobody".to_owned() } else { owners.join(", ") };
        return Err(OpsError::refused(format!("Name an owner who can sign in. In this copy that is {known}.")));
    }
    let sql = "UPDATE operators SET state = 'off', invite_hash = NULL, invite_expires_at = NULL
               WHERE name <> ?1 AND state <> 'off' RETURNING name";
    let mut off: Vec<String> =
        tx.prepare_cached(sql)?.query_map([name], |r| r.get(0))?.collect::<Result<_, rusqlite::Error>>()?;
    off.sort_unstable();
    for name in &off {
        tx.closed(ClosedKind::OperatorOff, name);
    }
    Ok(off)
}

fn dangerous(tx: &Tx, acting: &Acting, name: &str) -> Result<Row, OpsError> {
    acting.owner()?;
    let row = find(tx, name)?;
    acting.stepped()?;
    Ok(row)
}
