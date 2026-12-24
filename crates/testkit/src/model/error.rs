use http::StatusCode;
use serde_json::{Value, json};

/// Headers that describe the owner's account at the provider. The stand-in sends them with every answer, as the real
/// services do; none of them may reach a customer.
pub const OWNER_HEADERS: &[(&str, &str)] = &[
    ("anthropic-organization-id", "7d1f0c55-0000-4000-8000-00000000beef"),
    ("anthropic-workspace-id", "wrkspc_01MockOwnerWorkspace000"),
    ("anthropic-ratelimit-requests-limit", "4000"),
    ("anthropic-ratelimit-requests-remaining", "3999"),
    ("anthropic-ratelimit-tokens-limit", "2400000"),
    ("anthropic-ratelimit-tokens-remaining", "2399000"),
    ("openai-organization", "org-MockOwner0000000000001"),
    ("openai-project", "proj_MockOwner000000000001"),
    ("openai-processing-ms", "812"),
    ("x-ratelimit-limit-requests", "10000"),
    ("x-ratelimit-remaining-tokens", "1999000"),
    ("set-cookie", "__cf_bm=mock-cookie; path=/; HttpOnly; Secure"),
    ("cf-ray", "9b0000000000beef-SIN"),
    ("server", "cloudflare"),
];

/// An error of a model provider, with the words the real services use. It is written in the format of the endpoint
/// that was called.
#[derive(Clone, Debug, PartialEq)]
pub struct ApiError {
    /// The HTTP status.
    pub status: u16,
    /// `error.type`
    pub kind: String,
    /// `error.message`
    pub message: String,
    /// OpenAI: `error.code`. Anthropic: `error.details.error_code`.
    pub code: Option<String>,
    /// OpenAI only.
    pub param: Option<String>,
    /// Further response headers, for example `retry-after`.
    pub headers: Vec<(String, String)>,
    /// `/v1/responses` ends a stream either with `response.failed` or, when this is set, with a bare `error` event.
    pub bare_event: bool,
}

impl ApiError {
    /// Any error.
    pub fn new(status: u16, kind: &str, message: &str) -> Self {
        Self {
            status,
            kind: kind.to_owned(),
            message: message.to_owned(),
            code: None,
            param: None,
            headers: Vec::new(),
            bare_event: false,
        }
    }

    /// Sets the code.
    #[must_use]
    pub fn code(mut self, code: &str) -> Self {
        self.code = Some(code.to_owned());
        self
    }

    /// Names the field.
    #[must_use]
    pub fn param(mut self, param: &str) -> Self {
        self.param = Some(param.to_owned());
        self
    }

