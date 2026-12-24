-- BlanceAI database, version 1.
--
-- Conventions
--   Money       integer micro-rupiah (1 Rp = 1 000 000), unless the column says rupiah.
--   Prices      integer rupiah per 1 000 000 tokens, which is the same number as micro-rupiah per token.
--   Time        integer milliseconds, UTC. Days, weeks and months are counted in Asia/Jakarta (UTC+7).
--   *_hash      HMAC-SHA256 of a secret, 32 bytes. The secret itself is not stored.
--   *_enc       sealed value (XChaCha20-Poly1305, bound to its row). Opens only with the master key.
--   public ids  usr_, key_, req_, dev_, tok_, tgl_, out_ + 16 random base62 characters; they appear in addresses and
--               answers. Row numbers never do.
--   Free text   that a person of the house types about a customer lives in `notes`, which can be emptied. The append-only
--               tables only point to it.
--   JSON        checked with json_valid.
-- All tables are STRICT. Only crates/store/src/ledger.rs writes wallets, holds, ledger, usage_hours and the
-- money columns of api_keys and requests.

-- ── The schema itself ────────────────────────────────────────────────────────────────────────────────

CREATE TABLE schema_info (                            -- one row per migration
    version    INTEGER PRIMARY KEY,
    min_app    TEXT NOT NULL,                         -- the oldest program version that can still work with it
    applied_at INTEGER NOT NULL
) STRICT;

-- ── Settings and keys of the house ───────────────────────────────────────────────────────────────────

CREATE TABLE settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL CHECK (json_valid(value)),
    updated_at INTEGER NOT NULL,
    updated_by TEXT NOT NULL
) STRICT;

CREATE TABLE data_keys (
    id             INTEGER PRIMARY KEY,
    purpose        TEXT NOT NULL CHECK (purpose IN ('customer', 'provider', 'lookup', 'audit', 'identity')),   -- identity: never rotated
    master_version INTEGER NOT NULL,
    wrapped        BLOB NOT NULL,
    state          TEXT NOT NULL CHECK (state IN ('active', 'old')),
    created_at     INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX data_keys_active ON data_keys (purpose) WHERE state = 'active';

-- ── Customers ────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE users (
    id                  INTEGER PRIMARY KEY,
    public_id           TEXT NOT NULL UNIQUE,
    username            TEXT NOT NULL UNIQUE CHECK (username = lower(username) AND length(username) BETWEEN 1 AND 40),
    display_name        TEXT NOT NULL DEFAULT '' CHECK (length(display_name) <= 60),
    email_enc           BLOB,
    email_key           BLOB UNIQUE CHECK (email_key IS NULL OR length(email_key) = 32),   -- HMAC of the lower-case address
    email_verified_at   INTEGER,
    password_enc        BLOB,
    password_changed_at INTEGER,
    must_reset          INTEGER NOT NULL DEFAULT 0 CHECK (must_reset IN (0, 1)),
    state               TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'frozen', 'closing', 'erased')),
    state_reason        TEXT,
    state_at            INTEGER,
    close_after         INTEGER,
    on_hold             TEXT,                         -- while closing: why it was frozen before. Signing in does not open it then
    internal            INTEGER NOT NULL DEFAULT 0 CHECK (internal IN (0, 1)),  -- the owner's own account
    country             TEXT CHECK (country IS NULL OR length(country) = 2),
    account_kind        TEXT CHECK (account_kind IN ('person', 'company')),
    restricted_owner    INTEGER CHECK (restricted_owner IN (0, 1)),
    time_zone           TEXT NOT NULL DEFAULT 'Asia/Jakarta',
    language            TEXT NOT NULL DEFAULT 'en' CHECK (language IN ('en', 'id')),
    theme               TEXT NOT NULL DEFAULT 'system' CHECK (theme IN ('system', 'light', 'dark')),
    terms_version       TEXT,
    terms_at            INTEGER,
    privacy_version     TEXT,
    max_per_minute      INTEGER CHECK (max_per_minute > 0),   -- NULL: the general setting
    max_running         INTEGER CHECK (max_running > 0),
    notices             TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(notices)),
    risk_flags          TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(risk_flags)),
    remark              TEXT NOT NULL DEFAULT '',     -- operator's note, never shown to the customer
    old_gateway_id      INTEGER UNIQUE,
    created_at          INTEGER NOT NULL,
    last_sign_in_at     INTEGER,
    CHECK ((email_enc IS NULL) = (email_key IS NULL))
) STRICT;
CREATE INDEX users_created ON users (created_at);

-- The balance. One row per customer, made together with the customer.
CREATE TABLE wallets (
    user_id      INTEGER PRIMARY KEY REFERENCES users (id),
    balance      INTEGER NOT NULL DEFAULT 0,
    held         INTEGER NOT NULL DEFAULT 0,          -- sum of this customer's open holds
    strict_bound INTEGER NOT NULL DEFAULT 0 CHECK (strict_bound IN (0, 1)),
    low_below    INTEGER NOT NULL DEFAULT 20000000000 CHECK (low_below >= 0),   -- tell the customer below this balance
    low_told_at  INTEGER,                             -- cleared when the balance rises above it again
    paid         INTEGER NOT NULL DEFAULT 0 CHECK (paid IN (0, 1)),   -- 1 while there is credit other than the welcome gift, see 10-money.md 3.4
    CHECK (balance >= 0),
    CHECK (held >= 0),
    CHECK (held <= balance)
) STRICT;

CREATE TABLE signups (
    id               TEXT PRIMARY KEY,
    username         TEXT NOT NULL,                   -- not unique: an unfinished sign-up reserves nothing, checked again at the end
    email_enc        BLOB NOT NULL,
    email_key        BLOB NOT NULL,
    password_enc     BLOB NOT NULL,
    country          TEXT NOT NULL,
    account_kind     TEXT NOT NULL,
    restricted_owner INTEGER NOT NULL,
    terms_version    TEXT NOT NULL,
    privacy_version  TEXT NOT NULL,
    email_taken      INTEGER NOT NULL CHECK (email_taken IN (0, 1)),
    code_hash        BLOB NOT NULL,
    code_sent_at     INTEGER NOT NULL,
    tries            INTEGER NOT NULL DEFAULT 0,
    sends            INTEGER NOT NULL DEFAULT 1,
    ip               TEXT NOT NULL,
    created_at       INTEGER NOT NULL,
    expires_at       INTEGER NOT NULL
) STRICT;

