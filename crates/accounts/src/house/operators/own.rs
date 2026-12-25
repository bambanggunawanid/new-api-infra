//! What operators do with their own access: the page `/me` (PAR-165).

use blance_common::{Ms, Secret};
use blance_store::names::Subject;
use blance_store::{StoreError, places};
use blance_vault::Purpose;
use serde_json::json;

use super::act::{Acting, Told};
use super::{By, session};
use crate::house::OpsError;
use crate::people::hashing::Line;
use crate::people::{RecoveryCodes, factor};
use crate::{Accounts, OpsVisit};

/// A session of an operator in their own list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpsSessionView {
    pub is_this: bool,
    pub created_at: Ms,
    pub last_seen_at: Ms,
    pub tailnet_ip: String,
    pub tailnet_login: Option<String>,
    pub user_agent: String,
}

impl Accounts {
    /// Signs out here.
    pub async fn ops_sign_out(&self, visit: &OpsVisit) -> Result<(), StoreError> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                tx.execute(
                    "UPDATE operator_sessions SET ended_at = ?2, end_reason = 'signed_out'
                     WHERE id = ?1 AND ended_at IS NULL",
                    (visit.session.as_str(), tx.now()),
                )?;
                Ok(())
            })
            .await
    }

    /// Signs out everywhere else. Returns how many sessions ended.
    pub async fn ops_sign_out_others(&self, visit: &OpsVisit) -> Result<u32, OpsError> {
        self.act(By::operator(visit), |tx, acting| {
            let (operator, session, name) = own(acting)?;
            let ended = session::end_all(tx, operator, Some(session), "signed_out")?;
            acting.log(tx, "operator.others_signed_out", ("operator", name), Told::new(json!({"sessions": ended})))?;
            Ok(ended)
        })
        .await
    }

    /// The open sessions of this operator, newest first, and how many recovery codes are left.
    pub async fn ops_sessions(&self, visit: &OpsVisit) -> Result<(Vec<OpsSessionView>, u32), OpsError> {
        let visit = visit.clone();
        self.store()
            .read(move |c| {
                let sql =
                    "SELECT id = ?2, created_at, last_seen_at, tailnet_ip, tailnet_login, coalesce(user_agent, '')
                           FROM operator_sessions WHERE operator_id = ?1 AND ended_at IS NULL AND expires_at > ?3
                           ORDER BY created_at DESC";
                let mut statement = c.prepare_cached(sql)?;
                let rows = statement.query_map((visit.operator.row, visit.session.as_str(), c.now()), |r| {
                    Ok(OpsSessionView {
                        is_this: r.get(0)?,
                        created_at: r.get(1)?,
                        last_seen_at: r.get(2)?,
                        tailnet_ip: r.get(3)?,
                        tailnet_login: r.get(4)?,
                        user_agent: r.get(5)?,
                    })
                })?;
                let left = factor::recovery_codes_left(c, Subject::Operator, visit.operator.row.0)?;
                Ok((rows.collect::<Result<_, _>>()?, left))
            })
            .await
    }

    /// Changes the operator's own password. Needs a fresh code; all other sessions end.
    pub async fn change_ops_password(
        &self,
        visit: &OpsVisit,
        code: &str,
        password: Secret<String>,
    ) -> Result<(), OpsError> {
        let hashed = self.new_password(Line::Operators, &password, &visit.operator.name, "").await?;
        self.act(By::with_code(visit, code), move |tx, acting| {
            acting.stepped()?;
            let (operator, session, name) = own(acting)?;
            let place = places::operator_password(operator);
            let sealed = tx.seal(Purpose::Customer, &place, hashed.expose().as_bytes())?;
            tx.execute("UPDATE operators SET password_enc = ?2 WHERE id = ?1", (operator, sealed))?;
            session::end_all(tx, operator, Some(session), "password")?;
            acting.log(tx, "operator.password_changed", ("operator", name), Told::default())
        })
        .await
    }

    /// Ten new recovery codes. The old ones stop working. Needs a fresh code.
    pub async fn new_ops_recovery_codes(&self, visit: &OpsVisit, code: &str) -> Result<RecoveryCodes, OpsError> {
        self.act(By::with_code(visit, code), |tx, acting| {
            acting.stepped()?;
            let (operator, _, name) = own(acting)?;
            let codes = factor::make_recovery_codes(tx, Subject::Operator, operator.0)?;
            acting.log(tx, "operator.recovery_codes_made", ("operator", name), Told::default())?;
            Ok(codes)
        })
        .await
    }
}

fn own(acting: &Acting) -> Result<(blance_common::OperatorId, &str, &str), OpsError> {
    match acting {
        Acting::Operator { visit, .. } => Ok((visit.operator.row, visit.session.as_str(), &visit.operator.name)),
        Acting::Host(_) => Err(OpsError::SignedOut),
    }
}