    /// Adds a header.
    #[must_use]
    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }

    /// Adds `retry-after` in seconds.
    #[must_use]
    pub fn retry_after(self, seconds: u64) -> Self {
        self.header("retry-after", &seconds.to_string())
    }

    /// Adds `x-should-retry`.
    #[must_use]
    pub fn should_retry(self, retry: bool) -> Self {
        self.header("x-should-retry", if retry { "true" } else { "false" })
    }

    /// In a `/v1/responses` stream: the bare `error` event instead of `response.failed`.
    #[must_use]
    pub fn as_bare_event(mut self) -> Self {
        self.bare_event = true;
        self
    }

    // About the request itself: these belong to the customer.

    /// 400 about a field.
    pub fn invalid(message: &str) -> Self {
        Self::new(400, "invalid_request_error", message)
    }

    /// 400, the prompt does not fit. Claude Code recognises the words and shortens the conversation.
    pub fn prompt_too_long() -> Self {
        Self::invalid("prompt is too long: 1042311 tokens > 1000000 maximum")
    }

    /// 400 whose text names the owner's organisation, project, workspace, profile and user.
    pub fn with_owner_ids() -> Self {
        Self::invalid(
            "The file is not available to org-MockOwner0000000000001 (proj_MockOwner000000000001, \
             wrkspc_01MockOwnerWorkspace000, uprof_01MockProfile00000000, user-MockOwner000000000001).",
        )
    }

    /// 413.
    pub fn too_large() -> Self {
        Self::new(413, "request_too_large", "Request exceeds the maximum size")
    }

    /// 422, as some makers answer for a value they cannot use.
    pub fn unprocessable() -> Self {
        Self::new(422, "invalid_request_error", "The request could not be processed.")
    }

    /// 404 for an item of `/v1/responses` that would have to be stored at the provider. It is about the request, not about
    /// the model.
    pub fn item_not_found(id: &str) -> Self {
        let text = format!(
            "Item with id '{id}' not found. Items are not persisted when `store` is set to false. Try again with `store` \
             set to true, or remove this item from your input."
        );
        Self::new(404, "invalid_request_error", &text).param("input")
    }

    /// 404 as some makers answer when a request needs something that this model does not have. Others can go on using it.
    pub fn no_tools_here() -> Self {
        Self::new(404, "not_found_error", "No endpoints found that support tool use.")
    }

    /// 403 for a text that some makers refuse, in words that name the model. Everybody else can go on using it.
    pub fn text_flagged(model: &str) -> Self {
        let text = format!("{model} requires moderation. Your input was flagged for \"violence\".");
        Self::new(403, "permission_error", &text)
    }

    /// 403: the content is refused. The key itself is fine.
    pub fn content_refused() -> Self {
        Self::new(403, "permission_error", "This request was blocked by our usage policies.")
    }

    /// 403: the conversation was begun in another organisation.
    pub fn other_organization() -> Self {
        Self::new(403, "permission_error", "This conversation was started in a different organization.")
    }

    // About our catalogue: the owner's account cannot use the model.

    /// 404 for a model the owner cannot use.
    pub fn model_not_found(model: &str) -> Self {
        Self::new(404, "not_found_error", &format!("model: {model}")).code("model_not_found")
    }

    /// 403 that names the model.
    pub fn model_forbidden(model: &str) -> Self {
        let text = format!("Project `proj_MockOwner000000000001` does not have access to model `{model}`");
        Self::new(403, "invalid_request_error", &text).code("model_not_found")
    }

    // About the owner's key or account.

    /// 401 for a key that does not work.
    pub fn bad_key() -> Self {
        Self::new(401, "authentication_error", "invalid x-api-key").code("invalid_api_key").should_retry(false)
    }

    /// 401 because an `origin` header arrived.
    pub fn cors() -> Self {
        let text = "CORS requests are not allowed for this Organization because of its settings";
        Self::new(401, "authentication_error", text).should_retry(false)
    }

    /// 403 for a key without rights.
    pub fn key_forbidden() -> Self {
        Self::new(403, "permission_error", "Your API key does not have permission to use the specified resource.")
    }

    /// 400: the monthly limit that the owner set himself is reached. It looks like an error of the request.
    pub fn own_spend_limit() -> Self {
        Self::invalid(
            "You have reached your specified API usage limits. You will regain access on 2027-01-01 at 00:00 UTC.",
        )
    }

    /// The same for one workspace.
    pub fn own_workspace_spend_limit() -> Self {
        Self::invalid(
            "You have reached your specified workspace API usage limits. You will regain access on 2027-01-01 at \
             00:00 UTC.",
        )
    }

    /// 429 without `retry-after`: the monthly cap of the owner's tier.
    pub fn tier_spend_limit() -> Self {
        Self::new(
            429,
            "rate_limit_error",
            "You have reached your API usage limits: your organization has crossed its monthly API usage threshold, set \
             based on your organization's API tier. You will regain access on 2027-01-01 at 00:00 UTC.",
        )
        .code("enforced_spend_limit_reached")
    }

    /// 429: a limit in the owner's contract.
    pub fn contract_spend_limit() -> Self {
        Self::new(429, "rate_limit_error", "Your organization has reached its contract spend limit.")
            .code("contract_spend_limit_reached")
    }

    /// 400: the owner's organisation is on hold.
    pub fn organization_on_hold() -> Self {
        Self::invalid("This organization is on hold.").code("organization_on_hold")
    }

    /// 400: Anthropic's words for an empty prepaid balance.
    pub fn balance_too_low() -> Self {
        Self::invalid(
            "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or \
             purchase credits.",
        )
    }

    /// 402.
    pub fn billing() -> Self {
        Self::new(402, "billing_error", "There is an issue with your billing information.")
    }

    /// 400: billing is not set up for a linked account.
    pub fn linked_billing_required() -> Self {
        Self::invalid("Billing must be set up for the linked account.").code("linked_billing_required")
    }

    fn quota(code: &str, message: &str) -> Self {
        Self::new(429, "insufficient_quota", message).code(code)
    }

    /// 429: OpenAI's code for an empty prepaid balance.
    pub fn credit_balance_exhausted() -> Self {
        Self::quota("credit_balance_exhausted", "The credit balance for this request is depleted.")
    }

    /// 429 with OpenAI's older code.
    pub fn insufficient_quota() -> Self {
        Self::quota(
            "insufficient_quota",
            "You exceeded your current quota, please check your plan and billing details.",
        )
    }

    /// 429: the owner's organisation reached its monthly limit at OpenAI.
    pub fn organization_spend_limit() -> Self {
        Self::quota("organization_spend_limit_exceeded", "Your organization reached its monthly spend limit.")
    }

    /// 429: the owner's project reached its limit.
    pub fn project_spend_limit() -> Self {
        Self::quota("project_spend_limit_exceeded", "Your project reached its enforced spend limit.")
    }

    /// 429: the owner's key at the provider reached its limit. Our own code for a customer's cap has the same name.
    pub fn owner_key_spend_limit() -> Self {
        Self::quota("api_key_spend_limit_exceeded", "Your project API key reached its monthly spend limit.")
    }

    /// 400: OpenAI's hard limit.
    pub fn billing_hard_limit() -> Self {
        Self::new(400, "insufficient_quota", "Billing hard limit has been reached").code("billing_hard_limit_reached")
    }

    /// Every error that means "the owner's account cannot pay", whatever its status. Customers must never read one.
    pub fn account_list() -> Vec<Self> {
        vec![
            Self::own_spend_limit(),
            Self::own_workspace_spend_limit(),
            Self::tier_spend_limit(),
            Self::contract_spend_limit(),
            Self::organization_on_hold(),
            Self::balance_too_low(),
            Self::billing(),
            Self::linked_billing_required(),
            Self::credit_balance_exhausted(),
            Self::insufficient_quota(),
            Self::organization_spend_limit(),
            Self::project_spend_limit(),
            Self::owner_key_spend_limit(),
            Self::billing_hard_limit(),
        ]
    }

    // The provider is busy or broken.

    /// 429 of the ordinary kind.
    pub fn rate_limited(seconds: u64) -> Self {
        Self::new(
            429,
            "rate_limit_error",
            "This request would exceed your organization's rate limit of 2,000,000 input tokens per minute.",
        )
        .code("rate_limit_exceeded")
        .retry_after(seconds)
    }

    /// 429 because the use rose too fast.
    pub fn slow_down() -> Self {
        Self::new(429, "rate_limit_error", "Slow down: your request rate increased too quickly.").code("slow_down")
    }

    /// 529 of Anthropic.
    pub fn overloaded() -> Self {
        Self::new(529, "overloaded_error", "Overloaded")
    }

    /// 503 of OpenAI.
    pub fn server_overloaded() -> Self {
        let text = "The model is temporarily overloaded. Please try again later.";
        Self::new(503, "service_unavailable_error", text).code("server_is_overloaded")
    }

    /// 500.
    pub fn internal() -> Self {
        Self::new(500, "api_error", "Internal server error in pod mock-7f9c at 10.0.3.17")
    }

    /// 504.
    pub fn timed_out() -> Self {
        Self::new(504, "timeout_error", "The request timed out while processing.")
    }

    pub(crate) fn http_status(&self) -> StatusCode {
        StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR)
    }

    /// The body in Anthropic's or OpenAI's format.
    pub(crate) fn body(&self, anthropic: bool, request_id: &str) -> Value {
        if anthropic {
            let mut error = json!({"type": self.kind, "message": self.message});
            if let Some(code) = &self.code {
                error["details"] = json!({"error_code": code});
            }
            json!({"type": "error", "error": error, "request_id": request_id})
        } else {
            json!({"error": {"message": self.message, "type": self.kind, "param": self.param, "code": self.code}})
        }
    }
}
