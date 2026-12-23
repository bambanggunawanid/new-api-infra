//! The fields at the top of a body, each by its rule.

use blance_money::CacheAsk;

use super::keys::Once;
use super::refusal::Fault;
use super::top::{self, Rule};
use super::walk::{Done, Walk};
use super::{Field, Reasoning};
use crate::Endpoint;
use crate::json::{Kind, Span, unescape};

const WHOLE_NUMBER: &str = "Must be a whole number of 0 or more, written with digits only.";

impl Walk<'_> {
    /// The whole body.
    pub fn top(&mut self) -> Done {
        if self.cursor.kind()? != Kind::Object {
            return Err(Fault::not_an_object());
        }
        self.found.open = self.cursor.pos() + 1;
        self.strict_object(|walk, name, key| {
            let name = String::from_utf8_lossy(name);
            let known = top::rule(walk.found.endpoint, &name, key.span.start)?;
            let (kind, start) = walk.ahead()?;
            match known {
                _ if kind == Kind::Null => walk.skip()?,
                Some((_, rule)) => walk.known(rule, kind, start)?,
                None => walk.unknown(start)?,
            }
            let value = Span::new(start, walk.cursor.pos());
            walk.found.fields.push(Field { name: known.map(|k| k.0), key: key.span, value, kind });
            Ok(())
        })
    }

    fn known(&mut self, rule: Rule, kind: Kind, start: usize) -> Done {
        match rule {
            Rule::Pass => self.skip(),
            Rule::Model => self.skip(),
            Rule::Stream => {
                self.found.stream = kind == Kind::True;
                if !matches!(kind, Kind::True | Kind::False) {
                    return Err(Fault::wrong(start, "Input should be a valid boolean: true or false."));
                }
                self.skip()
            }
            // The counter has no limit, so whatever stands there is the provider's business.
            Rule::Limit if self.found.endpoint == Endpoint::CountTokens => self.skip(),
            Rule::Limit => self.whole_number(WHOLE_NUMBER).map(|_| ()),
            Rule::CacheControl => self.cache_control(),
            Rule::System => self.blocks(),
            Rule::Conversation => match self.found.endpoint {
                Endpoint::Messages | Endpoint::CountTokens => self.messages(),
                Endpoint::Chat => self.chat_messages(),
                Endpoint::Responses | Endpoint::Embeddings => self.input(),
            },
            Rule::Tools => self.tools(),
            Rule::Thinking => self.thinking(),
            Rule::ContextManagement => self.context_management(start),
            Rule::OneOf(allowed, sentence) => {
                let text = self.string()?;
                match text {
                    Some(text) if allowed.contains(&&*unescape(self.raw(text))) => Ok(()),
                    _ => Err(Fault::not_offered(start, sentence)),
                }
            }
            Rule::MustBeFalse(sentence) => {
                if kind != Kind::False {
                    return Err(Fault::not_offered(start, sentence));
                }
                self.skip()
            }
            Rule::MustBeOne => {
                let span = self.cursor.skip()?;
                if span.of(self.body) == b"1" {
                    return Ok(());
                }
                Err(Fault::not_offered(start, "Only one answer for each request is offered. Send 1 or leave it out."))
            }
            Rule::OnlyText => {
                let mut fine = kind == Kind::Array;
                if fine {
                    self.array(|walk| {
                        fine &= walk.string()?.is_some_and(|t| walk.raw(t) == b"text");
                        Ok(())
                    })?;
                }
                if fine { Ok(()) } else { Err(Fault::not_offered(start, "Only text output is offered.")) }
            }
            Rule::Only(names) => self.only(names, |_, _, _| Ok(false)),
            Rule::CacheOptions => self.cache_options(),
            Rule::CacheRetention => {
                let text = self.string()?;
                if text.is_none_or(|t| !matches!(self.raw(t), b"in_memory" | b"in-memory")) {
                    self.cache(CacheAsk::Hour1);
                }
                Ok(())
            }
            Rule::StreamOptions => self.only(&["include_usage", "include_obfuscation"], |walk, name, _| {
                if name != b"include_usage" {
                    return Ok(false);
                }
                walk.found.include_usage = walk.cursor.kind()? == Kind::True;
                walk.skip()?;
                Ok(true)
            }),
            Rule::ReasoningObject => {
                self.only(&["effort", "summary", "generate_summary", "context"], |walk, name, _| {
                    if name != b"effort" {
                        return Ok(false);
                    }
                    walk.effort()?;
                    Ok(true)
                })
            }
            Rule::Effort => self.effort(),
            Rule::Instructions => self.only_words(),
            Rule::Format => self.tool_text(Self::skip),
            Rule::OutputConfig => self.with_format(|walk, _| walk.skip()),
            Rule::TextOptions => self.with_format(Self::loose_value),
            Rule::Embed => self.embed(),
            Rule::Loose => self.loose(),
            Rule::Refused(sentence) => Err(Fault::field(start, sentence)),
            Rule::RefusedUnlessEmpty(sentence) => {
                let mut empty = kind == Kind::Array;
                if empty {
                    self.array(|walk| {
                        empty = false;
                        walk.skip()
                    })?;
                }
                if empty { Ok(()) } else { Err(Fault::field(start, sentence)) }
            }
        }
    }

    /// An object that may have only these keys. `each` reads the values it is interested in and says so.
    fn only(&mut self, names: &[&str], mut each: impl FnMut(&mut Self, &[u8], usize) -> Result<bool, Fault>) -> Done {
        let (kind, start) = self.ahead()?;
        if kind != Kind::Object {
            return Err(Fault::wrong(start, "Must be an object."));
        }
        self.strict_object(|walk, name, _| {
            let (kind, at) = walk.ahead()?;
            let known = names.iter().any(|n| n.as_bytes() == name);
            if !known && kind != Kind::Null {
                return Err(Fault::field(at, ""));
            }
            if each(walk, name, at)? { Ok(()) } else { walk.skip() }
        })
    }

    /// An object whose `format` may hold a schema. `each` reads every member.
    fn with_format(&mut self, each: impl Fn(&mut Self, &[u8]) -> Done) -> Done {
        if self.cursor.kind()? != Kind::Object {
            return self.loose();
        }
        self.object(
            |walk, name, _| {
                if name == b"format" { walk.tool_text(|walk| each(walk, name)) } else { each(walk, name) }
            },
        )
    }

    fn effort(&mut self) -> Done {
        if let Some(text) = self.string()? {
            self.found.reasoning = if self.raw(text) == b"none" { Reasoning::Off } else { Reasoning::On };
        }
        Ok(())
    }

    fn thinking(&mut self) -> Done {
        if self.cursor.kind()? != Kind::Object {
            return self.loose();
        }
        let mut once = Once::default();
        self.object(|walk, name, key| match name {
            b"type" => {
                once.add(0, key.span.start)?;
                if let Some(text) = walk.string()? {
                    let off = walk.raw(text) == b"disabled";
                    walk.found.reasoning = if off { Reasoning::Off } else { Reasoning::On };
                }
                Ok(())
            }
            b"budget_tokens" => {
                once.add(1, key.span.start)?;
                walk.found.thinking_budget = walk.whole_number(WHOLE_NUMBER)?;
                Ok(())
            }
            _ => walk.skip(),
        })
    }

    /// Edits that make the provider run a further model are refused. The others only leave out old parts.
    fn context_management(&mut self, start: usize) -> Done {
        if self.cursor.kind()? != Kind::Object {
            return self.skip();
        }
        let mut summary = false;
        self.object(|walk, _, _| {
            if walk.cursor.kind()? != Kind::Array {
                return walk.skip();
            }
            walk.array(|walk| {
                if walk.cursor.kind()? != Kind::Object {
                    return walk.skip();
                }
                walk.object(|walk, name, _| {
                    let text = walk.string()?;
                    summary |= name == b"type" && text.is_some_and(|t| unescape(walk.raw(t)).starts_with("compact"));
                    Ok(())
                })
            })
        })?;
        if summary {
            return Err(Fault::field(start, "Compaction runs a further model whose cost has no upper limit."));
        }
        Ok(())
    }

    /// `prompt_cache_options` of the OpenAI formats.
    fn cache_options(&mut self) -> Done {
        self.cache(CacheAsk::Minutes5);
        self.only(&["mode", "ttl"], |walk, name, _| {
            if name != b"ttl" {
                return Ok(false);
            }
            let text = walk.string()?;
            // Half an hour has the price of a short lifetime, everything else the price of a long one.
            if text.is_none_or(|t| walk.raw(t) != b"30m") {
                walk.cache(CacheAsk::Hour1);
            }
            Ok(true)
        })
    }

    /// `cache_control`, or a breakpoint of the OpenAI formats: an object with an optional lifetime.
    pub fn cache_control(&mut self) -> Done {
        match self.cursor.kind()? {
            Kind::Null => return self.skip(),
            Kind::Object => {}
            _ => {
                self.cache(CacheAsk::Hour1);
                return self.loose();
            }
        }
        self.cache(CacheAsk::Minutes5);
        // Half an hour is OpenAI's short lifetime. In the Messages format it is an unknown value.
        let messages = self.found.endpoint.dialect().is_messages();
        self.strict_object(|walk, name, _| {
            if name != b"ttl" {
                return walk.skip();
            }
            let null = walk.cursor.kind()? == Kind::Null;
            let text = walk.string()?;
            let short = |ttl: &[u8]| ttl == b"5m" || (ttl == b"30m" && !messages);
            if !null && text.is_none_or(|t| !short(walk.raw(t))) {
                walk.cache(CacheAsk::Hour1);
            }
            Ok(())
        })
    }
}
