use std::fmt::Write as _;

/// A page could not be rendered. The text is for the log: it names template, line and variable, never page data.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct RenderError(String);

impl From<minijinja::Error> for RenderError {
    fn from(error: minijinja::Error) -> Self {
        let mut text = error.to_string();
        let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(&error);
        while let Some(inner) = cause {
            let _ = write!(text, "; because {inner}");
            cause = inner.source();
        }
        Self(text)
    }
}

/// An error a template author can act on.
pub(crate) fn wrong(text: impl Into<String>) -> minijinja::Error {
    minijinja::Error::new(minijinja::ErrorKind::InvalidOperation, text.into())
}
