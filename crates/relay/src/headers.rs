//! Which headers pass, in both directions. Everything that is not named here stays where it is (PAR-269).

use blance_common::{Id, Req};
use blance_store::names::Wire;
use blance_wire::Dialect;
use blance_wire::error::ApiError;
use http::{HeaderMap, HeaderName, HeaderValue, header};

use crate::provider::USER_AGENT;
use crate::route::Way;

const VERSION: HeaderName = HeaderName::from_static("anthropic-version");
const BETA: HeaderName = HeaderName::from_static("anthropic-beta");
/// What a request without a version gets.
const OLDEST_VERSION: HeaderValue = HeaderValue::from_static("2023-06-01");
/// What our own requests to Anthropic's format are written for.
pub(crate) const OUR_VERSION: &str = "2026-10-21";
/// Makes the provider report how much it thought without showing it. Needed when a customer leaves early.
const COUNT_THINKING: &str = "thinking-token-count-2026-05-13";
/// Headers of Anthropic's family that say something about an account. Ours are set by us, the customer's never leave.
const ABOUT_ACCOUNTS: [&str; 4] = [
    "anthropic-user-profile-id",
    "anthropic-workspace-id",
    "anthropic-organization-id",
    "anthropic-dangerous-direct-browser-access",
];
/// What an OpenAI client may say, next to the names that begin with one of [`OPENAI_FAMILIES`].
const OPENAI: [&str; 4] = ["openai-beta", "session-id", "thread-id", "originator"];
const OPENAI_FAMILIES: [&str; 2] = ["x-codex-", "x-openai-internal-codex-"];

/// What the provider has to know besides the customer's own headers.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Extra<'a> {
    /// `anthropic-version` of a converted body, when it is not the usual one.
    pub version: Option<&'static str>,
    /// The model may think and the provider can say how much.
    pub count_thinking: bool,
    /// The customer's own profile at the provider.
    pub profile: Option<&'a str>,
}

/// The headers of a request to a provider, without the login. `client` are those of the customer.
pub(crate) fn outgoing(client: &HeaderMap, way: Way, wire: Wire, extra: &Extra<'_>) -> HeaderMap {
    let mut out = HeaderMap::with_capacity(12);
    // The scanner has read the body as JSON, so this is true whatever a client says.
    out.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    out.insert(header::USER_AGENT, HeaderValue::from_static(USER_AGENT));
    // Packed answers would arrive in lumps.
    out.insert(header::ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    if way == Way::Native {
        if let Some(accept) = client.get(header::ACCEPT) {
            out.insert(header::ACCEPT, accept.clone());
        }
        let passes: fn(&str) -> bool = match wire {
            Wire::Anthropic => |name| name.starts_with("anthropic-") && !ABOUT_ACCOUNTS.contains(&name),
            Wire::OpenAi => |name| OPENAI.contains(&name) || OPENAI_FAMILIES.iter().any(|f| name.starts_with(f)),
        };
        for (name, value) in client.iter().filter(|(name, _)| passes(name.as_str())) {
            out.append(name.clone(), value.clone());
        }
    } else {
        out.insert(header::ACCEPT, HeaderValue::from_static("text/event-stream"));
    }
    if wire == Wire::OpenAi {
        return out;
    }
    if way != Way::Native {
        out.insert(VERSION, HeaderValue::from_static(extra.version.unwrap_or(OUR_VERSION)));
    } else if !out.contains_key(VERSION) {
        out.insert(VERSION, OLDEST_VERSION);
    }
    join_betas(&mut out, extra.count_thinking);
    if let Some(profile) = extra.profile.and_then(|id| HeaderValue::from_str(id).ok()) {
        out.insert(HeaderName::from_static(ABOUT_ACCOUNTS[0]), profile);
    }
    out
}

/// The headers of a question of our own, without the login.
pub(crate) fn own(wire: Wire) -> HeaderMap {
    outgoing(&HeaderMap::new(), Way::Native, wire, &Extra::default())
}

/// Several headers of this name become one, and ours is added when it is missing.
fn join_betas(out: &mut HeaderMap, count_thinking: bool) {
    let sent: Vec<&[u8]> = out.get_all(BETA).iter().map(HeaderValue::as_bytes).collect();
    let mut all = sent.join(b",".as_slice());
    let is_there = all.split(|b| *b == b',').any(|one| one.trim_ascii() == COUNT_THINKING.as_bytes());
    if count_thinking && !is_there {
        if !all.is_empty() {
            all.push(b',');
        }
        all.extend_from_slice(COUNT_THINKING.as_bytes());
    }
    out.remove(BETA);
    if !all.is_empty()
        && let Ok(all) = HeaderValue::from_bytes(&all)
    {
        out.insert(BETA, all);
    }
}

/// How a request logs in at a provider.
pub(crate) fn login(headers: &mut HeaderMap, wire: Wire, key: &str) {
    let (name, value) = match wire {
        Wire::Anthropic => (HeaderName::from_static("x-api-key"), HeaderValue::from_str(key)),
        Wire::OpenAi => (header::AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {key}"))),
    };
    if let Ok(mut value) = value {
        // Keeps it out of every debug output.
        value.set_sensitive(true);
        headers.insert(name, value);
    }
}

/// What a browser may read of an answer.
const EXPOSED: &str = "request-id, x-request-id, retry-after, x-should-retry, x-blance-max-tokens, x-blance-ignored";

/// Names the request. Each family of SDKs reads another header.
pub(crate) fn name(headers: &mut HeaderMap, id: Id<Req>) {
    if let Ok(id) = HeaderValue::from_str(&id.to_string()) {
        headers.insert("request-id", id.clone());
        headers.insert("x-request-id", id);
    }
}

/// The headers that every answer of the API door has.
pub(crate) fn everywhere(headers: &mut HeaderMap, id: Id<Req>) {
    name(headers, id);
    headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, HeaderValue::from_static("*"));
    headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, HeaderValue::from_static(EXPOSED));
}

