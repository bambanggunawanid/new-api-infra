"""Tripay closed payment (tripay.md).

Request signature: HMAC-SHA256(private_key, merchant_code + merchant_ref + amount), lowercase hex.
Callback signature: HMAC-SHA256(private_key, raw body bytes) against header X-Callback-Signature.
Read-back: GET /transaction/detail?reference=<Tripay reference>.
"""

import hashlib
import hmac
import json
import threading
import time

from .. import httpc
from ..money import exact_whole, rupiah_text
from . import base

CHANNEL_CACHE_SECONDS = 600
# Channels for which the payment page asks for a phone number. Tripay says only "required for
# some channels"; OVO pushes the payment request to the customer's OVO number, so it cannot
# work without one. Extend this set when a sandbox create answers that a phone is missing.
PHONE_CHANNELS = frozenset({"OVO"})
_STATES = {"UNPAID": base.PENDING, "PAID": base.PAID, "EXPIRED": base.EXPIRED,
           "FAILED": base.FAILED, "REFUND": base.REFUNDED}


def request_signature(private_key: str, merchant_code: str, merchant_ref: str, amount: int) -> str:
    message = f"{merchant_code}{merchant_ref}{int(amount)}".encode("utf-8")
    return hmac.new(private_key.encode("utf-8"), message, hashlib.sha256).hexdigest()


def callback_signature(private_key: str, raw_body: bytes) -> str:
    return hmac.new(private_key.encode("utf-8"), raw_body, hashlib.sha256).hexdigest()


