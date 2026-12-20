"""Configuration from environment variables only, validated once at start.

validate() never touches the network, so `python -m billing selftest` can run anywhere.
The service refuses to start while validate() reports an error.
"""

import json
import os
import re
from dataclasses import dataclass, field
from urllib.parse import urlsplit

PROVIDER_BASES = {
    # (sandbox, production). Duitku POP and OxaPay v1; Tripay closed payment.
    "tripay": ("https://tripay.co.id/api-sandbox", "https://tripay.co.id/api"),
    "duitku": ("https://api-sandbox.duitku.com", "https://api-prod.duitku.com"),
    "oxapay": ("https://api.oxapay.com/v1", "https://api.oxapay.com/v1"),
}

DEFAULT_TRIPAY_CHANNELS = "QRIS,QRIS2,BRIVA,BNIVA,MANDIRIVA,BCAVA,PERMATAVA,OVO,DANA,SHOPEEPAY"
_HOST_RE = re.compile(r"^(?=.{1,253}$)([A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,63}$")
_COUNTRY_RE = re.compile(r"^[A-Z]{2}$")
_CHANNEL_RE = re.compile(r"^[A-Z0-9_]{2,32}$")
_USERNAME_RE = re.compile(r"^[^\s%]{1,64}$")


def _env(environ, name, default=""):
    value = environ.get(name)
    if value is None:
        return default
    # A trailing newline or quotes in .env are the commonest cause of signature failures.
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
        value = value[1:-1].strip()
    return value


def _int(environ, name, default, errors):
    raw = _env(environ, name, "")
    if raw == "":
        return default
    if not re.fullmatch(r"-?\d+", raw):
        errors.append(f"{name} must be a whole number (got {raw!r}).")
        return default
    return int(raw)


def _bool(environ, name, default, errors):
    raw = _env(environ, name, "").lower()
    if raw == "":
        return default
    if raw in ("1", "true", "yes", "on"):
        return True
    if raw in ("0", "false", "no", "off"):
        return False
    errors.append(f"{name} must be true or false (got {raw!r}).")
    return default


@dataclass
class Config:
    gateway_url: str = "http://172.30.0.10:3000"
    gateway_token: str = ""
    service_username: str = ""
    db_path: str = "/data/billing.db"
    bind: str = "0.0.0.0"
    public_port: int = 8090
    operator_port: int = 8091
    log_level: str = "info"
    web_hostname: str = ""
    rate: int = 16300
    provider: str = "none"
    packs: list = field(default_factory=lambda: [50000, 100000, 250000, 500000])
    min_idr: int = 20000
    max_idr: int = 5000000
    daily_max_idr: int = 10000000
    max_open_orders: int = 3
    order_ttl_min: int = 60
    terms_version: str = "1"
    tripay_mode: str = "sandbox"
    tripay_merchant_code: str = ""
    tripay_api_key: str = ""
    tripay_private_key: str = ""
    tripay_channels: list = field(default_factory=lambda: DEFAULT_TRIPAY_CHANNELS.split(","))
    duitku_mode: str = "sandbox"
    duitku_merchant_code: str = ""
    duitku_api_key: str = ""
    duitku_signature_version: int = 1
    crypto_enabled: bool = False
    crypto_provider: str = "oxapay"
    oxapay_mode: str = "sandbox"
    oxapay_merchant_key: str = ""
    crypto_min_idr: int = 50000
    crypto_block_countries: list = field(default_factory=lambda: ["ID"])
    crypto_allow_unknown_country: bool = False
    crypto_notice_version: str = "1"
    test_base_urls: dict = field(default_factory=dict)
    skip_readback: bool = False
    poll_seconds: int = 60
    force_ipv4: bool = True
    errors: list = field(default_factory=list)
    warnings: list = field(default_factory=list)

    # Derived helpers -------------------------------------------------------------------

    @property
    def bank_enabled(self) -> bool:
        return self.provider in ("tripay", "duitku")

    @property
    def payments_enabled(self) -> bool:
        return self.bank_enabled or self.crypto_enabled

    def mode_of(self, provider: str) -> str:
        return {"tripay": self.tripay_mode, "duitku": self.duitku_mode,
                "oxapay": self.oxapay_mode}.get(provider, "production")

    def base_url(self, provider: str) -> str:
        if provider in self.test_base_urls:
            return self.test_base_urls[provider].rstrip("/")
        sandbox, production = PROVIDER_BASES[provider]
        return sandbox if self.mode_of(provider) == "sandbox" else production

    def callback_url(self, provider: str) -> str:
        return f"https://{self.web_hostname}/api/pay/webhook/{provider}"

    def return_url(self, order_id: str = "") -> str:
        # Duitku appends its own query string, so it gets the bare page (critique 1.7).
        base = f"https://{self.web_hostname}/pay/return/"
        return f"{base}?o={order_id}" if order_id else base

    def crypto_min(self) -> int:
        return max(self.crypto_min_idr, self.min_idr)

    def redacted(self) -> dict:
        def secret(v):
            return "(set)" if v else "(empty)"
        return {
            "gateway_url": self.gateway_url,
            "gateway_token": secret(self.gateway_token),
            "service_username": self.service_username or "(empty)",
            "db_path": self.db_path,
            "bind": self.bind,
            "public_port": self.public_port,
            "operator_port": self.operator_port,
            "web_hostname": self.web_hostname or "(empty)",
            "rate_idr_per_usd": self.rate,
            "provider": self.provider,
            "packs_idr": self.packs,
            "min_idr": self.min_idr,
            "max_idr": self.max_idr,
            "daily_max_idr": self.daily_max_idr,
            "max_open_orders": self.max_open_orders,
            "order_ttl_min": self.order_ttl_min,
            "terms_version": self.terms_version,
            "tripay": {"mode": self.tripay_mode, "merchant_code": self.tripay_merchant_code or "(empty)",
                       "api_key": secret(self.tripay_api_key),
                       "private_key": secret(self.tripay_private_key),
                       "channels": self.tripay_channels},
            "duitku": {"mode": self.duitku_mode, "merchant_code": self.duitku_merchant_code or "(empty)",
                       "api_key": secret(self.duitku_api_key),
                       "signature_version": self.duitku_signature_version},
            "crypto": {"enabled": self.crypto_enabled, "provider": self.crypto_provider,
                       "mode": self.oxapay_mode, "merchant_key": secret(self.oxapay_merchant_key),
                       "min_idr": self.crypto_min(), "block_countries": self.crypto_block_countries,
                       "allow_unknown_country": self.crypto_allow_unknown_country,
                       "notice_version": self.crypto_notice_version},
            "test_base_urls": sorted(self.test_base_urls) or None,
            "skip_readback": self.skip_readback,
            "poll_seconds": self.poll_seconds,
            "force_ipv4": self.force_ipv4,
        }


