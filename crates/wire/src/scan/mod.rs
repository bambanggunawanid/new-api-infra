//! One pass over the body of a request, before anything is reserved or sent.
//!
//! The scanner checks what may be sold, and it returns numbers, flags and ranges. Nothing in its result grows with the
//! body: an attacker decides how large a body is, but not how much memory it costs beyond itself.

mod fields;
mod keys;
mod messages;
mod openai;
mod path;
mod refusal;
mod stored;
mod top;
mod walk;

use std::borrow::Cow;

use blance_money::CacheAsk;

use crate::Endpoint;
use crate::bound::Media;
use crate::error::{ApiError, Code};
use crate::json::{Cursor, Kind, Span, unescape};
use refusal::Fault;

/// More top-level keys are refused.
pub const MOST_KEYS: usize = 100;
/// More tools are refused.
pub const MOST_TOOLS: u32 = 2_000;
/// More content blocks are refused. A message with plain text counts as one.
pub const MOST_BLOCKS: u32 = 200_000;
/// Longer model names are refused.
pub const LONGEST_MODEL: usize = 100;

/// One field at the top of the body.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Field {
    /// The name, when the scanner knows it.
    pub name: Option<&'static str>,
    /// The key between its quotes.
    pub key: Span,
    /// The value, quotes included.
    pub value: Span,
    /// What the value is.
    pub kind: Kind,
}

/// What a request says about thinking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reasoning {
    /// Nothing: the model decides.
    #[default]
    Unsaid,
    /// Switched off.
    Off,
    /// Asked for, or left to the model in so many words.
    On,
}

/// What the scanner found in a body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    /// Whose format the body has.
    pub endpoint: Endpoint,
    /// Bytes of the whole body.
    pub size: u64,
    /// Where a new field can be put: directly after the first `{`.
    pub open: usize,
    /// Every field at the top, at most [`MOST_KEYS`].
    pub fields: Vec<Field>,
    /// The model the client asked for.
    pub model: String,
    /// The client wants events.
    pub stream: bool,
    /// The output limit the client asked for. `None` when the field is missing or null.
    pub limit: Option<u64>,
    /// `thinking.budget_tokens`.
    pub thinking_budget: Option<u64>,
    /// What the client says about thinking.
    pub reasoning: Reasoning,
    /// The longest cache lifetime that is asked for.
    pub cache: CacheAsk,
    /// Pictures and files.
    pub media: Media,
    /// Tools of any kind, at most [`MOST_TOOLS`].
    pub tools: u64,
    /// Tokens the maker adds for the types of these tools, next to what it adds for tools as such.
    pub tool_overhead: u64,
    /// Content blocks, at most [`MOST_BLOCKS`].
    pub blocks: u64,
    /// Bytes of text, without the escapes of JSON.
    pub text_bytes: u64,
    /// Bytes of tool descriptions, schemas, arguments and inputs, and of a schema for the answer.
    pub tool_bytes: u64,
    /// Bytes of signatures and encrypted reasoning from earlier answers.
    pub sealed_bytes: u64,
    /// Token ids in the input of embeddings.
    pub token_ids: u64,
    /// The messages carry thinking or encrypted content, so only the provider that made it can go on.
    pub tied_to_provider: bool,
    /// The client asked for the usage chunk of a Chat stream.
    pub include_usage: bool,
    /// Something that is only wrong when the body goes out unconverted.
    unfit: Option<Fault>,
}

/// The limit to ask the money for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    /// Output tokens to ask the money for.
    pub asked: u64,
    /// The client asked for more than the model can write, or did not ask at all.
    pub changed: bool,
}

impl Scan {
    fn new(endpoint: Endpoint, size: usize) -> Self {
        Self {
            endpoint,
            size: size as u64,
            open: 0,
            fields: Vec::new(),
            model: String::new(),
            stream: false,
            limit: None,
            thinking_budget: None,
            reasoning: Reasoning::Unsaid,
            cache: CacheAsk::None,
            media: Media::default(),
            tools: 0,
            tool_overhead: 0,
            blocks: 0,
            text_bytes: 0,
            tool_bytes: 0,
            sealed_bytes: 0,
            token_ids: 0,
            tied_to_provider: false,
            include_usage: false,
            unfit: None,
        }
    }

    /// The field with this name, null included.
    pub fn field(&self, name: &str) -> Option<&Field> {
        self.fields.iter().find(|f| f.name == Some(name))
    }

