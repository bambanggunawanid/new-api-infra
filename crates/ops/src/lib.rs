//! The operator's console.

use blance_ui::TemplateSet;

/// Every template of this crate. A file that is missing here fails the test in `tests/pages.rs`.
pub static TEMPLATES: TemplateSet = blance_ui::templates!("ops":
    "customers/list.html",
    "money/order.html",
    "today.html",
);
