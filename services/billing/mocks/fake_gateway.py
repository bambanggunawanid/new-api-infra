"""A fake gateway for tests and the local smoke run. Standard library only.

It implements just what the billing service calls, with the real gateway's shapes:
  GET  /api/user/self        session or access token -> {"success":true,"data":{id,username,status,role,...}}
  POST /api/user/manage      add_quota add/subtract; not idempotent, exactly like the real one
  GET  /api/log/             type-1 rows with other = JSON string {op:{action,params}, admin_info}
  POST|PUT /api/token/       echoes the request (key guard forwarding)

Failure modes for /api/user/manage (FakeGateway.manage_mode, or POST /_fake/mode {"manage": ...}):
  ok, refuse, gone, unauthorized, error_before, error_after, timeout_after, timeout_before, drop_after
Log reads can be broken with log_mode = "down".

Run alone: python mocks/fake_gateway.py   (FAKE_GATEWAY_PORT, default 3999). Control:
  POST /_fake/users {"username","token","status":1,"role":1}   GET /_fake/state   POST /_fake/mode {...}
"""

import json
import os
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit


class FakeGateway:
    def __init__(self, service_username="billing-svc", service_token="nap_service_token_for_tests"):
        self.lock = threading.Lock()
        self.users = {}
        self.tokens = {}
        self.logs = []
        self.token_requests = []
        self.manage_calls = 0
        self.manage_mode = "ok"
        self.log_mode = "ok"
        self.hang_seconds = 3.0
        self.service_username = service_username
        self.service_token = service_token
        self.add_user(service_username, service_token, role=10)

    def add_user(self, username, token, status=1, role=1, quota=0):
        with self.lock:
            uid = len(self.users) + 1
            self.users[uid] = {"id": uid, "username": username, "status": status, "role": role,
                               "quota": quota, "group": "default", "email": ""}
            self.tokens[token] = uid
            return uid

    def balance(self, uid):
        with self.lock:
            return self.users[uid]["quota"]

    def commit(self, admin, target, mode, value):
        with self.lock:
            user = self.users[target]
            before = user["quota"]
            user["quota"] = before + value if mode == "add" else before - value
            action = "user.quota_add" if mode == "add" else "user.quota_subtract"
            word = "Increased" if mode == "add" else "Decreased"
            other = {"op": {"action": action, "params": {"from": before, "mode": mode, "quota": value,
                                                         "requested_quota": value, "target_user_id": target,
                                                         "target_username": user["username"],
                                                         "to": user["quota"]}},
                     "admin_info": {"admin_id": admin["id"], "admin_username": admin["username"],
                                    "admin_role": admin["role"], "auth_method": "access_token"}}
            self.logs.append({"id": 1000 + len(self.logs), "user_id": target, "created_at": int(time.time()),
                              "type": 1, "content": f"{word} user quota by {value}",
                              "username": user["username"], "quota": 0, "other": json.dumps(other)})


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        return

    @property
    def gw(self) -> FakeGateway:
        return self.server.gw

    def _send(self, code, obj, close=False):
        body = json.dumps(obj).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        if close:
            self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def _who(self):
        auth = self.headers.get("Authorization", "")
        token = auth[7:] if auth.startswith("Bearer ") else ""
        uid = self.gw.tokens.get(token)
        return self.gw.users.get(uid) if uid else None

    def do_GET(self):
        parts = urlsplit(self.path)
        q = {k: v[0] for k, v in parse_qs(parts.query).items()}
        if parts.path == "/_fake/state":
            with self.gw.lock:
                return self._send(200, {"users": self.gw.users, "logs": self.gw.logs,
                                        "manage_calls": self.gw.manage_calls})
        user = self._who()
        if user is None:
            return self._send(401, {"success": False, "message": "Unauthorized, invalid access token",
                                    "code": "AUTH_UNAUTHORIZED"})
        if parts.path == "/api/user/self":
            return self._send(200, {"success": True, "message": "", "data": dict(user)})
        if parts.path == "/api/log/":
            if user["role"] < 10:
                return self._send(403, {"success": False, "code": "AUTH_INSUFFICIENT_PRIVILEGE", "message": "no"})
            if self.gw.log_mode == "down":
                return self._send(500, {"success": False, "message": "database is locked"})
            with self.gw.lock:
                rows = [r for r in self.gw.logs
                        if (not q.get("type") or r["type"] == int(q["type"]))
                        and (not q.get("username") or r["username"] == q["username"])
                        and r["created_at"] >= int(q.get("start_timestamp") or 0)]
            rows.sort(key=lambda r: -r["id"])
            page, size = int(q.get("p") or 1), int(q.get("page_size") or 10)
            items = rows[(page - 1) * size: page * size]
            return self._send(200, {"success": True, "message": "",
                                    "data": {"page": page, "page_size": size, "total": len(rows), "items": items}})
        return self._send(404, {"success": False, "message": "Not found."})

    def _body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(n) if n else b""

    def do_PUT(self):
        self.do_POST()

    def do_POST(self):
        parts = urlsplit(self.path)
        raw = self._body()
        if parts.path.startswith("/_fake/"):
            req = json.loads(raw or b"{}")
            if parts.path == "/_fake/users":
                uid = self.gw.add_user(req["username"], req["token"], req.get("status", 1), req.get("role", 1),
                                       req.get("quota", 0))
                return self._send(200, {"id": uid})
            if parts.path == "/_fake/mode":
                self.gw.manage_mode = req.get("manage", self.gw.manage_mode)
                self.gw.log_mode = req.get("log", self.gw.log_mode)
                return self._send(200, {"ok": True})
            return self._send(404, {})
        user = self._who()
        if parts.path == "/api/token/":
            with self.gw.lock:
                self.gw.token_requests.append({"method": self.command, "path": self.path, "body": raw.decode(),
                                               "xff": self.headers.get("X-Forwarded-For"),
                                               "auth": bool(user)})
            if user is None:
                return self._send(401, {"success": False, "message": "Unauthorized", "code": "AUTH_UNAUTHORIZED"})
            return self._send(200, {"success": True, "message": "", "data": json.loads(raw or b"{}")})
        if user is None:
            return self._send(401, {"success": False, "message": "Unauthorized, invalid access token",
                                    "code": "AUTH_UNAUTHORIZED"})
        if parts.path == "/api/user/manage":
            req = json.loads(raw)
            with self.gw.lock:
                self.gw.manage_calls += 1
            mode = self.gw.manage_mode
            if user["role"] < 10:
                return self._send(403, {"success": False, "code": "AUTH_INSUFFICIENT_PRIVILEGE", "message": "no"})
            if mode == "unauthorized":
                return self._send(401, {"success": False, "code": "AUTH_UNAUTHORIZED", "message": "invalid token"})
            if req.get("action") != "add_quota" or req.get("mode") not in ("add", "subtract"):
                return self._send(200, {"success": False, "message": "Invalid parameters"})
            target = int(req["id"])
            if mode == "gone" or target not in self.gw.users:
                return self._send(200, {"success": False, "message": "User does not exist"})
            if mode == "refuse":
                return self._send(200, {"success": False, "message": "database is locked"})
            if mode == "error_before":
                return self._send(502, {"success": False, "message": "bad gateway"})
            if mode == "timeout_before":
                time.sleep(self.gw.hang_seconds)
                return self._send(504, {"success": False, "message": "late"})
            self.gw.commit(user, target, req["mode"], int(req["value"]))
            if mode == "error_after":
                return self._send(500, {"success": False, "message": "internal error"})
            if mode == "timeout_after":
                time.sleep(self.gw.hang_seconds)
                return self._send(200, {"success": True, "message": ""})
            if mode == "drop_after":
                self.close_connection = True
                return None
            return self._send(200, {"success": True, "message": ""})
        return self._send(404, {"success": False, "message": "Not found."})


def start(gw: FakeGateway, host="127.0.0.1", port=0):
    server = ThreadingHTTPServer((host, port), Handler)
    server.daemon_threads = True
    server.gw = gw
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def main():
    gw = FakeGateway(os.environ.get("BILLING_SERVICE_USERNAME", "billing-svc"),
                     os.environ.get("BILLING_GATEWAY_TOKEN", "nap_service_token_for_tests"))
    server = ThreadingHTTPServer((os.environ.get("FAKE_GATEWAY_BIND", "127.0.0.1"),
                                  int(os.environ.get("FAKE_GATEWAY_PORT", "3999"))), Handler)
    server.daemon_threads = True
    server.gw = gw
    print(json.dumps({"event": "fake_gateway_started", "port": server.server_address[1]}), flush=True)
    server.serve_forever()


if __name__ == "__main__":
    main()
