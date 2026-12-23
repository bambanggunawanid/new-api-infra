//! The customer's pages: sign-in and console.

use blance_ui::TemplateSet;

/// Every template of this crate. A file that is missing here fails the test in `tests/pages.rs`.
pub static TEMPLATES: TemplateSet = blance_ui::templates!("web":
    "auth/code.html",
    "auth/frame.html",
    "auth/login.html",
    "auth/signup.html",
    "build/connect.html",
    "build/first_call.html",
    "build/prices.html",
    "build/tabs.html",
    "build/try.html",
    "find/page.html",
    "home/floor.html",
    "home/held.html",
    "home/new.html",
    "home/page.html",
    "home/status.html",
    "keys/delete.html",
    "keys/key.html",
    "keys/list.html",
    "keys/new.html",
    "keys/raise.html",
    "live/balance.html",
    "live/refused.html",
    "live/running.html",
    "live/settled.html",
    "money/page.html",
    "money/payment.html",
    "requests/detail.html",
    "requests/list.html",
    "requests/request.html",
);
