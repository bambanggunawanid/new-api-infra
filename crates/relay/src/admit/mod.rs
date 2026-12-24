//! What happens before a provider is chosen: who asks, whether they ask too much, and the body of the request.

mod body;
pub(crate) mod budget;
mod caller;
mod guests;
mod minute;
mod parcel;

pub(crate) use body::{Upload, read};
pub(crate) use caller::{Caller, Found, Known, find};
pub(crate) use guests::{Booked, CounterFull, Guest, Guests, Turn};
pub(crate) use parcel::Parcel;