CREATE TABLE email_proofs (                           -- new address, first address of an imported customer, undo link
    id          TEXT PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users (id),
    purpose     TEXT NOT NULL CHECK (purpose IN ('change', 'confirm', 'undo')),
    email_enc   BLOB NOT NULL,
    email_key   BLOB NOT NULL,
    taken       INTEGER NOT NULL DEFAULT 0 CHECK (taken IN (0, 1)),   -- somebody else's address: same page, no code that works
    secret_hash BLOB NOT NULL UNIQUE,
    tries       INTEGER NOT NULL DEFAULT 0,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    used_at     INTEGER
) STRICT;

CREATE TABLE password_resets (
    secret_hash BLOB PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users (id),
    purpose     TEXT NOT NULL DEFAULT 'reset' CHECK (purpose IN ('reset', 'set')),   -- 'set': made by an operator for a new customer
    ip          TEXT NOT NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL,
    used_at     INTEGER
) STRICT, WITHOUT ROWID;

CREATE TABLE totp (
    subject      TEXT NOT NULL CHECK (subject IN ('user', 'operator')),
    subject_id   INTEGER NOT NULL,
    secret_enc   BLOB NOT NULL,
    confirmed_at INTEGER,
    last_step    INTEGER NOT NULL DEFAULT 0,
    reset_after  INTEGER,                             -- a removal asked for by support, 72 hours later; mails on day 0 and 3 can stop it
    reset_by     TEXT,
    reset_stop_hash BLOB UNIQUE,
    created_at   INTEGER NOT NULL,
    PRIMARY KEY (subject, subject_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE recovery_codes (
    code_hash  BLOB PRIMARY KEY,
    subject    TEXT NOT NULL CHECK (subject IN ('user', 'operator')),
    subject_id INTEGER NOT NULL,
    created_at INTEGER NOT NULL,
    used_at    INTEGER
) STRICT, WITHOUT ROWID;
CREATE INDEX recovery_codes_subject ON recovery_codes (subject, subject_id);

CREATE TABLE sessions (
    id           TEXT PRIMARY KEY,
    user_id      INTEGER NOT NULL REFERENCES users (id),
    cur_hash     BLOB NOT NULL UNIQUE CHECK (length(cur_hash) = 32),
    next_hash    BLOB UNIQUE,                         -- offered to the browser, not yet confirmed
    next_at      INTEGER,
    offers       INTEGER NOT NULL DEFAULT 0,          -- offered in a row and never taken: somebody else holds this secret too
    prev_hash    BLOB UNIQUE,
    prev_until   INTEGER,
    created_at   INTEGER NOT NULL,
    rotated_at   INTEGER NOT NULL,
    last_seen_at INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    auth_at      INTEGER NOT NULL,                    -- last "confirm it's you"
    method       TEXT NOT NULL CHECK (method IN ('password', 'password+totp', 'password+recovery', 'signup')),
    ip           TEXT,
    country      TEXT,
    user_agent   TEXT,
    ended_at     INTEGER,
    end_reason   TEXT
) STRICT;
CREATE INDEX sessions_user ON sessions (user_id) WHERE ended_at IS NULL;

CREATE TABLE sign_in_challenges (                     -- the password was right, the code is still missing
    secret_hash BLOB PRIMARY KEY,
    subject     TEXT NOT NULL CHECK (subject IN ('user', 'operator')),
    subject_id  INTEGER NOT NULL,
    tries       INTEGER NOT NULL DEFAULT 0,
    return_to   TEXT,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE throttles (
    bucket        TEXT PRIMARY KEY,
    fails         INTEGER NOT NULL,
    window_at     INTEGER NOT NULL,
    blocked_until INTEGER
) STRICT, WITHOUT ROWID;

CREATE TABLE security_events (
    id         INTEGER PRIMARY KEY,
    user_id    INTEGER NOT NULL REFERENCES users (id),
    at         INTEGER NOT NULL,
    kind       TEXT NOT NULL,
    ip         TEXT,
    country    TEXT,
    user_agent TEXT,
    detail     TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(detail))
) STRICT;
CREATE INDEX security_events_user ON security_events (user_id, at);
CREATE INDEX security_events_mail ON security_events (at) WHERE detail ->> 'mail' = 1;   -- changes of keys that a mail tells

-- ── API keys ─────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE api_keys (
    id           INTEGER PRIMARY KEY,
    public_id    TEXT NOT NULL UNIQUE,
    user_id      INTEGER NOT NULL REFERENCES users (id),
    kind         TEXT NOT NULL DEFAULT 'normal' CHECK (kind IN ('normal', 'playground', 'device', 'telegram')),
    name         TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 50),
    tile         INTEGER NOT NULL DEFAULT 0 CHECK (tile >= 0),   -- which pattern and colour this key has everywhere
    lookup_hash  BLOB UNIQUE CHECK (lookup_hash IS NULL OR length(lookup_hash) = 32),
    secret_enc   BLOB,
    shown_prefix TEXT NOT NULL,                       -- 'sk-blc-7Kq2'
    shown_last4  TEXT NOT NULL CHECK (length(shown_last4) = 4),
    cap          INTEGER NOT NULL CHECK (cap > 0),
    cap_period   TEXT NOT NULL DEFAULT 'total' CHECK (cap_period IN ('total', 'day', 'week', 'month')),
    period_start INTEGER NOT NULL,
    spent        INTEGER NOT NULL DEFAULT 0 CHECK (spent >= 0),      -- in the current period
    held         INTEGER NOT NULL DEFAULT 0 CHECK (held >= 0),
    spent_ever   INTEGER NOT NULL DEFAULT 0 CHECK (spent_ever >= 0),
    near_told_at INTEGER,                             -- notice "near its cap" sent in this period
    stopped_at   INTEGER,                             -- a request was refused for the cap and none was accepted since
    state        TEXT NOT NULL DEFAULT 'active' CHECK (state IN ('active', 'paused', 'blocked', 'deleted')),
    state_by     TEXT CHECK (state_by IN ('customer', 'operator', 'system')),
    state_reason TEXT,
    state_at     INTEGER,
    expires_at   INTEGER,
    models       TEXT CHECK (models IS NULL OR (json_valid(models) AND json_array_length(models) BETWEEN 1 AND 200)),
    ip_nets      TEXT CHECK (ip_nets IS NULL OR (json_valid(ip_nets) AND json_array_length(ip_nets) BETWEEN 1 AND 50)),
    device_id    INTEGER REFERENCES devices (id),     -- made with this device's token …
    token_id     INTEGER REFERENCES personal_tokens (id),   -- … or with this personal token: counts against its allowance
    version      INTEGER NOT NULL DEFAULT 1,
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    revealed_at  INTEGER,
    CHECK ((state = 'deleted') = (secret_enc IS NULL)),
    CHECK ((state = 'deleted') = (lookup_hash IS NULL))
) STRICT;
CREATE INDEX api_keys_user ON api_keys (user_id) WHERE state <> 'deleted';
CREATE INDEX api_keys_device ON api_keys (device_id) WHERE device_id IS NOT NULL;   -- also deleted ones: they count against
CREATE INDEX api_keys_token ON api_keys (token_id) WHERE token_id IS NOT NULL;      -- the allowance of what made them
CREATE UNIQUE INDEX api_keys_playground ON api_keys (user_id) WHERE kind = 'playground' AND state <> 'deleted';

-- ── Command line, desktop app, scripts ───────────────────────────────────────────────────────────────

CREATE TABLE device_requests (                        -- a sign-in that waits for the customer's approval
    id             TEXT PRIMARY KEY,
    flow           TEXT NOT NULL CHECK (flow IN ('browser', 'code')),
    client         TEXT NOT NULL CHECK (client IN ('blance-cli', 'blance-desktop')),
    device_hash    BLOB UNIQUE,                       -- flow 'code'
    user_code_hash BLOB UNIQUE,
    code_hash      BLOB UNIQUE,                       -- flow 'browser': the one-time code sent to the loopback address
    code_challenge TEXT,
    redirect_uri   TEXT,
    state_param    TEXT,
    scopes         TEXT NOT NULL CHECK (json_valid(scopes)),
    device_name    TEXT NOT NULL CHECK (length(device_name) BETWEEN 1 AND 60),
    ip             TEXT NOT NULL,
    country        TEXT,
    interval_s     INTEGER NOT NULL DEFAULT 5,
    last_poll_at   INTEGER,
    state          TEXT NOT NULL CHECK (state IN ('pending', 'approved', 'denied', 'used', 'expired')),
    user_id        INTEGER REFERENCES users (id),
    cap            INTEGER,                           -- chosen at approval; the key itself is made when the program fetches its token
    cap_period     TEXT,
    device_id      INTEGER REFERENCES devices (id),   -- what the first exchange made; a second use of the code ends it
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER NOT NULL
) STRICT;
CREATE INDEX device_requests_device ON device_requests (device_id) WHERE device_id IS NOT NULL;

CREATE TABLE devices (
    id           INTEGER PRIMARY KEY,
    public_id    TEXT NOT NULL UNIQUE,
    user_id      INTEGER NOT NULL REFERENCES users (id),
    client       TEXT NOT NULL CHECK (client IN ('blance-cli', 'blance-desktop')),
    flow         TEXT NOT NULL CHECK (flow IN ('browser', 'code')),
    name         TEXT NOT NULL,                       -- 'erased' 90 days after its end
    scopes       TEXT NOT NULL CHECK (json_valid(scopes)),
    allowance    INTEGER NOT NULL DEFAULT 0 CHECK (allowance >= 0),   -- the most all keys made with this token may spend
    allowance_period TEXT NOT NULL DEFAULT 'total' CHECK (allowance_period IN ('total', 'day', 'week', 'month')),
    token_hash   BLOB UNIQUE,
    created_at   INTEGER NOT NULL,
    created_ip   TEXT,
    last_seen_at INTEGER NOT NULL,
    last_ip      TEXT,
    expires_at   INTEGER NOT NULL,                    -- absolute end; idle end is last_seen_at + 90 days
    ended_at     INTEGER,
    end_reason   TEXT
) STRICT;
CREATE INDEX devices_user ON devices (user_id);     -- also ended ones: they are listed for 90 days

CREATE TABLE personal_tokens (
    id           INTEGER PRIMARY KEY,
    public_id    TEXT NOT NULL UNIQUE,
    user_id      INTEGER NOT NULL REFERENCES users (id),
    name         TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 50),
    token_hash   BLOB NOT NULL UNIQUE,
    shown_last4  TEXT NOT NULL,
    scopes       TEXT NOT NULL CHECK (json_valid(scopes)),
    allowance    INTEGER NOT NULL DEFAULT 0 CHECK (allowance >= 0),
    allowance_period TEXT NOT NULL DEFAULT 'total' CHECK (allowance_period IN ('total', 'day', 'week', 'month')),
    created_at   INTEGER NOT NULL,
    expires_at   INTEGER NOT NULL,
    last_used_at INTEGER,
    ended_at     INTEGER
) STRICT;
CREATE INDEX personal_tokens_user ON personal_tokens (user_id);

