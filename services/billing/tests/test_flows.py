"""End-to-end flows: the real service, the fake gateway and the mock providers, all on loopback."""

import json
import time
import urllib.request
import unittest

from billing import orders
from billing.money import units_for
from tests.harness import Stack


class TripayFlow(Stack):
    def test_config_signed_out(self):
        status, body = self.call("GET", "/api/pay/config", token=None, headers={"CF-IPCountry": "ID"})
        self.assertEqual(status, 200)
        data = body["data"]
        self.assertTrue(data["enabled"])
        self.assertEqual(data["rate"], 16300)
        self.assertEqual(data["packs"], [50000, 100000, 250000, 500000])
        bank, crypto = data["methods"]
        self.assertEqual((bank["id"], bank["provider"], bank["picker"]), ("bank", "tripay", True))
        self.assertEqual((crypto["id"], crypto["provider"], crypto["allowed"]), ("crypto", "oxapay", False))
        self.assertEqual(crypto["min_idr"], 50000)
        self.assertTrue(data["needs_email"])
        status, body = self.call("GET", "/api/pay/config", token=None, headers={"CF-IPCountry": "SG"})
        self.assertTrue(body["data"]["methods"][1]["allowed"])

    def test_channels(self):
        status, body = self.call("GET", "/api/pay/channels?amount_idr=20000")
        self.assertEqual(status, 200)
        codes = [c["code"] for c in body["data"]]
        self.assertIn("QRIS", codes)
        self.assertNotIn("BRIVA", [c["code"] for c in body["data"] if c["min_idr"] > 20000])
        self.assertNotIn("ALFAMART", codes)  # not in TRIPAY_CHANNELS
        self.assertEqual(self.call("GET", "/api/pay/channels?amount_idr=x")[0], 400)
        self.assertEqual(self.call("GET", "/api/pay/channels?amount_idr=20000", token="bad")[0], 401)
        phone = {c["code"]: c["needs_phone"] for c in body["data"]}
        self.assertTrue(phone.get("OVO"))
        self.assertFalse(phone["QRIS"])

    def test_phone_channel_needs_a_phone(self):
        status, body = self.create(50000, channel="OVO")
        self.assertEqual((status, body["code"]), (400, "PHONE_REQUIRED"))
        status, body = self.create(50000, channel="OVO", phone="081234567890")
        self.assertEqual((status, body["data"]["status"]), (200, "pending"))

    def test_pay_once_with_duplicate_callbacks(self):
        status, body = self.create(100000)
        self.assertEqual(status, 200, body)
        order = body["data"]
        self.assertEqual(order["status"], "pending")
        self.assertTrue(order["checkout_url"].startswith("https://tripay.co.id/checkout/"))
        self.assertEqual(order["units"], units_for(100000, 16300))
        self.assertRegex(order["id"], orders.ID_RE)
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "times": 2})
        self.assertEqual([c["body"] for c in result["callbacks"]], ['{"success":true}'] * 2)
        self.wait_status(order["id"], ("credited",))
        self.mock_ctl(f"/_mock/orders/{order['id']}/fire", {"times": 2})  # replays after the credit
        time.sleep(0.3)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "credited")
        self.assertEqual(self.gw.balance(self.buyer_id), units_for(100000, 16300))
        self.assertEqual(self.gw.manage_calls, 1)
        self.assertEqual(self.events(order["id"]), [(None, "created"), ("created", "pending"), ("pending", "paid"),
                                                    ("paid", "crediting"), ("crediting", "credited")])
        status, body = self.call("GET", f"/api/pay/orders/{order['id']}")
        self.assertEqual(body["data"]["status"], "credited")
        self.assertIsNone(body["data"]["checkout_url"])
        # The contact is remembered: no e-mail needed next time.
        status, body = self.call("GET", "/api/pay/config")
        self.assertFalse(body["data"]["needs_email"])
        self.assertEqual(body["data"]["email_hint"], "b***@example.com")
        status, body = self.call("POST", "/api/pay/orders", {"amount_idr": 50000, "method": "bank", "channel": "QRIS"})
        self.assertEqual(status, 200, body)

    def test_forged_callback_does_nothing(self):
        order = self.create()[1]["data"]
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/forge")
        self.assertEqual(result["callbacks"][0]["status"], 200)
        self.assertIn('"success":false', result["callbacks"][0]["body"])
        raw = b'{"merchant_ref":"%s","reference":"%s","status":"PAID"}' % (order["id"].encode(),
                                                                           order["provider_ref"].encode())
        status, body = self.call("POST", "/api/pay/webhook/tripay", raw=raw, token=None,
                                 headers={"X-Callback-Signature": "0" * 64, "X-Callback-Event": "payment_status"})
        self.assertEqual((status, body), (200, {"success": False, "message": "Invalid signature"}))
        time.sleep(0.2)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "pending")
        self.assertEqual(self.gw.manage_calls, 0)

    def test_signed_callback_but_provider_says_unpaid(self):
        # A replayed or tester callback says PAID; the authenticated read-back says UNPAID.
        order = self.create()[1]["data"]
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "readback_status": "UNPAID"})
        self.assertEqual(result["callbacks"][0]["body"], '{"success":true}')
        time.sleep(0.3)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "pending")
        self.assertEqual(self.gw.manage_calls, 0)

    def test_readback_amount_mismatch_goes_to_review(self):
        order = self.create(100000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "readback_amount": 10000})
        got = self.wait_status(order["id"], ("needs_review",))
        self.assertEqual(got["status"], "needs_review")
        self.assertEqual(got["review_reason"], "amount_mismatch")
        self.assertEqual(self.gw.manage_calls, 0)

    def test_readback_for_another_order_is_ignored(self):
        order = self.create(100000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set",
                      {"status": "paid", "readback_order_id": "TU-20260101-AAAAAA"})
        time.sleep(0.3)
        got = self.app.orders.get(order["id"])
        self.assertEqual(got["status"], "pending")
        self.assertIn("another transaction", got["last_error"])
        self.assertEqual(self.gw.manage_calls, 0)

    def test_expired_callback_then_late_payment_is_credited(self):
        order = self.create()[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "expired"})
        self.assertEqual(self.wait_status(order["id"], ("expired",))["status"], "expired")
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")

    def test_cancelled_order_paid_late_is_credited(self):
        order = self.create()[1]["data"]
        status, body = self.call("POST", f"/api/pay/orders/{order['id']}/cancel")
        self.assertEqual(body["data"]["status"], "cancelled")
        self.assertEqual(self.call("POST", f"/api/pay/orders/{order['id']}/cancel")[0], 409)
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")

    def test_refund_after_credit_raises_alert_only(self):
        order = self.create()[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.wait_status(order["id"], ("credited",))
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "refunded"})
        time.sleep(0.3)
        got = self.app.orders.get(order["id"])
        self.assertEqual(got["status"], "credited")
        self.assertIn("refund", got["alert"].lower())
        # Taking the credit back handles the refund: the alert goes, and the provider repeating
        # itself does not bring it back.
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": 1000, "current_balance_units": got["units"], "note": "refunded by Tripay"})
        self.assertEqual((status, body["data"]["alert"]), (200, None))
        self.mock_ctl(f"/_mock/orders/{order['id']}/fire")
        self.assertEqual(self.op("POST", f"/api/billing/orders/{order['id']}/recheck")[1]["data"]["result"],
                         "refund_alert")
        self.assertIsNone(self.app.orders.get(order["id"])["alert"])

    def test_payment_failed_at_the_provider_is_not_called_expired(self):
        order = self.create()[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "failed"})
        got = self.wait_status(order["id"], ("failed",))
        self.assertEqual(got["status"], "failed")
        data = self.call("GET", f"/api/pay/orders/{order['id']}")[1]["data"]
        self.assertEqual((data["status"], data["failure"]), ("failed", "payment"))
        # Still payable: a late, verified payment is credited.
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")

    def test_orders_are_private(self):
        order = self.create()[1]["data"]
        self.assertEqual(self.call("GET", f"/api/pay/orders/{order['id']}", token="tok-buyer-b")[0], 404)
        self.assertEqual(self.call("POST", f"/api/pay/orders/{order['id']}/cancel", token="tok-buyer-b")[0], 404)
        status, body = self.call("GET", "/api/pay/orders", token="tok-buyer-b")
        self.assertEqual(body["data"]["total"], 0)
        status, body = self.call("GET", "/api/pay/orders")
        self.assertEqual(body["data"]["total"], 1)
        self.assertEqual(self.call("GET", f"/api/pay/orders/{order['id']}", token=None)[0], 401)
        status, body = self.call("GET", "/api/pay/orders", token="nonsense")
        self.assertEqual((status, body["code"]), (401, "AUTH_UNAUTHORIZED"))
        self.assertNotIn("error", body)

    def test_status_read_polls_the_provider(self):
        order = self.create()[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "fire": False})
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET last_check_at = 0 WHERE id = ?", (order["id"],))
        status, body = self.call("GET", f"/api/pay/orders/{order['id']}")
        self.assertIn(body["data"]["status"], ("paid", "crediting", "credited"))
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")

    def test_poller_finds_payment_without_callback(self):
        order = self.create()[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "fire": False})
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET created_at = created_at - 300, last_check_at = NULL WHERE id = ?",
                         (order["id"],))
        self.app.poller.cycle()
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")

    def test_poller_expires_overdue_orders(self):
        order = self.create()[1]["data"]
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET expires_at = ? WHERE id = ?", (int(time.time()) - 600, order["id"]))
        self.app.poller.cycle()
        self.assertEqual(self.app.orders.get(order["id"])["status"], "expired")

    def test_provider_create_failure(self):
        self.mock_ctl("/_mock/fail", {"provider": "tripay", "op": "create", "mode": "error"})
        status, body = self.create()
        self.assertEqual((status, body["code"]), (502, "PROVIDER_UNAVAILABLE"))
        rows = self.app.db.query("SELECT status FROM orders")
        self.assertEqual([r[0] for r in rows], ["failed"])

    def test_readback_failure_asks_provider_to_retry(self):
        order = self.create()[1]["data"]
        self.mock_ctl("/_mock/fail", {"provider": "tripay", "op": "status", "mode": "error"})
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.assertIn('"success":false', result["callbacks"][0]["body"])
        self.assertEqual(self.app.orders.get(order["id"])["status"], "pending")
        self.mock_ctl("/_mock/fail", {"provider": "tripay", "op": "status", "mode": "off"})
        self.mock_ctl(f"/_mock/orders/{order['id']}/fire")
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")


