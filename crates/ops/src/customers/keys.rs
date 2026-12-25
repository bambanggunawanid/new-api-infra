//! Stopping one key of a customer, and allowing it again (PAR-138). The key itself is never shown to an operator.

use axum::extract::Path;
use blance_accounts::Field;
use blance_common::{Id, Key};

use super::{find, href, link, may_lift, sheet};
use crate::act::{Done, Input, Review, Show, checked, note, run};
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::fields::Fields;

pub(super) async fn change(desk: Desk, Path((id, key, change)): Path<(String, String, String)>) -> Answer {
    let page = find(&desk, &id).await?;
    let who = &page.who;
    let key: Id<Key> = key.parse().map_err(|_| Fault::NotFound)?;
    let row = &page.keys.iter().find(|row| row.key.id == key).ok_or(Fault::NotFound)?.key;
    let shown = Show::Code(format!("{}…{}", row.prefix, row.last4));
    match change.as_str() {
        "stop" => {
            let sheet = sheet(who, format!("Stop the key {}", row.name), "")
                .ask(Input::area("reason", "What the customer reads").hint("One or two sentences for the mail."))
                .note("Only operators see it.")
                .next("Review the stop")
                .says("Requests with this key are refused from now on, and running ones stop. The other keys go on. The customer cannot resume it themselves.");
            let review = |form: &Fields| {
                let mut wrong = Vec::new();
                let note = note(form, &mut wrong);
                if form.get("reason").chars().count() < 3 {
                    wrong.push(Field::new("reason", "Write 3 to 500 characters. The customer reads this."));
                }
                let review = Review::new(format!("Stop the key {}?", row.name), "Stop the key")
                    .fact("Customer", link(who))
                    .fact("Key", shown.clone())
                    .change("State", "May send requests", "Stopped by us")
                    .fact("The customer reads", form.get("reason"))
                    .fact("Note", note)
                    .danger();
                checked(review, wrong)
            };
            run(&desk, sheet, review, async |form, by| {
                let (reason, note) = (form.get("reason").to_owned(), form.get("note").to_owned());
                desk.ops.accounts.block_key(by, who.id, key, reason, note).await?;
                Ok(Done::to(href(who.id), format!("The key {} is stopped.", row.name)))
            })
            .await
        }
        "allow" => {
            may_lift(&desk, "key.blocked", "key", key.to_string()).await?;
            let sheet = sheet(who, format!("Let the key {} work again?", row.name), "")
                .fact("Customer", link(who))
                .fact("Key", shown)
                .note("Why it is safe again.")
                .says("A key that was found in public never works again: whoever copied it still has it.")
                .at_once();
            let review = |_: &_| {
                Ok(Review::new("", "Allow the key")
                    .change("State", "Stopped by us", "May send requests")
                    .code("Letting a stopped key work again needs one."))
            };
            run(&desk, sheet, review, async |form, by| {
                desk.ops.accounts.allow_key(by, who.id, key, form.get("note").to_owned()).await?;
                Ok(Done::to(href(who.id), format!("The key {} may send requests again.", row.name)))
            })
            .await
        }
        _ => Err(Fault::NotFound),
    }
}
