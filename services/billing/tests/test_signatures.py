"""Signature vectors from the provider briefs (tripay.md 3.2 and 10, duitku.md 3.1 and 13,
crypto.md 4.7). Each was computed independently with openssl by the researchers."""

import hashlib
import unittest

from billing.providers import duitku, oxapay, tripay
from billing.providers.base import SignatureError

TRIPAY_CALLBACK = (b'{"reference":"DEV-T12345000001234ABCDE","merchant_ref":"TU-20261220-7K3QF9",'
                   b'"payment_method":"QRIS","payment_method_code":"QRIS2","total_amount":100000,'
                   b'"fee_merchant":1450,"fee_customer":0,"total_fee":1450,"amount_received":98550,'
                   b'"is_closed_payment":1,"status":"PAID","paid_at":1797750000,"note":null}')

DUITKU_V2_BODY = (b'{"paymentAmount":100000,"merchantOrderId":"TU-20261220-8F3K2Q","productDetails":'
                  b'"Top up saldo API Rp 100.000","additionalParam":"","merchantUserInfo":"u-2",'
                  b'"customerVaName":"buyer1","email":"buyer@example.com","itemDetails":[{"name":'
                  b'"Top up saldo API","price":100000,"quantity":1}],"customerDetail":{"firstName":'
                  b'"buyer1","email":"buyer@example.com"},"callbackUrl":'
                  b'"https://www.example.com/pay/callback/duitku","returnUrl":'
                  b'"https://www.example.com/pay/return","expiryPeriod":60}')

DUITKU_CALLBACK = ("merchantCode=DXXXX&amount=100000&merchantOrderId=TU-20261220-8F3K2Q&productDetail="
                   "Top+up+saldo+API+Rp+100.000&additionalParam=&paymentCode=NQ&resultCode=00&"
                   "merchantUserId=u-2&reference=DXXXXS875LXXXX32IJZ7&publisherOrderId=NQ26122010301234567&"
                   "settlementDate=2026-12-21&issuerCode=93600014&customerName=BUYER+ONE&signature=")

OXAPAY_BODY = (b'{"track_id":"151811887","status":"Paid","type":"invoice","module_name":"OxaPay",'
               b'"amount":50000,"value":2.71,"sent_value":2.71,"currency":"IDR","order_id":'
               b'"TOPUP-20261220-000123","email":"","note":"","fee_paid_by_payer":0,"under_paid_coverage":0,'
               b'"description":"Top-up Rp 50.000","date":1797749100,"txs":[{"status":"confirmed","tx_hash":'
               b'"a1b2c3","sent_amount":2.71,"received_amount":2.69916,"value":2.71,"sent_value":2.71,'
               b'"currency":"USDT","network":"Tron Network","sender_address":"TSenderExample","address":'
               b'"TReceiverExample","rate":1,"confirmations":21,"auto_convert_amount":0,'
               b'"auto_convert_currency":"USDT","date":1797749400}]}')
OXAPAY_HMAC = ("a55e2d89e2b437d0217445e4d87407b5f2b045bb3498fe4a65e793cf8fc6ffdd"
               "dcf367eeeebbb4361b29cab4d0b05d5bae4d50ba0d3028387703b36bca4684af")


class Cfg:
    """Just the fields the adapters read."""
    tripay_merchant_code = "T12345"
    tripay_api_key = "k"
    tripay_private_key = "EXAMPLEonlyPrivateKey0123456789"
    tripay_channels = ["QRIS2"]
    duitku_merchant_code = "DXXXX"
    duitku_api_key = "DXXXXCX80TZJ85Q70QCI"
    duitku_signature_version = 1
    oxapay_merchant_key = "TEST-MERCHANT-KEY-000000"
    oxapay_mode = "sandbox"
    force_ipv4 = False
    order_ttl_min = 60
    web_hostname = "example.com"

    def base_url(self, provider):
        return "http://127.0.0.1:9"

    def callback_url(self, provider):
        return f"https://example.com/api/pay/webhook/{provider}"

    def return_url(self, order_id=""):
        return "https://example.com/pay/return/"