class Limits(Stack):
    def test_amount_rules(self):
        cases = [({"amount_idr": 19999}, "AMOUNT_TOO_LOW"), ({"amount_idr": 5000001}, "AMOUNT_TOO_HIGH"),
                 ({"amount_idr": 20000.5}, "AMOUNT_INVALID"), ({"amount_idr": "50000"}, "AMOUNT_INVALID"),
                 ({"amount_idr": True}, "AMOUNT_INVALID"), ({"amount_idr": 50000, "method": "card"}, "METHOD_INVALID"),
                 ({"amount_idr": 50000, "channel": "ALFAMART"}, "CHANNEL_REQUIRED"),
                 ({"amount_idr": 50000, "channel": None}, "CHANNEL_REQUIRED"),
                 ({"amount_idr": 50000, "email": "not-an-email"}, "EMAIL_INVALID"),
                 ({"amount_idr": 50000, "phone": "12ab"}, "PHONE_INVALID"),
                 ({"amount_idr": 50000, "rate": 16000}, "RATE_MISMATCH")]
        for extra, code in cases:
            body = {"method": "bank", "channel": "QRIS", "email": "a@example.com"}
            body.update(extra)
            status, resp = self.call("POST", "/api/pay/orders", body)
            self.assertEqual(resp.get("code"), code, (extra, resp))
            self.assertIn(status, (400, 409))
        self.assertEqual(self.app.db.one("SELECT COUNT(*) FROM orders")[0], 0)

    def test_email_required_once(self):
        status, body = self.call("POST", "/api/pay/orders", {"amount_idr": 50000, "method": "bank", "channel": "QRIS"})
        self.assertEqual((status, body["code"]), (400, "EMAIL_REQUIRED"))

    def test_open_order_limit(self):
        for _ in range(3):
            self.assertEqual(self.create(20000)[0], 200)
        status, body = self.create(20000)
        self.assertEqual((status, body["code"]), (409, "TOO_MANY_OPEN_ORDERS"))
        self.assertEqual(self.create(20000, email="b@example.com")[0], 409)
        self.assertEqual(self.call("POST", "/api/pay/orders", {"amount_idr": 20000, "method": "bank",
                                   "channel": "QRIS", "email": "c@example.com"}, token="tok-buyer-b")[0], 200)

    def test_daily_maximum(self):
        for _ in range(2):
            oid = self.create(5000000)[1]["data"]["id"]
            self.mock_ctl(f"/_mock/orders/{oid}/set", {"status": "paid"})
        status, body = self.create(20000)
        self.assertEqual((status, body["code"]), (400, "DAILY_LIMIT"))
        self.assertIn("Rp 0", body["message"])

    def test_cancelled_checkouts_count_while_they_can_be_paid(self):
        # A customer cancel is local: the checkout stays payable at the provider until it
        # expires, and a late payment is credited. Cancelling must not free the daily room.
        for _ in range(2):
            oid = self.create(5000000)[1]["data"]["id"]
            self.assertEqual(self.call("POST", f"/api/pay/orders/{oid}/cancel")[1]["data"]["status"], "cancelled")
        status, body = self.create(20000)
        self.assertEqual((status, body["code"]), (400, "DAILY_LIMIT"))
        # Once the checkouts can no longer be paid, the room comes back.
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET expires_at = ?", (int(time.time()) - orders.LIVE_GRACE - 1,))
        self.assertEqual(self.create(20000)[0], 200)

    def test_refusals_do_not_use_up_the_creation_limit(self):
        for _ in range(3):
            self.assertEqual(self.create(20000)[0], 200)
        for _ in range(10):
            self.assertEqual(self.create(20000)[1]["code"], "TOO_MANY_OPEN_ORDERS")
        oid = self.app.db.one("SELECT id FROM orders ORDER BY created_at LIMIT 1")[0]
        self.call("POST", f"/api/pay/orders/{oid}/cancel")
        self.assertEqual(self.create(20000)[0], 200)

    def test_disabled_account_cannot_order(self):
        status, body = self.call("POST", "/api/pay/orders", {"amount_idr": 50000, "method": "bank", "channel": "QRIS",
                                                              "email": "a@example.com"}, token="tok-buyer-off")
        self.assertEqual((status, body["code"]), (403, "ACCOUNT_DISABLED"))

    def test_creation_rate_limit(self):
        codes = []
        for _ in range(12):
            status, body = self.create(20000)
            codes.append(body.get("code") if status != 200 else "ok")
            oid = (body.get("data") or {}).get("id")
            if oid:
                self.call("POST", f"/api/pay/orders/{oid}/cancel")
        self.assertEqual(codes[:10], ["ok"] * 10)
        self.assertEqual(codes[10:], ["RATE_LIMITED"] * 2)

    def test_body_limits_and_bad_json(self):
        status, body = self.call("POST", "/api/pay/orders", raw=b"{" + b" " * 70000 + b"}")
        self.assertEqual((status, body["code"]), (413, "REQUEST_TOO_LARGE"))
        status, body = self.call("POST", "/api/pay/orders", raw=b"{nope")
        self.assertEqual((status, body["code"]), (400, "BAD_REQUEST"))
        status, body = self.call("GET", "/api/pay/nothing")
        self.assertEqual((status, body["code"]), (404, "NOT_FOUND"))
        status, body = self.call("DELETE", "/api/pay/orders")
        self.assertEqual(status, 404)

    def test_operator_paths_are_not_public(self):
        self.assertEqual(self.call("GET", "/api/billing/status", token="tok-root")[0], 404)
        self.assertEqual(self.op("GET", "/api/pay/config")[0], 404)


