//! Requests: the list with its filters, one request, and what stopped it (PAR-063 to PAR-072).

mod causes;
mod chart;
mod detail;
mod filter;
mod list;
mod words;

use blance_common::Req;
use blance_ui::Section;
use serde::Serialize;

use crate::base::{Console, Named, Outcome, Pages, Sent, Who as _};
use crate::live::{self, View};
use detail::Detail;

pub(crate) fn pages() -> Pages {
    Pages::new().get("/app/requests", list::page).get("/app/requests/{id}", page).post("/app/requests/{id}/stop", stop)
}

#[derive(Serialize)]
struct Shown {
    back: String,
    detail: Detail,
}

/// One request on its own page (PAR-066, PAR-068).
async fn page(who: Console, named: Named<Req>) -> Outcome {
    let id = named.id()?;
    let customer = who.customer().clone();
    let shell = who.page("Request").section(Section::Requests).live(live::address(&who, View::Whole));
    let read = who.web().store.read(move |c| blance_views::request(c, &customer, id)).await;
    let (shell, found) = shell.need("This request", read).await?;
    let detail = Detail::new(found, &who.customer().zone);
    // Back to the list with its filters, when that was the page before.
    let back = who.came_from(&format!("/app/requests/{id}"), "/app/requests");
    let back = if back.starts_with("/app/requests?") { back } else { "/app/requests".to_owned() };
    Ok(shell.show("web/requests/request.html", Shown { back, detail }).await)
}

/// Ends one running request. What was written until then is charged.
async fn stop(named: Named<Req>, form: Sent<Console, ()>) -> Outcome {
    let id = named.id()?;
    let runs = form.who.web().accounts.stop_request(&form.who.visit, id).await?;
    let says = if runs {
        "The request is being stopped. What was written until then is charged."
    } else {
        "This request had ended already."
    };
    Ok(form.who.done(&format!("/app/requests/{id}"), says))
}
