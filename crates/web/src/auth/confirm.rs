//! `/confirm?next=…`: the password or a code once more, before something that needs it. Good for 15 minutes.

use axum::extract::Query;
use blance_accounts::people::return_to;
use serde::{Deserialize, Serialize};

use super::side::Side;
use crate::base::{Outcome, Proof, Sent, SignedIn, Who as _};

const MINUTES: u64 = 15;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Next {
    next: String,
}

#[derive(Serialize)]
struct Shown {
    door: &'static str,
    side: Side,
    username: String,
    next: String,
    proof: Proof,
}

pub(super) async fn page(who: SignedIn, Query(asked): Query<Next>) -> Outcome {
    let next = return_to(&asked.next).unwrap_or_else(|| "/app/account".to_owned());
    match who.proof_if_older(MINUTES).await? {
        None => Ok(who.go(&next)),
        Some(proof) => {
            let shown = Shown { door: "out", side: Side::Own, username: who.customer().username.clone(), next, proof };
            Ok(who.page("Confirm that it is you").step().show("web/auth/confirm.html", shown).await)
        }
    }
}

pub(super) async fn send(form: Sent<SignedIn, Next>) -> Outcome {
    let who = form.who;
    let next = return_to(&form.fields.next).unwrap_or_else(|| "/app/account".to_owned());
    let Some(mut proof) = who.proof_if_older(MINUTES).await? else { return Ok(who.go(&next)) };
    if proof.error.is_none() {
        proof.error = Some(if proof.with == "code" { "Enter a code." } else { "Enter your password." }.to_owned());
    }
    let shown = Shown { door: "out", side: Side::Own, username: who.customer().username.clone(), next, proof };
    Ok(who.page("Confirm that it is you").step().wrong("web/auth/confirm.html", shown).await)
}
