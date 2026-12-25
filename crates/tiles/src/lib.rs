//! Money drawn as a floor of tiles.
//!
//! One tile is one fixed amount. Every API key lays its own pattern as it spends, gold is what is left. The web
//! pages, the command line, the desktop app and the Telegram bot all draw the same geometry from this crate.
//!
//! * [`Account`] is the data, [`Floor::lay`] turns it into tiles for one [`Place`].
//! * [`Scale`] and [`Strip`] draw caps, one key and one request; [`Line`] is the thin strip under a page header;
//!   [`Adding`] shows credit that is about to be bought; [`Month`] is the operator's floor.
//! * [`Slot`] gives every key its [`Motif`], [`Colour`] and letter.
//! * [`svg`], [`cells`] and (feature `png`) [`png`] turn geometry into output, [`mark`] is the brand mark.
//!
//! Everything here is a pure function: no clock, no files, no network. Positions are whole tiles.

mod add;
pub mod cells;
pub mod colour;
mod day;
mod floor;
mod hero;
mod lay;
pub mod mark;
mod motif;
mod pixel;
#[cfg(feature = "png")]
pub mod png;
mod shape;
mod share;
mod slot;
mod strip;
pub mod svg;

pub use add::{AddError, Adding};
pub use colour::{Colour, Rgb, Swatch, Theme};
pub use day::{Day, Lang};
pub use floor::{
    Account, DayRow, Floor, Forecast, KeyId, Label, LabelRule, MAX_DAYS, OWN_PATTERNS, Place, Run, Share, Spend,
    UNNAMED, When, first_day,
};
pub use hero::{Breakpoint, HeroLayout, Space, hero, number_width};
pub use lay::{Area, Rect, Way, lay, outline};
pub use motif::{Detail, Motif};
pub use shape::{Shape, Step, Tone};
pub use share::{Steps, share, tile_count, unit};
pub use slot::{Fill, Slot};
pub use strip::{Break, Cap, Line, Month, Part, Scale, Strip, Tick, daily, request, runner};
