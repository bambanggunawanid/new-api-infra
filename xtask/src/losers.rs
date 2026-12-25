/// How a loser must stand in a line to be meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stands {
    /// As a word of its own: `cap_window`, but not `recap_window` or `x-cap_window`.
    AsWord,
    /// At the start of a quoted text: the ids that begin with it.
    Quoted,
    /// Anywhere, in small or capital letters: for sentences.
    InText,
}

/// A name that lost against another one for the same thing.
pub struct Loser {
    pub name: &'static str,
    pub winner: &'static str,
    pub stands: Stands,
    /// Only in files whose path begins or ends with one of these. Empty: everywhere.
    pub only: &'static [&'static str],
}

const fn word(name: &'static str, winner: &'static str) -> Loser {
    Loser { name, winner, stands: Stands::AsWord, only: &[] }
}

const fn quoted(name: &'static str, winner: &'static str) -> Loser {
    Loser { name, winner, stands: Stands::Quoted, only: &[] }
}

const fn text(name: &'static str, winner: &'static str) -> Loser {
    Loser { name, winner, stands: Stands::InText, only: &[] }
}

const fn only(only: &'static [&'static str], loser: &Loser) -> Loser {
    Loser { name: loser.name, winner: loser.winner, stands: loser.stands, only }
}

/// Where customers read page names.
const PAGES: &[&str] = &["crates/web/", "crates/site/", "crates/bot/", "crates/cli/"];

/// Names that belong to somebody else's format are not here: `max_output_tokens`, `reasoning` or `rate_limit_exceeded` are
/// right where a model maker says them.
pub const LOSERS: &[Loser] = &[
    // Money and tables
    word("accounts.balance", "wallets.balance"),
    word("accounts.held", "wallets.held"),
    word("accounts.strict_bound", "wallets.strict_bound"),
    word("cap_window", "cap_period"),
    word("window_start", "period_start"),
    word("requests.status", "requests.state"),
    word("requests.tokens_in", "requests.tokens_plain"),
    word("default_output_tokens", "models.default_output"),
    word("models.max_output_tokens", "models.max_output"),
    word("AccountId", "UserId"),
    quoted("acc_", "usr_"),
    text("signup credit", "welcome credit"),
    text("signup_credit", "the ledger kind `welcome`"),
    word("cache_write_short", "write_5m"),
    word("cache_write_long", "write_1h"),
    text("idr_micro per million", "`..._idr_per_mtok`, whole rupiah"),
    text("idr_micro_per_m", "`..._idr_per_mtok`, whole rupiah"),
    word("reserved_idr_micro", "held_idr_micro"),
    word("used_idr_micro", "spent_idr_micro"),
    word("email_outbox", "outbox"),
    word("vars_enc", "facts_enc"),
    word("provider_credentials", "provider_keys"),
    word("oauth_requests", "device_requests"),
    word("oauth_grants", "devices"),
    word("grant_id", "device_id"),
    only(&[".rs"], &word("&Transaction", "&Tx")),
    only(&[".rs"], &word("&rusqlite::Transaction", "&Tx")),
    // Keys and tokens
    word("blc_sk_", "sk-blc-"),
    word("sk-bl-", "sk-blc-"),
    word("sk-6gq9", "sk-blc-"),
    quoted("bat_", "blc_at_"),
    word("blc_rt_", "no refresh token exists"),
    word("keys:reveal", "no token shows a key"),
    word("/api/v1/notices", "/api/v1/live"),
    word("/api/v1/client/latest", "blance.json"),
    word("/oauth/device_authorization", "/oauth/device/code"),
    word("verification_uri_complete", "verification_uri"),
    word("/device?code=", "the code is typed"),
    word("--no-browser", "--device"),
    quoted("grt_", "dev_"),
    quoted("ntc_", "out_"),
    // Errors
    word("insufficient_credit", "credit_balance_exhausted"),
    word("key_cap_reached", "api_key_spend_limit_exceeded"),
    word("cap_below_spent", "a cap may be below what was spent"),
    word("duplicate_request", "already_created or idempotency_conflict"),
    quoted("ACCOUNT_DISABLED\"", "account_on_hold"),
    quoted("AMOUNT_INVALID\"", "amount_invalid"),
    quoted("AMOUNT_TOO_LOW\"", "amount_too_low"),
    quoted("AMOUNT_TOO_HIGH\"", "amount_too_high"),
    quoted("AUTH_UNAUTHORIZED\"", "a code in small letters"),
    quoted("CRYPTO_NOT_ALLOWED\"", "crypto_not_allowed"),
    quoted("DAILY_LIMIT\"", "daily_limit"),
    quoted("KEY_CAP_REQUIRED\"", "cap_required"),
    quoted("NOT_CANCELLABLE\"", "not_cancellable"),
    quoted("PROVIDER_UNAVAILABLE\"", "provider_unavailable"),
    quoted("TOO_MANY_OPEN_ORDERS\"", "too_many_open_orders"),
    // Headers and events
    word("blance-max-tokens", "x-blance-max-tokens"),
    word("blance-ignored", "x-blance-ignored"),
    word("blance-receipt", "x-blance-receipt"),
    word("blance-telegram-user", "x-blance-telegram-user"),
    word("blance-cost-idr-micro", "x-blance-cost-idr-micro"),
    word("blance-balance-idr-micro", "x-blance-balance-idr-micro"),
    word("blance-key-left-idr-micro", "x-blance-key-left-idr-micro"),
    word("blance-input-tokens", "x-blance-input-tokens"),
    word("blance-output-tokens", "x-blance-output-tokens"),
    word("blance_cost_idr_micro", "the event `blance_receipt`"),
    word("first_token", "first_byte"),
    word("first_token_at", "first_byte_at"),
    // Numbers
    text("client_max_body_size 25m", "client_max_body_size 32m"),
    // Paths and programs
    word("/webhooks/pay", "/api/pay/webhook/"),
    word("/auth/login", "/login"),
    word("/app/billing", "/app/money"),
    word("/app/overview", "/app"),
    word("/app/usage", "/app/requests"),
    word("/app/settings", "/app/account"),
    only(PAGES, &word(">Overview<", "Home")),
    only(PAGES, &word(">Usage<", "Requests")),
    only(PAGES, &word(">Billing<", "Money")),
    only(PAGES, &word(">Settings<", "Account")),
    // The containers are called blance-core-blue-1 and blance-core-green-1: the project and its services.
    only(&[".toml"], &word("blance-core", "blance-server")),
    text("core restore", "blancectl restore"),
    word("core:9090", "the bot's own port :9091"),
    word("BOT_CORE_TOKEN", "BOT_SERVICE_TOKEN"),
    text("one-minute proof", "the code inside each dangerous form"),
    // Kinds of notices
    word("balance_low", "low_balance"),
    word("payment_received", "payment_credited"),
];
