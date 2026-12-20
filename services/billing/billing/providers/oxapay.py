"""OxaPay v1 invoices priced in rupiah (crypto.md section 4).

Webhook: header HMAC = lowercase hex HMAC-SHA512(merchant API key, raw body). The merchant
key is both the API key and the webhook secret, and the body has no timestamp, so a webhook
alone proves nothing: every decision comes from GET /payment/{track_id}.
"""

import hashlib
import hmac
import json

from .. import httpc
from ..money import exact_whole, rupiah_text, to_decimal
from . import base

_STATES = {"new": base.PENDING, "waiting": base.PENDING, "paying": base.PENDING,
           "paid": base.PAID, "manual_accept": base.MANUAL, "underpaid": base.UNDERPAID,
           "expired": base.EXPIRED, "refunding": base.REFUNDED, "refunded": base.REFUNDED}
STABLECOINS = ("USDT", "USDC")


def webhook_signature(merchant_key: str, raw_body: bytes) -> str:
    return hmac.new(merchant_key.encode("utf-8"), raw_body, hashlib.sha512).hexdigest()


def summarise_txs(txs) -> dict:
    """What arrived on chain, for the record and for the operator. Amounts kept as strings."""
    out = {"txs": [], "stable_total": "0"}
    total = to_decimal("0")
    for tx in txs or []:
        if not isinstance(tx, dict):
            continue
        entry = {k: tx.get(k) for k in ("tx_hash", "currency", "network", "status", "confirmations")}
        amount = to_decimal(tx.get("amount") if tx.get("amount") is not None else tx.get("sent_amount"))
        entry["amount"] = str(amount) if amount is not None else None
        out["txs"].append(entry)
        if (amount is not None and str(tx.get("currency") or "").upper() in STABLECOINS
                and str(tx.get("status") or "").lower() == "confirmed"):
            total += amount
    out["stable_total"] = str(total)
    return out


def value_ratio(raw: dict):
    """sent_value / value from an OxaPay body (both in US dollars), when both are present."""
    value = to_decimal(raw.get("value"))
    sent = to_decimal(raw.get("sent_value"))
    if value is None or sent is None or value <= 0:
        return None
    return sent / value