-- ── Telegram ─────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE telegram_links (
    id               INTEGER PRIMARY KEY,
    public_id        TEXT NOT NULL UNIQUE,
    user_id          INTEGER NOT NULL REFERENCES users (id),
    code_hash        BLOB UNIQUE,
    code_expires_at  INTEGER,
    telegram_user_id INTEGER,
    api_key_id       INTEGER REFERENCES api_keys (id),   -- made when the customer presses Allow, never earlier
    cap              INTEGER CHECK (cap > 0),
    cap_period       TEXT CHECK (cap_period IN ('total', 'day', 'week', 'month')),
    claimed_name     TEXT CHECK (length(claimed_name) <= 64),   -- shown once for Allow or Refuse, then emptied
    claimed_username TEXT CHECK (length(claimed_username) <= 32),   -- without the @; emptied together with the name
    country          TEXT CHECK (country IS NULL OR length(country) = 2),   -- from the browser that pressed Allow, good for 90 days
    language         TEXT NOT NULL DEFAULT 'en' CHECK (language IN ('en', 'id')),
    model            TEXT,
    state            TEXT NOT NULL CHECK (state IN ('offered', 'claimed', 'linked', 'ended')),
    blocked_at       INTEGER,                         -- the person blocked the bot
    created_at       INTEGER NOT NULL,
    linked_at        INTEGER,
    ended_at         INTEGER
) STRICT;
CREATE INDEX telegram_links_user ON telegram_links (user_id);
CREATE UNIQUE INDEX telegram_one_account ON telegram_links (telegram_user_id) WHERE state = 'linked';

