//! Money: add credit, one payment, the statement, top-up codes (PAR-074 to PAR-094, 40-payments.md).

mod books;
mod buys;
mod methods;
mod order;
mod page;
mod words;

use crate::base::Pages;

pub(crate) use buys::ANSWER;

/// The way of a payment as people say it: `BNI virtual account`.
pub(crate) fn way_name(method: blance_store::names::PayMethod, channel: Option<&str>) -> String {
    methods::way(method, channel).name
}

pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/app/money", page::page)
        .post("/app/money", page::start)
        .post("/app/money/redeem", page::redeem)
        .get("/app/money/{order}", order::page)
        .post("/app/money/{order}/cancel", order::cancel)
}
