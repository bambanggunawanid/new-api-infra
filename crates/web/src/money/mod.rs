//! Money: add credit, one payment, the statement, top-up codes (PAR-074 to PAR-094, 40-payments.md).

mod books;
mod buys;
mod methods;
mod order;
mod page;
mod words;

use crate::base::Pages;

pub(crate) use buys::ANSWER;

pub(crate) fn pages() -> Pages {
    Pages::new()
        .get("/app/money", page::page)
        .post("/app/money", page::start)
        .post("/app/money/redeem", page::redeem)
        .get("/app/money/{order}", order::page)
        .post("/app/money/{order}/cancel", order::cancel)
}
