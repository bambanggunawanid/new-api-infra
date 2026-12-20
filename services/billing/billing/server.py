"""HTTP servers: public (8090, behind the web door) and operator (8091, behind ops-proxy).

Both are threaded, cap the number of requests in flight, cap request bodies at 64 KB, time
out slow clients, and never put a stack trace or an internal message in an answer.
"""

import json
import re
import secrets
import socket
import threading
import time
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

from . import keyguard, logs
from .gateway import GatewayDown, Unauthorized
from .orders import ID_RE, ApiError, CRYPTO_NOTICE, for_customer, for_operator
from .providers.base import ProviderError

MAX_BODY = 64 * 1024
MAX_IN_FLIGHT = 64
ORDER_PATH = re.compile(r"^/api/pay/orders/([A-Za-z0-9-]{1,40})$")
CANCEL_PATH = re.compile(r"^/api/pay/orders/([A-Za-z0-9-]{1,40})/cancel$")
WEBHOOK_PATH = re.compile(r"^/api/pay/webhook/(tripay|duitku|oxapay)$")
OP_ORDER_PATH = re.compile(r"^/api/billing/orders/([A-Za-z0-9-]{1,40})$")
OP_ACTION_PATH = re.compile(r"^/api/billing/orders/([A-Za-z0-9-]{1,40})/(recheck|resolve|reverse|clear-alert)$")

UNAUTHORIZED = (401, "AUTH_UNAUTHORIZED", "Your session has ended. Sign in again.")
GATEWAY_DOWN = (503, "GATEWAY_UNAVAILABLE", "The service is restarting. Try again in a few seconds.")
NOT_FOUND = (404, "NOT_FOUND", "Not found.")
RATE_LIMITED = (429, "RATE_LIMITED", "Too many requests. Wait a moment and try again.")


class Reply(Exception):
    def __init__(self, status, code, message):
        super().__init__(message)
        self.status, self.code, self.message = status, code, message