class TripayVectors(unittest.TestCase):
    def test_documented_request_signature(self):
        self.assertEqual(tripay.request_signature("ytf6ooi2gmlNPfpchd94jDOk8hRWOu", "T0001", "INV55567", 1500000),
                         "9f167eba844d1fcb369404e2bda53702e2f78f7aa12e91da6715414e65b8c86a")

    def test_example_exchange_request_signature(self):
        self.assertEqual(tripay.request_signature("EXAMPLEonlyPrivateKey0123456789", "T12345",
                                                  "TU-20261220-7K3QF9", 100000),
                         "3dfd0e6d07e422b8b3338e126d5c45ac02b8d958e1fe5658877f7a2a60a879cb")

    def test_callback_signature_over_raw_bytes(self):
        self.assertEqual(len(TRIPAY_CALLBACK), 301)
        self.assertEqual(tripay.callback_signature("EXAMPLEonlyPrivateKey0123456789", TRIPAY_CALLBACK),
                         "93b9339c89ecc49647a723428899675bfed411a90d48e14225be45e902af840f")

    def test_verify_callback_accepts_and_parses(self):
        adapter = tripay.Tripay(Cfg())
        sig = "93b9339c89ecc49647a723428899675bfed411a90d48e14225be45e902af840f"
        cb = adapter.verify_callback(TRIPAY_CALLBACK, {"X-Callback-Signature": sig.upper(),
                                                       "X-Callback-Event": "payment_status"}, None)
        self.assertEqual((cb.order_id, cb.provider_ref, cb.status, cb.ignore),
                         ("TU-20261220-7K3QF9", "DEV-T12345000001234ABCDE", "PAID", False))

    def test_verify_callback_refuses_reserialised_or_forged(self):
        adapter = tripay.Tripay(Cfg())
        sig = "93b9339c89ecc49647a723428899675bfed411a90d48e14225be45e902af840f"
        spaced = TRIPAY_CALLBACK.replace(b'":', b'": ')
        with self.assertRaises(SignatureError):
            adapter.verify_callback(spaced, {"X-Callback-Signature": sig, "X-Callback-Event": "payment_status"}, None)
        with self.assertRaises(SignatureError):
            adapter.verify_callback(TRIPAY_CALLBACK, {"X-Callback-Signature": "0" * 64}, None)
        with self.assertRaises(SignatureError):
            adapter.verify_callback(TRIPAY_CALLBACK, {}, None)

    def test_other_event_is_ignored_not_trusted(self):
        adapter = tripay.Tripay(Cfg())
        sig = tripay.callback_signature(Cfg.tripay_private_key, TRIPAY_CALLBACK)
        cb = adapter.verify_callback(TRIPAY_CALLBACK, {"X-Callback-Signature": sig, "X-Callback-Event": "other"}, None)
        self.assertTrue(cb.ignore)