-- The running conversation with the bot lives in the bot's memory only.

-- ── Models, providers, prices ────────────────────────────────────────────────────────────────────────

CREATE TABLE providers (
    id           INTEGER PRIMARY KEY,
    name         TEXT NOT NULL,
    wire         TEXT NOT NULL CHECK (wire IN ('anthropic', 'openai')),   -- the format it speaks
    preset       TEXT NOT NULL DEFAULT 'custom',
    base_url     TEXT NOT NULL,
    state        TEXT NOT NULL DEFAULT 'off' CHECK (state IN ('off', 'on', 'tripped', 'deleted')),   -- deleted: secrets wiped, row kept for old requests
    state_reason TEXT,
    state_at     INTEGER,
    approval_ref TEXT,                                -- where the provider allowed resale; without it only internal accounts are served
    approval_at  INTEGER,
    approval_by  TEXT,
    countries    TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(countries) AND json_type(countries) = 'array'),   -- '[]': nobody, '["*"]': no rule
    policy_date  TEXT,                                -- date of the policy the country list was copied from
    options      TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(options)),
    remark       TEXT NOT NULL DEFAULT '',
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    CHECK (approval_ref IS NULL OR length(trim(approval_ref)) >= 3),
    CHECK (state <> 'on' OR (json_array_length(countries) > 0 AND (countries = '["*"]' OR policy_date IS NOT NULL)))
) STRICT;
CREATE UNIQUE INDEX providers_name ON providers (name) WHERE state <> 'deleted';

CREATE TABLE provider_keys (
    id          INTEGER PRIMARY KEY,
    provider_id INTEGER NOT NULL REFERENCES providers (id),
    label       TEXT NOT NULL DEFAULT '',
    secret_enc  BLOB NOT NULL,
    shown_last4 TEXT NOT NULL,
    state       TEXT NOT NULL DEFAULT 'on' CHECK (state IN ('on', 'off', 'failed')),
    created_at  INTEGER NOT NULL,
    last_ok_at  INTEGER,
    last_error  TEXT
) STRICT;
CREATE INDEX provider_keys_provider ON provider_keys (provider_id);

CREATE TABLE end_users (                              -- a customer's profile at a model provider, so that a ban there hits one customer
    user_id     INTEGER NOT NULL REFERENCES users (id),
    provider_id INTEGER NOT NULL REFERENCES providers (id),
    profile     TEXT NOT NULL,
    state       TEXT NOT NULL DEFAULT 'ok' CHECK (state IN ('ok', 'restricted', 'banned')),
    checked_at  INTEGER,
    PRIMARY KEY (user_id, provider_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE models (
    id             INTEGER PRIMARY KEY,
    slug           TEXT NOT NULL UNIQUE,              -- the id customers send
    name           TEXT NOT NULL,
    maker          TEXT NOT NULL,
    kind           TEXT NOT NULL DEFAULT 'chat' CHECK (kind IN ('chat', 'embedding')),
    description    TEXT NOT NULL DEFAULT '',
    context_tokens INTEGER NOT NULL CHECK (context_tokens > 0),
    max_output     INTEGER NOT NULL CHECK (max_output >= 0),
    default_output INTEGER NOT NULL CHECK (default_output >= 0 AND default_output <= max_output),
    tool_overhead  INTEGER NOT NULL DEFAULT 1000 CHECK (tool_overhead >= 0),   -- tokens the maker adds when tools are sent
    image_tokens   INTEGER NOT NULL DEFAULT 4784 CHECK (image_tokens >= 0),    -- the most one image can cost
    min_tokens_per_s INTEGER NOT NULL DEFAULT 30 CHECK (min_tokens_per_s >= 0),   -- for answers the customer left when nothing was reported
    features       TEXT NOT NULL DEFAULT '[]' CHECK (json_valid(features)),    -- vision, pdf, tools, json, thinking, sampling, auto_cache, chat_cache, gift …
    state          TEXT NOT NULL DEFAULT 'off' CHECK (state IN ('on', 'hidden', 'off')),
    retires_at     INTEGER,
    sort           INTEGER NOT NULL DEFAULT 100,
    created_at     INTEGER NOT NULL,
    updated_at     INTEGER NOT NULL
) STRICT;

-- Append-only. The price of a model is its newest row with starts_at <= now; a request keeps the row it started with.
CREATE TABLE prices (
    id                  INTEGER PRIMARY KEY,
    model_id            INTEGER NOT NULL REFERENCES models (id),
    starts_at           INTEGER NOT NULL,
    unit                TEXT NOT NULL DEFAULT 'tokens' CHECK (unit IN ('tokens', 'request')),
    input               INTEGER NOT NULL DEFAULT 0 CHECK (input >= 0),
    output              INTEGER NOT NULL DEFAULT 0 CHECK (output >= 0),
    write_5m            INTEGER NOT NULL,             -- no defaults: a forgotten cache price would give input away
    write_1h            INTEGER NOT NULL,
    read                INTEGER NOT NULL CHECK (read >= 0),
    per_request         INTEGER NOT NULL DEFAULT 0 CHECK (per_request >= 0),   -- micro-rupiah
    long_over           INTEGER CHECK (long_over > 0),   -- total input above this: the long_ prices for the whole request
    long_input          INTEGER,
    long_output         INTEGER,
    long_write_5m       INTEGER,
    long_write_1h       INTEGER,
    long_read           INTEGER,
    cost                TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(cost)),   -- what the provider charges us, same field names, rupiah per 1M
    source              TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(source)), -- provider list price in US dollars, rate and markup used
    note                TEXT NOT NULL DEFAULT '',
    created_at          INTEGER NOT NULL,
    created_by          TEXT NOT NULL,
    CHECK (unit = 'request' OR input + output > 0),
    CHECK (unit = 'tokens' OR per_request > 0),
    -- Written and long-prompt tokens are never cheaper, so the highest price is a true worst case.
    CHECK (write_5m >= input AND write_1h >= write_5m AND read <= input),
    CHECK (long_over IS NULL OR (long_input >= input AND long_output >= output
           AND long_write_5m >= max(write_5m, long_input) AND long_write_1h >= max(write_1h, long_write_5m)
           AND long_read BETWEEN read AND long_input)),
    CHECK ((long_over IS NULL) = (long_input IS NULL) AND (long_over IS NULL) = (long_output IS NULL)
           AND (long_over IS NULL) = (long_write_5m IS NULL) AND (long_over IS NULL) = (long_write_1h IS NULL)
           AND (long_over IS NULL) = (long_read IS NULL)),
    UNIQUE (model_id, starts_at)
) STRICT;

