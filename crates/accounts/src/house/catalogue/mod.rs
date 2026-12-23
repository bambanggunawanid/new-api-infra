//! What is sold and who serves it, from the writing side: providers with their keys, models, prices, routes (PAR-144 to
//! PAR-161). Owners only. Everything read here comes back through [`Store::catalogue`](blance_store::Store::catalogue).
//!
//! `seen` in these functions is what the page showed when it was opened: `updated_at` of the row, or the newest price. When
//! somebody else has changed it since, nothing happens ([`OpsError::Changed`](super::OpsError::Changed)).

mod address;
mod helper;
mod model;
mod price;
mod provider;
mod provider_key;
mod provider_state;
mod route;

use blance_common::Ms;

pub use helper::{DollarPrice, Helped, from_dollars};
pub use model::{ModelChange, NewModel};
pub use price::{NewPrice, PriceStep, compare_prices, is_below_cost};
pub(crate) use provider::take_over;
pub use provider::{NewProvider, ProviderChange, ProviderDetail};
pub use provider_key::NewProviderKey;
pub use route::{NewRoute, RouteChange};

/// The next `updated_at` of a row: always later than the last one, also when two changes fall into one millisecond, because
/// it is the version that pages send back.
fn next_version(now: Ms, old: Ms) -> Ms {
    now.max(Ms::new(old.get() + 1))
}
