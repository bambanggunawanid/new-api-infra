"""Orders: creation, the state machine, provider status application and crediting.

  created -> pending -> paid -> crediting -> credited
  side exits: failed, expired, cancelled, needs_review, reversed, closed

`cancelled` is the customer's cancel: the checkout may still be paid, and a late payment is
credited. `closed` is an operator's decision not to credit: final, never polled, and a
payment reported for it later only raises an alert.

Exactly-once credit (critique 3.2): the order row exists before the provider is called; only
an authenticated provider read-back can make an order `paid`; one worker moves paid ->
crediting (committed, with time T) and then calls the gateway once. An unknown outcome is
settled from the gateway's own log, or handed to the operator; it is never retried.
"""

import json
import re
import secrets
import sqlite3
import threading
import time

from . import logs
from .gateway import GatewayDown
from .money import rupiah_text, strict_int, to_decimal, units_for
from .providers import base as pb

CREATED, PENDING, PAID, CREDITING, CREDITED = "created", "pending", "paid", "crediting", "credited"
FAILED, EXPIRED, CANCELLED, NEEDS_REVIEW, REVERSED = "failed", "expired", "cancelled", "needs_review", "reversed"
CLOSED = "closed"
ALL_STATUSES = (CREATED, PENDING, PAID, CREDITING, CREDITED, FAILED, EXPIRED, CANCELLED,
                NEEDS_REVIEW, REVERSED, CLOSED)

TRANSITIONS = {
    CREATED: {PENDING, FAILED, CANCELLED, PAID, EXPIRED, NEEDS_REVIEW},
    PENDING: {PAID, EXPIRED, FAILED, CANCELLED, NEEDS_REVIEW},
    EXPIRED: {PAID, NEEDS_REVIEW, CLOSED, CREDITED},
    CANCELLED: {PAID, NEEDS_REVIEW},
    FAILED: {PAID, NEEDS_REVIEW},
    PAID: {CREDITING, NEEDS_REVIEW, CREDITED, CLOSED},
    CREDITING: {CREDITED, PAID, NEEDS_REVIEW},
    NEEDS_REVIEW: {PAID, CREDITED, CLOSED},
    CREDITED: {REVERSED},
    REVERSED: set(),          # a further take-back stays `reversed` and adds to reversed_units
    CLOSED: {PAID, CREDITED},  # only an operator's later decision (resolve) reopens it
}
# Orders that a late, verified payment can still turn into `paid` (late payments are honoured).
# `closed` is not one: an operator closed it, and that decision stands.
PAYABLE = (CREATED, PENDING, EXPIRED, CANCELLED, FAILED)
# Orders that count toward the customer's daily maximum.
COUNTED = (CREATED, PENDING, PAID, CREDITING, CREDITED, NEEDS_REVIEW, REVERSED)
# Orders that count only while their provider checkout can still be paid (a late payment of
# these is credited): a customer cancel is local, the checkout stays open at the provider.
COUNTED_WHILE_LIVE = (CANCELLED, EXPIRED, FAILED)
LIVE_GRACE = 900  # seconds after expires_at that a checkout still counts as payable

ID_ALPHABET = "23456789ABCDEFGHJKLMNPQRSTUVWXYZ"
ID_RE = re.compile(r"^TU-\d{8}-[" + ID_ALPHABET + r"]{6}$")
EMAIL_RE = re.compile(r"^[A-Za-z0-9.!#$%&'*+/=?^_`{|}~-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?"
                      r"(?:\.[A-Za-z0-9](?:[A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$")
PHONE_RE = re.compile(r"^\+?[0-9]{7,15}$")
WIB = 7 * 3600  # Asia/Jakarta has no daylight saving time.
BACKOFF = (30, 60, 120, 300, 600, 1800, 3600)
CRYPTO_TOLERANCE = to_decimal("0.01")
UNKNOWN_SETTLE_WAIT = 5.0
# After an unknown credit outcome the gateway's log is read UNKNOWN_SETTLE_WAIT seconds later,
# then again after each of these pauses, before the order is handed to the operator. A paused
# or overloaded gateway can write a queued credit after it has answered the first log read.
SETTLE_RETRY_AFTER = (15, 45)
REVIEW_RECHECK_AFTER = (60, 300, 900)
CLOSED_PAID_ALERT = ("payment reported for an order an operator closed; nothing was credited. "
                     "Settle it with the customer, then clear the alert")
REFUND_ALERT_PREFIX = "provider reports"  # the refund alert of apply_status; a reversal clears it

CRYPTO_NOTICE = ("Crypto payments are handled by OxaPay, a company outside Indonesia. Pay the exact "
                 "amount shown, on the network you choose, within the time limit. A payment on the "
                 "wrong network, after the time limit or for a different amount may be lost or added "
                 "only in part. Crypto payments cannot be refunded in crypto; mistakes are settled as "
                 "account credit. Credit is added after the network confirms the payment. Crypto "
                 "payment is not available to customers in Indonesia.")


class ApiError(Exception):
    def __init__(self, status, code, message):
        super().__init__(message)
        self.status = status
        self.code = code
        self.message = message


def new_order_id(now=None) -> str:
    t = time.gmtime((now or time.time()) + WIB)
    suffix = "".join(secrets.choice(ID_ALPHABET) for _ in range(6))
    return f"TU-{t.tm_year:04d}{t.tm_mon:02d}{t.tm_mday:02d}-{suffix}"


def row_dict(row) -> dict:
    return dict(row) if row is not None else None


def can_transition(src, dst) -> bool:
    return dst in TRANSITIONS.get(src, set())


def normalise_phone(value):
    if value is None or value == "":
        return None
    if not isinstance(value, str):
        return False
    compact = re.sub(r"[\s().-]", "", value)
    return compact if PHONE_RE.match(compact) else False


def valid_email(value) -> bool:
    return isinstance(value, str) and len(value) <= 254 and bool(EMAIL_RE.match(value))


