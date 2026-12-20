"""Duitku POP, hosted payment page (duitku.md).

All signatures are lowercase hex HMAC-SHA256 keyed with the API key, no separators:
  createInvoice header  v1: merchantCode + timestamp_ms
                        v2: merchantCode + timestamp_ms + sha256_hex(exact body bytes)
  callback form field   v1: merchantCode + amount + merchantOrderId
                        v2: v1 + reference + paymentCode + resultCode + publisherOrderId
  transactionStatus     merchantCode + merchantOrderId
Version 1 is the default (critique 2.1 B): it is the form Duitku's own shipped plugins use.
The callback is verified with the version stored on the order, using the received strings.
"""

import hashlib
import hmac
import json
import re
import time
from urllib.parse import parse_qs

from .. import httpc
from ..money import exact_whole, rupiah_text
from . import base

_STATES = {"00": base.PAID, "01": base.PENDING, "02": base.EXPIRED}


def _state(code, order) -> str:
    """Duitku's "02" means failed, expired or cancelled. Before the order's own deadline it
    cannot be the deadline, so it is a payment that did not go through."""
    state = _STATES.get(code, base.UNKNOWN)
    if state == base.EXPIRED and time.time() < (order.get("expires_at") or 0):
        return base.FAILED
    return state
_VA_NAME = re.compile(r"[^A-Za-z0-9 .]")


def sign(api_key: str, string_to_sign: str) -> str:
    return hmac.new(api_key.encode("utf-8"), string_to_sign.encode("utf-8"), hashlib.sha256).hexdigest()


def request_signature(api_key, merchant_code, timestamp_ms, body: bytes, version: int) -> str:
    s = f"{merchant_code}{timestamp_ms}"
    if version == 2:
        s += hashlib.sha256(body).hexdigest()
    return sign(api_key, s)


def callback_string(fields: dict, version: int) -> str:
    s = f"{fields.get('merchantCode', '')}{fields.get('amount', '')}{fields.get('merchantOrderId', '')}"
    if version == 2:
        s += (f"{fields.get('reference', '')}{fields.get('paymentCode', '')}"
              f"{fields.get('resultCode', '')}{fields.get('publisherOrderId', '')}")
    return s


def status_signature(api_key, merchant_code, merchant_order_id) -> str:
    return sign(api_key, f"{merchant_code}{merchant_order_id}")


