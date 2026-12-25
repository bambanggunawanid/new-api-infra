//! What the app knows, as plain data, and the one function that changes it. No window, no files, no network.
//!
//! [`State`] is everything the window shows. [`State::take`] takes one [`Input`] (something the customer did, something
//! the engine reported, or a timer that ran out) and answers with [`Effect`]s: what the rest of the app must do now.

mod account;
mod asked;
mod chat;
mod clean;
mod draft;
mod find;
mod floor;
mod ids;
mod input;
mod notice;
mod pages;
pub mod palette;
mod preset;
mod reduce;
mod settings;
mod state;
#[cfg(test)]
mod tests;
mod when;
mod words;

pub use account::{Account, Session, SignIn, Update};
pub use asked::{front, is_short, lines, passages};
pub use chat::{Answer, Conversation, End, Failure, Message, Part, Phase, Receipt, Refusal, Said, title_from};
pub use clean::one_line;
pub use draft::{Before, Draft, FileKind, FileRef, FileTrouble, MAX_ALL_FILES, MAX_FILE, Place, kind_of};
pub use find::{Hit, find_all};
pub use floor::{Drawn, draw};
pub use ids::{ConversationId, MessageId, Mint, PresetId};
pub use input::{Act, Effect, Export, Input, Say, Step, Timer};
pub use notice::{KeySecret, Notice};
pub use pages::{Kind, Page, Pages};
pub use palette::{Item, Palette};
pub use preset::Preset;
pub use settings::{Looks, Settings, TEXT_SIZES};
pub use state::{Blocked, Finding, Found, KeyForm, Overlay, Quick, Short, State, View};
pub use when::{clock, day_of, moment, until};
pub use words::Words;

pub use blance_tiles::Lang;