class OxaPay(base.Provider):
    name = "oxapay"
    picker = False

    def __init__(self, cfg):
        self.base_url = cfg.base_url("oxapay")
        self.key = cfg.oxapay_merchant_key
        self.sandbox = cfg.oxapay_mode == "sandbox"
        self.force_ipv4 = cfg.force_ipv4 and self.base_url.startswith("https://")
        self.cfg = cfg

    def _check(self, resp, what):
        body = resp.json()
        if (resp.status != 200 or not isinstance(body, dict) or exact_whole(body.get("status")) != 200
                or not isinstance(body.get("data"), dict)):
            message = ""
            if isinstance(body, dict):
                err = body.get("error") if isinstance(body.get("error"), dict) else {}
                message = f"{body.get('message')} {err.get('type', '')} {err.get('key', '')}".strip()
            raise base.ProviderError(f"oxapay {what} HTTP {resp.status}: {message[:200]}", status=resp.status)
        return body["data"]

    def create_payment(self, order, channel, contact) -> base.Created:
        amount = int(order["amount_idr"])
        payload = {
            "amount": amount,
            "currency": "IDR",
            "lifetime": int(self.cfg.order_ttl_min),
            "fee_paid_by_payer": 0,
            "under_paid_coverage": 1,
            "mixed_payment": True,
            "callback_url": self.cfg.callback_url("oxapay"),
            "return_url": self.cfg.return_url(order["id"]),
            "order_id": order["id"],
            "description": "Account credit " + rupiah_text(amount),
            "sandbox": self.sandbox,
        }
        # Nothing personal goes to the crypto processor: no e-mail, no name (crypto.md 7.6).
        try:
            resp = httpc.post_json(self.base_url + "/payment/invoice", payload,
                                   headers={"merchant_api_key": self.key}, timeout=30,
                                   force_ipv4=self.force_ipv4)
        except httpc.NotSent as exc:
            raise base.ProviderError(f"oxapay not reached: {exc}", sent=False) from None
        except httpc.Unknown as exc:
            raise base.ProviderError(f"oxapay no answer: {exc}", sent=True) from None
        data = self._check(resp, "invoice")
        track = str(data.get("track_id") or "")
        url = str(data.get("payment_url") or "")
        if not track or not (url.startswith("https://") or url.startswith("http://")):
            raise base.ProviderError("oxapay invoice answer has no track_id or payment_url")
        expires = exact_whole(data.get("expired_at")) or int(order["expires_at"])
        return base.Created(track, url, int(expires), {
            "track_id": track, "payment_url": url, "expired_at": data.get("expired_at"),
            "date": data.get("date"), "sandbox": self.sandbox})

    def _status_from(self, data) -> base.Status:
        raw_status = str(data.get("status") or "").strip().lower()
        currency_ok = str(data.get("currency") or "").upper() == "IDR"
        received = summarise_txs(data.get("txs"))
        ratio = value_ratio(data)
        if ratio is None:
            for tx in data.get("txs") or []:
                if isinstance(tx, dict) and value_ratio(tx) is not None:
                    ratio = value_ratio(tx)
                    break
        if ratio is not None:
            received["value_ratio"] = str(ratio.quantize(to_decimal("0.0001")))
        return base.Status(
            state=_STATES.get(raw_status, base.UNKNOWN),
            order_id=str(data.get("order_id") or ""),
            amount=exact_whole(data.get("amount")) if currency_ok else None,
            provider_ref=str(data.get("track_id") or ""),
            raw_status=raw_status,
            raw={k: data.get(k) for k in ("track_id", "type", "amount", "currency", "status",
                                          "order_id", "expired_at", "date", "value", "sent_value",
                                          "under_paid_coverage", "fee_paid_by_payer")},
            received=received,
            currency_ok=currency_ok)

    def read_status(self, order) -> base.Status:
        track = order.get("provider_ref")
        if not track:
            raise base.ProviderError("order has no OxaPay track id", sent=False)
        if not str(track).isalnum():
            raise base.ProviderError("stored OxaPay track id is malformed", sent=False)
        try:
            resp = httpc.get_json(f"{self.base_url}/payment/{track}",
                                  headers={"merchant_api_key": self.key}, timeout=15,
                                  force_ipv4=self.force_ipv4)
        except httpc.NotSent as exc:
            raise base.ProviderError(f"oxapay not reached: {exc}", sent=False) from None
        except httpc.Unknown as exc:
            raise base.ProviderError(f"oxapay no answer: {exc}", sent=True) from None
        return self._status_from(self._check(resp, "payment"))

    def verify_callback(self, raw_body, headers, version_for) -> base.Callback:
        received = str(base.headers_get(headers, "HMAC", "")).strip().lower()
        expected = webhook_signature(self.key, raw_body)
        if len(received) != 128 or not hmac.compare_digest(expected, received):
            raise base.SignatureError("oxapay webhook signature mismatch")
        try:
            data = json.loads(raw_body.decode("utf-8"))
        except (UnicodeDecodeError, ValueError):
            raise base.SignatureError("oxapay webhook body is not JSON") from None
        if not isinstance(data, dict):
            raise base.SignatureError("oxapay webhook body is not an object")
        kind = str(data.get("type") or "").lower()
        keep = ("track_id", "status", "type", "amount", "value", "sent_value", "currency",
                "order_id", "date", "fee_paid_by_payer", "under_paid_coverage")
        raw = {k: data.get(k) for k in keep}
        received_info = summarise_txs(data.get("txs"))
        ratio = value_ratio(data)
        if ratio is not None:
            received_info["value_ratio"] = str(ratio.quantize(to_decimal("0.0001")))
        return base.Callback(order_id=str(data.get("order_id") or ""),
                             provider_ref=str(data.get("track_id") or ""),
                             status=str(data.get("status") or "").lower(),
                             raw=raw, received=received_info, ignore=(kind != "invoice"))

    def callback_from_body(self, cb, order) -> base.Status:
        data = dict(cb.raw)
        status = self._status_from(data)
        status.received = cb.received
        return status

    def ack(self):
        return 200, "text/plain; charset=utf-8", b"ok"

    def nack_signature(self):
        return 400, "text/plain; charset=utf-8", b"invalid signature"

    def nack_retry(self):
        return 500, "text/plain; charset=utf-8", b"try again later"