class DuitkuVectors(unittest.TestCase):
    KEY = "DXXXXCX80TZJ85Q70QCI"

    def test_pop_v1_header(self):
        self.assertEqual(duitku.request_signature(self.KEY, "DXXXX", "1797737400000", DUITKU_V2_BODY, 1),
                         "deac0557ba329732247ce9030d9f30dcac40a578ea9898115882b9c2693ff4ef")

    def test_pop_v2_header_hashes_exact_body(self):
        self.assertEqual(len(DUITKU_V2_BODY), 477)
        self.assertEqual(hashlib.sha256(DUITKU_V2_BODY).hexdigest(),
                         "ce0bd41d0df54c5eafecaa956c985d84a9f8a69196786d55d678cf9acde22013")
        self.assertEqual(duitku.request_signature(self.KEY, "DXXXX", "1797737400000", DUITKU_V2_BODY, 2),
                         "25f9058b4e228cd1baba2a70957711a5ea3e4a637ed8a266227eb50a1599a4ff")

    def test_status_and_published_vectors(self):
        self.assertEqual(duitku.status_signature(self.KEY, "DXXXX", "TU-20261220-8F3K2Q"),
                         "50c56768b7cdd353c98b04ce29e5edf5acf016d74ecb93e5cc58a2eae7426e8b")
        self.assertEqual(duitku.status_signature(self.KEY, "DXXXX", "ORDER123"),
                         "b80fd7de2ea8d95da86994ea0ba547bcdcd4451935929ee85ce52f04f3d98fd0")
        self.assertEqual(duitku.sign(self.KEY, "DXXXX40000ORDER123"),
                         "48aed82d03914dc87da05226fd6c60b89f9a28ba81089e347e4c1de6552e2bfd")

    def test_callback_v1_and_v2_strings(self):
        fields = {"merchantCode": "DXXXX", "amount": "100000", "merchantOrderId": "TU-20261220-8F3K2Q",
                  "reference": "DXXXXS875LXXXX32IJZ7", "paymentCode": "NQ", "resultCode": "00",
                  "publisherOrderId": "NQ26122010301234567"}
        self.assertEqual(duitku.sign(self.KEY, duitku.callback_string(fields, 2)),
                         "d0efa597e6686202e26354aab661e6ae8898085783a44b97e01124e184121e67")
        self.assertEqual(duitku.sign(self.KEY, duitku.callback_string(fields, 1)),
                         "cdb36570afbb7f3218221fe1591ff58bb9575117d3eaca15f22acf45961ae437")

    def test_verify_form_callback_per_stored_version(self):
        adapter = duitku.Duitku(Cfg())
        v2 = (DUITKU_CALLBACK + "d0efa597e6686202e26354aab661e6ae8898085783a44b97e01124e184121e67").encode()
        cb = adapter.verify_callback(v2, {}, lambda order_id: 2)
        self.assertEqual((cb.order_id, cb.provider_ref, cb.status), ("TU-20261220-8F3K2Q", "DXXXXS875LXXXX32IJZ7", "00"))
        with self.assertRaises(SignatureError):  # same body checked as a version-1 order
            adapter.verify_callback(v2, {}, lambda order_id: 1)
        v1 = (DUITKU_CALLBACK + "cdb36570afbb7f3218221fe1591ff58bb9575117d3eaca15f22acf45961ae437").encode()
        self.assertEqual(adapter.verify_callback(v1, {}, lambda order_id: None).order_id, "TU-20261220-8F3K2Q")

    def test_legacy_md5_and_other_merchant_refused(self):
        adapter = duitku.Duitku(Cfg())
        with self.assertRaises(SignatureError):
            adapter.verify_callback((DUITKU_CALLBACK + "42162605b3e48e8f9688d19bc07357a6").encode(), {}, lambda o: 1)
        other = DUITKU_CALLBACK.replace("merchantCode=DXXXX", "merchantCode=DYYYY")
        with self.assertRaises(SignatureError):
            adapter.verify_callback((other + "cdb36570afbb7f3218221fe1591ff58bb9575117d3eaca15f22acf45961ae437").encode(),
                                    {}, lambda o: 1)


class OxaPayVectors(unittest.TestCase):
    def test_webhook_hmac_sha512(self):
        self.assertEqual(len(OXAPAY_BODY), 629)
        self.assertEqual(hashlib.sha256(OXAPAY_BODY).hexdigest(),
                         "e819c4dcd24d19abcca5cfc3ac9f54815141acd35ec961fb8a9f3cff8eac3a43")
        self.assertEqual(oxapay.webhook_signature("TEST-MERCHANT-KEY-000000", OXAPAY_BODY), OXAPAY_HMAC)

    def test_verify_and_parse(self):
        adapter = oxapay.OxaPay(Cfg())
        cb = adapter.verify_callback(OXAPAY_BODY, {"hmac": OXAPAY_HMAC}, None)
        self.assertEqual((cb.order_id, cb.provider_ref, cb.status, cb.ignore),
                         ("TOPUP-20261220-000123", "151811887", "paid", False))
        self.assertEqual(cb.received["value_ratio"], "1.0000")
        self.assertEqual(cb.received["stable_total"], "2.71")  # webhook txs carry sent_amount, not amount

    def test_forged_webhook(self):
        adapter = oxapay.OxaPay(Cfg())
        with self.assertRaises(SignatureError):
            adapter.verify_callback(OXAPAY_BODY + b" ", {"HMAC": OXAPAY_HMAC}, None)
        with self.assertRaises(SignatureError):
            adapter.verify_callback(OXAPAY_BODY, {"HMAC": OXAPAY_HMAC[:-2] + "00"}, None)


if __name__ == "__main__":
    unittest.main()