class Crypto(Stack):
    def test_country_and_notice(self):
        body = {"amount_idr": 50000, "method": "crypto", "accept_crypto_notice": True}
        for country in ("ID", "", "XX", "T1"):
            status, resp = self.call("POST", "/api/pay/orders", body, headers={"CF-IPCountry": country} if country else None)
            self.assertEqual((status, resp["code"]), (403, "CRYPTO_NOT_ALLOWED"), country)
        status, resp = self.call("POST", "/api/pay/orders", dict(body, accept_crypto_notice=False),
                                 headers={"CF-IPCountry": "SG"})
        self.assertEqual(resp["code"], "CRYPTO_NOTICE_REQUIRED")
        status, resp = self.create(20000, method="crypto")
        self.assertEqual(resp["code"], "AMOUNT_TOO_LOW")
        status, resp = self.create(50000, method="crypto")
        self.assertEqual(status, 200, resp)
        stored = self.app.orders.get(resp["data"]["id"])
        self.assertEqual((stored["country"], stored["notice_version"]), ("SG", "1"))
        self.assertIsNotNone(stored["notice_accepted_at"])
        sent = [o for o in self.mock.state.tx.values() if o["provider"] == "oxapay"]
        self.assertEqual(len(sent), 1)  # the mock refuses e-mail in the invoice, so none was sent

    def test_paid_once(self):
        order = self.create(100000, method="crypto")[1]["data"]
        self.assertTrue(order["checkout_url"].startswith("https://pay.oxapay.com/"))
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paying"})
        time.sleep(0.2)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "pending")
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "times": 2})
        self.assertEqual([c["body"] for c in result["callbacks"]], ["ok", "ok"])
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 1)

    def test_small_shortfall_credited_large_mismatch_reviewed(self):
        ok = self.create(100000, method="crypto")[1]["data"]
        self.mock_ctl(f"/_mock/orders/{ok['id']}/set", {"status": "paid", "sent_ratio": "0.995"})
        self.assertEqual(self.wait_status(ok["id"], ("credited",))["status"], "credited")
        over = self.create(100000, method="crypto")[1]["data"]
        self.mock_ctl(f"/_mock/orders/{over['id']}/set", {"status": "paid", "sent_ratio": "1.5"})
        got = self.wait_status(over["id"], ("needs_review",))
        self.assertEqual((got["status"], got["review_reason"]), ("needs_review", "overpaid"))
        self.assertIn("1.5", got["received"])
        self.assertEqual(self.gw.manage_calls, 1)

    def test_ten_percent_short_paid_callback_is_underpaid(self):
        order = self.create(100000, method="crypto")[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "sent_ratio": "0.9"})
        got = self.wait_status(order["id"], ("needs_review",))
        self.assertEqual((got["status"], got["review_reason"]), ("needs_review", "underpaid"))
        self.assertIn("0.9", got["received"])
        self.assertEqual(self.gw.manage_calls, 0)

    def test_underpaid_waits_then_review(self):
        order = self.create(100000, method="crypto")[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "underpaid", "sent_ratio": "0.5", "fire": False})
        self.assertEqual(self.app.orders.refresh(order["id"], "test"), "underpaid_waiting")
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET expires_at = ? WHERE id = ?", (int(time.time()) - 10, order["id"]))
        self.assertEqual(self.app.orders.refresh(order["id"], "test"), "needs_review")
        self.assertEqual(self.app.orders.get(order["id"])["review_reason"], "underpaid")
        self.assertEqual(self.gw.manage_calls, 0)

    def test_in_flight_payment_finishes_after_crypto_is_switched_off(self):
        status, body = self.create(60000, method="crypto")
        order = body["data"]
        self.app.cfg.crypto_enabled = False
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 1)

    def test_forged_webhook_400(self):
        order = self.create(100000, method="crypto")[1]["data"]
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/forge")
        self.assertEqual(result["callbacks"][0]["status"], 400)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "pending")