/// `retry-after` and `x-should-retry` of an error.
pub(crate) fn about_retry(headers: &mut HeaderMap, error: &ApiError, dialect: Dialect) {
    for (name, value) in error.headers(dialect) {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
}

/// A header with text of our own. Text that does not fit is left out.
pub(crate) fn set(headers: &mut HeaderMap, name: &'static str, value: &str) {
    if let Ok(value) = HeaderValue::from_str(value) {
        headers.insert(name, value);
    }
}

/// A number from a provider's header.
pub(crate) fn number(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.trim().parse().ok()
}

/// The provider's `x-should-retry`.
pub(crate) fn should_retry(headers: &HeaderMap) -> Option<bool> {
    match headers.get("x-should-retry")?.to_str().ok()?.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// The program that sends a request, for lists and statistics: `claude-code`, `openai-python`, `blance-cli`.
pub(crate) fn client_name(user_agent: &str) -> Option<String> {
    let first = user_agent.split_whitespace().next()?;
    let mut parts = first.split('/');
    let (name, second) = (parts.next()?.to_ascii_lowercase(), parts.next().unwrap_or("").to_ascii_lowercase());
    let name = match (name.as_str(), second.as_str()) {
        ("claude-cli" | "claude-code", _) => "claude-code".to_owned(),
        ("codex_cli_rs" | "codex_exec" | "codex-tui" | "codex", _) => "codex".to_owned(),
        // `OpenAI/Python 3.76.1`, `Anthropic/JS 1.25.0`, `AsyncOpenAI/Python …`
        ("openai" | "asyncopenai" | "anthropic" | "asyncanthropic", language) if !language.is_empty() => {
            format!("{}-{language}", name.trim_start_matches("async"))
        }
        _ => name,
    };
    let fine = |c: &char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    let name: String = name.chars().filter(fine).take(40).collect();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        let mut headers = HeaderMap::new();
        for (name, value) in list {
            headers.append(*name, value.parse().unwrap());
        }
        headers
    }

    fn names(headers: &HeaderMap) -> Vec<&str> {
        let mut names: Vec<&str> = headers.keys().map(HeaderName::as_str).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn relay_5_1_only_listed_headers_reach_an_anthropic_provider() {
        let sent = headers(&[
            ("authorization", "Bearer sk-blc-1"),
            ("x-api-key", "sk-blc-1"),
            ("content-type", "text/plain"),
            ("content-encoding", "gzip"),
            ("accept", "application/json"),
            ("accept-encoding", "gzip, br"),
            ("user-agent", "claude-cli/2"),
            ("origin", "https://example.com"),
            ("cookie", "a=b"),
            ("x-stainless-lang", "js"),
            ("x-app", "cli"),
            ("x-blance-receipt", "1"),
            ("x-forwarded-for", "1.2.3.4"),
            ("anthropic-version", "2026-10-21"),
            ("anthropic-beta", "a-1, b-2"),
            ("anthropic-beta", "c-3"),
            ("anthropic-something-new", "x"),
            ("anthropic-user-profile-id", "uprof_theirs"),
            ("anthropic-workspace-id", "wrkspc_theirs"),
            ("anthropic-organization-id", "org"),
            ("anthropic-dangerous-direct-browser-access", "true"),
            ("idempotency-key", "1"),
        ]);
        let extra = Extra { version: None, count_thinking: true, profile: Some("uprof_ours") };
        let out = outgoing(&sent, Way::Native, Wire::Anthropic, &extra);
        assert_eq!(
            names(&out),
            [
                "accept",
                "accept-encoding",
                "anthropic-beta",
                "anthropic-something-new",
                "anthropic-user-profile-id",
                "anthropic-version",
                "content-type",
                "user-agent",
            ]
        );
        assert_eq!(out["anthropic-beta"], "a-1, b-2,c-3,thinking-token-count-2026-05-13");
        assert_eq!(
            (&out["anthropic-user-profile-id"], &out["content-type"]),
            (&"uprof_ours".parse().unwrap(), &"application/json".parse().unwrap())
        );
        assert_eq!(
            (&out["accept-encoding"], &out["user-agent"]),
            (&"identity".parse().unwrap(), &USER_AGENT.parse().unwrap())
        );
        assert_eq!(out["anthropic-version"], "2026-10-21");
    }

    #[test]
    fn relay_5_1_only_listed_headers_reach_an_openai_provider() {
        let sent = headers(&[
            ("authorization", "Bearer sk-blc-1"),
            ("openai-organization", "org-theirs"),
            ("openai-project", "proj_theirs"),
            ("origin", "https://example.com"),
            ("openai-beta", "responses=v1"),
            ("x-codex-exclude", "tools"),
            ("x-openai-internal-codex-responses-lite", "true"),
            ("session-id", "s"),
            ("thread-id", "t"),
            ("originator", "codex_exec"),
            ("accept", "text/event-stream"),
            ("anthropic-version", "2023-06-01"),
            ("x-client-request-id", "1"),
        ]);
        let out = outgoing(&sent, Way::Native, Wire::OpenAi, &Extra::default());
        assert_eq!(
            names(&out),
            [
                "accept",
                "accept-encoding",
                "content-type",
                "openai-beta",
                "originator",
                "session-id",
                "thread-id",
                "user-agent",
                "x-codex-exclude",
                "x-openai-internal-codex-responses-lite",
            ]
        );
    }

    #[test]
    fn a_version_is_always_sent_and_betas_are_added_once() {
        let out = outgoing(&headers(&[]), Way::Native, Wire::Anthropic, &Extra::default());
        assert_eq!(out["anthropic-version"], "2023-06-01");
        assert!(!out.contains_key("anthropic-beta"));
        let sent = headers(&[("anthropic-beta", COUNT_THINKING), ("anthropic-version", "2023-06-01")]);
        let out = outgoing(&sent, Way::Native, Wire::Anthropic, &Extra { count_thinking: true, ..Extra::default() });
        assert_eq!(out["anthropic-beta"], COUNT_THINKING);
        // A converted request brings nothing of the customer's.
        let out = outgoing(&sent, Way::ChatToMessages, Wire::Anthropic, &Extra::default());
        assert_eq!((&out["anthropic-version"], out.get("anthropic-beta")), (&OUR_VERSION.parse().unwrap(), None));
        let old = Extra { version: Some("2023-06-01"), ..Extra::default() };
        assert_eq!(outgoing(&sent, Way::ChatToMessages, Wire::Anthropic, &old)["anthropic-version"], "2023-06-01");
        assert_eq!(names(&outgoing(&sent, Way::MessagesToResponses, Wire::OpenAi, &Extra::default())).len(), 4);
    }

    #[test]
    fn programs_are_known_by_their_user_agent() {
        for (agent, name) in [
            ("claude-cli/2.1.357 (external, sdk-cli)", "claude-code"),
            ("codex_exec/0.180.0 (Ubuntu 24.4.0; x86_64) unknown", "codex"),
            ("OpenAI/Python 3.76.1", "openai-python"),
            ("AsyncAnthropic/Python 2.25.0", "anthropic-python"),
            ("Anthropic/JS 1.25.0", "anthropic-js"),
            ("blance-cli/0.1.0", "blance-cli"),
            ("curl/8.5.0", "curl"),
            ("Mozilla/5.0 (X11)", "mozilla"),
        ] {
            assert_eq!(client_name(agent).as_deref(), Some(name));
        }
        assert_eq!(client_name(""), None);
        assert_eq!(client_name("<script>/1").as_deref(), Some("script"));
    }

    #[test]
    fn a_login_does_not_show_in_debug_output() {
        for wire in [Wire::Anthropic, Wire::OpenAi] {
            let mut headers = HeaderMap::new();
            login(&mut headers, wire, "secret-key");
            assert_eq!(headers.len(), 1);
            assert!(!format!("{headers:?}").contains("secret-key"));
        }
    }
}