    /// The text of a field, when it is a string.
    pub fn text<'a>(&self, body: &'a [u8], name: &str) -> Option<Cow<'a, str>> {
        let field = self.field(name).filter(|f| f.kind == Kind::Text)?;
        Some(unescape(Span::new(field.value.start + 1, field.value.end - 1).of(body)))
    }

    /// The names of fields the scanner does not know, each cut to 64 characters. They were passed on and are only
    /// counted, so the operator hears about new ones.
    pub fn unknown_fields(&self, body: &[u8]) -> Vec<String> {
        let unknown = self.fields.iter().filter(|f| f.name.is_none());
        unknown.map(|f| unescape(f.key.of(body)).chars().take(64).collect()).collect()
    }

    /// The place of the field with the output limit, when there is one with a number.
    pub fn limit_field(&self) -> Option<&Field> {
        limit_names(self.endpoint).iter().find_map(|name| self.field(name).filter(|f| f.kind == Kind::Number))
    }

    /// Checks what is wrong only for a provider that gets the body as it is.
    pub fn check_unconverted(&self, body: &[u8]) -> Result<(), ApiError> {
        self.unfit.as_ref().map_or(Ok(()), |fault| Err(fault.explain(body, self.endpoint.dialect())))
    }

    /// The limit to ask for: the client's, else the model's usual one. A limit the model cannot reach is an error,
    /// as it is at the provider, except for a converted request, where it is lowered.
    pub fn limit_for(&self, model_default: u64, model_max: u64, converted: bool) -> Result<Limit, ApiError> {
        let name = self.limit_field().and_then(|f| f.name).unwrap_or("max_tokens");
        match self.limit {
            None if self.endpoint == Endpoint::Messages => {
                Err(ApiError::new(Code::InvalidRequest, "max_tokens: Field required").at("max_tokens"))
            }
            None => Ok(Limit { asked: model_default.min(model_max), changed: true }),
            Some(asked) if asked <= model_max => Ok(Limit { asked, changed: false }),
            Some(_) if converted => Ok(Limit { asked: model_max, changed: true }),
            Some(asked) => {
                let text = format!(
                    "{name}: {asked} > {model_max}, which is the maximum allowed number of output tokens for this model"
                );
                Err(ApiError::new(Code::InvalidRequest, text).at(name))
            }
        }
    }
}

/// The names of the output limit, the preferred one first.
pub(crate) const fn limit_names(endpoint: Endpoint) -> &'static [&'static str] {
    match endpoint {
        Endpoint::Messages => &["max_tokens"],
        Endpoint::Chat => &["max_completion_tokens", "max_tokens"],
        Endpoint::Responses => &["max_output_tokens"],
        Endpoint::CountTokens | Endpoint::Embeddings => &[],
    }
}

/// Reads a body and refuses what cannot be priced, bounded or kept apart from other customers.
pub fn scan(endpoint: Endpoint, body: &[u8]) -> Result<Scan, ApiError> {
    let dialect = endpoint.dialect();
    run(endpoint, body).map_err(|fault| fault.explain(body, dialect))
}

fn run(endpoint: Endpoint, body: &[u8]) -> Result<Scan, Fault> {
    // Checked once here, so nothing further down has to.
    if let Err(e) = std::str::from_utf8(body) {
        return Err(Fault::not_json(e.valid_up_to()));
    }
    let mut walk =
        walk::Walk { cursor: Cursor::new(body), body, found: Scan::new(endpoint, body.len()), spare: Vec::new() };
    walk.top()?;
    walk.cursor.end()?;
    let mut found = walk.found;
    finish(&mut found, body)?;
    Ok(found)
}

/// The rules that need the whole body.
fn finish(found: &mut Scan, body: &[u8]) -> Result<(), Fault> {
    let model = found.field("model").copied();
    match model {
        Some(field) if field.kind == Kind::Text => {
            let name = unescape(Span::new(field.value.start + 1, field.value.end - 1).of(body));
            if name.is_empty() || name.chars().count() > LONGEST_MODEL {
                return Err(Fault::wrong(field.value.start, "The name of the model must have 1 to 100 characters."));
            }
            found.model = name.into_owned();
        }
        Some(field) => return Err(Fault::wrong(field.value.start, "The name of the model must be a string.")),
        None => return Err(Fault::missing("model")),
    }
    let limits = limit_names(found.endpoint).iter().filter_map(|n| found.field(n).filter(|f| f.kind == Kind::Number));
    let mut limits = limits.map(|f| (f.value.start, crate::json::plain_integer(f.value.of(body))));
    if let Some((_, first)) = limits.next() {
        if let Some((at, second)) = limits.next()
            && second != first
        {
            return Err(Fault::wrong(at, "Send either max_completion_tokens or max_tokens, not two different limits."));
        }
        found.limit = first;
    }
    Ok(())
}
