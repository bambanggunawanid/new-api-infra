"""Money arithmetic, configuration rules, the state machine table, the key guard and redaction."""

import json
import unittest

from billing import config, keyguard, logs, orders
from billing.money import exact_whole, rupiah_text, strict_int, units_for
from tests.harness import base_env


class Money(unittest.TestCase):
    def test_units_round_up_and_match_the_brief_table(self):
        # pay-internals.md 1.4, with the rounding fixed in critique 1.9 (ceil).
        self.assertEqual(units_for(20000, 16300), 613497)
        self.assertEqual(units_for(50000, 16300), 1533743)
        self.assertEqual(units_for(100000, 16300), 3067485)
        self.assertEqual(units_for(250000, 16300), 7668712)
        self.assertEqual(units_for(500000, 16300), 15337424)
        self.assertEqual(units_for(16300, 16300), 500000)  # exact division is not rounded up
        self.assertEqual(units_for(5000000, 18426), (5000000 * 500000 + 18425) // 18426)

    def test_units_refuse_non_integers(self):
        for bad in (0, -1, 1.5, True, "100"):
            with self.assertRaises(ValueError):
                units_for(bad, 16300)
        with self.assertRaises(ValueError):
            units_for(100, 0)

    def test_never_shows_less_than_paid(self):
        for rate in (15999, 16300, 18426):
            for rupiah in range(20000, 20500):
                units = units_for(rupiah, rate)
                self.assertGreaterEqual(units * rate, rupiah * 500000)
                self.assertLess((units - 1) * rate, rupiah * 500000)

    def test_rupiah_text(self):
        self.assertEqual(rupiah_text(1234567), "Rp 1.234.567")
        self.assertEqual(rupiah_text(20000), "Rp 20.000")

    def test_strict_and_exact(self):
        self.assertIsNone(strict_int(True))
        self.assertIsNone(strict_int(1.0))
        self.assertIsNone(strict_int("5"))
        self.assertEqual(strict_int(5), 5)
        self.assertEqual(exact_whole("100000"), 100000)
        self.assertEqual(exact_whole("100000.00"), 100000)
        self.assertEqual(exact_whole(100000.0), 100000)
        self.assertIsNone(exact_whole("100000.01"))
        self.assertIsNone(exact_whole("NaN"))
        self.assertIsNone(exact_whole(None))
        self.assertIsNone(exact_whole("1e5x"))


class Config(unittest.TestCase):
    def test_defaults_are_valid_and_payments_off(self):
        cfg = config.load({})
        self.assertEqual(cfg.errors, [])
        self.assertFalse(cfg.payments_enabled)
        self.assertEqual(cfg.packs, [50000, 100000, 250000, 500000])
        self.assertEqual((cfg.min_idr, cfg.max_idr, cfg.daily_max_idr, cfg.max_open_orders, cfg.order_ttl_min),
                         (20000, 5000000, 10000000, 3, 60))
        self.assertEqual(cfg.crypto_block_countries, ["ID"])
        self.assertEqual(cfg.duitku_signature_version, 1)

    def test_good_payment_config(self):
        self.assertEqual(config.load(base_env()).errors, [])

    def test_test_base_urls_refused_in_production(self):
        urls = json.dumps({"tripay": "http://mock:8099/tripay"})
        self.assertEqual(config.load(base_env(BILLING_TEST_BASE_URLS=urls)).errors, [])
        for mode in ("TRIPAY_MODE", "DUITKU_MODE", "OXAPAY_MODE"):
            cfg = config.load(base_env(BILLING_TEST_BASE_URLS=urls, **{mode: "production"}))
            self.assertTrue(any("BILLING_TEST_BASE_URLS" in e for e in cfg.errors), mode)

    def test_skip_readback_refused_in_production(self):
        self.assertEqual(config.load(base_env(PAY_SANDBOX_SKIP_READBACK="true")).errors, [])
        cfg = config.load(base_env(PAY_SANDBOX_SKIP_READBACK="true", TRIPAY_MODE="production"))
        self.assertTrue(any("PAY_SANDBOX_SKIP_READBACK" in e for e in cfg.errors))

    def test_production_base_urls(self):
        cfg = config.load(base_env(TRIPAY_MODE="production", DUITKU_MODE="production", OXAPAY_MODE="production"))
        self.assertEqual(cfg.errors, [])
        self.assertEqual(cfg.base_url("tripay"), "https://tripay.co.id/api")
        self.assertEqual(cfg.base_url("duitku"), "https://api-prod.duitku.com")
        self.assertEqual(cfg.base_url("oxapay"), "https://api.oxapay.com/v1")
        sandbox = config.load(base_env())
        self.assertEqual(sandbox.base_url("tripay"), "https://tripay.co.id/api-sandbox")
        self.assertEqual(sandbox.base_url("duitku"), "https://api-sandbox.duitku.com")

    def test_required_values(self):
        cases = [
            ({"TRIPAY_PRIVATE_KEY": ""}, "TRIPAY"),
            ({"PAY_PROVIDER": "duitku", "DUITKU_API_KEY": ""}, "DUITKU"),
            ({"OXAPAY_MERCHANT_KEY": ""}, "OXAPAY_MERCHANT_KEY"),
            ({"BILLING_GATEWAY_TOKEN": ""}, "BILLING_GATEWAY_TOKEN"),
            ({"BILLING_SERVICE_USERNAME": ""}, "BILLING_SERVICE_USERNAME"),
            ({"WEB_HOSTNAME": "https://example.com/"}, "WEB_HOSTNAME"),
            ({"PAY_PROVIDER": "stripe"}, "PAY_PROVIDER"),
            ({"PAY_IDR_PER_USD": "16300.5"}, "PAY_IDR_PER_USD"),
            ({"PAY_PACKS_IDR": "10000,50000"}, "Pack 10000"),
            ({"PAY_MAX_IDR": "10000"}, "PAY_MAX_IDR"),
            ({"DUITKU_SIGNATURE_VERSION": "3", "PAY_PROVIDER": "duitku"}, "DUITKU_SIGNATURE_VERSION"),
            ({"BILLING_PUBLIC_PORT": "8091"}, "must differ"),
            ({"CRYPTO_BLOCK_COUNTRIES": "IDN"}, "CRYPTO_BLOCK_COUNTRIES"),
            ({"CRYPTO_ENABLED": "maybe"}, "CRYPTO_ENABLED"),
        ]
        for overrides, needle in cases:
            cfg = config.load(base_env(**overrides))
            self.assertTrue(any(needle in e for e in cfg.errors), (overrides, cfg.errors))

    def test_secrets_are_trimmed_and_redacted(self):
        cfg = config.load(base_env(TRIPAY_PRIVATE_KEY='"secret-value"\n'))
        self.assertEqual(cfg.tripay_private_key, "secret-value")
        text = json.dumps(cfg.redacted())
        for secret in ("secret-value", "nap_service_token_for_tests", "DXXXXCX80TZJ85Q70QCI",
                       "TEST-MERCHANT-KEY-000000", "DEV-test-api-key"):
            self.assertNotIn(secret, text)

    def test_provider_facing_urls(self):
        cfg = config.load(base_env())
        self.assertEqual(cfg.callback_url("duitku"), "https://example.com/api/pay/webhook/duitku")
        self.assertEqual(cfg.return_url("TU-20261220-ABCDEF"), "https://example.com/pay/return/?o=TU-20261220-ABCDEF")
        self.assertEqual(cfg.return_url(), "https://example.com/pay/return/")


class StateMachine(unittest.TestCase):
    def test_happy_path_and_side_exits(self):
        path = ["created", "pending", "paid", "crediting", "credited", "reversed"]
        for a, b in zip(path, path[1:]):
            self.assertTrue(orders.can_transition(a, b), (a, b))
        for src in ("created", "pending", "expired", "cancelled", "failed"):
            self.assertTrue(orders.can_transition(src, "paid"), src)  # late payments are honoured

    def test_forbidden(self):
        forbidden = [("credited", "paid"), ("credited", "crediting"), ("credited", "credited"),
                     ("reversed", "credited"), ("pending", "credited"), ("pending", "crediting"),
                     ("crediting", "crediting"), ("paid", "pending"), ("needs_review", "crediting"),
                     ("credited", "needs_review"), ("created", "credited")]
        for a, b in forbidden:
            self.assertFalse(orders.can_transition(a, b), (a, b))

    def test_every_status_is_in_the_table(self):
        self.assertEqual(set(orders.TRANSITIONS), set(orders.ALL_STATUSES))
        for targets in orders.TRANSITIONS.values():
            self.assertTrue(targets <= set(orders.ALL_STATUSES))

    def test_order_ids(self):
        seen = set()
        for _ in range(2000):
            oid = orders.new_order_id()
            self.assertRegex(oid, orders.ID_RE)
            self.assertEqual(len(oid), 18)
            self.assertNotRegex(oid[12:], "[01IO]")
            seen.add(oid)
        self.assertEqual(len(seen), 2000)


class KeyGuard(unittest.TestCase):
    def body(self, **kw):
        base = {"name": "k", "remain_quota": 500000, "unlimited_quota": False, "group": ""}
        base.update(kw)
        return json.dumps(base).encode()

    def test_accepts_capped_keys(self):
        self.assertIsNone(keyguard.check(self.body(), False, "POST"))
        self.assertIsNone(keyguard.check(self.body(group="default"), False, "POST"))
        self.assertIsNone(keyguard.check(self.body(remain_quota=0), False, "PUT"))
        no_flag = json.dumps({"name": "k", "remain_quota": 1}).encode()
        self.assertIsNone(keyguard.check(no_flag, False, "POST"))

    def test_refuses_uncapped_or_odd_caps(self):
        for kw in ({"unlimited_quota": True}, {"unlimited_quota": 1}, {"remain_quota": 0},
                   {"remain_quota": -5}, {"remain_quota": 1.5}, {"remain_quota": "100"},
                   {"remain_quota": True}, {"remain_quota": None}):
            refusal = keyguard.check(self.body(**kw), False, "POST")
            self.assertEqual(refusal[1]["code"], "KEY_CAP_REQUIRED", kw)
        self.assertEqual(keyguard.check(self.body(remain_quota=-1), False, "PUT")[1]["code"], "KEY_CAP_REQUIRED")
        missing = json.dumps({"name": "k"}).encode()
        self.assertEqual(keyguard.check(missing, False, "POST")[1]["code"], "KEY_CAP_REQUIRED")

    def test_refuses_groups_and_bad_bodies(self):
        self.assertEqual(keyguard.check(self.body(group="vip"), False, "POST")[1]["code"], "KEY_GROUP_NOT_ALLOWED")
        for raw in (b"", b"[]", b"not json", b'{"remain_quota": NaN}'):
            self.assertEqual(keyguard.check(raw, False, "POST")[1]["code"], "BAD_REQUEST", raw)

    def test_status_only_passes(self):
        self.assertIsNone(keyguard.check(b'{"id":3,"status":2}', True, "PUT"))
        # Only the id and the status go on, whatever else the body carries.
        refusal, out = keyguard.guard(b'{"id":3,"status":2,"unlimited_quota":true,"group":"vip"}', True, "PUT")
        self.assertIsNone(refusal)
        self.assertEqual(json.loads(out), {"id": 3, "status": 2})

    def test_other_spellings_and_duplicates_are_refused(self):
        # Go's encoding/json matches names without regard to case (with Unicode simple
        # folding) and lets the last of two equal names win.
        for raw in ('{"name":"k","remain_quota":1000,"Unlimited_Quota":true}',
                    '{"name":"k","remain_quota":1000,"unlimited_quota":false,"UNLIMITED_QUOTA":true}',
                    '{"name":"k","remain_quota":1000,"unlimited_Quota":true}',
                    '{"name":"k","remain_quota":1000,"Group":"vip"}',
                    '{"name":"k","remain_quota":1000,"group":"","GROUP":"vip"}',
                    '{"name":"k","remain_quota":1000,"group":"","group":"vip"}',
                    '{"name":"k","remain_quota":1000,"Remain_Quota":0}',
                    '{"name":"k","remain_quota":1000,"unlimited_quota":false,"unlimited_quota":false}',
                    '{"name":"k","remain_quota":1000,"\u0055nlimited_quota":true}',
                    '{"name":"k","remain_quota":1000,"group":"","grou\u017f":"x","\u017ftatus":1}',
                    '{"name":"k","remain_quota":1000,"unlimited_quota":false,"Auto_Groups":["vip"]}',
                    '{"name":"k","remain_quota":1000,"unlimited_quota":false,"model_limits":"a","model_limits":"b"}'):
            for method in ("POST", "PUT"):
                refusal, out = keyguard.guard(raw.encode(), False, method)
                self.assertIsNotNone(refusal, raw)
                self.assertIsNone(out)
        # U+017F (long s) folds to "s" and U+212A (Kelvin sign) to "k" in Go.
        for name in ("\u017ftatus", "\\u017ftatus", "\u212aey", "\\u212aey", "remain_quota".upper(),
                     "allow_ip\u017f"):
            raw = '{"name":"k","remain_quota":1000,"%s":true}' % name
            self.assertEqual(keyguard.check(raw.encode(), False, "POST")[1]["code"], "BAD_REQUEST", name)
        self.assertEqual(keyguard.check(b'{"id":1,"id":2,"status":1}', True, "PUT")[1]["code"], "BAD_REQUEST")

    def test_forwards_only_the_checked_fields(self):
        raw = (b'{"name":"k","remain_quota":1000,"group":"default","model_limits_enabled":true,'
               b'"model_limits":"gpt-4o","allow_ips":"","expired_time":-1,"cross_group_retry":false,'
               b'"key":"sk-x","used_quota":5,"user_id":9,"something_else":{"Unlimited_Quota":true}}')
        refusal, out = keyguard.guard(raw, False, "POST")
        self.assertIsNone(refusal)
        sent = json.loads(out)
        self.assertEqual(sent, {"name": "k", "remain_quota": 1000, "group": "default", "model_limits_enabled": True,
                                "model_limits": "gpt-4o", "allow_ips": "", "expired_time": -1,
                                "cross_group_retry": False, "unlimited_quota": False})
        self.assertTrue(out.isascii())
        # A lone surrogate is passed on escaped, never as bytes that cannot be encoded.
        refusal, out = keyguard.guard(b'{"name":"\\ud800k","remain_quota":1}', False, "POST")
        self.assertIsNone(refusal)


class Redaction(unittest.TestCase):
    def test_redact(self):
        out = logs.redact({"email": "budi@example.com", "phone": "081234567890", "signature": "abc",
                           "nested": {"Authorization": "Bearer nap_abcdefghijk", "customer_name": "Budi"},
                           "note": "token nap_ABCDEFGHIJKLMN for budi@example.com",
                           "sig": "a" * 64})
        self.assertEqual(out["email"], "b***@example.com")
        self.assertEqual(out["phone"], "***90")
        self.assertEqual(out["signature"], "***")
        self.assertEqual(out["nested"]["Authorization"], "***")
        self.assertEqual(out["nested"]["customer_name"], "***")
        self.assertNotIn("ABCDEFGHIJKLMN", out["note"])
        self.assertNotIn("budi@", out["note"])
        self.assertEqual(out["sig"], "<hex>")


if __name__ == "__main__":
    unittest.main()