class CryptoOff(Stack):
    env_overrides = {"CRYPTO_ENABLED": "false"}

    def test_crypto_off(self):
        status, body = self.call("GET", "/api/pay/config", token=None)
        self.assertEqual([m["id"] for m in body["data"]["methods"]], ["bank"])
        status, body = self.create(50000, method="crypto")
        self.assertEqual(body["code"], "METHOD_UNAVAILABLE")
        # The adapter stays configured: callbacks are still checked (a forged one is refused),
        # so payments started before crypto was switched off can finish.
        self.assertEqual(self.call("POST", "/api/pay/webhook/oxapay", raw=b"{}", token=None)[0], 400)


class Disabled(Stack):
    env_overrides = {"CRYPTO_ENABLED": "false", "PAY_PROVIDER": "none"}

    def test_everything_off(self):
        status, body = self.call("GET", "/api/pay/config", token=None)
        self.assertEqual((body["data"]["enabled"], body["data"]["methods"]), (False, []))
        self.assertEqual(self.create(50000)[1]["code"], "METHOD_UNAVAILABLE")


class DuitkuV1(Stack):
    env_overrides = {"PAY_PROVIDER": "duitku"}

    def test_pay_once(self):
        status, body = self.call("GET", "/api/pay/channels?amount_idr=50000")
        self.assertEqual(body["data"], [])
        status, body = self.create(100000)
        self.assertEqual(status, 200, body)
        order = body["data"]
        self.assertEqual(order["provider"], "duitku")
        self.assertEqual(self.app.orders.get(order["id"])["signature_version"], 1)
        result = self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "times": 2})
        self.assertEqual([c["body"] for c in result["callbacks"]], ["OK", "OK"])
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 1)

    def test_forged_401_and_failed_status(self):
        order = self.create(100000)[1]["data"]
        self.assertEqual(self.mock_ctl(f"/_mock/orders/{order['id']}/forge")["callbacks"][0]["status"], 401)
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "failed"})
        # Duitku's "02" before the order's deadline: the payment failed, time did not run out.
        self.assertEqual(self.wait_status(order["id"], ("failed",))["status"], "failed")
        self.assertEqual(self.call("GET", f"/api/pay/orders/{order['id']}")[1]["data"]["failure"], "payment")

    def test_callback_amount_lie_is_overruled_by_readback(self):
        # Version 1 signs the amount but not the result code: a "failed" callback for a paid
        # order and a paid callback with a wrong amount both defer to transactionStatus.
        order = self.create(100000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "readback_amount": 99000})
        got = self.wait_status(order["id"], ("needs_review",))
        self.assertEqual(got["status"], "needs_review")


