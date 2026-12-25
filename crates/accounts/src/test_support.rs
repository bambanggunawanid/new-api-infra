//! For tests of other crates: act as somebody without signing in. The feature `test-support` is only ever asked for by
//! `blance-testkit`, which no program depends on.
#![allow(clippy::expect_used, clippy::panic, reason = "only tests call this, and they must end with the reason")]

use blance_common::{Ms, Network, OperatorId, UserId, random_base62};
use blance_store::{Conn, StoreError};

use crate::{Customer, Operator, OpsVisit, SessionId, StepUp, Visit};

/// The customer in a row of `users`.
pub fn customer(c: &Conn, user: UserId) -> Result<Customer, StoreError> {
    Customer::load(c, user)?.ok_or(StoreError::NotFound("the customer"))
}

/// A page view of this customer, who signed in at `auth_at`. The session has no row.
pub fn visit(customer: Customer, auth_at: Ms, network: Network) -> Visit {
    Visit { customer, session: SessionId(random_base62(22)), auth_at, network, set_cookies: Vec::new() }
}

/// The operator in a row of `operators`.
pub fn operator(c: &Conn, row: OperatorId) -> Result<Operator, StoreError> {
    Operator::load(c, row)?.ok_or(StoreError::NotFound("the operator"))
}

/// A page view of this operator, who signed in at `auth_at` from inside the private network.
pub fn ops_visit(operator: Operator, auth_at: Ms) -> OpsVisit {
    OpsVisit {
        tailnet_login: Some(format!("{}@example.com", operator.name)),
        operator,
        session: SessionId(random_base62(22)),
        auth_at,
        tailnet_ip: "100.64.0.9".to_owned(),
        set_cookies: Vec::new(),
    }
}

/// What a fresh code of this operator's second factor gives.
pub const fn step_up(operator: &Operator) -> StepUp {
    StepUp { operator: operator.row }
}