CREATE TABLE routes (
    id             INTEGER PRIMARY KEY,
    model_id       INTEGER NOT NULL REFERENCES models (id),
    provider_id    INTEGER NOT NULL REFERENCES providers (id),
    upstream_model TEXT NOT NULL,
    priority       INTEGER NOT NULL DEFAULT 1,
    weight         INTEGER NOT NULL DEFAULT 1 CHECK (weight > 0),
    enabled        INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    cost           TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(cost)),   -- replaces prices.cost when this provider charges something else
    UNIQUE (model_id, provider_id, upstream_model)
) STRICT;

-- ── Requests ─────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE requests (
    id              INTEGER PRIMARY KEY,
    public_id       TEXT NOT NULL UNIQUE,
    user_id         INTEGER NOT NULL REFERENCES users (id),
    key_id          INTEGER NOT NULL REFERENCES api_keys (id),
    model_id        INTEGER NOT NULL REFERENCES models (id),
    provider_id     INTEGER NOT NULL REFERENCES providers (id),   -- the route is chosen before the reserve; the last one tried stays
    price_id        INTEGER NOT NULL REFERENCES prices (id),
    endpoint        TEXT NOT NULL CHECK (endpoint IN ('messages', 'chat', 'responses', 'embeddings')),
    streamed        INTEGER NOT NULL CHECK (streamed IN (0, 1)),
    started_at      INTEGER NOT NULL,
    first_byte_at   INTEGER,
    ended_at        INTEGER,
    state           TEXT NOT NULL DEFAULT 'running'
                    CHECK (state IN ('running', 'ok', 'cut', 'left', 'stopped', 'failed', 'lost')),
                    -- cut: the provider ended early. left: the customer disconnected. stopped: ended by us or on request.
                    -- failed: an error, free. lost: our own crash, free.
    http_status     INTEGER,
    error_code      TEXT,
    stop_reason     TEXT,
    tokens_plain    INTEGER NOT NULL DEFAULT 0,       -- plain input: neither written to nor read from a cache
    tokens_write_5m INTEGER NOT NULL DEFAULT 0,
    tokens_write_1h INTEGER NOT NULL DEFAULT 0,
    tokens_read     INTEGER NOT NULL DEFAULT 0,
    tokens_out      INTEGER NOT NULL DEFAULT 0,       -- all output, thinking included
    tokens_thinking INTEGER NOT NULL DEFAULT 0,
    estimated       INTEGER NOT NULL DEFAULT 0 CHECK (estimated IN (0, 1)),
    long_price      INTEGER NOT NULL DEFAULT 0 CHECK (long_price IN (0, 1)),
    limit_asked     INTEGER,
    limit_sent      INTEGER,
    limit_left      INTEGER,                          -- micro-rupiah that were left when the limit was lowered; NULL: it was not
    limit_by_key    INTEGER CHECK (limit_by_key IN (0, 1)),   -- 1: the key's cap was the smaller side, 0: the balance
    hold_first      INTEGER NOT NULL,                 -- the reservation made before sending
    hold_last       INTEGER NOT NULL,                 -- after it was adjusted to the real input
    cost            INTEGER NOT NULL DEFAULT 0 CHECK (cost >= 0),
    absorbed        INTEGER NOT NULL DEFAULT 0 CHECK (absorbed >= 0),
    provider_cost   INTEGER NOT NULL DEFAULT 0 CHECK (provider_cost >= 0),
    core_us         INTEGER,                          -- our own time before sending, microseconds
    upstream_id     TEXT,
    client          TEXT,                             -- claude-code, openai-python, blance-cli …
    ip              TEXT,                             -- removed after 90 days
    country         TEXT,
    CHECK (cost <= hold_last)
) STRICT;
CREATE INDEX requests_user_time ON requests (user_id, started_at);
CREATE INDEX requests_key_time ON requests (key_id, started_at);
CREATE INDEX requests_time ON requests (started_at);
CREATE INDEX requests_running ON requests (user_id) WHERE state = 'running';
-- Few requests end in another way than 'ok', so these two stay small, and a normal request never touches them. They hold
-- everything that is added up, because the requests themselves lie far apart on the disk.
CREATE INDEX requests_odd_user ON requests (user_id, started_at, state, key_id, model_id, provider_id, error_code,
    tokens_plain, tokens_write_5m, tokens_write_1h, tokens_read, tokens_out, cost) WHERE state NOT IN ('running', 'ok');
CREATE INDEX requests_odd_time ON requests (started_at, state, key_id, model_id, provider_id, error_code,
    tokens_plain, tokens_write_5m, tokens_write_1h, tokens_read, tokens_out, cost) WHERE state NOT IN ('running', 'ok');

CREATE TABLE holds (
    request_id INTEGER PRIMARY KEY REFERENCES requests (id),
    user_id    INTEGER NOT NULL REFERENCES users (id),
    key_id     INTEGER NOT NULL REFERENCES api_keys (id),
    amount     INTEGER NOT NULL CHECK (amount >= 0),
    created_at INTEGER NOT NULL,
    instance   TEXT NOT NULL
) STRICT;
CREATE INDEX holds_instance ON holds (instance);
CREATE INDEX holds_user ON holds (user_id);