class DuitkuV2(Stack):
    env_overrides = {"PAY_PROVIDER": "duitku", "DUITKU_SIGNATURE_VERSION": "2"}

    def test_pay_once_v2(self):
        order = self.create(250000)[1]["data"]
        self.assertEqual(self.app.orders.get(order["id"])["signature_version"], 2)
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "times": 2})
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")
        self.assertEqual(self.gw.balance(self.buyer_id), units_for(250000, 16300))


class CreditOutcomes(Stack):
    def paid_order(self, amount=100000, token="tok-buyer-a"):
        status, body = self.call("POST", "/api/pay/orders", {"amount_idr": amount, "method": "bank", "channel": "QRIS",
                                                              "email": "a@example.com"}, token=token)
        order = body["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        return order

    def test_unknown_outcome_found_in_log(self):
        for mode in ("error_after", "timeout_after", "drop_after"):
            self.gw.manage_mode = mode
            order = self.paid_order()
            got = self.wait_status(order["id"], ("credited", "needs_review"))
            self.assertEqual(got["status"], "credited", mode)
            self.assertIsNotNone(got["credit_log_id"])
        self.assertEqual(self.gw.manage_calls, 3)
        self.assertEqual(self.gw.balance(self.buyer_id), 3 * units_for(100000, 16300))

    def test_unknown_outcome_not_found_goes_to_review_without_retry(self):
        self.gw.manage_mode = "error_before"
        order = self.paid_order()
        got = self.wait_status(order["id"], ("credited", "needs_review"))
        self.assertEqual((got["status"], got["review_reason"]), ("needs_review", "credit_unknown"))
        time.sleep(0.5)
        self.assertEqual(self.gw.manage_calls, 1)
        self.assertEqual(self.gw.balance(self.buyer_id), 0)
        # The log was read three times before the order was handed to the operator.
        looks = [e for e in self.app.orders.events(order["id"]) if "looking again" in (e["note"] or "")]
        self.assertEqual(len(looks), 2)

    def test_unknown_outcome_credit_written_late_is_found_without_review(self):
        # Seen in the sandbox: a paused gateway answers the first log read before it writes the
        # credit it queued. The order stays `crediting` and the next read finds the credit.
        orders.SETTLE_RETRY_AFTER = (2, 2)
        self.gw.manage_mode = "error_before"
        order = self.paid_order()
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline and not self.app.orders.get(order["id"])["review_checks"]:
            time.sleep(0.05)
        got = self.app.orders.get(order["id"])
        self.assertEqual((got["status"], got["review_checks"]), ("crediting", 1))
        service = self.gw.users[self.gw.tokens[self.gw.service_token]]
        self.gw.commit(service, self.buyer_id, "add", got["units"])  # the late credit lands
        got = self.wait_status(order["id"], ("credited", "needs_review"))
        self.assertEqual(got["status"], "credited")
        self.assertNotIn("needs_review", [e["to_status"] for e in self.app.orders.events(order["id"])])
        self.assertEqual(self.gw.manage_calls, 1)
        self.assertEqual(self.gw.balance(self.buyer_id), got["units"])

    def test_operator_credit_rechecks_log_for_a_late_credit(self):
        # Seen in the sandbox: a paused gateway applied the timed-out credit only after the
        # service had looked at its log. "credit" from the operator must find it, not add again.
        self.gw.manage_mode = "error_before"
        order = self.paid_order()
        got = self.wait_status(order["id"], ("credited", "needs_review"))
        self.assertEqual(got["review_reason"], "credit_unknown")
        service = self.gw.users[self.gw.tokens[self.gw.service_token]]
        self.gw.commit(service, self.buyer_id, "add", got["units"])  # the late credit lands
        self.gw.manage_mode = "ok"
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "credit", "note": "customer asked"})
        self.assertEqual((status, body["data"]["status"]), (200, "credited"))
        self.assertEqual(self.gw.manage_calls, 1)
        self.assertEqual(self.gw.balance(self.buyer_id), got["units"])

    def test_operator_credit_refused_while_log_unreadable(self):
        self.gw.manage_mode = "error_before"
        order = self.paid_order()
        self.assertEqual(self.wait_status(order["id"], ("needs_review",))["review_reason"], "credit_unknown")
        self.gw.manage_mode = "ok"
        self.gw.log_mode = "down"
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "credit", "note": "customer asked"})
        self.assertEqual((status, body["code"]), (503, "GATEWAY_UNAVAILABLE"))
        self.assertEqual(self.gw.manage_calls, 1)
        self.gw.log_mode = "ok"
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "credit", "note": "checked: not credited"})
        self.assertEqual((status, body["data"]["status"]), (200, "credited"))
        self.assertEqual(self.gw.manage_calls, 2)
        self.assertEqual(self.gw.balance(self.buyer_id), units_for(100000, 16300))

    def test_log_unreadable_keeps_crediting_then_settles(self):
        self.gw.manage_mode = "error_after"
        self.gw.log_mode = "down"
        order = self.paid_order()
        time.sleep(1.0)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "crediting")
        self.gw.log_mode = "ok"
        self.assertEqual(self.app.orders.settle_unknown(order["id"], "test"), "credited")
        self.assertEqual(self.gw.manage_calls, 1)

    def test_same_size_credits_are_not_confused(self):
        first = self.paid_order(50000)
        self.assertEqual(self.wait_status(first["id"], ("credited",))["status"], "credited")
        self.gw.manage_mode = "error_before"  # nothing committed for the second one
        second = self.paid_order(50000)
        got = self.wait_status(second["id"], ("credited", "needs_review"))
        self.assertEqual(got["status"], "needs_review")
        self.gw.manage_mode = "error_after"  # committed for the third one
        third = self.paid_order(50000)
        got = self.wait_status(third["id"], ("credited", "needs_review"))
        self.assertEqual(got["status"], "credited")

    def test_refusal_backs_off_and_retries(self):
        self.gw.manage_mode = "refuse"
        order = self.paid_order()
        got = self.wait_status(order["id"], ("paid",))
        time.sleep(0.3)
        got = self.app.orders.get(order["id"])
        self.assertEqual(got["status"], "paid")
        self.assertGreater(got["next_credit_at"], time.time() + 20)
        self.assertIn("refused", got["last_error"])
        self.gw.manage_mode = "ok"
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET next_credit_at = 0 WHERE id = ?", (order["id"],))
        self.app.worker.wake()
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 2)
        self.assertEqual(self.gw.balance(self.buyer_id), units_for(100000, 16300))

    def test_unauthorized_token_is_a_refusal(self):
        self.gw.manage_mode = "unauthorized"
        order = self.paid_order()
        time.sleep(0.5)
        self.assertEqual(self.app.orders.get(order["id"])["status"], "paid")

    def test_missing_user_goes_to_review(self):
        self.gw.manage_mode = "gone"
        order = self.paid_order()
        got = self.wait_status(order["id"], ("needs_review",))
        self.assertEqual(got["review_reason"], "user_missing")

    def test_crash_recovery_of_crediting(self):
        order = self.create()[1]["data"]
        self.app.shutdown(wait=5)
        # Simulate a crash right after `crediting` was committed and the credit landed.
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET status = 'crediting', credit_started_at = ?, paid_at = ? WHERE id = ?",
                         (int(time.time()) - 2, int(time.time()) - 2, order["id"]))
        self.gw.commit(self.gw.users[1], self.buyer_id, "add", order["units"])
        from billing.app import App
        self.app = App(self.cfg)
        self.app.gateway.timeout = 1.0
        self.app.start()
        self.assertEqual(self.wait_status(order["id"], ("credited", "needs_review"))["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 0)


class Operator(Stack):
    def test_requires_operator(self):
        self.assertEqual(self.op("GET", "/api/billing/status", token="tok-buyer-a")[0], 403)
        self.assertEqual(self.op("GET", "/api/billing/status", token=None)[0], 401)
        status, body = self.op("GET", "/api/billing/status")
        self.assertEqual(status, 200)
        data = body["data"]
        self.assertTrue(data["gateway_token"]["ok"])
        self.assertEqual(data["gateway_token"]["username"], "billing-svc")
        self.assertEqual(data["modes"]["tripay"], "sandbox")
        text = json.dumps(data)
        for secret in ("nap_service_token_for_tests", "EXAMPLEonlyPrivateKey", "DXXXXCX80", "TEST-MERCHANT-KEY"):
            self.assertNotIn(secret, text)

    def test_resolve_reverse_and_summary(self):
        self.gw.manage_mode = "error_before"
        order = self.create(100000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        self.wait_status(order["id"], ("needs_review",))
        self.gw.manage_mode = "ok"
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve", {"action": "credit"})
        self.assertEqual((status, body["code"]), (400, "NOTE_REQUIRED"))
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "credit", "note": "checked the gateway log: not credited"})
        self.assertEqual((status, body["data"]["status"]), (200, "credited"))
        units = units_for(100000, 16300)
        self.assertEqual(self.gw.balance(self.buyer_id), units)
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": units, "current_balance_units": 1000, "note": "refund by transfer"})
        self.assertEqual((status, body["data"]["status"], body["data"]["reversed_units"]), (200, "reversed", 1000))
        self.assertEqual(self.gw.balance(self.buyer_id), units - 1000)
        # A further take-back adds to the first one (QA-4).
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": 1, "current_balance_units": 10, "note": "x"})
        self.assertEqual((status, body["data"]["status"], body["data"]["reversed_units"]), (200, "reversed", 1001))
        status, body = self.op("GET", f"/api/billing/orders/{order['id']}")
        self.assertGreaterEqual(len(body["data"]["events"]), 7)
        self.assertTrue(any(p["kind"] == "callback" for p in body["data"]["payloads"]))
        status, body = self.op("GET", "/api/billing/orders?q=" + order["id"][:11])
        self.assertEqual(body["data"]["total"], 1)
        status, body = self.op("GET", "/api/billing/orders?status=reversed&provider=tripay")
        self.assertEqual(body["data"]["total"], 1)
        status, body = self.op("GET", "/api/billing/summary?days=7")
        self.assertEqual(body["data"]["totals"]["rupiah"], 100000)
        # Credit customers hold from payments: added less taken back.
        self.assertEqual(body["data"]["totals"]["credited_units"], units - 1001)
        self.assertEqual(body["data"]["by_day"][0]["credited_units"], units - 1001)
        self.assertEqual(body["data"]["totals"]["uncredited_units"], 0)
        self.assertEqual(body["data"]["by_method"][0]["provider"], "tripay")

    def test_mark_credited_and_cancel(self):
        self.gw.manage_mode = "gone"
        a = self.create(50000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{a['id']}/set", {"status": "paid"})
        self.wait_status(a["id"], ("needs_review",))
        status, body = self.op("POST", f"/api/billing/orders/{a['id']}/resolve",
                               {"action": "mark_credited", "note": "added by hand in the dashboard"})
        self.assertEqual(body["data"]["status"], "credited")
        b = self.create(50000)[1]["data"]
        self.assertEqual(self.op("POST", f"/api/billing/orders/{b['id']}/resolve",
                                 {"action": "cancel", "note": "x"})[0], 409)  # pending is not resolvable
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET expires_at = 1 WHERE id = ?", (b["id"],))
        self.app.poller.cycle()
        status, body = self.op("POST", f"/api/billing/orders/{b['id']}/resolve", {"action": "cancel", "note": "dup"})
        self.assertEqual(body["data"]["status"], "closed")

    def test_closed_by_an_operator_is_final(self):
        # The order needs review; the operator adds the credit by hand and closes the order.
        # A later read-back that says paid, by the poller or a recheck, must not credit it.
        order = self.create(50000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "readback_amount": 49000})
        self.assertEqual(self.wait_status(order["id"], ("needs_review",))["status"], "needs_review")
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "cancel", "note": "settled by hand"})
        self.assertEqual((status, body["data"]["status"]), (200, "closed"))
        self.assertEqual(self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                                 {"action": "cancel", "note": "again"})[0], 409)
        self.assertEqual(self.op("POST", f"/api/billing/orders/{order['id']}/recheck")[1]["data"]["result"],
                         "closed_alert")
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "readback_amount": 50000})
        with self.app.db.tx() as conn:
            conn.execute("UPDATE orders SET last_check_at = 0 WHERE id = ?", (order["id"],))
        self.assertNotIn(order["id"], self.app.orders.due_checks())
        self.app.poller.cycle()
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/recheck")
        self.assertEqual(body["data"]["result"], "closed_alert")
        got = self.app.orders.get(order["id"])
        self.assertEqual(got["status"], "closed")
        self.assertIn("operator closed", got["alert"])
        time.sleep(0.3)
        self.assertEqual((self.gw.manage_calls, self.gw.balance(self.buyer_id)), (0, 0))
        self.assertEqual(self.call("GET", f"/api/pay/orders/{order['id']}")[1]["data"]["status"], "closed")
        # The alert is cleared with a note; it does not come back when the provider repeats itself.
        self.assertEqual(self.op("POST", f"/api/billing/orders/{order['id']}/clear-alert", {})[1]["code"],
                         "NOTE_REQUIRED")
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/clear-alert",
                               {"note": "customer was credited by hand"})
        self.assertEqual((status, body["data"]["alert"], body["data"]["status"]), (200, None, "closed"))
        self.mock_ctl(f"/_mock/orders/{order['id']}/fire")
        self.op("POST", f"/api/billing/orders/{order['id']}/recheck")
        self.assertIsNone(self.app.orders.get(order["id"])["alert"])
        self.assertEqual(self.op("POST", f"/api/billing/orders/{order['id']}/clear-alert", {"note": "x"})[0], 409)
        # The operator can still change their mind, with a note.
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/resolve",
                               {"action": "credit", "note": "credit after all"})
        self.assertEqual(body["data"]["status"], "credited")
        self.assertEqual(self.gw.manage_calls, 1)

    def test_partial_reversals_add_up(self):
        order = self.create(50000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid"})
        units = self.wait_status(order["id"], ("credited",))["units"]
        part = units_for(10000, 16300)
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": part, "current_balance_units": units, "note": "part"})
        self.assertEqual((status, body["data"]["status"], body["data"]["reversed_units"]), (200, "reversed", part))
        mine = self.call("GET", f"/api/pay/orders/{order['id']}")[1]["data"]
        self.assertEqual((mine["reversed_units"], mine["reversed_idr"]), (part, 10000))
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": units - part + 1, "current_balance_units": units, "note": "too much"})
        self.assertEqual((status, body["code"]), (400, "UNITS_TOO_HIGH"))
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": units - part, "current_balance_units": units, "note": "the rest"})
        self.assertEqual((status, body["data"]["reversed_units"]), (200, units))
        self.assertEqual(self.gw.balance(self.buyer_id), 0)
        self.assertEqual(self.call("GET", f"/api/pay/orders/{order['id']}")[1]["data"]["reversed_idr"], 50000)
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/reverse",
                               {"units": 1, "current_balance_units": 10, "note": "x"})
        self.assertEqual((status, body["code"]), (409, "NOT_REVERSIBLE"))
        status, body = self.op("GET", "/api/billing/summary?days=7")
        totals = body["data"]["totals"]
        self.assertEqual((totals["units"], totals["credited_units"], totals["reversed_units"]), (units, 0, units))

    def test_recheck(self):
        order = self.create(50000)[1]["data"]
        self.mock_ctl(f"/_mock/orders/{order['id']}/set", {"status": "paid", "fire": False})
        status, body = self.op("POST", f"/api/billing/orders/{order['id']}/recheck")
        self.assertEqual(body["data"]["result"], "paid")
        self.assertEqual(self.wait_status(order["id"], ("credited",))["status"], "credited")