class Orders:
    def __init__(self, cfg, db, gateway, providers, wake=None):
        self.cfg = cfg
        self.db = db
        self.gateway = gateway
        self.providers = providers
        self.wake = wake or (lambda: None)
        self.money_lock = threading.Lock()
        self._check_locks = {}
        self._check_guard = threading.Lock()
        self._credited_signal = threading.Condition()

    # Basic access ----------------------------------------------------------------------------

    def get(self, order_id):
        return row_dict(self.db.one("SELECT * FROM orders WHERE id = ?", (order_id,)))

    def events(self, order_id):
        return [dict(r) for r in self.db.query(
            "SELECT at, from_status, to_status, actor, note FROM order_events WHERE order_id = ? ORDER BY id",
            (order_id,))]

    def payloads(self, order_id):
        out = []
        for r in self.db.query("SELECT at, kind, body FROM provider_payloads WHERE order_id = ? ORDER BY id",
                               (order_id,)):
            try:
                body = json.loads(r["body"])
            except ValueError:
                body = r["body"]
            out.append({"at": r["at"], "kind": r["kind"], "body": body})
        return out

    def _event(self, conn, order_id, src, dst, actor, note):
        conn.execute("INSERT INTO order_events(order_id, at, from_status, to_status, actor, note) "
                     "VALUES(?, ?, ?, ?, ?, ?)", (order_id, int(time.time()), src, dst, actor,
                                                 (note or "")[:1000]))

    def _payload(self, conn, order_id, kind, body):
        text = json.dumps(logs.redact(body), ensure_ascii=False, default=str)[:20000]
        conn.execute("INSERT INTO provider_payloads(order_id, at, kind, body) VALUES(?, ?, ?, ?)",
                     (order_id, int(time.time()), kind, text))

    def _move(self, conn, order, dst, actor, note, **fields) -> bool:
        """One state change with its audit row, inside the caller's transaction.

        The UPDATE is conditional on the status we read, so a concurrent change (another
        thread, or a second callback) makes this a no-op instead of a double transition.
        """
        src = order["status"]
        if not can_transition(src, dst):
            raise ValueError(f"illegal transition {src} -> {dst}")
        now = int(time.time())
        fields["status"] = dst
        fields["updated_at"] = now
        cols = ", ".join(f"{k} = ?" for k in fields)
        cur = conn.execute(f"UPDATE orders SET {cols} WHERE id = ? AND status = ?",
                           (*fields.values(), order["id"], src))
        if cur.rowcount != 1:
            return False
        self._event(conn, order["id"], src, dst, actor, note)
        logs.info("order_status", order=order["id"], from_status=src, to_status=dst, actor=actor,
                  note=note)
        order.update(fields)
        return True

    def _raise_alert(self, conn, order, note, actor) -> bool:
        """Set the order's alert, once per cause: a provider that repeats itself (callback retries,
        a recheck) does not bring back an alert the operator has already handled."""
        note = note[:300]
        if order.get("alert") or conn.execute("SELECT 1 FROM order_events WHERE order_id = ? AND note = ? LIMIT 1",
                                              (order["id"], note)).fetchone():
            return False
        conn.execute("UPDATE orders SET alert = ?, updated_at = ? WHERE id = ?", (note, int(time.time()), order["id"]))
        self._event(conn, order["id"], order["status"], order["status"], actor, note)
        return True

    def _fresh(self, conn, order_id):
        return row_dict(conn.execute("SELECT * FROM orders WHERE id = ?", (order_id,)).fetchone())

    # Customer side ---------------------------------------------------------------------------

    def contact(self, user_id):
        return row_dict(self.db.one("SELECT email, phone FROM customer_contacts WHERE user_id = ?",
                                    (user_id,))) or {}

    def crypto_allowed(self, country: str) -> bool:
        cc = (country or "").strip().upper()
        if not re.fullmatch(r"[A-Z]{2}", cc) or cc in ("XX", "T1"):
            return self.cfg.crypto_allow_unknown_country
        return cc not in self.cfg.crypto_block_countries

    def create(self, ident, body, country, admit=None) -> dict:
        """`admit` is asked once all checks passed (the open-order and daily limits included),
        just before anything is written or sent: the per-customer creation limit counts orders
        that reach a provider, not refusals."""
        cfg = self.cfg
        if not isinstance(body, dict):
            raise ApiError(400, "BAD_REQUEST", "The request could not be read.")
        if ident.status != 1:
            raise ApiError(403, "ACCOUNT_DISABLED", "This account is disabled. Contact us.")
        if body.get("rate") is not None and strict_int(body.get("rate")) != cfg.rate:
            raise ApiError(409, "RATE_MISMATCH", "Prices have changed. Reload the page and try again.")
        method = body.get("method")
        if method not in ("bank", "crypto"):
            raise ApiError(400, "METHOD_INVALID", "Choose a payment method.")
        amount = strict_int(body.get("amount_idr"))
        if amount is None or amount <= 0:
            raise ApiError(400, "AMOUNT_INVALID", "Enter a whole rupiah amount.")

        contact = {}
        channel = None
        if method == "bank":
            if not cfg.bank_enabled or cfg.provider not in self.providers:
                raise ApiError(400, "METHOD_UNAVAILABLE", "This payment method is not available.")
            provider = self.providers[cfg.provider]
            minimum = cfg.min_idr
        else:
            if not cfg.crypto_enabled or "oxapay" not in self.providers:
                raise ApiError(400, "METHOD_UNAVAILABLE", "This payment method is not available.")
            if not self.crypto_allowed(country):
                raise ApiError(403, "CRYPTO_NOT_ALLOWED", "Crypto payment is not available in your country.")
            if body.get("accept_crypto_notice") is not True:
                raise ApiError(400, "CRYPTO_NOTICE_REQUIRED", "Read and accept the crypto payment notice first.")
            provider = self.providers["oxapay"]
            minimum = cfg.crypto_min()
        if amount < minimum:
            raise ApiError(400, "AMOUNT_TOO_LOW", f"The smallest amount is {rupiah_text(minimum)}.")
        if amount > cfg.max_idr:
            raise ApiError(400, "AMOUNT_TOO_HIGH", f"The largest amount is {rupiah_text(cfg.max_idr)}.")

        if method == "bank":
            stored = self.contact(ident.user_id)
            email = body.get("email")
            if email not in (None, ""):
                if not valid_email(email):
                    raise ApiError(400, "EMAIL_INVALID", "Enter a valid e-mail address.")
            else:
                email = stored.get("email")
            if not email:
                raise ApiError(400, "EMAIL_REQUIRED", "Enter your e-mail address.")
            phone = normalise_phone(body.get("phone"))
            if phone is False:
                raise ApiError(400, "PHONE_INVALID", "Enter a valid phone number, digits only.")
            phone = phone or stored.get("phone")
            contact = {"email": email, "phone": phone}
            if provider.picker:
                channel = body.get("channel")
                if not isinstance(channel, str) or channel.upper() not in cfg.tripay_channels:
                    raise ApiError(400, "CHANNEL_REQUIRED", "Choose how you want to pay.")
                channel = channel.upper()
                try:
                    usable = {c["code"] for c in provider.list_methods(amount)}
                except pb.ProviderError as exc:
                    logs.warning("channel_list_failed", provider=provider.name, error=str(exc))
                    raise ApiError(502, "PROVIDER_UNAVAILABLE",
                                   "Payments cannot be started right now. Nothing was charged. "
                                   "Try again in a few minutes.") from None
                if channel not in usable:
                    raise ApiError(400, "CHANNEL_INVALID", "This way of paying is not available for this amount.")
                if channel in getattr(provider, "phone_channels", ()) and not phone:
                    raise ApiError(400, "PHONE_REQUIRED", "Enter the phone number for this way of paying.")

        now = int(time.time())
        units = units_for(amount, cfg.rate)
        order = None
        with self.db.tx() as conn:
            open_count = conn.execute(
                "SELECT COUNT(*) FROM orders WHERE user_id = ? AND status IN ('created', 'pending') "
                "AND (expires_at IS NULL OR expires_at > ?)", (ident.user_id, now)).fetchone()[0]
            if open_count >= cfg.max_open_orders:
                raise ApiError(409, "TOO_MANY_OPEN_ORDERS",
                               f"You have {open_count} unpaid payments. Pay or cancel one first.")
            spent = _daily_spent(conn, ident.user_id, now)
            if spent + amount > cfg.daily_max_idr:
                left = max(0, cfg.daily_max_idr - spent)
                raise ApiError(400, "DAILY_LIMIT",
                               f"This is over the daily limit of {rupiah_text(cfg.daily_max_idr)}. "
                               f"You can add up to {rupiah_text(left)} in the next 24 hours.")
            # Asked inside the transaction so that no other order of this customer slips in
            # between; the limiter is in memory and answers at once.
            if admit is not None and not admit():
                raise ApiError(429, "RATE_LIMITED", "Too many payments started. Wait a few minutes and try again.")
            if method == "bank" and (body.get("email") not in (None, "") or body.get("phone") not in (None, "")):
                conn.execute(
                    "INSERT INTO customer_contacts(user_id, email, phone, updated_at) VALUES(?, ?, ?, ?) "
                    "ON CONFLICT(user_id) DO UPDATE SET email = excluded.email, "
                    "phone = COALESCE(excluded.phone, customer_contacts.phone), updated_at = excluded.updated_at",
                    (ident.user_id, contact["email"], normalise_phone(body.get("phone")) or None, now))
            for _ in range(10):
                order_id = new_order_id(now)
                try:
                    conn.execute(
                        "INSERT INTO orders(id, user_id, username, provider, provider_mode, method, channel, "
                        "amount_idr, rate, units, status, signature_version, created_at, updated_at, "
                        "expires_at, country, notice_version, notice_accepted_at) "
                        "VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'created', ?, ?, ?, ?, ?, ?, ?)",
                        (order_id, ident.user_id, ident.username, provider.name, cfg.mode_of(provider.name),
                         method, channel, amount, cfg.rate, units,
                         cfg.duitku_signature_version if provider.name == "duitku" else None,
                         now, now, now + cfg.order_ttl_min * 60,
                         (country or "").upper()[:2] or None,
                         cfg.crypto_notice_version if method == "crypto" else None,
                         now if method == "crypto" else None))
                except sqlite3.IntegrityError:
                    continue
                self._event(conn, order_id, None, CREATED, f"customer:{ident.user_id}",
                            f"{rupiah_text(amount)} by {method}" + (f" ({channel})" if channel else ""))
                order = self._fresh(conn, order_id)
                break
            if order is None:
                raise ApiError(503, "TRY_AGAIN", "Something went wrong. Try again.")
        logs.info("order_created", order=order["id"], user_id=ident.user_id, provider=provider.name,
                  amount_idr=amount, units=units, method=method, channel=channel)

        try:
            created = provider.create_payment(order, channel, contact)
        except pb.ProviderError as exc:
            note = f"provider refused or did not answer: {logs.scrub_text(str(exc))[:300]}"
            with self.db.tx() as conn:
                fresh = self._fresh(conn, order["id"])
                self._move(conn, fresh, FAILED, "system", note, last_error=note)
            logs.warning("provider_create_failed", order=order["id"], provider=provider.name,
                         error=str(exc), sent=exc.sent)
            raise ApiError(502, "PROVIDER_UNAVAILABLE",
                           "The payment could not be started. Nothing was charged. Try again in a few minutes.")
        except Exception as exc:  # noqa: BLE001 - an adapter bug must not leave the order `created`
            with self.db.tx() as conn:
                fresh = self._fresh(conn, order["id"])
                self._move(conn, fresh, FAILED, "system", "payment start failed", last_error=type(exc).__name__)
            logs.error("provider_create_crashed", order=order["id"], provider=provider.name,
                       error=type(exc).__name__)
            raise ApiError(502, "PROVIDER_UNAVAILABLE",
                           "The payment could not be started. Nothing was charged. Try again in a few minutes.")

        with self.db.tx() as conn:
            fresh = self._fresh(conn, order["id"])
            self._payload(conn, order["id"], "create", created.raw)
            try:
                moved = self._move(conn, fresh, PENDING, "provider", f"checkout created ({provider.name})",
                                   provider_ref=created.provider_ref, checkout_url=created.checkout_url,
                                   expires_at=int(created.expires_at), provider_status="created")
            except sqlite3.IntegrityError:
                moved = False
                self._move(conn, fresh, NEEDS_REVIEW, "system",
                           "provider returned a reference that another order already has",
                           review_reason="duplicate_reference")
            if not moved and fresh["status"] == CREATED:
                raise ApiError(503, "TRY_AGAIN", "Something went wrong. Try again.")
            order = self._fresh(conn, order["id"])
        return order

    def cancel(self, ident, order_id) -> dict:
        order = self.get(order_id)
        if not order or order["user_id"] != ident.user_id:
            raise ApiError(404, "NOT_FOUND", "Payment not found.")
        with self.db.tx() as conn:
            order = self._fresh(conn, order_id)
            if order["status"] not in (CREATED, PENDING):
                raise ApiError(409, "NOT_CANCELLABLE", "This payment can no longer be cancelled.")
            self._move(conn, order, CANCELLED, f"customer:{ident.user_id}", "cancelled by the customer")
        return self.get(order_id)

    def list_for(self, user_id, page, size):
        total = self.db.one("SELECT COUNT(*) FROM orders WHERE user_id = ?", (user_id,))[0]
        rows = self.db.query("SELECT * FROM orders WHERE user_id = ? ORDER BY created_at DESC, id DESC "
                             "LIMIT ? OFFSET ?", (user_id, size, (page - 1) * size))
        return [dict(r) for r in rows], total

    def open_summary(self, user_id):
        spent = _daily_spent(self.db.conn(), user_id, int(time.time()))
        return {"daily_left_idr": max(0, self.cfg.daily_max_idr - spent)}

    # Provider status --------------------------------------------------------------------------

    def _check_lock(self, order_id):
        with self._check_guard:
            lock = self._check_locks.get(order_id)
            if lock is None:
                if len(self._check_locks) > 2000:
                    self._check_locks = {k: v for k, v in self._check_locks.items() if v.locked()}
                lock = self._check_locks[order_id] = threading.Lock()
            return lock

    def refresh(self, order_id, actor, *, blocking=True) -> str:
        """Ask the provider for the order's status now and apply it. Returns a short result."""
        lock = self._check_lock(order_id)
        if not lock.acquire(blocking=blocking, timeout=20 if blocking else -1):
            return "busy"
        try:
            order = self.get(order_id)
            if not order:
                return "missing"
            provider = self.providers.get(order["provider"])
            if provider is None:
                return "provider_not_configured"
            if not order.get("provider_ref"):
                return "no_reference"
            try:
                status = provider.read_status(order)
            except pb.ProviderError as exc:
                with self.db.tx() as conn:
                    conn.execute("UPDATE orders SET last_check_at = ?, check_count = check_count + 1, "
                                 "last_error = ? WHERE id = ?",
                                 (int(time.time()), f"status read failed: {str(exc)[:200]}", order_id))
                logs.warning("provider_status_failed", order=order_id, provider=order["provider"], error=str(exc))
                return "provider_error"
            return self.apply_status(order_id, status, actor)
        finally:
            lock.release()

    def apply_status(self, order_id, st: pb.Status, actor, extra_received=None) -> str:
        order = self.get(order_id)
        if not order:
            return "missing"
        # The read-back must be about this order and this provider transaction.
        if st.order_id != order["id"] or (order["provider_ref"] and st.provider_ref
                                          and st.provider_ref != order["provider_ref"]):
            logs.error("readback_mismatch", order=order_id, provider=order["provider"],
                       readback_order=st.order_id, readback_ref=st.provider_ref,
                       stored_ref=order["provider_ref"])
            with self.db.tx() as conn:
                conn.execute("UPDATE orders SET last_check_at = ?, last_error = ? WHERE id = ?",
                             (int(time.time()), "provider answer was about another transaction", order_id))
                self._event(conn, order_id, order["status"], order["status"], actor,
                            "ignored: provider answer was about another transaction")
            return "mismatch"
        received = dict(st.received or {})
        if extra_received:
            for k, v in extra_received.items():
                received.setdefault(k, v)
        now = int(time.time())
        result = "unchanged"
        with self.db.tx() as conn:
            order = self._fresh(conn, order_id)
            conn.execute("UPDATE orders SET last_check_at = ?, check_count = check_count + 1, "
                         "provider_status = ? WHERE id = ?", (now, st.raw_status[:40], order_id))
            # The poller reads open orders for up to a day; keep only answers that say something new.
            if st.state != pb.PENDING or st.raw_status != (order.get("provider_status") or ""):
                self._payload(conn, order_id, f"status:{actor}", {"state": st.state, **st.raw})
            status = order["status"]
            if status == CLOSED and st.state in (pb.PAID, pb.UNDERPAID, pb.MANUAL):
                # An operator closed this order; the decision stands. Money that arrives anyway
                # is the operator's to settle, so say so loudly and change nothing else.
                note = f"{CLOSED_PAID_ALERT} (provider status {st.raw_status or st.state})"
                if self._raise_alert(conn, order, note, actor):
                    if received:
                        conn.execute("UPDATE orders SET received = ? WHERE id = ?", (json.dumps(received), order_id))
                    logs.error("closed_order_paid", order=order_id, provider=order["provider"])
                result = "closed_alert"
            elif st.state == pb.PAID:
                if status in PAYABLE:
                    result = self._apply_paid(conn, order, st, received, actor)
            elif st.state == pb.UNDERPAID:
                if status in PAYABLE:
                    note = "partial payment received: " + _received_note(received)
                    if (order["expires_at"] or 0) > now and status in (CREATED, PENDING):
                        conn.execute("UPDATE orders SET received = ? WHERE id = ?",
                                     (json.dumps(received), order_id))
                        result = "underpaid_waiting"
                    else:
                        self._move(conn, order, NEEDS_REVIEW, actor, note, review_reason="underpaid",
                                   received=json.dumps(received))
                        result = "needs_review"
            elif st.state == pb.MANUAL:
                if status in PAYABLE:
                    self._move(conn, order, NEEDS_REVIEW, actor,
                               "accepted by hand in the provider dashboard: " + _received_note(received),
                               review_reason="manual_accept", received=json.dumps(received))
                    result = "needs_review"
            elif st.state == pb.EXPIRED:
                if status in (CREATED, PENDING):
                    self._move(conn, order, EXPIRED, actor, f"provider reports {st.raw_status or st.state}")
                    result = "expired"
            elif st.state == pb.FAILED:
                # The provider says the payment itself did not go through (not that time ran out).
                if status in (CREATED, PENDING):
                    self._move(conn, order, FAILED, actor, f"provider reports {st.raw_status or st.state}",
                               last_error=f"payment failed at the provider ({(st.raw_status or st.state)[:40]})")
                    result = "failed"
            elif st.state == pb.REFUNDED:
                note = f"provider reports {st.raw_status or 'refund'}; check the payment and reverse the credit if needed"
                self._raise_alert(conn, order, note, actor)
                result = "refund_alert"
        if result == "paid":
            self.wake()
        return result

    def _apply_paid(self, conn, order, st, received, actor) -> str:
        problems = []
        if not st.currency_ok:
            problems.append("currency is not IDR")
        if st.amount is None or st.amount != order["amount_idr"]:
            problems.append(f"amount {st.amount} does not equal {order['amount_idr']}")
        # When the only problem is the crypto value ratio, the stored reason says which way
        # it is off; a currency or rupiah-amount problem stays `amount_mismatch`.
        reason = "amount_mismatch" if problems else None
        ratio = to_decimal(received.get("value_ratio")) if order["method"] == "crypto" else None
        if ratio is not None and abs(ratio - 1) > CRYPTO_TOLERANCE:
            kind = "overpaid" if ratio > 1 else "underpaid"
            problems.append(f"{kind}: received {ratio} of the invoice value")
            reason = reason or kind
        fields = {"received": json.dumps(received)} if received else {}
        if order["provider_ref"] is None and st.provider_ref:
            fields["provider_ref"] = st.provider_ref
        if problems:
            note = "paid but not credited: " + "; ".join(problems)
            self._move(conn, order, NEEDS_REVIEW, actor, note, review_reason=reason, **fields)
            logs.error("paid_amount_mismatch", order=order["id"], problems=problems)
            return "needs_review"
        try:
            self._move(conn, order, PAID, actor, f"payment confirmed by {order['provider']} ({st.raw_status})",
                       paid_at=int(time.time()), next_credit_at=int(time.time()), **fields)
        except sqlite3.IntegrityError:
            fields.pop("provider_ref", None)
            self._move(conn, order, NEEDS_REVIEW, actor,
                       "paid, but the provider reference belongs to another order", review_reason="duplicate_reference",
                       **fields)
            return "needs_review"
        return "paid"

    # Webhooks ---------------------------------------------------------------------------------

    def handle_webhook(self, provider_name, raw_body, headers):
        """Returns (http_status, content_type, body) for the provider."""
        provider = self.providers.get(provider_name)
        if provider is None:
            return 404, "application/json", b'{"success":false,"message":"Not found."}'

        def version_for(order_id):
            row = self.db.one("SELECT signature_version FROM orders WHERE id = ? AND provider = ?",
                              (order_id, provider_name))
            return row[0] if row and row[0] else None

        try:
            cb = provider.verify_callback(raw_body, headers, version_for)
        except pb.SignatureError as exc:
            logs.warning("webhook_rejected", provider=provider_name, reason=str(exc), size=len(raw_body))
            return provider.nack_signature()
        if cb.ignore:
            logs.info("webhook_ignored", provider=provider_name, order=cb.order_id)
            return provider.nack_ignore()
        order = self.get(cb.order_id) if ID_RE.match(cb.order_id or "") else None
        if (not order or order["provider"] != provider_name
                or (order["provider_ref"] and cb.provider_ref != order["provider_ref"])):
            logs.error("webhook_unknown_order", provider=provider_name, order=cb.order_id, ref=cb.provider_ref)
            return provider.nack_ignore()
        with self.db.tx() as conn:
            self._payload(conn, order["id"], "callback", {"status": cb.status, **cb.raw})
        logs.info("webhook_received", provider=provider_name, order=order["id"], status=cb.status)
        if self.cfg.skip_readback:
            status = provider.callback_from_body(cb, order)
            self.apply_status(order["id"], status, f"callback:{provider_name}", extra_received=cb.received)
            return provider.ack()
        if not order["provider_ref"]:
            # Created order whose create answer was lost: adopt the reference only through read-back.
            order = dict(order, provider_ref=cb.provider_ref)
        lock = self._check_lock(order["id"])
        if not lock.acquire(timeout=20):
            return provider.nack_retry()
        try:
            try:
                status = provider.read_status(order)
            except pb.ProviderError as exc:
                logs.warning("webhook_readback_failed", provider=provider_name, order=order["id"], error=str(exc))
                return provider.nack_retry()
            result = self.apply_status(order["id"], status, f"callback:{provider_name}", extra_received=cb.received)
        finally:
            lock.release()
        logs.info("webhook_applied", provider=provider_name, order=order["id"], result=result)
        return provider.ack()

    # Crediting ---------------------------------------------------------------------------------

    def next_due(self):
        row = self.db.one("SELECT id FROM orders WHERE status = 'paid' AND (next_credit_at IS NULL OR "
                          "next_credit_at <= ?) ORDER BY paid_at, id LIMIT 1", (int(time.time()),))
        return row[0] if row else None

    def credit(self, order_id, stop=None) -> str:
        """The one gateway credit call for an order. Only the credit worker calls this."""
        with self.money_lock:
            t = int(time.time())
            with self.db.tx() as conn:
                order = self._fresh(conn, order_id)
                if not order or order["status"] != PAID:
                    return "not_paid"
                self._move(conn, order, CREDITING, "worker", f"crediting {order['units']} units",
                           credit_started_at=t, credit_attempts=order["credit_attempts"] + 1, review_checks=0)
            result = self.gateway.adjust_quota(order["user_id"], "add", order["units"])
            if result.outcome == "ok":
                with self.db.tx() as conn:
                    fresh = self._fresh(conn, order_id)
                    self._move(conn, fresh, CREDITED, "worker", "credit added",
                               credited_at=int(time.time()), credit_response=result.detail[:500],
                               last_error=None, review_reason=None)
                self._signal()
                logs.info("credit_ok", order=order_id, user_id=order["user_id"], units=order["units"])
                return "credited"
            if result.outcome == "refused":
                with self.db.tx() as conn:
                    fresh = self._fresh(conn, order_id)
                    if result.gone:
                        self._move(conn, fresh, NEEDS_REVIEW, "worker",
                                   "the customer account no longer exists; refund by hand",
                                   last_error=result.detail[:500], review_reason="user_missing")
                    else:
                        attempts = fresh["credit_attempts"]
                        delay = BACKOFF[min(attempts - 1, len(BACKOFF) - 1)]
                        self._move(conn, fresh, PAID, "worker", f"gateway refused, retry in {delay}s",
                                   last_error=result.detail[:500], next_credit_at=int(time.time()) + delay)
                logs.warning("credit_refused", order=order_id, detail=result.detail)
                self._signal()
                return "refused"
            with self.db.tx() as conn:
                conn.execute("UPDATE orders SET last_error = ?, next_credit_at = ? WHERE id = ?",
                             (f"outcome unknown: {result.detail[:400]}",
                              int(time.time() + UNKNOWN_SETTLE_WAIT), order_id))
                self._event(conn, order_id, CREDITING, CREDITING, "worker",
                            "no clear answer from the gateway; checking its log")
            logs.error("credit_unknown", order=order_id, detail=result.detail)
            if stop is not None:
                stop.wait(UNKNOWN_SETTLE_WAIT)
            else:
                time.sleep(UNKNOWN_SETTLE_WAIT)
            return self._settle_locked(order_id, "worker")

    def settle_unknown(self, order_id, actor) -> str:
        with self.money_lock:
            return self._settle_locked(order_id, actor)

    def next_settle(self):
        """A `crediting` order whose credit got no clear answer and whose next log read is due."""
        row = self.db.one("SELECT id FROM orders WHERE status = 'crediting' AND review_checks > 0 "
                          "AND next_credit_at <= ? ORDER BY next_credit_at, id LIMIT 1", (int(time.time()),))
        return row[0] if row else None

    def _settle_locked(self, order_id, actor) -> str:
        """Decide an unknown credit outcome from the gateway log. Never calls the credit again."""
        order = self.get(order_id)
        if not order or order["status"] not in (CREDITING, NEEDS_REVIEW):
            return "not_applicable"
        if order["status"] == NEEDS_REVIEW and order["review_reason"] != "credit_unknown":
            return "not_applicable"
        since = int(order["credit_started_at"] or order["paid_at"] or order["created_at"]) - 5
        try:
            rows = self.gateway.find_quota_log(order["username"], order["user_id"], order["units"], since)
        except GatewayDown as exc:
            logs.warning("log_lookup_failed", order=order_id, error=str(exc))
            with self.db.tx() as conn:
                conn.execute("UPDATE orders SET last_error = ?, next_credit_at = ? WHERE id = ?",
                             (f"outcome unknown; log lookup failed: {str(exc)[:300]}",
                              int(time.time()) + SETTLE_RETRY_AFTER[0], order_id))
            return "lookup_failed"
        with self.db.tx() as conn:
            order = self._fresh(conn, order_id)
            if order["status"] not in (CREDITING, NEEDS_REVIEW):
                return "not_applicable"
            claimed = {r[0] for r in conn.execute(
                "SELECT credit_log_id FROM orders WHERE credit_log_id IS NOT NULL").fetchall()}
            candidates = sorted((r for r in rows if r[0] not in claimed), key=lambda r: r[0])
            # Credits of the same size for the same customer that we know succeeded but whose log
            # row we never recorded may own some of these rows; only a surplus is ours.
            others = conn.execute(
                "SELECT COUNT(*) FROM orders WHERE id != ? AND user_id = ? AND units = ? "
                "AND status IN ('credited', 'reversed') AND credit_log_id IS NULL AND credited_at >= ?",
                (order_id, order["user_id"], order["units"], since)).fetchone()[0]
            if len(candidates) > others:
                log_id = candidates[-1][0]
                self._move(conn, order, CREDITED, actor, f"credit found in the gateway log (row {log_id})",
                           credited_at=int(time.time()), credit_log_id=log_id, review_reason=None,
                           last_error=None)
                result = "credited"
            elif order["status"] == CREDITING and order["review_checks"] < len(SETTLE_RETRY_AFTER):
                # Not there yet. A gateway that was paused or overloaded can still write the
                # credit it queued, so look again later; never send the credit a second time.
                delay = SETTLE_RETRY_AFTER[order["review_checks"]]
                conn.execute("UPDATE orders SET review_checks = review_checks + 1, next_credit_at = ?, "
                             "updated_at = ? WHERE id = ?", (int(time.time()) + delay, int(time.time()), order_id))
                self._event(conn, order_id, CREDITING, CREDITING, actor,
                            f"no credit in the gateway's log yet; looking again in {delay} s")
                result = "waiting"
            elif order["status"] == CREDITING:
                self._move(conn, order, NEEDS_REVIEW, actor,
                           "the gateway did not answer and no credit was found in its log; check before crediting",
                           review_reason="credit_unknown", review_checks=0)
                result = "needs_review"
            else:
                conn.execute("UPDATE orders SET review_checks = review_checks + 1, updated_at = ? WHERE id = ?",
                             (int(time.time()), order_id))
                result = "not_found"
        self._signal()
        logs.info("credit_settled", order=order_id, result=result)
        return result

    def _signal(self):
        with self._credited_signal:
            self._credited_signal.notify_all()

    def wait_settled(self, order_id, timeout):
        deadline = time.monotonic() + timeout
        with self._credited_signal:
            while True:
                order = self.get(order_id)
                if not order or order["status"] not in (PAID, CREDITING):
                    return order
                left = deadline - time.monotonic()
                if left <= 0:
                    return order
                self._credited_signal.wait(min(left, 1.0))

    # Operator actions ------------------------------------------------------------------------------

    def resolve(self, order_id, action, note, operator) -> dict:
        if action not in ("credit", "mark_credited", "cancel"):
            raise ApiError(400, "ACTION_INVALID", "Action must be credit, mark_credited or cancel.")
        if not isinstance(note, str) or not note.strip():
            raise ApiError(400, "NOTE_REQUIRED", "Write a note that says why.")
        note = note.strip()[:500]
        actor = f"operator:{operator}"
        if action == "credit":
            current = self.get(order_id)
            if current and current["status"] == NEEDS_REVIEW and current["review_reason"] == "credit_unknown":
                # The earlier credit call got no answer. A gateway that was slow (or paused) can
                # apply it after our first look at its log, so look again before crediting:
                # an operator's "credit" must never become the second credit.
                result = self.settle_unknown(order_id, actor)
                if result == "credited":
                    return self.get(order_id)
                if result == "lookup_failed":
                    raise ApiError(503, "GATEWAY_UNAVAILABLE",
                                   "The gateway's log cannot be read now, so it is not known whether this credit "
                                   "was already added. Try again in a minute.")
        with self.db.tx() as conn:
            order = self._fresh(conn, order_id)
            if not order:
                raise ApiError(404, "NOT_FOUND", "Order not found.")
            if order["status"] not in (NEEDS_REVIEW, PAID, EXPIRED, CLOSED) or (
                    order["status"] == CLOSED and action == "cancel"):
                raise ApiError(409, "NOT_RESOLVABLE",
                               "Only orders that need review, are paid or have expired can be resolved.")
            now = int(time.time())
            # Reopening a closed order is the operator's answer to its alert, if it had one.
            reopen = {"alert": None} if order["status"] == CLOSED else {}
            if action == "credit":
                if order["status"] == PAID:
                    conn.execute("UPDATE orders SET next_credit_at = ?, updated_at = ? WHERE id = ?",
                                 (now, now, order_id))
                    self._event(conn, order_id, PAID, PAID, actor, "credit now: " + note)
                else:
                    self._move(conn, order, PAID, actor, "credit approved: " + note,
                               paid_at=order["paid_at"] or now, next_credit_at=now, review_reason=None, **reopen)
            elif action == "mark_credited":
                self._move(conn, order, CREDITED, actor, "credited by hand: " + note,
                           credited_at=now, review_reason=None, **reopen)
            else:
                # Final: `closed` is not payable and not polled, so nothing credits it later.
                self._move(conn, order, CLOSED, actor, "closed without credit: " + note, review_reason=None)
        if action == "credit":
            self.wake()
            self.wait_settled(order_id, 20)
        return self.get(order_id)

    def reverse(self, order_id, units, balance, note, operator) -> dict:
        units = strict_int(units)
        balance = strict_int(balance)
        if units is None or units <= 0:
            raise ApiError(400, "UNITS_INVALID", "Enter the credit to take back, in units.")
        if balance is None:
            raise ApiError(400, "BALANCE_REQUIRED", "Send the customer's current balance in units.")
        if not isinstance(note, str) or not note.strip():
            raise ApiError(400, "NOTE_REQUIRED", "Write a note that says why.")
        note = note.strip()[:500]
        actor = f"operator:{operator}"
        with self.money_lock:
            order = self.get(order_id)
            if not order:
                raise ApiError(404, "NOT_FOUND", "Order not found.")
            already = order["reversed_units"] or 0
            if order["status"] not in (CREDITED, REVERSED):
                raise ApiError(409, "NOT_REVERSIBLE", "Only credited orders can be reversed.")
            if already >= order["units"]:
                raise ApiError(409, "NOT_REVERSIBLE", "All of this order's credit was already taken back.")
            if units > order["units"] - already:
                raise ApiError(400, "UNITS_TOO_HIGH",
                               "That is more than this order added." if not already else
                               "That is more than is left of this order's credit.")
            # The gateway does not stop at zero; the caller's fresh balance is the floor.
            amount = min(units, balance)
            if amount <= 0:
                raise ApiError(409, "NOTHING_TO_REVERSE", "The customer's balance is empty. Nothing was taken back.")
            t = int(time.time())
            result = self.gateway.adjust_quota(order["user_id"], "subtract", amount)
            outcome = result.outcome
            if outcome == "unknown":
                time.sleep(UNKNOWN_SETTLE_WAIT)
                try:
                    rows = self.gateway.find_quota_log(order["username"], order["user_id"], amount, t - 5,
                                                       action="user.quota_subtract")
                    outcome = "ok" if rows else "unknown"
                except GatewayDown:
                    outcome = "unknown"
            with self.db.tx() as conn:
                fresh = self._fresh(conn, order_id)
                status = fresh["status"]
                if outcome == "ok":
                    total = (fresh["reversed_units"] or 0) + amount
                    left = fresh["units"] - total
                    text = f"took back {amount} units" + (f" ({left} of the order's units remain)" if left > 0 else "")
                    fields = {"reversed_units": total, "reversed_at": int(time.time())}
                    if (fresh["alert"] or "").startswith(REFUND_ALERT_PREFIX):
                        fields["alert"] = None  # the refund the provider reported is now handled
                    if status == CREDITED:
                        self._move(conn, fresh, REVERSED, actor, f"{text}: {note}", **fields)
                    else:
                        # A further take-back of an order already (partly) reversed.
                        fields["updated_at"] = int(time.time())
                        cols = ", ".join(f"{k} = ?" for k in fields)
                        conn.execute(f"UPDATE orders SET {cols} WHERE id = ?", (*fields.values(), order_id))
                        self._event(conn, order_id, status, status, actor, f"{text}: {note}")
                elif outcome == "refused":
                    self._event(conn, order_id, status, status, actor,
                                f"reversal refused by the gateway: {result.detail[:200]}")
                else:
                    conn.execute("UPDATE orders SET alert = ? WHERE id = ?",
                                 ("reversal outcome unknown; check the customer's balance and log", order_id))
                    self._event(conn, order_id, status, status, actor,
                                f"reversal of {amount} units sent, outcome unknown: {note}")
            logs.info("reversal", order=order_id, units=amount, outcome=outcome)
            if outcome == "refused":
                raise ApiError(502, "GATEWAY_REFUSED", "The gateway refused the change. Nothing was taken back.")
            if outcome == "unknown":
                raise ApiError(502, "REVERSAL_UNKNOWN",
                               "No clear answer from the gateway. Check the customer's balance before trying again.")
        return self.get(order_id)

    def clear_alert(self, order_id, note, operator) -> dict:
        """The operator has handled what the alert said. Recorded in the trail, status unchanged."""
        if not isinstance(note, str) or not note.strip():
            raise ApiError(400, "NOTE_REQUIRED", "Write a note that says why.")
        note = note.strip()[:500]
        with self.db.tx() as conn:
            order = self._fresh(conn, order_id)
            if not order:
                raise ApiError(404, "NOT_FOUND", "Order not found.")
            if not order["alert"]:
                raise ApiError(409, "NO_ALERT", "This order has no alert.")
            conn.execute("UPDATE orders SET alert = NULL, updated_at = ? WHERE id = ?", (int(time.time()), order_id))
            self._event(conn, order_id, order["status"], order["status"], f"operator:{operator}",
                        f"alert cleared ({order['alert'][:200]}): {note}")
        return self.get(order_id)

    # Poller helpers -------------------------------------------------------------------------------

    def due_checks(self, limit=50):
        now = int(time.time())
        rows = self.db.query(
            "SELECT id, status, created_at, expires_at, last_check_at, provider_ref FROM orders "
            "WHERE provider_ref IS NOT NULL AND ("
            " (status IN ('created', 'pending') AND created_at < ?)"
            " OR (status IN ('expired', 'cancelled', 'failed') AND COALESCE(expires_at, created_at) > ?)"
            ") ORDER BY COALESCE(last_check_at, 0) LIMIT 500", (now - 120, now - 86400))
        due = []
        for r in rows:
            last = r["last_check_at"] or 0
            age = now - r["created_at"]
            expires = r["expires_at"] or r["created_at"]
            if r["status"] in (CREATED, PENDING):
                if age < 15 * 60:
                    interval = 60
                elif now < expires + 1800:
                    interval = 300
                else:
                    interval = 3600
            else:
                interval = 3600
            if now - last >= interval:
                due.append(r["id"])
            if len(due) >= limit:
                break
        return due

    def expire_overdue(self, grace=300) -> list:
        """Pending orders past their deadline: one last provider read, then expire."""
        now = int(time.time())
        rows = self.db.query("SELECT id FROM orders WHERE status IN ('created', 'pending') AND expires_at < ? "
                             "LIMIT 200", (now - grace,))
        done = []
        for r in rows:
            self.refresh(r["id"], "poller", blocking=False)
            with self.db.tx() as conn:
                order = self._fresh(conn, r["id"])
                if order["status"] in (CREATED, PENDING):
                    self._move(conn, order, EXPIRED, "poller", "not paid in time")
                    done.append(order["id"])
        # A `created` order the provider never confirmed (crash between our insert and its
        # answer): the customer never got a checkout link, so it cannot be paid.
        stuck = self.db.query("SELECT id FROM orders WHERE status = 'created' AND created_at < ?", (now - 600,))
        for r in stuck:
            with self.db.tx() as conn:
                order = self._fresh(conn, r["id"])
                if order["status"] == CREATED and not order["provider_ref"]:
                    self._move(conn, order, FAILED, "poller", "payment was never started at the provider")
                    done.append(order["id"])
        return done

    def stuck_crediting(self, older_than=60):
        """`crediting` orders nobody is looking after: left by a crash, or whose first log read
        failed. Those already waiting for their next log read (review_checks > 0) belong to the
        credit worker (next_settle)."""
        return [r[0] for r in self.db.query(
            "SELECT id FROM orders WHERE status = 'crediting' AND credit_started_at < ? AND review_checks = 0",
            (int(time.time()) - older_than,))]

    def review_rechecks(self):
        now = int(time.time())
        out = []
        for r in self.db.query("SELECT id, updated_at, review_checks FROM orders WHERE status = 'needs_review' "
                               "AND review_reason = 'credit_unknown' AND review_checks < ?",
                               (len(REVIEW_RECHECK_AFTER),)):
            if now - r["updated_at"] >= REVIEW_RECHECK_AFTER[r["review_checks"]]:
                out.append(r["id"])
        return out