class Duitku(base.Provider):
    name = "duitku"
    picker = False

    def __init__(self, cfg):
        self.base_url = cfg.base_url("duitku")
        self.merchant_code = cfg.duitku_merchant_code
        self.api_key = cfg.duitku_api_key
        self.version = cfg.duitku_signature_version
        self.force_ipv4 = cfg.force_ipv4 and self.base_url.startswith("https://")
        self.cfg = cfg

    def _post(self, path, body: bytes, headers, timeout):
        hdrs = {"Content-Type": "application/json"}
        hdrs.update(headers)
        try:
            resp = httpc.request("POST", self.base_url + path, body=body, headers=hdrs,
                                 timeout=timeout, force_ipv4=self.force_ipv4)
        except httpc.NotSent as exc:
            raise base.ProviderError(f"duitku not reached: {exc}", sent=False) from None
        except httpc.Unknown as exc:
            raise base.ProviderError(f"duitku no answer: {exc}", sent=True) from None
        data = resp.json()
        if resp.status != 200 or not isinstance(data, dict):
            message = data.get("Message") if isinstance(data, dict) else resp.body[:200]
            raise base.ProviderError(f"duitku HTTP {resp.status}: {message}", status=resp.status)
        return data

    def create_payment(self, order, channel, contact) -> base.Created:
        amount = int(order["amount_idr"])
        payload = {
            "paymentAmount": amount,
            "merchantOrderId": order["id"],
            "productDetails": "Account credit " + rupiah_text(amount),
            "email": contact.get("email") or "",
            "customerVaName": (_VA_NAME.sub("", order["username"]) or "Customer")[:20],
            "itemDetails": [{"name": "Account credit", "price": amount, "quantity": 1}],
            "callbackUrl": self.cfg.callback_url("duitku"),
            "returnUrl": self.cfg.return_url(),
            "expiryPeriod": int(self.cfg.order_ttl_min),
        }
        if contact.get("phone"):
            payload["phoneNumber"] = re.sub(r"\D", "", contact["phone"])
        # Serialise once; v2 signs a hash of exactly these bytes.
        body = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
        ts = str(int(time.time() * 1000))
        headers = {
            "x-duitku-merchantcode": self.merchant_code,
            "x-duitku-timestamp": ts,
            "x-duitku-signature": request_signature(self.api_key, self.merchant_code, ts, body, self.version),
        }
        if self.version == 2:
            headers["x-duitku-signature-version"] = "2"
        data = self._post("/api/merchant/createInvoice", body, headers, timeout=30)
        if str(data.get("statusCode")) != "00":
            raise base.ProviderError(f"duitku create refused: {data.get('statusMessage')}")
        reference = str(data.get("reference") or "")
        url = str(data.get("paymentUrl") or "")
        if not reference or not (url.startswith("https://") or url.startswith("http://")):
            raise base.ProviderError("duitku create answer has no reference or payment URL")
        return base.Created(reference, url, int(order["expires_at"]), {
            "reference": reference, "statusCode": data.get("statusCode"),
            "statusMessage": data.get("statusMessage"), "paymentUrl": url,
            "signature_version": self.version})

    def read_status(self, order) -> base.Status:
        payload = {"merchantCode": self.merchant_code, "merchantOrderId": order["id"],
                   "signature": status_signature(self.api_key, self.merchant_code, order["id"])}
        body = json.dumps(payload, separators=(",", ":")).encode("utf-8")
        data = self._post("/api/merchant/transactionStatus", body, {}, timeout=15)
        code = str(data.get("statusCode") or "")
        return base.Status(
            state=_state(code, order),
            order_id=str(data.get("merchantOrderId") or ""),
            amount=exact_whole(data.get("amount")),
            provider_ref=str(data.get("reference") or ""),
            raw_status=code,
            raw={k: data.get(k) for k in ("merchantOrderId", "reference", "amount", "fee",
                                          "statusCode", "statusMessage")})

    def verify_callback(self, raw_body, headers, version_for) -> base.Callback:
        try:
            text = raw_body.decode("utf-8")
        except UnicodeDecodeError:
            raise base.SignatureError("duitku callback is not UTF-8") from None
        parsed = parse_qs(text, keep_blank_values=True, strict_parsing=False, max_num_fields=100)
        fields = {k: v[0] for k, v in parsed.items() if v}
        received = str(fields.get("signature") or "").strip().lower()
        order_id = str(fields.get("merchantOrderId") or "")
        if len(received) == 32:
            raise base.SignatureError("duitku callback carries a legacy MD5 signature")
        if fields.get("merchantCode") != self.merchant_code:
            raise base.SignatureError("duitku callback for another merchant code")
        version = version_for(order_id) or self.version
        expected = sign(self.api_key, callback_string(fields, version))
        if len(received) != 64 or not hmac.compare_digest(expected, received):
            raise base.SignatureError("duitku callback signature mismatch")
        keep = ("merchantCode", "amount", "merchantOrderId", "paymentCode", "resultCode",
                "reference", "publisherOrderId", "settlementDate", "issuerCode")
        return base.Callback(order_id=order_id, provider_ref=str(fields.get("reference") or ""),
                             status=str(fields.get("resultCode") or ""),
                             raw={k: fields.get(k) for k in keep if k in fields})

    def callback_from_body(self, cb, order) -> base.Status:
        code = {"00": "00", "01": "02"}.get(cb.status, "")
        return base.Status(state=_state(code, order), order_id=cb.order_id,
                           amount=exact_whole(cb.raw.get("amount")), provider_ref=cb.provider_ref,
                           raw_status=cb.status, raw=dict(cb.raw))

    def ack(self):
        return 200, "text/plain; charset=utf-8", b"OK"

    def nack_signature(self):
        return 401, "text/plain; charset=utf-8", b"Invalid signature"

    def nack_retry(self):
        # Duitku resends until it sees HTTP 200 (up to 5 times).
        return 503, "text/plain; charset=utf-8", b"Try again later"

    def nack_ignore(self):
        return 200, "text/plain; charset=utf-8", b"Ignored"
