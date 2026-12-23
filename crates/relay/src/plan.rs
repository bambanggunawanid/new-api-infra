//! What is sent for a request: its body in the provider's format, and the most it can cost.

use std::sync::Arc;

use blance_money::CacheAsk;
use blance_shapes::Code;
use blance_store::catalogue::{Catalogue, Model, PriceRow};
use blance_vault::Vault;
use blance_wire::Endpoint;
use blance_wire::bound::{self, ModelSize};
use blance_wire::convert::{ClaudeModel, Converted, ResponsesModel, chat_to_messages, messages_to_responses};
use blance_wire::error::ApiError;
use blance_wire::scan::Reasoning;
use blance_wire::splice::{self, Changes, Identity};

use crate::admit::{Caller, Upload};
use crate::route::{Choice, Way};
use crate::words::Deny;

/// A request that was read, with the model it is for.
pub(crate) struct Plan {
    pub endpoint: Endpoint,
    pub catalogue: Arc<Catalogue>,
    slug: String,
    pub price: PriceRow,
    pub way: Way,
    end_user: String,
    cache_key: String,
}

/// The body for one provider, still without its output limit: that depends on the money.
pub(crate) enum Draft {
    /// The customer's own bytes. A few ranges are changed when it is sent.
    Own,
    Converted(Box<Converted>),
}

/// The size of a request, as far as it is known before the provider has seen it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Size {
    /// The most input tokens it can have.
    pub input: u64,
    pub cache: CacheAsk,
    /// Output tokens to ask the money for.
    pub asked: u64,
    /// The client named no limit, or one that the model cannot reach.
    pub is_changed: bool,
    pub thinking: Option<u64>,
    /// The body has files that only a provider can count.
    pub has_files: bool,
    /// The provider's counter takes this body.
    pub is_countable: bool,
}

impl Plan {
    pub fn new(
        endpoint: Endpoint,
        catalogue: &Arc<Catalogue>,
        (model, price): (&Model, &PriceRow),
        way: Way,
        (caller, upload, vault): (&Caller, &Upload, &Vault),
    ) -> Self {
        // What the customer calls the cache is only ever a part of its name.
        let asked = upload.scan.text(&upload.bytes, "prompt_cache_key");
        Self {
            endpoint,
            slug: model.slug.clone(),
            price: price.clone(),
            way,
            end_user: caller.end_user.clone(),
            cache_key: caller.cache_key(vault, asked.as_deref()),
            catalogue: catalogue.clone(),
        }
    }

    /// The model. The snapshot is kept as long as the request, so it is always there.
    pub fn model(&self) -> Option<&Model> {
        self.catalogue.model(&self.slug)
    }

    pub fn slug(&self) -> &str {
        &self.slug
    }