def load(environ=None) -> Config:
    env = os.environ if environ is None else environ
    errors, warnings = [], []
    c = Config()
    c.gateway_url = _env(env, "BILLING_GATEWAY_URL", c.gateway_url).rstrip("/")
    c.gateway_token = _env(env, "BILLING_GATEWAY_TOKEN")
    c.service_username = _env(env, "BILLING_SERVICE_USERNAME")
    c.db_path = _env(env, "BILLING_DB_PATH", c.db_path)
    c.bind = _env(env, "BILLING_BIND", c.bind)
    c.public_port = _int(env, "BILLING_PUBLIC_PORT", c.public_port, errors)
    c.operator_port = _int(env, "BILLING_OPERATOR_PORT", c.operator_port, errors)
    c.log_level = _env(env, "BILLING_LOG_LEVEL", c.log_level).lower()
    c.web_hostname = _env(env, "WEB_HOSTNAME").lower()
    c.rate = _int(env, "PAY_IDR_PER_USD", c.rate, errors)
    c.provider = _env(env, "PAY_PROVIDER", "none").lower() or "none"
    c.min_idr = _int(env, "PAY_MIN_IDR", c.min_idr, errors)
    c.max_idr = _int(env, "PAY_MAX_IDR", c.max_idr, errors)
    c.daily_max_idr = _int(env, "PAY_DAILY_MAX_IDR", c.daily_max_idr, errors)
    c.max_open_orders = _int(env, "PAY_MAX_OPEN_ORDERS", c.max_open_orders, errors)
    c.order_ttl_min = _int(env, "PAY_ORDER_TTL_MIN", c.order_ttl_min, errors)
    c.terms_version = _env(env, "PAY_TERMS_VERSION", c.terms_version)
    packs_raw = _env(env, "PAY_PACKS_IDR", "50000,100000,250000,500000")
    packs = []
    for part in [p.strip() for p in packs_raw.split(",") if p.strip()]:
        if not part.isdigit():
            errors.append(f"PAY_PACKS_IDR has a value that is not a whole number: {part!r}.")
            continue
        packs.append(int(part))
    c.packs = sorted(set(packs))

    c.tripay_mode = _env(env, "TRIPAY_MODE", "sandbox").lower()
    c.tripay_merchant_code = _env(env, "TRIPAY_MERCHANT_CODE")
    c.tripay_api_key = _env(env, "TRIPAY_API_KEY")
    c.tripay_private_key = _env(env, "TRIPAY_PRIVATE_KEY")
    channels_raw = _env(env, "TRIPAY_CHANNELS", DEFAULT_TRIPAY_CHANNELS)
    c.tripay_channels = [ch.strip().upper() for ch in channels_raw.split(",") if ch.strip()]

    c.duitku_mode = _env(env, "DUITKU_MODE", "sandbox").lower()
    c.duitku_merchant_code = _env(env, "DUITKU_MERCHANT_CODE")
    c.duitku_api_key = _env(env, "DUITKU_API_KEY")
    c.duitku_signature_version = _int(env, "DUITKU_SIGNATURE_VERSION", 1, errors)

    c.crypto_enabled = _bool(env, "CRYPTO_ENABLED", False, errors)
    c.crypto_provider = _env(env, "CRYPTO_PROVIDER", "oxapay").lower()
    c.oxapay_mode = _env(env, "OXAPAY_MODE", "sandbox").lower()
    c.oxapay_merchant_key = _env(env, "OXAPAY_MERCHANT_KEY")
    c.crypto_min_idr = _int(env, "CRYPTO_MIN_IDR", c.crypto_min_idr, errors)
    block_raw = _env(env, "CRYPTO_BLOCK_COUNTRIES", "ID")
    c.crypto_block_countries = [x.strip().upper() for x in block_raw.split(",") if x.strip()]
    c.crypto_allow_unknown_country = _bool(env, "CRYPTO_ALLOW_UNKNOWN_COUNTRY", False, errors)
    c.crypto_notice_version = _env(env, "CRYPTO_NOTICE_VERSION", "1")

    raw_urls = _env(env, "BILLING_TEST_BASE_URLS")
    if raw_urls:
        try:
            parsed = json.loads(raw_urls)
            if not isinstance(parsed, dict):
                raise ValueError
            c.test_base_urls = {str(k).lower(): str(v) for k, v in parsed.items()}
        except ValueError:
            errors.append("BILLING_TEST_BASE_URLS must be a JSON object such as "
                          '{"tripay":"http://mock:8099/tripay"}.')
    c.skip_readback = _bool(env, "PAY_SANDBOX_SKIP_READBACK", False, errors)
    c.poll_seconds = _int(env, "BILLING_POLL_SECONDS", 60, errors)
    c.force_ipv4 = _bool(env, "BILLING_FORCE_IPV4", True, errors)

    c.errors, c.warnings = errors, warnings
    validate(c)
    return c


