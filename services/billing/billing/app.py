"""Wiring: one App object holds configuration, storage, adapters and the threads."""

import signal
import threading
import time

from . import __version__, logs, providers
from .db import Database
from .gateway import Gateway
from .orders import CREDITING, NEEDS_REVIEW, Orders, for_operator
from .ratelimit import Limiter
from .server import BillingServer, Handler
from .worker import CreditWorker, Poller

# Orders whose money arrived: paid ones, and those an operator is deciding or closed after payment.
PAID_LIKE = ("('paid', 'crediting', 'credited', 'reversed') "
             "OR (status IN ('needs_review', 'closed') AND paid_at IS NOT NULL)")
# Credit the customers hold from payments: what was added, less what was taken back.
NET_CREDIT = ("SUM(CASE WHEN status IN ('credited', 'reversed') THEN units - COALESCE(reversed_units, 0) "
              "ELSE 0 END)")
# Paid, but the credit is not (yet) on the customer's balance.
NOT_CREDITED = "SUM(CASE WHEN status IN ('credited', 'reversed') THEN 0 ELSE units END)"


class App:
    def __init__(self, cfg):
        self.cfg = cfg
        self.started_at = int(time.time())
        self.db = Database(cfg.db_path)
        self.gateway = Gateway(cfg.gateway_url, cfg.gateway_token, cfg.service_username)
        self.providers = providers.build(cfg)
        self.stop_event = threading.Event()
        self.worker = CreditWorker(None, self.stop_event)
        self.orders = Orders(cfg, self.db, self.gateway, self.providers, wake=self.worker.wake)
        self.worker.orders = self.orders
        self.poller = Poller(self.orders, cfg.poll_seconds, self.stop_event, self.worker.wake)
        self.create_limiter = Limiter(10, 600)       # orders sent to a provider, per customer per 10 minutes
        self.attempt_limiter = Limiter(40, 600)      # order attempts (valid or not), per customer per 10 minutes
        self.read_limiter = Limiter(120, 60)         # status and channel reads per customer per minute
        self.ip_limiter = Limiter(300, 60)           # authenticated calls per client address per minute
        self.check_slots = threading.BoundedSemaphore(4)  # provider reads triggered by customers
        self._token_status = (0.0, None)
        self._token_lock = threading.Lock()
        self.servers = []

    # Operator views ----------------------------------------------------------------------------

    def summary(self, days: int) -> dict:
        """Money in by the day it was paid (WIB). `units` is what was paid for; `credited_units`
        is the credit customers hold from it (added, less taken back, also when the take-back
        came on a later day); `reversed_units` the part taken back; `uncredited_units` paid
        but not on the balance (still crediting, needs review, or closed by an operator)."""
        since = int(time.time()) - days * 86400
        q = self.db.query
        amounts = (f"SUM(amount_idr) AS rupiah, SUM(units) AS units, {NET_CREDIT} AS credited_units, "
                   f"COALESCE(SUM(reversed_units), 0) AS reversed_units, {NOT_CREDITED} AS uncredited_units")
        by_day = [dict(r) for r in q(
            f"SELECT date(paid_at + 25200, 'unixepoch') AS day, COUNT(*) AS paid_count, {amounts} "
            f"FROM orders WHERE paid_at >= ? AND (status IN {PAID_LIKE}) GROUP BY day ORDER BY day",
            (since,))]
        by_method = [dict(r) for r in q(
            f"SELECT provider, method, COUNT(*) AS paid_count, SUM(amount_idr) AS rupiah, SUM(units) AS units "
            f"FROM orders WHERE paid_at >= ? AND (status IN {PAID_LIKE}) GROUP BY provider, method "
            f"ORDER BY provider, method", (since,))]
        status_counts = {r["status"]: r["n"] for r in q(
            "SELECT status, COUNT(*) AS n FROM orders WHERE created_at >= ? GROUP BY status", (since,))}
        totals = dict(q(f"SELECT COUNT(*) AS paid_count, COALESCE(SUM(amount_idr), 0) AS rupiah, "
                        f"COALESCE(SUM(units), 0) AS units, COALESCE({NET_CREDIT}, 0) AS credited_units, "
                        f"COALESCE(SUM(reversed_units), 0) AS reversed_units, "
                        f"COALESCE({NOT_CREDITED}, 0) AS uncredited_units FROM orders WHERE paid_at >= ? "
                        f"AND (status IN {PAID_LIKE})", (since,))[0])
        needs_review = self.db.one("SELECT COUNT(*) FROM orders WHERE status = 'needs_review'")[0]
        alerts = self.db.one("SELECT COUNT(*) FROM orders WHERE alert IS NOT NULL")[0]
        return {"days": days, "since": since, "rate": self.cfg.rate, "totals": totals, "by_day": by_day,
                "by_method": by_method, "status_counts": status_counts, "needs_review": needs_review,
                "alerts": alerts}

    def search_orders(self, status, text, provider, page, size):
        where, params = [], []
        statuses = [s for s in (status or "").split(",") if s]
        if statuses:
            if statuses == ["alert"]:
                where.append("alert IS NOT NULL")
            else:
                where.append("status IN (" + ",".join("?" * len(statuses)) + ")")
                params.extend(statuses)
        if provider:
            where.append("provider = ?")
            params.append(provider)
        if text:
            like = "%" + text.replace("\\", "\\\\").replace("%", "\\%").replace("_", "\\_")[:100] + "%"
            where.append("(id LIKE ? ESCAPE '\\' OR username LIKE ? ESCAPE '\\' OR provider_ref LIKE ? ESCAPE '\\'"
                         " OR CAST(user_id AS TEXT) = ?)")
            params.extend([like, like, like, text.strip()])
        clause = ("WHERE " + " AND ".join(where)) if where else ""
        total = self.db.one(f"SELECT COUNT(*) FROM orders {clause}", params)[0]
        rows = self.db.query(f"SELECT * FROM orders {clause} ORDER BY created_at DESC, id DESC LIMIT ? OFFSET ?",
                             (*params, size, (page - 1) * size))
        return [dict(r) for r in rows], total

    def recheck(self, order_id, operator) -> dict:
        order = self.orders.get(order_id)
        actor = f"operator:{operator}"
        if order["status"] == CREDITING or (order["status"] == NEEDS_REVIEW
                                            and order["review_reason"] == "credit_unknown"):
            result = self.orders.settle_unknown(order_id, actor)
        else:
            result = self.orders.refresh(order_id, actor)
        return {"result": result, "order": for_operator(self.orders.get(order_id))}

    def token_status(self) -> dict:
        with self._token_lock:
            at, value = self._token_status
            if value is not None and time.monotonic() - at < 60:
                return value
        value = self.gateway.check_token()
        with self._token_lock:
            self._token_status = (time.monotonic(), value)
        return value

    def status(self) -> dict:
        cfg = self.cfg
        counts = {r["status"]: r["n"] for r in self.db.query(
            "SELECT status, COUNT(*) AS n FROM orders WHERE status IN "
            "('created', 'pending', 'paid', 'crediting', 'needs_review') GROUP BY status")}
        last_error = self.db.one("SELECT id, last_error, updated_at FROM orders WHERE status = 'paid' "
                                 "AND last_error IS NOT NULL ORDER BY updated_at DESC LIMIT 1")
        return {
            "version": __version__,
            "started_at": self.started_at,
            "provider": cfg.provider,
            "provider_configured": cfg.provider in self.providers,
            "modes": {"tripay": cfg.tripay_mode, "duitku": cfg.duitku_mode, "oxapay": cfg.oxapay_mode},
            "configured_providers": sorted(self.providers),
            "crypto": {"enabled": cfg.crypto_enabled, "configured": "oxapay" in self.providers,
                       "block_countries": cfg.crypto_block_countries, "min_idr": cfg.crypto_min()},
            "payments_enabled": cfg.payments_enabled,
            "rate": cfg.rate,
            "web_hostname": cfg.web_hostname,
            "duitku_signature_version": cfg.duitku_signature_version,
            "gateway_token": self.token_status(),
            "last_poll": self.poller.last_poll,
            "last_poll_counts": self.poller.last_counts,
            "credit_worker_last_run": self.worker.last_run,
            "queue": counts,
            "last_credit_error": dict(last_error) if last_error else None,
            "sandbox_overrides": {"test_base_urls": bool(cfg.test_base_urls), "skip_readback": cfg.skip_readback},
            "warnings": cfg.warnings,
        }

    # Life cycle ----------------------------------------------------------------------------------

    def start(self):
        logs.set_level(self.cfg.log_level)
        self.db.migrate()
        public = BillingServer((self.cfg.bind, self.cfg.public_port), Handler, self, "public")
        operator = BillingServer((self.cfg.bind, self.cfg.operator_port), Handler, self, "operator")
        self.servers = [public, operator]
        for srv in self.servers:
            threading.Thread(target=srv.serve_forever, kwargs={"poll_interval": 0.5},
                             name=f"http-{srv.kind}", daemon=True).start()
        self.worker.start()
        self.poller.start()
        logs.info("started", version=__version__, public_port=self.cfg.public_port,
                  operator_port=self.cfg.operator_port, provider=self.cfg.provider,
                  crypto=self.cfg.crypto_enabled, providers=sorted(self.providers),
                  warnings=self.cfg.warnings)

    def shutdown(self, wait=25.0):
        self.stop_event.set()
        self.worker.wake()
        for srv in self.servers:
            srv.shutdown()
            srv.server_close()
        # Let an in-flight credit finish: interrupting it would turn a clean answer into an unknown.
        self.worker.join(wait)
        self.poller.join(5)
        logs.info("stopped")


def run(cfg) -> int:
    app = App(cfg)
    app.start()
    done = threading.Event()

    def on_signal(signum, frame):
        done.set()

    signal.signal(signal.SIGTERM, on_signal)
    signal.signal(signal.SIGINT, on_signal)
    while not done.wait(1.0):
        pass
    app.shutdown()
    return 0
