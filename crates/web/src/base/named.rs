//! Ids in an address: `/app/keys/{id}`.

use std::convert::Infallible;

use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;
use blance_common::Id;

use super::answer::Answer;

/// The id that stands in the address of a page. Whatever is no id names nothing: 404, like an id that nobody has. It is
/// read by the handler, after the form was checked.
pub struct Named<K>(Option<Id<K>>);

impl<K> Named<K> {
    pub fn id(self) -> Result<Id<K>, Answer> {
        self.0.ok_or_else(Answer::not_found)
    }
}

impl<S, K> FromRequestParts<S> for Named<K>
where
    S: Send + Sync,
    Id<K>: std::str::FromStr,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Infallible> {
        let text = Path::<String>::from_request_parts(parts, state).await.ok();
        Ok(Self(text.and_then(|Path(text)| text.parse().ok())))
    }
}