-- Hourly totals, kept for good. Detailed rows go after 13 months.
CREATE TABLE usage_hours (
    user_id       INTEGER NOT NULL,
    hour          INTEGER NOT NULL,                   -- start of the hour, UTC
    key_id        INTEGER NOT NULL,
    model_id      INTEGER NOT NULL,
    provider_id   INTEGER NOT NULL,
    requests      INTEGER NOT NULL DEFAULT 0,
    failed        INTEGER NOT NULL DEFAULT 0,         -- those that brought nothing: failed, lost, or an error code and no cost
    tokens_in     INTEGER NOT NULL DEFAULT 0,         -- all input, cache included
    tokens_read   INTEGER NOT NULL DEFAULT 0,
    tokens_out    INTEGER NOT NULL DEFAULT 0,
    cost          INTEGER NOT NULL DEFAULT 0,
    provider_cost INTEGER NOT NULL DEFAULT 0,
    absorbed      INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (user_id, hour, key_id, model_id, provider_id)
) STRICT, WITHOUT ROWID;
CREATE INDEX usage_hours_hour ON usage_hours (hour);
CREATE INDEX usage_hours_key ON usage_hours (key_id, hour);   -- one key of an account that has a thousand

-- Requests refused before they started: counted by cause, with the facts of the newest one.
CREATE TABLE refusals (
    user_id  INTEGER NOT NULL,
    hour     INTEGER NOT NULL,
    key_id   INTEGER NOT NULL,
    code     TEXT NOT NULL,
    model    TEXT NOT NULL DEFAULT '' CHECK (length(model) <= 100),   -- only ids from the catalogue
    count    INTEGER NOT NULL DEFAULT 0,
    first_at INTEGER NOT NULL,
    last_at  INTEGER NOT NULL,
    http_status  INTEGER NOT NULL,
    last_request TEXT NOT NULL,                       -- req_ id
    last_tokens  INTEGER,                             -- input it brought
    last_limit   INTEGER,                             -- output it asked for
    last_needed  INTEGER,                             -- micro-rupiah it could have cost
    last_left    INTEGER,                             -- micro-rupiah that were left
    PRIMARY KEY (user_id, hour, key_id, code, model)
) STRICT, WITHOUT ROWID;
CREATE INDEX refusals_hour ON refusals (hour);

-- ── Credit ───────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE notes (                                  -- free text by operators; emptied when the customer is erased
    id      INTEGER PRIMARY KEY,
    user_id INTEGER REFERENCES users (id),
    at      INTEGER NOT NULL,
    text    TEXT NOT NULL CHECK (text = '' OR length(trim(text)) >= 3)
) STRICT;

CREATE TABLE ledger (
    id            INTEGER PRIMARY KEY,
    user_id       INTEGER NOT NULL REFERENCES users (id),
    at            INTEGER NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('topup', 'code', 'welcome', 'add', 'take', 'reversal', 'import')),
    amount        INTEGER NOT NULL CHECK (amount <> 0),
    balance_after INTEGER NOT NULL CHECK (balance_after >= 0),
    ref           TEXT NOT NULL,                      -- see 10-money.md 3.5. A source counts once
    actor         TEXT NOT NULL,                      -- payment:tripay, operator:rina, customer, system
    note_id       INTEGER REFERENCES notes (id),
    UNIQUE (kind, ref),
    CHECK ((kind IN ('take', 'reversal')) = (amount < 0)),
    CHECK (kind NOT IN ('add', 'take') OR note_id IS NOT NULL)
) STRICT;
CREATE INDEX ledger_user ON ledger (user_id, at);
CREATE INDEX ledger_actor ON ledger (actor, at);
CREATE INDEX ledger_time ON ledger (at);

CREATE TABLE orders (
    id                TEXT PRIMARY KEY,               -- TU-YYYYMMDD-XXXXXX
    user_id           INTEGER NOT NULL REFERENCES users (id),
    method            TEXT NOT NULL CHECK (method IN ('bank', 'crypto')),
    provider          TEXT NOT NULL CHECK (provider IN ('tripay', 'duitku', 'oxapay')),
    provider_mode     TEXT NOT NULL CHECK (provider_mode IN ('sandbox', 'production')),
    channel           TEXT,
    rupiah            INTEGER NOT NULL CHECK (rupiah > 0),              -- whole rupiah, what the customer pays
    state             TEXT NOT NULL CHECK (state IN ('created', 'pending', 'credited', 'failed', 'expired',
                                                     'cancelled', 'needs_review', 'closed', 'reversed')),
    provider_ref      TEXT,
    checkout_url      TEXT,
    pay_code          TEXT,                           -- account number or payment code, when the provider gives one
    qr_text           TEXT,                           -- content of the QR code, drawn by us
    signature_version INTEGER,
    provider_state    TEXT,
    fee               INTEGER,                        -- what the payment provider keeps, micro-rupiah, when it says so
    created_at        INTEGER NOT NULL,
    updated_at        INTEGER NOT NULL,
    expires_at        INTEGER NOT NULL,
    credited_at       INTEGER,
    credited          INTEGER NOT NULL DEFAULT 0 CHECK (credited >= 0),
    taken_back        INTEGER NOT NULL DEFAULT 0 CHECK (taken_back >= 0),
    checked_at        INTEGER,
    checks            INTEGER NOT NULL DEFAULT 0,
    last_error        TEXT,
    review_reason     TEXT,
    alert             TEXT,
    received          TEXT CHECK (received IS NULL OR json_valid(received)),
    contact_enc       BLOB,                           -- receipt address and phone given for this payment
    country           TEXT,
    notice_version    TEXT,
    notice_at         INTEGER,
    form_token        TEXT UNIQUE,                    -- one order per submitted form
    linked_ledger_id  INTEGER REFERENCES ledger (id), -- closed because an operator had already added the credit by hand
    told_at           INTEGER,                        -- a signed message came, and the provider has not yet answered our question
    told_ref          TEXT,                           -- the provider's number in that message
    CHECK (taken_back <= credited),
    CHECK ((state IN ('credited', 'reversed')) = (credited > 0))
) STRICT;
CREATE UNIQUE INDEX orders_provider_ref ON orders (provider, provider_ref) WHERE provider_ref IS NOT NULL;
CREATE INDEX orders_user ON orders (user_id, created_at);
CREATE INDEX orders_state ON orders (state, updated_at);
CREATE INDEX orders_told ON orders (told_at) WHERE told_at IS NOT NULL;
CREATE INDEX orders_time ON orders (created_at);
CREATE INDEX orders_alert ON orders (created_at) WHERE alert IS NOT NULL;

