"""Mock Tripay, Duitku POP and OxaPay for the sandbox and the tests. Standard library only.

It speaks each provider's documented request and answer shapes, checks the request
signatures the real provider checks, and signs its callbacks with the same formulas. A test
script drives it through /_mock/...:

  GET  /_mock/orders                       every transaction the mock knows
  POST /_mock/orders/<order id>/set        {"status": "paid"|"expired"|"underpaid"|"failed"|"refunded"|"pending",
                                            "fire": true, "times": 1, "amount": <callback amount override>,
                                            "sent_ratio": "1.0" (OxaPay), "readback_amount": <read-back override>,
                                            "readback_order_id": <read-back override>,
                                            "readback_status": <Tripay read-back status override>}
  POST /_mock/orders/<order id>/fire       {"times": 2}  replay the last callback
  POST /_mock/orders/<order id>/forge      send a callback with a wrong signature
  POST /_mock/fail                         {"provider": "tripay", "op": "create"|"status", "mode": "error"|"timeout"|"off"}
  POST /_mock/reset
  GET  /checkout/<provider>/<reference>    a stand-in checkout page (only with MOCK_CHECKOUT_BASE)

Environment: the same credential names the billing service reads (TRIPAY_MERCHANT_CODE,
TRIPAY_API_KEY, TRIPAY_PRIVATE_KEY, DUITKU_MERCHANT_CODE, DUITKU_API_KEY, OXAPAY_MERCHANT_KEY),
MOCK_PORT (default 8099), MOCK_BIND (default 0.0.0.0) and MOCK_CALLBACK_BASE: callbacks go to
the path of the callback URL the service registered, on this base instead of the public host
(for example http://172.30.0.50:8090), because a sandbox has no public host name.
MOCK_CHECKOUT_BASE (optional, for example http://172.30.0.41:8099): checkout links point at this
mock's own stand-in page instead of the real providers' hosts, so a browser test can follow the
redirect without leaving the sandbox. MOCK_RETURN_BASE (optional, for example
http://172.30.0.20:8080): the stand-in page's "Return to the shop" link uses the return URL the
service registered with its scheme and host replaced by this base (Duitku's link also gets
?merchantOrderId=&resultCode=&reference= appended, as Duitku does).

Run: python mocks/mock_providers.py   Base URLs for the service:
  BILLING_TEST_BASE_URLS={"tripay":"http://HOST:8099/tripay","duitku":"http://HOST:8099/duitku",
                          "oxapay":"http://HOST:8099/oxapay/v1"}
"""

import hashlib
import hmac
import html
import http.client
import json
import os
import re
import secrets
import threading
import time
from decimal import Decimal
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

TRIPAY_CHANNELS = [
    ("QRIS", "QRIS by ShopeePay", "E-Wallet", 1000, 5000000),
    ("QRIS2", "QRIS", "E-Wallet", 1000, 5000000),
    ("BRIVA", "BRI Virtual Account", "Virtual Account", 10000, 10000000),
    ("BNIVA", "BNI Virtual Account", "Virtual Account", 10000, 10000000),
    ("MANDIRIVA", "Mandiri Virtual Account", "Virtual Account", 10000, 10000000),
    ("BCAVA", "BCA Virtual Account", "Virtual Account", 10000, 10000000),
    ("PERMATAVA", "Permata Virtual Account", "Virtual Account", 10000, 10000000),
    ("OVO", "OVO", "E-Wallet", 1000, 10000000),
    ("DANA", "DANA", "E-Wallet", 1000, 10000000),
    ("SHOPEEPAY", "ShopeePay", "E-Wallet", 1000, 10000000),
    ("ALFAMART", "Alfamart", "Convenience Store", 10000, 2500000),
]


def hmac_hex(key, message, algo=hashlib.sha256):
    if isinstance(message, str):
        message = message.encode("utf-8")
    return hmac.new(key.encode("utf-8"), message, algo).hexdigest()


