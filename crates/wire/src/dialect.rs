/// The language a client speaks. It decides the shape of errors, pings and the last frames of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dialect {
    /// Anthropic's Messages format.
    Messages,
    /// OpenAI's Chat Completions, and everything else that is not one of the other two.
    Chat,
    /// OpenAI's Responses. Complete answers look like Chat, a broken stream does not.
    Responses,
}

/// What a request on the API door asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// `/v1/messages`
    Messages,
    /// `/v1/messages/count_tokens`
    CountTokens,
    /// `/v1/chat/completions`
    Chat,
    /// `/v1/responses`
    Responses,
    /// `/v1/embeddings`
    Embeddings,
}

impl Dialect {
    /// The dialect of an answer to this path. `/v1/models` is used by both families: the one that sends
    /// `anthropic-version` gets Anthropic's shape.
    pub fn of(path: &str, anthropic_version: bool) -> Self {
        let mut path = path.strip_prefix("/v1").unwrap_or(path);
        // A base address that already ends in /v1 is the commonest mistake.
        path = path.strip_prefix("/v1").unwrap_or(path);
        let is = |name: &str| path.strip_prefix(name).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        if is("/messages") || (is("/models") && anthropic_version) {
            Self::Messages
        } else if is("/responses") {
            Self::Responses
        } else {
            Self::Chat
        }
    }

    pub(crate) const fn is_messages(self) -> bool {
        matches!(self, Self::Messages)
    }
}

impl Endpoint {
    /// The language of the clients of this endpoint.
    pub const fn dialect(self) -> Dialect {
        match self {
            Self::Messages | Self::CountTokens => Dialect::Messages,
            Self::Responses => Dialect::Responses,
            Self::Chat | Self::Embeddings => Dialect::Chat,
        }
    }

    /// The path a customer sees.
    pub const fn path(self) -> &'static str {
        match self {
            Self::Messages => "/v1/messages",
            Self::CountTokens => "/v1/messages/count_tokens",
            Self::Chat => "/v1/chat/completions",
            Self::Responses => "/v1/responses",
            Self::Embeddings => "/v1/embeddings",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_path_decides_the_dialect() {
        for (path, version, dialect) in [
            ("/v1/messages", false, Dialect::Messages),
            ("/v1/v1/messages/count_tokens", false, Dialect::Messages),
            ("/v1/messagesx", true, Dialect::Chat),
            ("/v1/models/claude-x", true, Dialect::Messages),
            ("/v1/models", false, Dialect::Chat),
            ("/responses", false, Dialect::Responses),
            ("/v1/chat/completions", true, Dialect::Chat),
            ("/v1/files", false, Dialect::Chat),
        ] {
            assert_eq!(Dialect::of(path, version), dialect, "{path}");
        }
        for endpoint in
            [Endpoint::Messages, Endpoint::CountTokens, Endpoint::Chat, Endpoint::Responses, Endpoint::Embeddings]
        {
            assert_eq!(Dialect::of(endpoint.path(), false), endpoint.dialect());
        }
    }
}