class Tripay(base.Provider):
    name = "tripay"
    picker = True
    phone_channels = PHONE_CHANNELS

    def __init__(self, cfg):
        self.base_url = cfg.base_url("tripay")
        self.merchant_code = cfg.tripay_merchant_code
        self.api_key = cfg.tripay_api_key
        self.private_key = cfg.tripay_private_key
        self.allowed = list(cfg.tripay_channels)
        self.force_ipv4 = cfg.force_ipv4 and self.base_url.startswith("https://")
        self.cfg = cfg
        self._channels = None
        self._channels_until = 0.0
        self._lock = threading.Lock()

    def _headers(self):
        return {"Authorization": "Bearer " + self.api_key}

    def _call(self, method, path, *, payload=None, query=None, timeout=20):
        url = self.base_url + path
        try:
            if method == "GET":
                resp = httpc.get_json(url, headers=self._headers(), query=query, timeout=timeout,
                                      force_ipv4=self.force_ipv4)
            else:
                resp = httpc.post_json(url, payload, headers=self._headers(), timeout=timeout,
                                       force_ipv4=self.force_ipv4)
        except httpc.NotSent as exc:
            raise base.ProviderError(f"tripay not reached: {exc}", sent=False) from None
        except httpc.Unknown as exc:
            raise base.ProviderError(f"tripay no answer: {exc}", sent=True) from None
        body = resp.json()
        if resp.status != 200 or not isinstance(body, dict) or body.get("success") is not True:
            message = body.get("message") if isinstance(body, dict) else resp.body[:200]
            raise base.ProviderError(f"tripay HTTP {resp.status}: {message}", status=resp.status)
        return body

    # Channels ------------------------------------------------------------------------------

    def channels(self) -> list:
        now = time.monotonic()
        with self._lock:
            if self._channels is not None and self._channels_until > now:
                return self._channels
        body = self._call("GET", "/merchant/payment-channel", timeout=10)
        out = []
        for ch in body.get("data") or []:
            if not isinstance(ch, dict) or ch.get("active") is False:
                continue
            code = str(ch.get("code") or "").upper()
            if code not in self.allowed:
                continue
            out.append({
                "code": code,
                "name": str(ch.get("name") or code),
                "group": str(ch.get("group") or ""),
                "icon_url": str(ch.get("icon_url") or ""),
                "min_idr": exact_whole(ch.get("minimum_amount")) or 0,
                "max_idr": exact_whole(ch.get("maximum_amount")) or 0,
                "needs_phone": code in PHONE_CHANNELS,
            })
        order = {code: i for i, code in enumerate(self.allowed)}
        out.sort(key=lambda c: order.get(c["code"], 999))
        with self._lock:
            self._channels = out
            self._channels_until = now + CHANNEL_CACHE_SECONDS
        return out

    def list_methods(self, amount: int) -> list:
        result = []
        for ch in self.channels():
            if ch["min_idr"] and amount < ch["min_idr"]:
                continue
            if ch["max_idr"] and amount > ch["max_idr"]:
                continue
            result.append(dict(ch))
        return result

    # Create --------------------------------------------------------------------------------

    def create_payment(self, order, channel, contact) -> base.Created:
        amount = int(order["amount_idr"])
        label = "Account credit " + rupiah_text(amount)
        payload = {
            "method": channel,
            "merchant_ref": order["id"],
            "amount": amount,
            "customer_name": order["username"][:50],
            "customer_email": contact.get("email") or "",
            "order_items": [{"sku": "CREDIT", "name": label, "price": amount, "quantity": 1}],
            "callback_url": self.cfg.callback_url("tripay"),
            "return_url": self.cfg.return_url(order["id"]),
            "expired_time": int(order["expires_at"]),
            "signature": request_signature(self.private_key, self.merchant_code, order["id"], amount),
        }
        if contact.get("phone"):
            payload["customer_phone"] = contact["phone"]
        body = self._call("POST", "/transaction/create", payload=payload, timeout=30)
        data = body.get("data") or {}
        reference = str(data.get("reference") or "")
        url = str(data.get("checkout_url") or data.get("pay_url") or "")
        if not reference or not (url.startswith("https://") or url.startswith("http://")):
            raise base.ProviderError("tripay create answer has no reference or checkout URL")
        if str(data.get("merchant_ref") or order["id"]) != order["id"]:
            raise base.ProviderError("tripay create answer is for another order")
        expires = exact_whole(data.get("expired_time")) or int(order["expires_at"])
        return base.Created(reference, url, int(expires), {
            "reference": reference, "merchant_ref": data.get("merchant_ref"),
            "payment_method": data.get("payment_method"), "amount": data.get("amount"),
            "fee_merchant": data.get("fee_merchant"), "fee_customer": data.get("fee_customer"),
            "status": data.get("status"), "expired_time": data.get("expired_time"),
            "checkout_url": url})

    # Status --------------------------------------------------------------------------------

    def _status_from(self, data: dict, order: dict) -> base.Status:
        raw_status = str(data.get("status") or "").upper()
        amount = exact_whole(data.get("amount"))
        fee_customer = exact_whole(data.get("fee_customer")) or 0
        # When the customer pays the fee Tripay may include it in `amount` (tripay.md 3.3):
        # the official handler credits amount - fee_customer. Either form must equal our order.
        if amount is not None and amount != order["amount_idr"] and fee_customer > 0:
            if amount - fee_customer == order["amount_idr"]:
                amount = amount - fee_customer
        return base.Status(
            state=_STATES.get(raw_status, base.UNKNOWN),
            order_id=str(data.get("merchant_ref") or ""),
            amount=amount,
            provider_ref=str(data.get("reference") or ""),
            raw_status=raw_status,
            raw={k: data.get(k) for k in ("reference", "merchant_ref", "payment_method", "amount",
                                          "fee_merchant", "fee_customer", "amount_received",
                                          "status", "paid_at", "expired_time")})

    def read_status(self, order) -> base.Status:
        ref = order.get("provider_ref")
        if not ref:
            raise base.ProviderError("order has no Tripay reference", sent=False)
        body = self._call("GET", "/transaction/detail", query={"reference": ref}, timeout=15)
        data = body.get("data")
        if not isinstance(data, dict):
            raise base.ProviderError("tripay detail answer has no data")
        return self._status_from(data, order)

    # Callback ------------------------------------------------------------------------------

    def verify_callback(self, raw_body, headers, version_for) -> base.Callback:
        received = str(base.headers_get(headers, "X-Callback-Signature", "")).strip().lower()
        expected = callback_signature(self.private_key, raw_body)
        if len(received) != 64 or not hmac.compare_digest(expected, received):
            raise base.SignatureError("tripay callback signature mismatch")
        event = str(base.headers_get(headers, "X-Callback-Event", "")).strip()
        try:
            data = json.loads(raw_body.decode("utf-8"))
        except (UnicodeDecodeError, ValueError):
            raise base.SignatureError("tripay callback body is not JSON") from None
        if not isinstance(data, dict):
            raise base.SignatureError("tripay callback body is not an object")
        ignore = event != "payment_status" or exact_whole(data.get("is_closed_payment")) != 1
        return base.Callback(order_id=str(data.get("merchant_ref") or ""),
                             provider_ref=str(data.get("reference") or ""),
                             status=str(data.get("status") or "").upper(),
                             raw={k: data.get(k) for k in (
                                 "reference", "merchant_ref", "payment_method_code", "total_amount",
                                 "fee_merchant", "fee_customer", "amount_received",
                                 "is_closed_payment", "status", "paid_at")},
                             ignore=ignore)

    def callback_from_body(self, cb, order) -> base.Status:
        data = dict(cb.raw)
        data["amount"] = exact_whole(data.get("total_amount"))
        return self._status_from(data, order)

    def ack(self):
        return 200, "application/json", b'{"success":true}'

    def nack_signature(self):
        return 200, "application/json", b'{"success":false,"message":"Invalid signature"}'

    def nack_retry(self):
        # Tripay retries a non-success answer up to 3 times, 2 minutes apart.
        return 200, "application/json", b'{"success":false,"message":"Try again later"}'

    def nack_ignore(self):
        return 200, "application/json", b'{"success":false,"message":"Unknown transaction"}'