CREATE TABLE order_events (
    id         INTEGER PRIMARY KEY,
    order_id   TEXT NOT NULL REFERENCES orders (id),
    at         INTEGER NOT NULL,
    from_state TEXT,
    to_state   TEXT,
    actor      TEXT NOT NULL,
    note       TEXT NOT NULL DEFAULT ''
) STRICT;
CREATE INDEX order_events_order ON order_events (order_id, id);

CREATE TABLE order_payloads (
    id       INTEGER PRIMARY KEY,
    order_id TEXT NOT NULL,                           -- may name an order we do not know
    provider TEXT NOT NULL,
    at       INTEGER NOT NULL,
    kind     TEXT NOT NULL,
    body     TEXT NOT NULL                            -- secrets and personal data masked, at most 20 000 characters
) STRICT;
CREATE INDEX order_payloads_order ON order_payloads (order_id, id);
CREATE INDEX order_payloads_kind ON order_payloads (kind, id);
-- Money that belongs to no order we know. Few, or none.
CREATE INDEX order_payloads_unknown ON order_payloads (order_id, provider, id) WHERE kind = 'unknown';

CREATE TABLE topup_codes (
    id         INTEGER PRIMARY KEY,
    batch      TEXT NOT NULL,
    name       TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 40),
    code_hash  BLOB NOT NULL UNIQUE,
    shown_last4 TEXT NOT NULL,
    amount     INTEGER NOT NULL CHECK (amount > 0),
    state      TEXT NOT NULL DEFAULT 'unused' CHECK (state IN ('unused', 'used', 'off')),
    expires_at INTEGER,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    used_at    INTEGER,
    used_by    INTEGER REFERENCES users (id)
) STRICT;

-- ── Operators ────────────────────────────────────────────────────────────────────────────────────────

CREATE TABLE operators (
    id                INTEGER PRIMARY KEY,
    name              TEXT NOT NULL UNIQUE CHECK (length(name) BETWEEN 1 AND 40),
    role              TEXT NOT NULL CHECK (role IN ('owner', 'staff')),
    password_enc      BLOB,
    tailnet_login     TEXT,
    state             TEXT NOT NULL CHECK (state IN ('invited', 'active', 'off')),
    invite_hash       BLOB UNIQUE,
    invite_expires_at INTEGER,
    created_at        INTEGER NOT NULL,
    last_sign_in_at   INTEGER
) STRICT;

CREATE TABLE operator_sessions (
    id            TEXT PRIMARY KEY,
    operator_id   INTEGER NOT NULL REFERENCES operators (id),
    cur_hash      BLOB NOT NULL UNIQUE CHECK (length(cur_hash) = 32),
    next_hash     BLOB UNIQUE,
    next_at       INTEGER,
    prev_hash     BLOB UNIQUE,
    prev_until    INTEGER,
    created_at    INTEGER NOT NULL,
    rotated_at    INTEGER NOT NULL,
    last_seen_at  INTEGER NOT NULL,
    expires_at    INTEGER NOT NULL,
    auth_at       INTEGER NOT NULL,
    tailnet_ip    TEXT NOT NULL,
    tailnet_login TEXT,
    user_agent    TEXT,
    ended_at      INTEGER,
    end_reason    TEXT
) STRICT;

CREATE TABLE audit_log (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,  -- never reused: a gap shows that lines are missing
    at            INTEGER NOT NULL,
    actor_kind    TEXT NOT NULL CHECK (actor_kind IN ('operator', 'host', 'system')),
    actor_id      INTEGER,
    actor_name    TEXT NOT NULL,
    tailnet_ip    TEXT,
    tailnet_login TEXT,
    action        TEXT NOT NULL,
    target_kind   TEXT NOT NULL,
    target_id     TEXT NOT NULL,
    before_json   TEXT CHECK (before_json IS NULL OR json_valid(before_json)),   -- ids, amounts, states, or the word 'changed'
    after_json    TEXT CHECK (after_json IS NULL OR json_valid(after_json)),
    amount        INTEGER,
    note_id       INTEGER REFERENCES notes (id),
    note_mac      BLOB,                               -- the chain covers this, so an emptied note does not break it
    prev_mac      BLOB NOT NULL,
    mac           BLOB NOT NULL,
    CHECK (amount IS NULL OR note_id IS NOT NULL)
) STRICT;
CREATE INDEX audit_target ON audit_log (target_kind, target_id, at);
CREATE INDEX audit_time ON audit_log (at);

CREATE TABLE switches (                               -- emergency stops
    scope        TEXT NOT NULL CHECK (scope IN ('all', 'signup', 'provider', 'model', 'customer', 'customer_provider', 'key', 'country', 'device_flow')),
    target       TEXT NOT NULL,
    reason       TEXT NOT NULL CHECK (length(trim(reason)) >= 3),
    public_text  TEXT,
    stop_running INTEGER NOT NULL CHECK (stop_running IN (0, 1)),
    set_by       TEXT NOT NULL,
    set_at       INTEGER NOT NULL,
    until        INTEGER,
    PRIMARY KEY (scope, target)
) STRICT, WITHOUT ROWID;

CREATE TABLE signals (                                -- "stop running requests of …", read by every live server once a second
    id     INTEGER PRIMARY KEY AUTOINCREMENT,         -- never reused: servers remember the last one they read
    at     INTEGER NOT NULL,
    kind   TEXT NOT NULL CHECK (kind IN ('request', 'key', 'user', 'session', 'device', 'provider', 'model', 'country',
                                               'customer_provider', 'all')),
    target TEXT NOT NULL
) STRICT;

CREATE TABLE barred (                                 -- survives erasure on purpose, holds nothing readable
    value_hash   BLOB PRIMARY KEY,
    kind         TEXT NOT NULL CHECK (kind IN ('email', 'telegram')),
    reason       TEXT NOT NULL,
    created_at   INTEGER NOT NULL,
    delete_after INTEGER NOT NULL
) STRICT, WITHOUT ROWID;

CREATE TABLE privacy_requests (
    id          INTEGER PRIMARY KEY,
    user_id     INTEGER NOT NULL REFERENCES users (id),
    kind        TEXT NOT NULL CHECK (kind IN ('export', 'erase', 'correct', 'restrict', 'object')),
    received_at INTEGER NOT NULL,
    verified_at INTEGER,
    due_at      INTEGER NOT NULL,
    state       TEXT NOT NULL CHECK (state IN ('open', 'done', 'refused')),
    answer      TEXT,
    closed_at   INTEGER
) STRICT;

