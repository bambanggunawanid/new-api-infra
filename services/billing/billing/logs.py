"""Structured JSON log lines on stdout, with redaction.

Rules (BUILD 3): never log tokens, API keys, signatures, e-mail addresses or phone numbers
in full. Every field passes through redact() before it is written, so a careless call site
cannot leak a secret by naming it in a dict.
"""

import json
import re
import sys
import threading
import time

_lock = threading.Lock()
_level_rank = {"debug": 10, "info": 20, "warning": 30, "error": 40}
_min_level = 20

# Keys whose values are secrets: replaced entirely.
_SECRET_KEYS = {
    "authorization", "token", "access_token", "gateway_token", "signature", "hmac",
    "x-callback-signature", "x-duitku-signature", "api_key", "private_key", "merchant_key",
    "merchant_api_key", "password", "proof", "x-security-proof", "secret", "key",
}
# Keys whose values are personal data: masked, never dropped, so an operator can still match.
_EMAIL_KEYS = {"email", "customer_email"}
_PHONE_KEYS = {"phone", "customer_phone", "phonenumber"}
_NAME_KEYS = {"customer_name", "customername", "customervaname", "sender_address"}

_EMAIL_RE = re.compile(r"([A-Za-z0-9._%+-])[A-Za-z0-9._%+-]*@([A-Za-z0-9.-]+\.[A-Za-z]{2,})")
_BEARER_RE = re.compile(r"(?i)\b(bearer\s+)[A-Za-z0-9._~+/=-]{6,}")
_NAP_RE = re.compile(r"\bnap_[A-Za-z0-9]{8,}")
_HEX_RE = re.compile(r"\b[0-9a-fA-F]{64,128}\b")


def set_level(name: str) -> None:
    global _min_level
    _min_level = _level_rank.get((name or "info").lower(), 20)


def mask_email(value: str) -> str:
    if not isinstance(value, str) or "@" not in value:
        return "***" if value else ""
    local, _, domain = value.partition("@")
    return (local[:1] or "*") + "***@" + domain


def mask_phone(value) -> str:
    s = str(value or "")
    digits = re.sub(r"\D", "", s)
    if not digits:
        return ""
    return "***" + digits[-2:]


def scrub_text(text: str) -> str:
    """Masks secrets and addresses that may sit inside free text (error bodies, messages)."""
    if not isinstance(text, str):
        return text
    text = _BEARER_RE.sub(r"\1***", text)
    text = _NAP_RE.sub("nap_***", text)
    text = _HEX_RE.sub("<hex>", text)
    return _EMAIL_RE.sub(lambda m: m.group(1) + "***@" + m.group(2), text)


def redact(value, key: str = ""):
    k = key.lower() if isinstance(key, str) else ""
    if k in _SECRET_KEYS:
        return "***" if value not in (None, "") else value
    if k in _EMAIL_KEYS:
        return mask_email(value) if value else value
    if k in _PHONE_KEYS:
        return mask_phone(value) if value else value
    if k in _NAME_KEYS:
        return "***" if value else value
    if isinstance(value, dict):
        return {kk: redact(vv, kk) for kk, vv in value.items()}
    if isinstance(value, (list, tuple)):
        return [redact(v) for v in value]
    if isinstance(value, str):
        return scrub_text(value)
    return value


def log(level: str, event: str, **fields) -> None:
    if _level_rank.get(level, 20) < _min_level:
        return
    record = {"ts": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "level": level,
              "service": "billing", "event": event}
    for k, v in fields.items():
        record[k] = redact(v, k)
    line = json.dumps(record, ensure_ascii=False, default=str, separators=(",", ":"))
    with _lock:
        try:
            sys.stdout.write(line + "\n")
            sys.stdout.flush()
        except (OSError, ValueError):
            pass


def info(event: str, **fields) -> None:
    log("info", event, **fields)


def warning(event: str, **fields) -> None:
    log("warning", event, **fields)


def error(event: str, **fields) -> None:
    log("error", event, **fields)


def debug(event: str, **fields) -> None:
    log("debug", event, **fields)
