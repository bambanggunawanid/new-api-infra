"""Starts a real billing App against the fake gateway and the mock providers, on loopback ports."""

import json
import os
import shutil
import socket
import tempfile
import time
import unittest
import urllib.error
import urllib.request

from billing import config, orders
from billing.app import App
from mocks import fake_gateway, mock_providers

CREDS = {
    "tripay_merchant_code": "T12345",
    "tripay_api_key": "DEV-test-api-key",
    "tripay_private_key": "EXAMPLEonlyPrivateKey0123456789",
    "duitku_merchant_code": "DXXXX",
    "duitku_api_key": "DXXXXCX80TZJ85Q70QCI",
    "oxapay_merchant_key": "TEST-MERCHANT-KEY-000000",
}


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def base_env(**overrides):
    env = {
        "BILLING_GATEWAY_TOKEN": "nap_service_token_for_tests",
        "BILLING_SERVICE_USERNAME": "billing-svc",
        "WEB_HOSTNAME": "example.com",
        "PAY_IDR_PER_USD": "16300",
        "PAY_PROVIDER": "tripay",
        "TRIPAY_MODE": "sandbox",
        "TRIPAY_MERCHANT_CODE": CREDS["tripay_merchant_code"],
        "TRIPAY_API_KEY": CREDS["tripay_api_key"],
        "TRIPAY_PRIVATE_KEY": CREDS["tripay_private_key"],
        "DUITKU_MERCHANT_CODE": CREDS["duitku_merchant_code"],
        "DUITKU_API_KEY": CREDS["duitku_api_key"],
        "OXAPAY_MERCHANT_KEY": CREDS["oxapay_merchant_key"],
        "CRYPTO_ENABLED": "true",
        "BILLING_LOG_LEVEL": "error",
        "BILLING_POLL_SECONDS": "3600",
    }
    env.update({k: str(v) for k, v in overrides.items()})
    return env


class Stack(unittest.TestCase):
    """One fresh service, fake gateway and mock provider per test."""

    env_overrides = {}

    def setUp(self):
        orders.UNKNOWN_SETTLE_WAIT = 0.05
        orders.SETTLE_RETRY_AFTER = (0, 0)
        self.tmp = tempfile.mkdtemp(prefix="billing-test-")
        self.gw = fake_gateway.FakeGateway()
        self.gw_server = fake_gateway.start(self.gw)
        self.buyer_id = self.gw.add_user("buyer-a", "tok-buyer-a")
        self.other_id = self.gw.add_user("buyer-b", "tok-buyer-b")
        self.disabled_id = self.gw.add_user("buyer-off", "tok-buyer-off", status=2)
        self.op_id = self.gw.add_user("ops-root", "tok-root", role=100)
        self.public_port, self.operator_port = free_port(), free_port()
        self.mock = mock_providers.start(CREDS, callback_base=f"http://127.0.0.1:{self.public_port}")
        mport = self.mock.server_address[1]
        urls = {"tripay": f"http://127.0.0.1:{mport}/tripay", "duitku": f"http://127.0.0.1:{mport}/duitku",
                "oxapay": f"http://127.0.0.1:{mport}/oxapay/v1"}
        env = base_env(BILLING_GATEWAY_URL=f"http://127.0.0.1:{self.gw_server.server_address[1]}",
                       BILLING_DB_PATH=os.path.join(self.tmp, "billing.db"),
                       BILLING_PUBLIC_PORT=self.public_port, BILLING_OPERATOR_PORT=self.operator_port,
                       BILLING_BIND="127.0.0.1", BILLING_TEST_BASE_URLS=json.dumps(urls),
                       **self.env_overrides)
        self.cfg = config.load(env)
        self.assertEqual(self.cfg.errors, [])
        self.app = App(self.cfg)
        self.app.gateway.timeout = 1.0
        self.gw.hang_seconds = 2.0
        self.app.start()

    def tearDown(self):
        self.app.shutdown(wait=5)
        self.app.db.close_thread()
        for server in (self.gw_server, self.mock):
            server.shutdown()
            server.server_close()
        shutil.rmtree(self.tmp, ignore_errors=True)

    # HTTP helpers --------------------------------------------------------------------------

    def call(self, method, path, body=None, token="tok-buyer-a", port=None, headers=None, raw=None):
        url = f"http://127.0.0.1:{port or self.public_port}{path}"
        data = raw if raw is not None else (json.dumps(body).encode() if body is not None else None)
        req = urllib.request.Request(url, data=data, method=method)
        if token:
            req.add_header("Authorization", "Bearer " + token)
        if data is not None:
            req.add_header("Content-Type", "application/json")
        for k, v in (headers or {}).items():
            req.add_header(k, v)
        try:
            with urllib.request.urlopen(req, timeout=20) as resp:
                status, payload = resp.status, resp.read()
        except urllib.error.HTTPError as err:
            status, payload = err.code, err.read()
        try:
            return status, json.loads(payload)
        except ValueError:
            return status, payload.decode()

    def op(self, method, path, body=None, token="tok-root"):
        return self.call(method, path, body, token=token, port=self.operator_port)

    def mock_ctl(self, path, body=None):
        port = self.mock.server_address[1]
        req = urllib.request.Request(f"http://127.0.0.1:{port}{path}", data=json.dumps(body or {}).encode(),
                                     method="POST")
        with urllib.request.urlopen(req, timeout=30) as resp:
            return json.loads(resp.read())

    def create(self, amount=100000, method="bank", **extra):
        body = {"amount_idr": amount, "method": method}
        if method == "bank" and self.cfg.provider == "tripay":
            body.setdefault("channel", "QRIS")
        if method == "bank":
            body.setdefault("email", "buyer@example.com")
        if method == "crypto":
            body.setdefault("accept_crypto_notice", True)
        body.update(extra)
        headers = {"CF-IPCountry": "SG"} if method == "crypto" else None
        return self.call("POST", "/api/pay/orders", body, headers=headers)

    def wait_status(self, order_id, wanted, timeout=8.0):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            order = self.app.orders.get(order_id)
            if order["status"] in wanted:
                return order
            time.sleep(0.05)
        return self.app.orders.get(order_id)

    def events(self, order_id):
        return [(e["from_status"], e["to_status"]) for e in self.app.orders.events(order_id)]
