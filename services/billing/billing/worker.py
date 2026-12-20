"""Background threads: the single credit worker and the poller.

There is exactly one credit worker per process: crediting is serialised on purpose so that
the gateway log lookup after an unknown outcome is unambiguous.
"""

import threading
import time

from . import logs


class CreditWorker(threading.Thread):
    def __init__(self, orders, stop: threading.Event):
        super().__init__(name="credit-worker", daemon=True)
        self.orders = orders
        self.stop = stop
        self.wake_event = threading.Event()
        self.last_run = 0

    def wake(self):
        self.wake_event.set()

    def run(self):
        # Recovery first: a `crediting` order left by a crash may or may not have been credited.
        for order_id in self.orders.stuck_crediting(older_than=0):
            self._guard(self.orders.settle_unknown, order_id, "startup")
        while not self.stop.is_set():
            self.last_run = int(time.time())
            # An earlier credit with no clear answer is looked up again before any new one.
            order_id = self._guard(self.orders.next_settle)
            if order_id:
                self._guard(self.orders.settle_unknown, order_id, "worker")
                continue
            order_id = self._guard(self.orders.next_due)
            if order_id:
                self._guard(self.orders.credit, order_id, self.stop)
                continue
            self.wake_event.wait(5)
            self.wake_event.clear()
        self.orders.db.close_thread()

    def _guard(self, fn, *args):
        try:
            return fn(*args)
        except Exception as exc:  # noqa: BLE001 - the worker must survive any single failure
            logs.error("worker_error", fn=getattr(fn, "__name__", "?"), error=f"{type(exc).__name__}: {exc}")
            self.stop.wait(5)
            return None


class Poller(threading.Thread):
    def __init__(self, orders, interval: int, stop: threading.Event, wake_credit):
        super().__init__(name="poller", daemon=True)
        self.orders = orders
        self.interval = interval
        self.stop = stop
        self.wake_credit = wake_credit
        self.last_poll = 0
        self.last_counts = {}

    def run(self):
        # First cycle shortly after start, so a restart catches up quickly.
        self.stop.wait(min(10, self.interval))
        while not self.stop.is_set():
            started = time.monotonic()
            try:
                self.cycle()
            except Exception as exc:  # noqa: BLE001
                logs.error("poller_error", error=f"{type(exc).__name__}: {exc}")
            self.last_poll = int(time.time())
            self.stop.wait(max(1.0, self.interval - (time.monotonic() - started)))
        self.orders.db.close_thread()

    def cycle(self):
        counts = {"checked": 0, "expired": 0, "settled": 0, "rechecked": 0}
        for order_id in self.orders.due_checks():
            if self.stop.is_set():
                return
            self.orders.refresh(order_id, "poller", blocking=False)
            counts["checked"] += 1
        counts["expired"] = len(self.orders.expire_overdue())
        for order_id in self.orders.stuck_crediting(older_than=60):
            self.orders.settle_unknown(order_id, "poller")
            counts["settled"] += 1
        for order_id in self.orders.review_rechecks():
            self.orders.settle_unknown(order_id, "poller")
            counts["rechecked"] += 1
        if self.orders.next_due():
            self.wake_credit()
        self.last_counts = counts
        if any(counts.values()):
            logs.info("poll_cycle", **counts)