class KeyGuardForwarding(Stack):
    def test_forwarding(self):
        good = {"name": "k", "remain_quota": 1000, "unlimited_quota": False, "group": ""}
        status, body = self.call("POST", "/api/token/", good, headers={"X-Forwarded-For": "203.0.113.7"})
        self.assertEqual((status, body["data"]["remain_quota"]), (200, 1000))
        self.assertEqual(self.gw.token_requests[-1]["xff"], "203.0.113.7")
        status, body = self.call("POST", "/api/token/", dict(good, unlimited_quota=True))
        self.assertEqual((status, body["code"]), (400, "KEY_CAP_REQUIRED"))
        status, body = self.call("PUT", "/api/token/?status_only=true", {"id": 1, "status": 2})
        self.assertEqual(status, 200)
        self.assertEqual(self.gw.token_requests[-1]["path"], "/api/token/?status_only=true")
        status, body = self.call("POST", "/api/token/", good, token="bad")
        self.assertEqual(status, 401)  # the gateway's own answer, unchanged
        self.assertEqual(len(self.gw.token_requests), 3)
        # Another spelling of a field, or a field twice, never reaches the gateway.
        for raw in (b'{"name":"k","remain_quota":1000,"Unlimited_Quota":true}',
                    b'{"name":"k","remain_quota":1000,"unlimited_quota":false,"unlimited_quota":true}',
                    b'{"id":4,"name":"k","remain_quota":1000,"Group":"vip"}'):
            for method in ("POST", "PUT"):
                status, body = self.call(method, "/api/token/", raw=raw)
                self.assertEqual((status, body["code"]), (400, "BAD_REQUEST"), raw)
        self.assertEqual(len(self.gw.token_requests), 3)
        # What is forwarded is the checked object, not the client's bytes.
        status, body = self.call("PUT", "/api/token/", raw=b'{"id":4, "name":"k", "remain_quota":0, "used_quota":9}')
        self.assertEqual(status, 200)
        self.assertEqual(json.loads(self.gw.token_requests[-1]["body"]),
                         {"id": 4, "name": "k", "remain_quota": 0, "unlimited_quota": False})
        self.assertEqual(self.call("DELETE", "/api/token/")[0], 404)

    def test_health(self):
        req = urllib.request.Request(f"http://127.0.0.1:{self.public_port}/healthz")
        with urllib.request.urlopen(req, timeout=5) as resp:
            self.assertEqual(json.loads(resp.read()), {"ok": True})


if __name__ == "__main__":
    unittest.main()