class BillingServer(ThreadingHTTPServer):
    daemon_threads = True
    allow_reuse_address = True
    request_queue_size = 128

    def __init__(self, addr, handler, app, kind):
        self.app = app
        self.kind = kind
        self._slots = threading.BoundedSemaphore(MAX_IN_FLIGHT)
        super().__init__(addr, handler)

    def process_request(self, request, client_address):
        if not self._slots.acquire(blocking=False):
            # Too busy: answer at once rather than queueing behind slow requests.
            body = b'{"success":false,"message":"The service is busy. Try again in a few seconds.","code":"BUSY"}'
            try:
                request.settimeout(2)
                request.sendall(b"HTTP/1.1 503 Service Unavailable\r\nContent-Type: application/json\r\n"
                                b"Connection: close\r\nContent-Length: " + str(len(body)).encode() + b"\r\n\r\n" + body)
            except OSError:
                pass
            self.shutdown_request(request)
            return
        super().process_request(request, client_address)

    def process_request_thread(self, request, client_address):
        try:
            super().process_request_thread(request, client_address)
        finally:
            self._slots.release()
            self.app.db.close_thread()


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    server_version = "billing"
    sys_version = ""
    timeout = 20  # seconds a client may take to send its request

    def log_message(self, fmt, *args):
        return

    def log_error(self, fmt, *args):
        return

    def send_error(self, code, message=None, explain=None):
        # Replaces the HTML error page of BaseHTTPRequestHandler (malformed requests, etc.).
        self.close_connection = True
        try:
            self._send(code, {"success": False, "message": "The request could not be read.", "code": "BAD_REQUEST"})
        except OSError:
            pass

    # Plumbing -------------------------------------------------------------------------------

    @property
    def app(self):
        return self.server.app

    def do_GET(self):
        self._handle("GET")

    def do_POST(self):
        self._handle("POST")

    def do_PUT(self):
        self._handle("PUT")

    def do_DELETE(self):
        self._handle("DELETE")

    def do_PATCH(self):
        self._handle("PATCH")

    def do_HEAD(self):
        self._handle("HEAD")

    def do_OPTIONS(self):
        self._handle("OPTIONS")

    def _send(self, status, payload, content_type="application/json", raw=None):
        body = raw if raw is not None else json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("X-Request-Id", getattr(self, "request_id", "-"))
        if self.close_connection:
            self.send_header("Connection", "close")
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(body)
        self._status_sent = status

    def ok(self, data, status=200):
        self._send(status, {"success": True, "data": data})

    def fail(self, status, code, message):
        self._send(status, {"success": False, "message": message, "code": code})

    def _read_body(self):
        if self.headers.get("Transfer-Encoding"):
            raise Reply(411, "LENGTH_REQUIRED", "The request could not be read.")
        raw_len = self.headers.get("Content-Length")
        if raw_len is None:
            return b""
        if not raw_len.isdigit():
            raise Reply(400, "BAD_REQUEST", "The request could not be read.")
        length = int(raw_len)
        if length > MAX_BODY:
            self.close_connection = True
            raise Reply(413, "REQUEST_TOO_LARGE", "The request is too large.")
        data = self.rfile.read(length)
        if len(data) != length:
            self.close_connection = True
            raise Reply(400, "BAD_REQUEST", "The request could not be read.")
        return data

    def _json_body(self):
        if not self.body:
            raise Reply(400, "BAD_REQUEST", "The request could not be read.")
        try:
            data = json.loads(self.body.decode("utf-8"), parse_constant=_refuse_constant)
        except (UnicodeDecodeError, ValueError):
            raise Reply(400, "BAD_REQUEST", "The request could not be read.") from None
        if not isinstance(data, dict):
            raise Reply(400, "BAD_REQUEST", "The request could not be read.")
        return data

    def client_ip(self):
        # Set by the proxy in front (edge-proxy or ops-proxy); the bridge is not reachable otherwise.
        return (self.headers.get("X-Real-IP") or self.client_address[0] or "-").strip()[:64]

    def _handle(self, method):
        self.request_id = secrets.token_hex(8)
        self._status_sent = 0
        started = time.monotonic()
        parts = urlsplit(self.path)
        self.route_path = parts.path
        self.query = {k: v[0] for k, v in parse_qs(parts.query, keep_blank_values=True).items() if v}
        try:
            self.body = self._read_body()
            if self.server.kind == "operator":
                self._route_operator(method)
            else:
                self._route_public(method)
        except Reply as r:
            self.fail(r.status, r.code, r.message)
        except ApiError as e:
            self.fail(e.status, e.code, e.message)
        except (socket.timeout, ConnectionError, BrokenPipeError):
            self.close_connection = True
        except Exception as exc:  # noqa: BLE001 - nothing internal ever reaches a client
            logs.error("request_crashed", path=self.route_path, method=method, request_id=self.request_id,
                       error=f"{type(exc).__name__}: {exc}", trace=traceback.format_exc(limit=8))
            if not self._status_sent:
                try:
                    self.fail(500, "INTERNAL", "Something went wrong. Try again.")
                except OSError:
                    pass
        finally:
            if self.route_path != "/healthz":
                logs.info("http", kind=self.server.kind, method=method, path=_loggable(self.route_path),
                          status=self._status_sent, ms=int((time.monotonic() - started) * 1000),
                          request_id=self.request_id, ip=self.client_ip())

    # Identity -------------------------------------------------------------------------------

    def identify(self, operator=False):
        app = self.app
        if not app.ip_limiter.allow(("auth", self.client_ip())):
            raise Reply(*RATE_LIMITED)
        try:
            ident = app.gateway.identify(self.headers.get("Authorization", ""))
        except Unauthorized:
            raise Reply(*UNAUTHORIZED) from None
        except GatewayDown as exc:
            logs.warning("identity_gateway_down", error=str(exc))
            raise Reply(*GATEWAY_DOWN) from None
        if operator and ident.role < 10:
            raise Reply(403, "FORBIDDEN", "Operators only.")
        return ident

    # Public routes ----------------------------------------------------------------------------

    def _route_public(self, method):
        path = self.route_path
        app = self.app
        if path == "/healthz" and method in ("GET", "HEAD"):
            return self.health()
        if path == "/api/token/" and method in ("POST", "PUT"):
            return self.key_guard(method)
        m = WEBHOOK_PATH.match(path)
        if m and method == "POST":
            return self.webhook(m.group(1))
        if path == "/api/pay/config" and method == "GET":
            return self.pay_config()
        if path == "/api/pay/channels" and method == "GET":
            return self.channels()
        if path == "/api/pay/orders" and method == "POST":
            ident = self.identify()
            if not app.attempt_limiter.allow(ident.user_id):
                raise Reply(*RATE_LIMITED)
            body = self._json_body()
            order = app.orders.create(ident, body, self.headers.get("CF-IPCountry", ""),
                                      admit=lambda: app.create_limiter.allow(ident.user_id))
            return self.ok(for_customer(order))
        if path == "/api/pay/orders" and method == "GET":
            ident = self.identify()
            page, size = _paging(self.query, 20, 50)
            items, total = app.orders.list_for(ident.user_id, page, size)
            return self.ok({"items": [for_customer(o) for o in items], "total": total, "page": page, "size": size})
        m = ORDER_PATH.match(path)
        if m and method == "GET":
            return self.order_status(m.group(1))
        m = CANCEL_PATH.match(path)
        if m and method == "POST":
            ident = self.identify()
            if not ID_RE.match(m.group(1)):
                raise Reply(404, "NOT_FOUND", "Payment not found.")
            return self.ok(for_customer(app.orders.cancel(ident, m.group(1))))
        raise Reply(*NOT_FOUND)

    def health(self):
        if self.app.db.ping():
            return self._send(200, {"ok": True})
        return self._send(503, {"ok": False})

    def pay_config(self):
        app, cfg = self.app, self.app.cfg
        if not app.ip_limiter.allow(("config", self.client_ip())):
            raise Reply(*RATE_LIMITED)
        country = self.headers.get("CF-IPCountry", "")
        methods = []
        if cfg.bank_enabled and cfg.provider in app.providers:
            provider = app.providers[cfg.provider]
            methods.append({"id": "bank", "provider": cfg.provider,
                            "label": "Bank transfer, QRIS or e-wallet", "picker": provider.picker,
                            "min_idr": cfg.min_idr, "max_idr": cfg.max_idr})
        if cfg.crypto_enabled and "oxapay" in app.providers:
            methods.append({"id": "crypto", "provider": "oxapay", "label": "Crypto (USDT or USDC)",
                            "picker": False, "min_idr": cfg.crypto_min(), "max_idr": cfg.max_idr,
                            "allowed": app.orders.crypto_allowed(country), "notice": CRYPTO_NOTICE,
                            "notice_version": cfg.crypto_notice_version})
        data = {"enabled": bool(methods), "rate": cfg.rate, "currency": "IDR", "packs": cfg.packs,
                "min_idr": cfg.min_idr, "max_idr": cfg.max_idr, "daily_max_idr": cfg.daily_max_idr,
                "order_ttl_min": cfg.order_ttl_min, "max_open_orders": cfg.max_open_orders,
                "methods": methods, "needs_email": cfg.bank_enabled, "email_hint": None,
                "terms_version": cfg.terms_version}
        auth = self.headers.get("Authorization", "")
        # A signed-in customer also gets what is left of the daily maximum (any method, crypto
        # only included) and, for bank methods, whether an e-mail is already stored.
        if auth and methods:
            try:
                ident = app.gateway.identify(auth)
            except (Unauthorized, GatewayDown):
                ident = None
            if ident:
                if cfg.bank_enabled:
                    stored = app.orders.contact(ident.user_id)
                    if stored.get("email"):
                        data["needs_email"] = False
                        data["email_hint"] = logs.mask_email(stored["email"])
                data.update(app.orders.open_summary(ident.user_id))
        return self.ok(data)

    def channels(self):
        app, cfg = self.app, self.app.cfg
        ident = self.identify()
        if not app.read_limiter.allow(("channels", ident.user_id)):
            raise Reply(*RATE_LIMITED)
        amount = self.query.get("amount_idr", "")
        if not amount.isdigit() or len(amount) > 12:
            raise Reply(400, "AMOUNT_INVALID", "Enter a whole rupiah amount.")
        provider = app.providers.get(cfg.provider) if cfg.bank_enabled else None
        if provider is None or not provider.picker:
            return self.ok([])
        try:
            return self.ok(provider.list_methods(int(amount)))
        except ProviderError as exc:
            logs.warning("channel_list_failed", provider=provider.name, error=str(exc))
            raise Reply(502, "PROVIDER_UNAVAILABLE",
                        "Payment methods cannot be loaded right now. Try again in a few minutes.") from None

    def order_status(self, order_id):
        app = self.app
        ident = self.identify()
        if not app.read_limiter.allow(("order", ident.user_id)):
            raise Reply(*RATE_LIMITED)
        if not ID_RE.match(order_id):
            raise Reply(404, "NOT_FOUND", "Payment not found.")
        order = app.orders.get(order_id)
        if not order or order["user_id"] != ident.user_id:
            raise Reply(404, "NOT_FOUND", "Payment not found.")
        if (order["status"] == "pending" and order["provider_ref"]
                and (order["last_check_at"] or 0) < time.time() - 15):
            if app.check_slots.acquire(blocking=False):
                try:
                    app.orders.refresh(order_id, "customer", blocking=False)
                finally:
                    app.check_slots.release()
                order = app.orders.get(order_id)
        return self.ok(for_customer(order))

    def webhook(self, provider_name):
        app = self.app
        # Every configured adapter takes callbacks, also with its method switched off for new
        # orders: payments already in flight must still be finished (providers.build).
        provider = app.providers.get(provider_name)
        if provider is None:
            raise Reply(*NOT_FOUND)
        try:
            status, ctype, body = app.orders.handle_webhook(provider_name, self.body, self.headers)
        except Exception as exc:  # noqa: BLE001 - make the provider retry; the poller is the backstop
            logs.error("webhook_crashed", provider=provider_name, error=f"{type(exc).__name__}: {exc}",
                       trace=traceback.format_exc(limit=8))
            status, ctype, body = provider.nack_retry()
        self._send(status, None, content_type=ctype, raw=body)

    def key_guard(self, method):
        if not self.app.ip_limiter.allow(("keys", self.client_ip())):
            raise Reply(*RATE_LIMITED)
        status_only = self.query.get("status_only", "").lower() in ("true", "1")
        refusal, checked = keyguard.guard(self.body, status_only if method == "PUT" else False, method)
        if refusal:
            logs.info("key_guard_refused", method=method, code=refusal[1]["code"])
            return self._send(refusal[0], refusal[1])
        status, ctype, body = keyguard.forward(self.app.cfg.gateway_url, method, self.path, checked, self.headers)
        self._send(status, None, content_type=ctype, raw=body)

    # Operator routes -------------------------------------------------------------------------

    def _route_operator(self, method):
        path = self.route_path
        app = self.app
        if path == "/healthz" and method in ("GET", "HEAD"):
            return self.health()
        if not path.startswith("/api/billing/"):
            raise Reply(*NOT_FOUND)
        ident = self.identify(operator=True)
        operator = ident.username
        if path == "/api/billing/summary" and method == "GET":
            days = _int_param(self.query, "days", 30, 1, 366)
            return self.ok(app.summary(days))
        if path == "/api/billing/status" and method == "GET":
            return self.ok(app.status())
        if path == "/api/billing/orders" and method == "GET":
            page, size = _paging(self.query, 50, 100)
            items, total = app.search_orders(self.query.get("status", ""), self.query.get("q", ""),
                                             self.query.get("provider", ""), page, size)
            return self.ok({"items": [for_operator(o) for o in items], "total": total, "page": page, "size": size})
        m = OP_ORDER_PATH.match(path)
        if m and method == "GET":
            order = app.orders.get(m.group(1))
            if not order:
                raise Reply(404, "NOT_FOUND", "Order not found.")
            data = for_operator(order)
            data["events"] = app.orders.events(order["id"])
            data["payloads"] = app.orders.payloads(order["id"])
            # the receipt e-mail/phone the customer gave at checkout (operator port only; never logged)
            data["contact"] = app.orders.contact(order["user_id"]) if order.get("user_id") else {}
            return self.ok(data)
        m = OP_ACTION_PATH.match(path)
        if m and method == "POST":
            order_id, action = m.group(1), m.group(2)
            if not app.orders.get(order_id):
                raise Reply(404, "NOT_FOUND", "Order not found.")
            logs.info("operator_action", operator=operator, order=order_id, action=action)
            if action == "recheck":
                return self.ok(app.recheck(order_id, operator))
            body = self._json_body()
            if action == "resolve":
                order = app.orders.resolve(order_id, body.get("action"), body.get("note"), operator)
            elif action == "clear-alert":
                order = app.orders.clear_alert(order_id, body.get("note"), operator)
            else:
                order = app.orders.reverse(order_id, body.get("units"), body.get("current_balance_units"),
                                           body.get("note"), operator)
            return self.ok(for_operator(order))
        raise Reply(*NOT_FOUND)


def _refuse_constant(name):
    raise ValueError(name)


def _int_param(query, name, default, lo, hi):
    raw = query.get(name, "")
    if raw == "":
        return default
    if not raw.isdigit() or len(raw) > 9:
        raise Reply(400, "BAD_REQUEST", f"{name} must be a whole number.")
    return max(lo, min(hi, int(raw)))


def _paging(query, default_size, max_size):
    return _int_param(query, "page", 1, 1, 100000), _int_param(query, "size", default_size, 1, max_size)


def _loggable(path):
    # Order ids are fine to log (they carry no personal data); anything else long is cut.
    return path[:120]

