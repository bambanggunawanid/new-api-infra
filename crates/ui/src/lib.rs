//! Everything the pages of this product have in common: the template engine, the shells, the components, styles, fonts,
//! the one script, asset addresses and security headers. No I/O: a page is a pure function of its data.
//!
//! * [`Engine`] renders a template of a [`TemplateSet`] with a [`Page`] (what the shell needs) and the page's own data.
//! * Templates show numbers, dates and drawings only through the filters and functions of this crate, so an amount looks
//!   the same everywhere. They are listed below; `ui/guide.html` shows every component with the line that makes it.
//! * [`Assets`] serves styles, fonts and the script under addresses that change with their content.
//! * [`headers`] is the one place that decides the security headers of a page.
//! * `check` (feature `check`) holds the rules every page has to pass and reads sample data.
//!
//! # Filters
//!
//! * Amounts in micro-rupiah: `rupiah`, `rupiah_signed`, `rupiah_exact` (with sen), `price`, `digits` (no "Rp"), `brief`,
//!   `axis` ("26 rb"), `percent(of)`, `size_class` (a class such as `len-9` for large type). Whole rupiah: `idr`,
//!   `idr_signed`, `idr_digits`, `rate`.
//! * Numbers and words: `count`, `plural(one, many)`, `seconds`, `duration` (milliseconds), `nobreak`, `tie`,
//!   `lower_first`, `whole("e-wallet")` (this word is never broken), `lit` (a line of code with its strings marked).
//! * Times, all in the zone of the page: `time`, `clock`, `day`, `weekday`, `day_number`, `day_long`, `day_head`,
//!   `day_word`, `date`, `last_day`, `short_date`, `iso`, `is_today`, `when`, `at`, `on`, `ago`, `left_until`, `lasts`.
//!
//! # Functions
//!
//! * `asset(name)`, `form_token()`, `classes(…)`, `with_query(path, name=value)`, `zone_label()`.
//! * Tiles: `tile(slot or "gold", px)`, `home_floor`, `bare_floor`, `credit_line`, `cap_scale`, `runner`, `request_strip`,
//!   `day_columns`, `adding`, `gold`, `arrived`, `month_floor`, `share_strip`, `capped`, `letter`, `mark`.
//! * Charts: `skyline`, `takings`, `reached`, `time_bar`, `time_line`, `spark`, `squares`, `qr`.

mod assets;
mod capped;
mod charts;
#[cfg(feature = "check")]
pub mod check;
mod dates;
mod draw;
mod engine;
mod error;
mod filters;
pub mod headers;
mod letter;
mod page;
mod side;

pub use assets::{Asset, Assets, StaticFile, minify_css, minify_js};
pub use engine::{Engine, Mail, Source, TemplateSet};
pub use error::RenderError;
pub use letter::{Amount, Letter, letter};
pub use page::{Banner, Buy, Flash, Money, OpsCounts, Page, Person, Section, Site, SpentBy, ThemeChoice};

/// The layouts, components and message pages of this crate. Every [`Engine`] has them.
pub static TEMPLATES: TemplateSet = templates!("ui":
    "ui/guide.html",
    "ui/layouts/base.html",
    "ui/layouts/console.html",
    "ui/layouts/site.html",
    "ui/layouts/message.html",
    "ui/layouts/ops.html",
    "ui/layouts/letter.html",
    "ui/layouts/mail.html",
    "ui/layouts/mail.txt",
    "ui/mail/code.html",
    "ui/mail/code.txt",
    "ui/mail/notice.html",
    "ui/mail/notice.txt",
    "ui/message/not_found.html",
    "ui/message/maintenance.html",
    "ui/parts/act.html",
    "ui/parts/code.html",
    "ui/parts/form.html",
    "ui/parts/key.html",
    "ui/parts/list.html",
    "ui/parts/money.html",
    "ui/parts/page.html",
    "ui/parts/request.html",
    "ui/parts/state.html",
    "ui/parts/table.html",
);
