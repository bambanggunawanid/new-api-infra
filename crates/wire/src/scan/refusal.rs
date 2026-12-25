use super::path::{Path, value_at};
use crate::Dialect;
use crate::error::{ApiError, Code};
use crate::json::Broken;

/// Something in a body that makes core refuse it. It holds only a place; the texts are made when somebody reads them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Fault {
    /// The first byte of the value it is about.
    at: usize,
    what: What,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    NotJson,
    TooDeep,
    NotAnObject,
    Missing(&'static str),
    /// A value that is not allowed, with a sentence.
    Wrong(&'static str),
    /// A field that is not offered, with a sentence. Clients of the Messages format know "Extra inputs".
    Field(&'static str),
    /// Something else that is not offered.
    NotOffered(&'static str),
    /// A tool type. The value is its name.
    Tool,
    /// A type of an item or a content part.
    Type(&'static str),
    Doubled,
    /// Signed by our own conversion, so no provider can read it.
    OurSignature,
}

impl From<Broken> for Fault {
    fn from(broken: Broken) -> Self {
        Self { at: broken.at, what: if broken.deep { What::TooDeep } else { What::NotJson } }
    }
}

impl Fault {
    pub const fn not_json(at: usize) -> Self {
        Self { at, what: What::NotJson }
    }

    pub const fn not_an_object() -> Self {
        Self { at: 0, what: What::NotAnObject }
    }

    pub const fn missing(name: &'static str) -> Self {
        Self { at: 0, what: What::Missing(name) }
    }

    pub const fn wrong(at: usize, sentence: &'static str) -> Self {
        Self { at, what: What::Wrong(sentence) }
    }

    pub const fn field(at: usize, sentence: &'static str) -> Self {
        Self { at, what: What::Field(sentence) }
    }

    pub const fn not_offered(at: usize, sentence: &'static str) -> Self {
        Self { at, what: What::NotOffered(sentence) }
    }

    pub const fn tool(at: usize) -> Self {
        Self { at, what: What::Tool }
    }

    pub const fn kind(at: usize, sentence: &'static str) -> Self {
        Self { at, what: What::Type(sentence) }
    }

    pub const fn doubled(at: usize) -> Self {
        Self { at, what: What::Doubled }
    }

    pub const fn our_signature(at: usize) -> Self {
        Self { at, what: What::OurSignature }
    }

    /// The error for the client. On the Messages format it begins with the words Claude Code knows, because it then
    /// takes out only the one feature and goes on.
    pub fn explain(&self, body: &[u8], dialect: Dialect) -> ApiError {
        let anthropic = dialect.is_messages();
        let path = Path::to(body, self.at);
        let param = path.brackets();
        // `field: ` at the front, as Anthropic's API does it.
        let front = |text: &str| {
            let dots = path.dots();
            if anthropic && !dots.is_empty() { format!("{dots}: {text}") } else { text.to_owned() }
        };
        let (code, text) = match self.what {
            What::NotJson => {
                let text = format!("The body is not valid JSON. The mistake is near byte {}.", self.at);
                return ApiError::new(Code::InvalidRequest, text);
            }
            What::TooDeep => {
                return ApiError::new(Code::InvalidRequest, "The body has more than 128 levels of nesting.");
            }
            What::NotAnObject => return ApiError::new(Code::InvalidRequest, "The body must be a JSON object."),
            What::Missing(name) => {
                let text = if anthropic {
                    format!("{name}: Field required")
                } else {
                    format!("The field '{name}' is missing.")
                };
                return ApiError::new(Code::InvalidRequest, text).at(name);
            }
            What::Wrong(sentence) => (Code::InvalidRequest, front(sentence)),
            What::NotOffered(sentence) => (Code::FeatureNotOffered, front(sentence)),
            What::Field(sentence) if anthropic => {
                (Code::FeatureNotOffered, front(&format!("Extra inputs are not permitted. {sentence}")))
            }
            What::Field(sentence) => {
                (Code::FeatureNotOffered, format!("The field '{param}' is not offered here. {sentence}"))
            }
            What::Tool => {
                let name = self.value(body);
                let text = if anthropic {
                    format!("{}: Input tag '{name}' is not offered here.", path.clone().parent().dots())
                } else {
                    format!("Tools of the type '{name}' are not offered here.")
                };
                (Code::FeatureNotOffered, text)
            }
            What::Type(sentence) => (
                Code::FeatureNotOffered,
                front(&format!("The type '{}' is not offered here. {sentence}", self.value(body))),
            ),
            What::Doubled => {
                (Code::InvalidRequest, front("This key stands twice in the same object, or in a different spelling."))
            }
            What::OurSignature => {
                let place = path.clone().parent().dots();
                (Code::InvalidRequest, format!("{place}: Invalid `signature` in `thinking` block"))
            }
        };
        ApiError::new(code, text.trim_end()).at(param)
    }

    /// The value the client sent, short enough for a sentence.
    fn value(&self, body: &[u8]) -> String {
        let value = value_at(body, self.at).and_then(|node| node.str().map(std::borrow::Cow::into_owned));
        let value = value.unwrap_or_default();
        value.chars().filter(|c| !c.is_control() && *c != '\'').take(60).collect()
    }
}