def validate(c: Config) -> Config:
    e, w = c.errors, c.warnings
    if not (1 <= c.public_port <= 65535) or not (1 <= c.operator_port <= 65535):
        e.append("BILLING_PUBLIC_PORT and BILLING_OPERATOR_PORT must be TCP ports.")
    if c.public_port == c.operator_port:
        e.append("BILLING_PUBLIC_PORT and BILLING_OPERATOR_PORT must differ: operator endpoints "
                 "must never be reachable on the public port.")
    gw = urlsplit(c.gateway_url)
    if gw.scheme not in ("http", "https") or not gw.netloc or gw.path not in ("", "/"):
        e.append("BILLING_GATEWAY_URL must be a base URL such as http://172.30.0.10:3000.")
    if not (1000 <= c.rate <= 1_000_000):
        e.append("PAY_IDR_PER_USD must be a whole number of rupiah per US dollar, for example 16300.")
    if c.provider not in ("none", "tripay", "duitku"):
        e.append("PAY_PROVIDER must be none, tripay or duitku.")
    if c.min_idr < 1000:
        e.append("PAY_MIN_IDR must be at least 1000.")
    if c.max_idr < c.min_idr:
        e.append("PAY_MAX_IDR must not be below PAY_MIN_IDR.")
    if c.daily_max_idr < c.max_idr:
        e.append("PAY_DAILY_MAX_IDR must not be below PAY_MAX_IDR.")
    if not (1 <= c.max_open_orders <= 20):
        e.append("PAY_MAX_OPEN_ORDERS must be between 1 and 20.")
    if not (15 <= c.order_ttl_min <= 1440):
        e.append("PAY_ORDER_TTL_MIN must be between 15 and 1440 minutes.")
    for p in c.packs:
        if p < c.min_idr or p > c.max_idr:
            e.append(f"Pack {p} in PAY_PACKS_IDR is outside PAY_MIN_IDR..PAY_MAX_IDR.")
    if not (5 <= c.poll_seconds <= 3600):
        e.append("BILLING_POLL_SECONDS must be between 5 and 3600.")
    if c.log_level not in ("debug", "info", "warning", "error"):
        e.append("BILLING_LOG_LEVEL must be debug, info, warning or error.")
    for name, mode in (("TRIPAY_MODE", c.tripay_mode), ("DUITKU_MODE", c.duitku_mode),
                       ("OXAPAY_MODE", c.oxapay_mode)):
        if mode not in ("sandbox", "production"):
            e.append(f"{name} must be sandbox or production.")

    if c.provider == "tripay":
        if not c.tripay_merchant_code or not c.tripay_api_key or not c.tripay_private_key:
            e.append("PAY_PROVIDER=tripay needs TRIPAY_MERCHANT_CODE, TRIPAY_API_KEY and TRIPAY_PRIVATE_KEY.")
        if not c.tripay_channels:
            e.append("TRIPAY_CHANNELS must list at least one channel code.")
        for ch in c.tripay_channels:
            if not _CHANNEL_RE.match(ch):
                e.append(f"TRIPAY_CHANNELS has an invalid code: {ch!r}.")
        if c.order_ttl_min > 60:
            w.append("Tripay QRIS, DANA and ShopeePay accept at most 60 minutes; PAY_ORDER_TTL_MIN is higher.")
        if c.order_ttl_min < 60:
            w.append("Some Tripay virtual accounts need at least 60 minutes; PAY_ORDER_TTL_MIN is lower.")
    if c.provider == "duitku":
        if not c.duitku_merchant_code or not c.duitku_api_key:
            e.append("PAY_PROVIDER=duitku needs DUITKU_MERCHANT_CODE and DUITKU_API_KEY.")
        if c.duitku_signature_version not in (1, 2):
            e.append("DUITKU_SIGNATURE_VERSION must be 1 or 2.")
    if c.crypto_enabled:
        if c.crypto_provider != "oxapay":
            e.append("CRYPTO_PROVIDER must be oxapay.")
        if not c.oxapay_merchant_key:
            e.append("CRYPTO_ENABLED=true needs OXAPAY_MERCHANT_KEY.")
        if c.crypto_min_idr > c.max_idr:
            e.append("CRYPTO_MIN_IDR must not be above PAY_MAX_IDR.")
        if not (15 <= c.order_ttl_min <= 2880):
            e.append("OxaPay invoices live 15 to 2880 minutes; adjust PAY_ORDER_TTL_MIN.")
    for cc in c.crypto_block_countries:
        if not _COUNTRY_RE.match(cc):
            e.append(f"CRYPTO_BLOCK_COUNTRIES has an invalid country code: {cc!r}.")

    if c.payments_enabled:
        if not c.web_hostname or not _HOST_RE.match(c.web_hostname):
            e.append("WEB_HOSTNAME must be the site's host name (no scheme, no path) when payments are on.")
        elif c.web_hostname.startswith("www."):
            w.append("WEB_HOSTNAME starts with www.; providers must be given the apex name the site serves.")
        if not c.gateway_token:
            e.append("BILLING_GATEWAY_TOKEN is empty: paid orders could never be credited.")
        if not c.service_username or not _USERNAME_RE.match(c.service_username):
            e.append("BILLING_SERVICE_USERNAME must name the service account that owns BILLING_GATEWAY_TOKEN.")

    # Sandbox-only switches. A production key must never be pointed at a mock, and production
    # must never credit without the provider's own confirmation (critique 2.1 C).
    all_sandbox = all(m == "sandbox" for m in (c.tripay_mode, c.duitku_mode, c.oxapay_mode))
    if c.test_base_urls:
        if not all_sandbox:
            e.append("BILLING_TEST_BASE_URLS is set but a provider mode is production. Refusing to start.")
        for k, v in c.test_base_urls.items():
            if k not in PROVIDER_BASES:
                e.append(f"BILLING_TEST_BASE_URLS has an unknown provider: {k!r}.")
            parts = urlsplit(v)
            if parts.scheme not in ("http", "https") or not parts.netloc:
                e.append(f"BILLING_TEST_BASE_URLS[{k}] is not a URL.")
    if c.skip_readback and not all_sandbox:
        e.append("PAY_SANDBOX_SKIP_READBACK is on but a provider mode is production. Refusing to start.")
    if c.skip_readback:
        w.append("PAY_SANDBOX_SKIP_READBACK is on: callbacks are trusted without a status read-back.")
    if c.crypto_enabled and c.oxapay_mode == "sandbox" and c.bank_enabled and c.mode_of(c.provider) == "production":
        w.append("Crypto is on in OxaPay sandbox mode while bank payments are in production: "
                 "set OXAPAY_MODE=production or crypto invoices will not take real money.")
    return c