class MockState:
    def __init__(self, creds, callback_base="", checkout_base="", return_base=""):
        self.creds = creds
        self.callback_base = callback_base.rstrip("/")
        self.checkout_base = checkout_base.rstrip("/")
        self.return_base = return_base.rstrip("/")
        self.lock = threading.Lock()
        self.tx = {}
        self.fail = {}
        self.calls = []

    def reset(self):
        with self.lock:
            self.tx.clear()
            self.fail.clear()
            self.calls.clear()


class MockHandler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "mock-providers"
    sys_version = ""

    def log_message(self, *a):
        return

    @property
    def st(self) -> MockState:
        return self.server.state

    def _send(self, code, obj=None, raw=None, ctype="application/json"):
        body = raw if raw is not None else json.dumps(obj, separators=(",", ":")).encode()
        self.send_response(code)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def do_GET(self):
        self._route("GET")

    def do_POST(self):
        self._route("POST")

    def _route(self, method):
        parts = urlsplit(self.path)
        path, query = parts.path, {k: v[0] for k, v in parse_qs(parts.query).items()}
        raw = self._body() if method == "POST" else b""
        with self.st.lock:
            self.st.calls.append((method, path))
        try:
            if path.startswith("/_mock/"):
                return self._control(method, path, raw)
            if path.startswith("/checkout/") and method == "GET":
                return self._checkout_page(path)
            if path.startswith("/tripay/"):
                return self._tripay(method, path[len("/tripay"):], query, raw)
            if path.startswith("/duitku/"):
                return self._duitku(method, path[len("/duitku"):], raw)
            if path.startswith("/oxapay/v1/"):
                return self._oxapay(method, path[len("/oxapay/v1"):], raw)
        except _Timeout:
            time.sleep(30)
            return None
        self._send(404, {"message": "not found"})

    def _checkout_url(self, provider, ref, real_url):
        if not self.st.checkout_base:
            return real_url
        return f"{self.st.checkout_base}/checkout/{provider}/{ref}"

    def _checkout_page(self, path):
        m = re.fullmatch(r"/checkout/(tripay|duitku|oxapay)/([A-Za-z0-9-]{1,40})", path)
        tx = self._find_ref(m.group(1), m.group(2)) if m else None
        if not tx:
            return self._send(404, raw=b"<!doctype html><title>Not found</title><p>Unknown payment.</p>",
                              ctype="text/html; charset=utf-8")
        page = ("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>Mock checkout</title></head>"
                f"<body><h1>Mock checkout</h1><p id=\"provider\">{html.escape(tx['provider'])}</p>"
                f"<p id=\"order\">{html.escape(str(tx['order_id']))}</p><p id=\"amount\">{html.escape(str(tx['amount']))}</p>"
                f"<p id=\"reference\">{html.escape(tx['ref'])}</p>"
                f"<p><a id=\"return\" href=\"{html.escape(self._return_link(tx), quote=True)}\">Return to the shop</a></p>"
                "</body></html>")
        return self._send(200, raw=page.encode("utf-8"), ctype="text/html; charset=utf-8")

    def _return_link(self, tx):
        url = tx.get("return_url") or ""
        base = self.st.return_base
        if base and url:
            parts = urlsplit(url)
            url = base + parts.path + (f"?{parts.query}" if parts.query else "")
        if tx["provider"] == "duitku" and url:
            status = "00" if tx["status"] == "00" else "01"
            url += ("&" if "?" in url else "?") + urlencode(
                {"merchantOrderId": tx["order_id"], "resultCode": status, "reference": tx["ref"]})
        return url

    def _failure(self, provider, op):
        mode = self.st.fail.get((provider, op))
        if mode == "timeout":
            raise _Timeout()
        return mode == "error"

    # Tripay ------------------------------------------------------------------------------------

    def _tripay(self, method, path, query, raw):
        c = self.st.creds
        auth = self.headers.get("Authorization", "")
        if not auth.startswith("Bearer "):
            return self._send(400, {"success": False, "message": "Undefined Authorization token. Please add to "
                                    "your request header 'Authorization: Bearer your_api_key_here'"})
        if auth[7:] != c["tripay_api_key"]:
            return self._send(400, {"success": False, "message": "Invalid API Key"})
        if method == "GET" and path == "/merchant/payment-channel":
            data = [{"group": g, "code": code, "name": name, "type": "direct",
                     "fee_merchant": {"flat": 750, "percent": 0.7}, "fee_customer": {"flat": 0, "percent": 0},
                     "total_fee": {"flat": 750, "percent": "0.70"}, "minimum_fee": 0, "maximum_fee": 0,
                     "minimum_amount": lo, "maximum_amount": hi, "icon_url": f"https://tripay.co.id/{code}.png",
                     "active": True} for code, name, g, lo, hi in TRIPAY_CHANNELS]
            return self._send(200, {"success": True, "message": "Success", "data": data})
        if method == "POST" and path == "/transaction/create":
            if self._failure("tripay", "create"):
                return self._send(500, raw=b"upstream error", ctype="text/plain")
            req = json.loads(raw)
            amount = req.get("amount")
            expected = hmac_hex(c["tripay_private_key"], f"{c['tripay_merchant_code']}{req.get('merchant_ref', '')}{amount}")
            if req.get("signature") != expected:
                return self._send(400, {"success": False, "message": "Invalid signature"})
            if req.get("method") not in {ch[0] for ch in TRIPAY_CHANNELS}:
                return self._send(400, {"success": False, "message": "Payment channel is not enabled"})
            items = req.get("order_items") or []
            if sum(int(i["price"]) * int(i["quantity"]) for i in items) != amount:
                return self._send(400, {"success": False, "message": "Total amount of items does not match"})
            if not req.get("customer_email") or not req.get("customer_name"):
                return self._send(400, {"success": False, "message": "customer_email is required"})
            ref = "DEV-T" + secrets.token_hex(6).upper()
            with self.st.lock:
                if req["merchant_ref"] in self.st.tx:
                    return self._send(400, {"success": False, "message": "Duplicate merchant_ref"})
                self.st.tx[req["merchant_ref"]] = {
                    "provider": "tripay", "order_id": req["merchant_ref"], "ref": ref, "amount": amount,
                    "status": "UNPAID", "callback_url": req.get("callback_url"), "method": req["method"],
                    "expires_at": req.get("expired_time"), "created_at": int(time.time()),
                    "return_url": req.get("return_url")}
            data = self._tripay_tx(self.st.tx[req["merchant_ref"]])
            data.update({"customer_name": req["customer_name"], "customer_email": req["customer_email"],
                         "return_url": req.get("return_url"), "order_items": items,
                         "instructions": [{"title": "Pay", "steps": ["Scan the code"]}]})
            return self._send(200, {"success": True, "message": "", "data": data})
        if method == "GET" and path == "/transaction/detail":
            if self._failure("tripay", "status"):
                return self._send(500, raw=b"upstream error", ctype="text/plain")
            tx = self._find_ref("tripay", query.get("reference"))
            if not tx:
                return self._send(400, {"success": False, "message": "Transaction not found"})
            return self._send(200, {"success": True, "message": "", "data": self._tripay_tx(tx, readback=True)})
        return self._send(404, {"success": False, "message": "Not found"})

    def _tripay_tx(self, tx, readback=False):
        amount = tx.get("readback_amount", tx["amount"]) if readback else tx["amount"]
        return {"reference": tx["ref"], "merchant_ref": tx.get("readback_order_id", tx["order_id"]) if readback
                else tx["order_id"], "payment_selection_type": "static", "payment_method": tx["method"],
                "payment_name": tx["method"], "amount": amount, "fee_merchant": 1450, "fee_customer": 0,
                "total_fee": 1450, "amount_received": amount - 1450, "pay_code": None, "pay_url": None,
                "checkout_url": self._checkout_url("tripay", tx["ref"], f"https://tripay.co.id/checkout/{tx['ref']}"),
                "status": tx.get("readback_status", tx["status"]) if readback else tx["status"],
                "expired_time": tx["expires_at"], "paid_at": tx.get("paid_at"),
                "qr_string": None, "qr_url": None}

    # Duitku ------------------------------------------------------------------------------------

    def _duitku(self, method, path, raw):
        c = self.st.creds
        if method == "POST" and path == "/api/merchant/createInvoice":
            if self._failure("duitku", "create"):
                return self._send(500, {"Message": "Internal error"})
            code = self.headers.get("x-duitku-merchantcode", "")
            ts = self.headers.get("x-duitku-timestamp", "")
            sig = self.headers.get("x-duitku-signature", "")
            version = self.headers.get("x-duitku-signature-version") or "1"
            if code != c["duitku_merchant_code"]:
                return self._send(404, {"Message": "Merchant not found"})
            s = f"{code}{ts}" + (hashlib.sha256(raw).hexdigest() if version == "2" else "")
            if version not in ("1", "2") or sig != hmac_hex(c["duitku_api_key"], s):
                return self._send(401, {"Message": "Wrong signature"})
            if not ts.isdigit() or abs(int(ts) - time.time() * 1000) > 300_000:
                return self._send(401, {"Message": "Wrong signature"})
            req = json.loads(raw)
            amount = req.get("paymentAmount")
            if not isinstance(amount, int) or amount < 10000:
                return self._send(400, {"Message": "Minimum Payment 10000 IDR"})
            if not req.get("email") or not req.get("callbackUrl") or not req.get("returnUrl"):
                return self._send(400, {"Message": "email, callbackUrl and returnUrl are required"})
            items = req.get("itemDetails") or []
            if items and sum(int(i["price"]) for i in items) != amount:
                return self._send(409, {"Message": "payment amount must match the total of itemDetails"})
            ref = "DXXXXS" + secrets.token_hex(7).upper()
            with self.st.lock:
                if req["merchantOrderId"] in self.st.tx:
                    return self._send(409, {"Message": "Duplicate merchantOrderId"})
                self.st.tx[req["merchantOrderId"]] = {
                    "provider": "duitku", "order_id": req["merchantOrderId"], "ref": ref, "amount": amount,
                    "status": "01", "callback_url": req["callbackUrl"], "version": int(version),
                    "created_at": int(time.time()), "return_url": req.get("returnUrl")}
            return self._send(200, {"merchantCode": code, "reference": ref,
                                    "paymentUrl": self._checkout_url(
                                        "duitku", ref, f"https://app-sandbox.duitku.com/redirect_checkout?reference={ref}"),
                                    "statusCode": "00", "statusMessage": "SUCCESS"})
        if method == "POST" and path == "/api/merchant/transactionStatus":
            if self._failure("duitku", "status"):
                return self._send(500, {"Message": "Internal error"})
            req = json.loads(raw)
            if req.get("merchantCode") != c["duitku_merchant_code"]:
                return self._send(404, {"Message": "Merchant not found"})
            if req.get("signature") != hmac_hex(c["duitku_api_key"], f"{req['merchantCode']}{req.get('merchantOrderId')}"):
                return self._send(401, {"Message": "Wrong signature"})
            tx = self.st.tx.get(req.get("merchantOrderId"))
            if not tx or tx["provider"] != "duitku":
                return self._send(400, {"Message": "Transaction not found"})
            amount = tx.get("readback_amount", tx["amount"])
            return self._send(200, {"merchantOrderId": tx.get("readback_order_id", tx["order_id"]),
                                    "reference": tx["ref"], "amount": str(amount), "fee": "700.00",
                                    "statusCode": tx["status"],
                                    "statusMessage": {"00": "SUCCESS", "01": "PROCESS", "02": "FAILED"}[tx["status"]]})
        return self._send(404, {"Message": "Not found"})

    # OxaPay ------------------------------------------------------------------------------------

    def _oxapay(self, method, path, raw):
        c = self.st.creds
        if self.headers.get("merchant_api_key") != c["oxapay_merchant_key"]:
            return self._send(401, {"data": {}, "message": "The provided merchant API key is invalid.",
                                    "error": {}, "status": 401, "version": "1.0.0"})
        if method == "POST" and path == "/payment/invoice":
            if self._failure("oxapay", "create"):
                return self._send(500, {"data": {}, "message": "error", "error": {"type": "server"},
                                        "status": 500, "version": "1.0.0"})
            req = json.loads(raw)
            if req.get("currency") != "IDR" or not isinstance(req.get("amount"), int):
                return self._send(400, {"data": {}, "message": "invalid amount", "error": {}, "status": 400,
                                        "version": "1.0.0"})
            if "email" in req:
                return self._send(400, {"data": {}, "message": "the mock refuses personal data", "error": {},
                                        "status": 400, "version": "1.0.0"})
            track = str(secrets.randbelow(10 ** 9) + 10 ** 8)
            now = int(time.time())
            with self.st.lock:
                self.st.tx[req["order_id"]] = {
                    "provider": "oxapay", "order_id": req["order_id"], "ref": track, "amount": req["amount"],
                    "status": "new", "callback_url": req.get("callback_url"), "created_at": now,
                    "return_url": req.get("return_url"),
                    "expires_at": now + int(req.get("lifetime") or 60) * 60, "sent_ratio": "1"}
            return self._send(200, {"data": {"track_id": track,
                                             "payment_url": self._checkout_url("oxapay", track, f"https://pay.oxapay.com/{track}"),
                                             "expired_at": now + int(req.get("lifetime") or 60) * 60, "date": now},
                                    "message": "Operation completed successfully!", "error": {}, "status": 200,
                                    "version": "1.0.0"})
        m = re.fullmatch(r"/payment/(\d+)", path)
        if method == "GET" and m:
            if self._failure("oxapay", "status"):
                return self._send(500, {"data": {}, "message": "error", "error": {}, "status": 500,
                                        "version": "1.0.0"})
            tx = self._find_ref("oxapay", m.group(1))
            if not tx:
                return self._send(404, {"data": {}, "message": "not found", "error": {}, "status": 404,
                                        "version": "1.0.0"})
            data = self._oxapay_body(tx, readback=True)
            return self._send(200, {"data": data, "message": "Operation completed successfully!", "error": {},
                                    "status": 200, "version": "1.0.0"})
        return self._send(404, {"data": {}, "message": "not found", "error": {}, "status": 404, "version": "1.0.0"})

    def _oxapay_body(self, tx, readback=False):
        value = (Decimal(tx["amount"]) * Decimal("0.0000542714")).quantize(Decimal("0.0001"))
        sent = (value * Decimal(tx.get("sent_ratio", "1"))).quantize(Decimal("0.0001"))
        txs = []
        if tx["status"] in ("paying", "paid", "underpaid", "manual_accept"):
            txs.append({"status": "confirmed" if tx["status"] != "paying" else "confirming", "tx_hash": "a1b2c3",
                        "amount": float(sent), "sent_amount": float(sent), "received_amount": float(sent),
                        "value": float(value), "sent_value": float(sent), "currency": "USDT",
                        "network": "Tron Network", "address": "TReceiverExample", "rate": 1,
                        "confirmations": 21, "date": int(time.time())})
        amount = tx.get("readback_amount", tx["amount"]) if readback else tx.get("callback_amount", tx["amount"])
        order_id = tx.get("readback_order_id", tx["order_id"]) if readback else tx["order_id"]
        return {"track_id": tx["ref"], "type": "invoice", "amount": amount, "currency": "IDR",
                "status": tx["status"] if readback else tx["status"].capitalize(), "order_id": order_id,
                "value": float(value), "sent_value": float(sent), "fee_paid_by_payer": 0,
                "under_paid_coverage": 1, "description": "Account credit", "date": tx["created_at"],
                "expired_at": tx["expires_at"], "txs": txs, "module_name": "OxaPay", "email": "", "note": ""}

    # Control -----------------------------------------------------------------------------------

    def _find_ref(self, provider, ref):
        with self.st.lock:
            for tx in self.st.tx.values():
                if tx["provider"] == provider and tx["ref"] == ref:
                    return tx
        return None

    def _control(self, method, path, raw):
        req = json.loads(raw) if raw else {}
        if path == "/_mock/orders" and method == "GET":
            with self.st.lock:
                return self._send(200, {"orders": list(self.st.tx.values()), "calls": len(self.st.calls)})
        if path == "/_mock/reset" and method == "POST":
            self.st.reset()
            return self._send(200, {"ok": True})
        if path == "/_mock/fail" and method == "POST":
            key = (req.get("provider"), req.get("op"))
            with self.st.lock:
                if req.get("mode") in (None, "off"):
                    self.st.fail.pop(key, None)
                else:
                    self.st.fail[key] = req["mode"]
            return self._send(200, {"ok": True})
        m = re.fullmatch(r"/_mock/orders/([A-Za-z0-9-]+)/(set|fire|forge)", path)
        if not m or method != "POST":
            return self._send(404, {"message": "not found"})
        order_id, action = m.groups()
        tx = self.st.tx.get(order_id)
        if not tx:
            return self._send(404, {"message": "unknown order"})
        if action == "set":
            self._set_status(tx, req)
            fire = req.get("fire", True)
            if tx["provider"] == "oxapay" and tx["status"] not in ("paying", "paid") and not req.get("force"):
                fire = False  # OxaPay documents webhooks only for paying and paid.
            if tx["provider"] == "tripay" and tx["status"] == "UNPAID":
                fire = False
            results = [self._fire(tx, build=True) for _ in range(int(req.get("times", 1)))] if fire else []
            return self._send(200, {"ok": True, "tx": tx, "callbacks": results})
        if action == "fire":
            results = [self._fire(tx, build=not tx.get("last_callback")) for _ in range(int(req.get("times", 1)))]
            return self._send(200, {"ok": True, "callbacks": results})
        results = [self._fire(tx, build=True, forge=True)]
        return self._send(200, {"ok": True, "callbacks": results})

    def _set_status(self, tx, req):
        status = req.get("status", "paid")
        if "amount" in req:
            tx["callback_amount"] = req["amount"]
        if "readback_amount" in req:
            tx["readback_amount"] = req["readback_amount"]
        if "readback_order_id" in req:
            tx["readback_order_id"] = req["readback_order_id"]
        if "sent_ratio" in req:
            tx["sent_ratio"] = str(req["sent_ratio"])
        if "readback_status" in req:
            tx["readback_status"] = req["readback_status"]
        if tx["provider"] == "tripay":
            tx["status"] = {"paid": "PAID", "expired": "EXPIRED", "failed": "FAILED", "refunded": "REFUND",
                            "pending": "UNPAID"}.get(status, "UNPAID")
            if tx["status"] == "PAID":
                tx["paid_at"] = int(time.time())
        elif tx["provider"] == "duitku":
            tx["status"] = {"paid": "00", "pending": "01"}.get(status, "02")
        else:
            tx["status"] = {"paid": "paid", "paying": "paying", "underpaid": "underpaid", "expired": "expired",
                            "refunded": "refunded", "pending": "waiting", "manual": "manual_accept"}.get(status, status)

    def _build_callback(self, tx, forge=False):
        c = self.st.creds
        if tx["provider"] == "tripay":
            amount = tx.get("callback_amount", tx["amount"])
            body = json.dumps({"reference": tx["ref"], "merchant_ref": tx["order_id"],
                               "payment_method": tx["method"], "payment_method_code": tx["method"],
                               "total_amount": amount, "fee_merchant": 1450, "fee_customer": 0, "total_fee": 1450,
                               "amount_received": amount - 1450, "is_closed_payment": 1, "status": tx["status"],
                               "paid_at": tx.get("paid_at"), "note": None}, separators=(",", ":")).encode()
            key = c["tripay_private_key"] + ("x" if forge else "")
            headers = {"Content-Type": "application/json", "X-Callback-Event": "payment_status",
                       "X-Callback-Signature": hmac_hex(key, body)}
        elif tx["provider"] == "duitku":
            amount = str(tx.get("callback_amount", tx["amount"]))
            fields = {"merchantCode": c["duitku_merchant_code"], "amount": amount, "merchantOrderId": tx["order_id"],
                      "productDetail": "Account credit", "additionalParam": "", "paymentCode": "NQ",
                      "resultCode": "00" if tx["status"] == "00" else "01", "merchantUserId": "",
                      "reference": tx["ref"], "publisherOrderId": "NQ" + tx["ref"][-10:],
                      "settlementDate": time.strftime("%Y-%m-%d"), "issuerCode": "93600014"}
            s = f"{fields['merchantCode']}{fields['amount']}{fields['merchantOrderId']}"
            if tx.get("version") == 2:
                s += f"{fields['reference']}{fields['paymentCode']}{fields['resultCode']}{fields['publisherOrderId']}"
            fields["signature"] = hmac_hex(c["duitku_api_key"] + ("x" if forge else ""), s)
            body = urlencode(fields).encode()
            headers = {"Content-Type": "application/x-www-form-urlencoded"}
        else:
            body = json.dumps(self._oxapay_body(tx), separators=(",", ":")).encode()
            key = c["oxapay_merchant_key"] + ("x" if forge else "")
            headers = {"Content-Type": "application/json", "HMAC": hmac_hex(key, body, hashlib.sha512)}
        return body, headers

    def _fire(self, tx, build=True, forge=False):
        if build or forge:
            body, headers = self._build_callback(tx, forge=forge)
            if not forge:
                tx["last_callback"] = {"body": body.decode(), "headers": headers}
        else:
            body, headers = tx["last_callback"]["body"].encode(), tx["last_callback"]["headers"]
        target = urlsplit(tx["callback_url"] or "")
        base = urlsplit(self.st.callback_base) if self.st.callback_base else target
        conn = http.client.HTTPConnection(base.hostname, base.port or 80, timeout=30)
        try:
            conn.request("POST", target.path, body=body, headers=headers)
            resp = conn.getresponse()
            return {"status": resp.status, "body": resp.read().decode("utf-8", "replace")}
        except OSError as exc:
            return {"status": 0, "body": f"{type(exc).__name__}: {exc}"}
        finally:
            conn.close()