def _daily_spent(conn, user_id, now) -> int:
    """Rupiah of this customer's orders in the last 24 hours that count toward the daily maximum:
    every order that is or may become credit, and cancelled, expired or failed orders while
    their provider checkout can still be paid (a late payment of those is credited)."""
    counted = ",".join("?" * len(COUNTED))
    live = ",".join("?" * len(COUNTED_WHILE_LIVE))
    return conn.execute(
        f"SELECT COALESCE(SUM(amount_idr), 0) FROM orders WHERE user_id = ? AND created_at > ? AND "
        f"(status IN ({counted}) OR (status IN ({live}) AND provider_ref IS NOT NULL "
        f"AND COALESCE(expires_at, created_at) > ?))",
        (user_id, now - 86400, *COUNTED, *COUNTED_WHILE_LIVE, now - LIVE_GRACE)).fetchone()[0]


def _received_note(received) -> str:
    if not received:
        return "no details"
    parts = []
    if received.get("stable_total") not in (None, "0"):
        parts.append(f"{received['stable_total']} in stablecoins")
    if received.get("value_ratio"):
        parts.append(f"{received['value_ratio']} of the invoice value")
    return ", ".join(parts) or "no details"


# Serialisation -------------------------------------------------------------------------------------

CUSTOMER_FIELDS = ("id", "status", "amount_idr", "units", "method", "provider", "channel", "provider_ref",
                   "created_at", "updated_at", "expires_at", "paid_at", "credited_at", "reversed_units",
                   "reversed_at")


def for_customer(order) -> dict:
    out = {k: order.get(k) for k in CUSTOMER_FIELDS}
    out["checkout_url"] = order.get("checkout_url") if order.get("status") in (CREATED, PENDING) else None
    # `failed` covers two different things: the payment page could not be made ("start"), or
    # the provider reported that the payment itself did not go through ("payment").
    if order.get("status") == FAILED:
        out["failure"] = "payment" if order.get("provider_ref") else "start"
    else:
        out["failure"] = None
    # A take-back can be part of the order: the rupiah share of the credit taken back.
    if order.get("reversed_units") and order.get("units"):
        out["reversed_idr"] = min(order["amount_idr"],
                                  (order["amount_idr"] * order["reversed_units"] + order["units"] // 2) // order["units"])
    else:
        out["reversed_idr"] = None
    return out


def for_operator(order) -> dict:
    out = dict(order)
    for key in ("received", "credit_response"):
        if out.get(key):
            try:
                out[key] = json.loads(out[key])
            except ValueError:
                pass
    out["amount_text"] = rupiah_text(order["amount_idr"])
    return out