    fn identity(&self) -> Identity<'_> {
        Identity { end_user: &self.end_user, cache_key: &self.cache_key }
    }

    /// Writes the body for a provider. Large bodies take a while: see [`crate::flow`].
    pub fn draft(&self, upload: &Upload, model: &Model, choice: &Choice) -> Result<Draft, ApiError> {
        let (body, scan) = (&upload.bytes, &upload.scan);
        let converted = match self.way {
            Way::Native => {
                scan.check_unconverted(body)?;
                return Ok(Draft::Own);
            }
            Way::ChatToMessages => {
                let facts = ClaudeModel {
                    name: &choice.model,
                    forced_tools: model.has("forced_tools"),
                    mid_system: model.has("mid_system"),
                    sampling: model.has("sampling"),
                    thinking_off: model.has("thinking_off"),
                    chat_cache: model.has("chat_cache"),
                };
                chat_to_messages(body, scan, &facts, &self.end_user)?
            }
            Way::MessagesToResponses => {
                let facts = ResponsesModel { name: &choice.model, effort_none: model.has("effort_none") };
                messages_to_responses(body, scan, &facts, &self.identity())?
            }
        };
        Ok(Draft::Converted(Box::new(converted)))
    }

    /// The body with the output limit that was reserved.
    pub fn body(&self, upload: &Upload, draft: &Draft, choice: &Choice, limit: u64) -> splice::Body {
        match draft {
            Draft::Converted(converted) => converted.body(limit),
            Draft::Own => {
                let changes = Changes {
                    model: (choice.model != upload.scan.model).then_some(choice.model.as_str()),
                    limit: (self.endpoint != Endpoint::Embeddings).then_some(limit),
                    identity: self.identity(),
                    preset: choice.options.preset,
                };
                splice::outgoing(&upload.bytes, &upload.scan, &changes)
            }
        }
    }

    /// The body for the provider's token counter, and its path. `None`: no counter takes this one.
    pub fn count_body(&self, upload: &Upload, draft: &Draft, choice: &Choice) -> Option<(&'static str, splice::Body)> {
        let path = match (self.endpoint, self.way) {
            (Endpoint::Messages, Way::Native) | (Endpoint::Chat, Way::ChatToMessages) => "/v1/messages/count_tokens",
            (Endpoint::Responses, Way::Native) | (Endpoint::Messages, Way::MessagesToResponses) => {
                "/v1/responses/input_tokens"
            }
            _ => return None,
        };
        let body = match draft {
            Draft::Converted(converted) => converted.count_body(),
            Draft::Own => splice::count_body(&upload.bytes, &upload.scan, Some(&choice.model))?,
        };
        Some((path, body))
    }

    /// The most this request can use (10-money.md 3.2, 20-relay.md 5.4).
    pub fn size(&self, upload: &Upload, draft: &Draft, model: &Model, choice: &Choice) -> Result<Size, Deny> {
        let (scan, size) = (&upload.scan, model_size(model));
        let (input, media, mut cache, least) = match draft {
            Draft::Converted(c) => (c.input_bound(&size), c.media, c.cache, c.least_limit),
            Draft::Own => {
                // The limit has at most 20 digits; everything else that is added is in the length already.
                let length = self.body(upload, draft, choice, u64::MAX).len() as u64;
                (bound::from_bytes(scan, length, &size), scan.media, scan.cache, 0)
            }
        };
        if model.has("auto_cache") {
            cache = cache.max(CacheAsk::Minutes5);
        }
        let limit = if self.endpoint == Endpoint::Embeddings {
            None
        } else {
            Some(scan.limit_for(model.default_output, model.max_output, self.way != Way::Native)?)
        };
        let is_anthropic = matches!(
            (self.endpoint, self.way),
            (Endpoint::Messages, Way::Native) | (Endpoint::Chat, Way::ChatToMessages)
        );
        let has_counter =
            !matches!((self.endpoint, self.way), (Endpoint::Chat, Way::Native) | (Endpoint::Embeddings, _));
        // Anthropic's counter does not fetch pictures.
        let is_countable = has_counter && choice.options.counter && !(is_anthropic && media.images_by_address > 0);
        if media.files > 0 && !is_countable {
            return Err(uncountable_file(self.endpoint, media.images_by_address > 0 && is_anthropic));
        }
        Ok(Size {
            input,
            cache,
            asked: limit.map_or(0, |limit| limit.asked.max(least)),
            is_changed: limit.is_some_and(|limit| limit.changed),
            thinking: scan.thinking_budget,
            has_files: media.files > 0,
            is_countable,
        })
    }

    /// Names of what the customer sent and the provider does not get.
    pub fn ignored(&self, upload: &Upload, draft: &Draft, choice: &Choice) -> Vec<String> {
        match draft {
            Draft::Converted(converted) => converted.ignored.clone(),
            Draft::Own => {
                let names = splice::ignored(&upload.scan, &upload.bytes, choice.options.preset);
                names.into_iter().map(str::to_owned).collect()
            }
        }
    }
}

/// The sizes the bounds are made of.
pub(crate) const fn model_size(model: &Model) -> ModelSize {
    ModelSize {
        context_tokens: model.context_tokens,
        image_tokens: model.image_tokens,
        tool_overhead: model.tool_overhead,
    }
}

/// Whether the answer can contain thinking that nobody sees.
pub(crate) fn may_think(model: &Model, reasoning: Reasoning) -> bool {
    // Where thinking cannot be switched off, asking for it changes nothing.
    model.has("thinking") && (reasoning != Reasoning::Off || !(model.has("thinking_off") || model.has("effort_none")))
}

fn uncountable_file(endpoint: Endpoint, because_of_pictures: bool) -> Deny {
    let text = if because_of_pictures {
        "A request with a PDF can only have pictures that are sent inline, not by address."
    } else if endpoint == Endpoint::Chat {
        "PDF files are not offered here. Send them to /v1/responses, or to /v1/messages with a model that reads them."
    } else {
        "PDF files are not offered for this model."
    };
    ApiError::new(Code::FeatureNotOffered, text).into()
}