class _Timeout(Exception):
    pass


def creds_from_env(env=None):
    env = os.environ if env is None else env
    return {
        "tripay_merchant_code": env.get("TRIPAY_MERCHANT_CODE", "T0001"),
        "tripay_api_key": env.get("TRIPAY_API_KEY", "DEV-mock-api-key"),
        "tripay_private_key": env.get("TRIPAY_PRIVATE_KEY", "mock-private-key"),
        "duitku_merchant_code": env.get("DUITKU_MERCHANT_CODE", "DXXXX"),
        "duitku_api_key": env.get("DUITKU_API_KEY", "DXXXXCX80TZJ85Q70QCI"),
        "oxapay_merchant_key": env.get("OXAPAY_MERCHANT_KEY", "TEST-MERCHANT-KEY-000000"),
    }


def start(creds, callback_base="", host="127.0.0.1", port=0):
    """Start in a background thread (tests). Returns the server; .server_address has the port."""
    server = ThreadingHTTPServer((host, port), MockHandler)
    server.daemon_threads = True
    server.state = MockState(creds, callback_base)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main():
    server = ThreadingHTTPServer((os.environ.get("MOCK_BIND", "0.0.0.0"), int(os.environ.get("MOCK_PORT", "8099"))),
                                 MockHandler)
    server.daemon_threads = True
    server.state = MockState(creds_from_env(), os.environ.get("MOCK_CALLBACK_BASE", ""),
                             os.environ.get("MOCK_CHECKOUT_BASE", ""), os.environ.get("MOCK_RETURN_BASE", ""))
    print(json.dumps({"event": "mock_providers_started", "port": server.server_address[1]}), flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