-- ── Messages out ─────────────────────────────────────────────────────────────────────────────────────

-- Written in the same transaction as the event that causes it. dedupe_key stops doubles ('cap80:key_…:2026-12').
CREATE TABLE outbox (
    id         INTEGER PRIMARY KEY,
    public_id  TEXT NOT NULL UNIQUE,
    channel    TEXT NOT NULL CHECK (channel IN ('email', 'telegram', 'telegram_ops')),
    user_id    INTEGER REFERENCES users (id),
    target_enc BLOB,                                  -- address or Telegram user id; NULL for the operators. Emptied when sent
    kind       TEXT NOT NULL,                         -- signup_code, payment_credited, key_near_cap, order_review …
    facts_enc  BLOB,                                  -- sealed JSON for the text template. Emptied when sent
    dedupe_key TEXT NOT NULL UNIQUE,
    silent     INTEGER NOT NULL DEFAULT 0 CHECK (silent IN (0, 1)),
    state      TEXT NOT NULL CHECK (state IN ('queued', 'sending', 'sent', 'failed', 'expired')),
    tries      INTEGER NOT NULL DEFAULT 0,
    next_at    INTEGER NOT NULL,
    not_after  INTEGER NOT NULL,
    reply      TEXT,
    created_at INTEGER NOT NULL,
    sent_at    INTEGER
) STRICT;
CREATE INDEX outbox_due ON outbox (channel, next_at, tries, state) WHERE state IN ('queued', 'sending');
CREATE INDEX outbox_user ON outbox (user_id, kind) WHERE user_id IS NOT NULL;
CREATE INDEX outbox_failed ON outbox (created_at) WHERE state = 'failed';

-- ── Running the service ──────────────────────────────────────────────────────────────────────────────

CREATE TABLE once (                                   -- the same form or Idempotency-Key gives the same result, 24 hours
    scope     TEXT NOT NULL,                          -- 'api:key', 'form:key', 'ops:add', 'ops:take', 'ops:codes' …
    actor     TEXT NOT NULL,                          -- usr_, dev_ or tok_ id, operator name: another token never sees it
    token     BLOB NOT NULL CHECK (length(token) = 32),   -- HMAC of the form token or Idempotency-Key
    body_hash BLOB NOT NULL CHECK (length(body_hash) = 32),
    answer    TEXT NOT NULL,                          -- public id of what was made, never a secret
    at        INTEGER NOT NULL,
    PRIMARY KEY (scope, actor, token)
) STRICT, WITHOUT ROWID;

CREATE TABLE leases (                                 -- which server is alive, and which one runs a job
    name   TEXT PRIMARY KEY,                          -- 'instance:<id>', and 'active' for the one server that runs the jobs
    holder TEXT NOT NULL,
    until  INTEGER NOT NULL,
    data   TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data))
) STRICT;

CREATE TABLE job_runs (
    name        TEXT PRIMARY KEY,
    started_at  INTEGER,
    finished_at INTEGER,
    ok_at       INTEGER,
    error       TEXT,
    data        TEXT NOT NULL DEFAULT '{}' CHECK (json_valid(data))
) STRICT;

CREATE TABLE journal_lines (                          -- lines for /journal/closed.jsonl that are not in the file yet
    id   INTEGER PRIMARY KEY AUTOINCREMENT,
    line TEXT NOT NULL CHECK (json_valid(line))
) STRICT;

CREATE TABLE minutes (                                -- small numbers for the operator's charts, 30 days
    at    INTEGER NOT NULL,
    name  TEXT NOT NULL,                              -- 'core_p50_us', 'core_p95_us', 'first_byte_p95_ms:3', 'rss_bytes' …
    value INTEGER NOT NULL,
    PRIMARY KEY (at, name)
) STRICT, WITHOUT ROWID;

CREATE TABLE import_runs (
    id     INTEGER PRIMARY KEY,
    source TEXT NOT NULL UNIQUE,
    at     INTEGER NOT NULL,
    report TEXT NOT NULL CHECK (json_valid(report))
) STRICT;

-- ── What nobody may rewrite ──────────────────────────────────────────────────────────────────────────

CREATE TRIGGER ledger_no_update BEFORE UPDATE ON ledger BEGIN SELECT RAISE (ABORT, 'the ledger is append-only'); END;
CREATE TRIGGER ledger_no_delete BEFORE DELETE ON ledger BEGIN SELECT RAISE (ABORT, 'the ledger is append-only'); END;
CREATE TRIGGER audit_no_update BEFORE UPDATE ON audit_log BEGIN SELECT RAISE (ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER audit_no_delete BEFORE DELETE ON audit_log BEGIN SELECT RAISE (ABORT, 'the audit log is append-only'); END;
CREATE TRIGGER prices_no_update BEFORE UPDATE ON prices BEGIN SELECT RAISE (ABORT, 'prices are append-only'); END;
CREATE TRIGGER prices_no_delete BEFORE DELETE ON prices BEGIN SELECT RAISE (ABORT, 'prices are append-only'); END;

-- ── What must hold, whatever the code does ───────────────────────────────────────────────────────────

-- Nothing more is ever held than fits under the cap, and within one period a key that is past its cap only shrinks. Another
-- period counts other requests, and their sum may already be above a cap that was lowered since.
CREATE TRIGGER api_keys_cap BEFORE UPDATE OF spent, held, cap ON api_keys
WHEN NEW.spent + NEW.held > NEW.cap AND
     (NEW.held > OLD.held OR (NEW.spent + NEW.held > OLD.spent + OLD.held AND NEW.cap_period = OLD.cap_period AND
                              NEW.period_start = OLD.period_start))
BEGIN SELECT RAISE (ABORT, 'a key may not grow past its cap'); END;

CREATE TRIGGER models_start_off BEFORE INSERT ON models WHEN NEW.state <> 'off'
BEGIN SELECT RAISE (ABORT, 'a new model starts switched off'); END;

CREATE TRIGGER models_need_price BEFORE UPDATE OF state ON models
WHEN NEW.state <> 'off' AND NOT EXISTS (SELECT 1 FROM prices WHERE model_id = NEW.id)
BEGIN SELECT RAISE (ABORT, 'a model without a price cannot be served'); END;
