//! Asking a model, in Anthropic's format: the question, the stream of the answer, what it cost, and what happens when the
//! connection breaks.

mod answer;
mod lost;
mod models;
mod preview;
mod question;

pub use answer::{Answer, Finished, Part, Stop};
pub use lost::{Cost, Lost, Why, cost_of};
pub use models::{ModelName, Models};
pub use preview::{Preview, longest_for};
pub use question::{Question, Role, Turn, usual_longest};
