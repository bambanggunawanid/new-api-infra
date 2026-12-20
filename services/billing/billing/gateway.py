"""Calls to the gateway over the compose bridge.

Three kinds: checking a customer's own session token (GET /api/user/self), changing a
balance with the service account's scoped token (POST /api/user/manage, add_quota), and
reading the admin log to settle an unknown outcome (GET /api/log/, type 1).
"""

import hashlib
import json
import threading
import time
from dataclasses import dataclass

from . import httpc, logs

IDENTITY_TTL = 10.0


@dataclass
class Identity:
    user_id: int
    username: str
    status: int
    role: int


class GatewayDown(Exception):
    pass


class Unauthorized(Exception):
    pass


@dataclass
class CreditResult:
    # "ok": committed. "refused": definitely not committed. "unknown": maybe committed.
    outcome: str
    detail: str
    gone: bool = False  # the gateway says the user does not exist


class Gateway:
    def __init__(self, base_url: str, token: str, service_username: str):
        self.base = base_url.rstrip("/")
        self.token = token
        self.service_username = service_username
        self.timeout = 15.0  # balance changes and log reads; identity checks use a shorter one
        self._cache = {}
        self._cache_lock = threading.Lock()

    # Customer and operator identity ------------------------------------------------------

    def identify(self, authorization: str) -> Identity:
        if not authorization or not authorization.lower().startswith("bearer "):
            raise Unauthorized()
        token = authorization[7:].strip()
        if not token or len(token) > 4096:
            raise Unauthorized()
        key = hashlib.sha256(token.encode("utf-8")).hexdigest()
        now = time.monotonic()
        with self._cache_lock:
            hit = self._cache.get(key)
            if hit and hit[0] > now:
                return hit[1]
        try:
            resp = httpc.get_json(self.base + "/api/user/self",
                                  headers={"Authorization": "Bearer " + token}, timeout=8)
        except (httpc.NotSent, httpc.Unknown) as exc:
            raise GatewayDown(str(exc)) from None
        if resp.status in (401, 403):
            raise Unauthorized()
        if resp.status >= 500:
            raise GatewayDown(f"HTTP {resp.status}")
        body = resp.json()
        if resp.status != 200 or not isinstance(body, dict) or body.get("success") is not True:
            raise Unauthorized()
        data = body.get("data") or {}
        try:
            ident = Identity(int(data["id"]), str(data["username"]), int(data["status"]),
                             int(data.get("role") or 0))
        except (KeyError, TypeError, ValueError):
            raise Unauthorized() from None
        if ident.user_id <= 0:
            raise Unauthorized()
        with self._cache_lock:
            if len(self._cache) > 5000:
                self._cache = {k: v for k, v in self._cache.items() if v[0] > now}
            self._cache[key] = (now + IDENTITY_TTL, ident)
        return ident

    # Balance changes -----------------------------------------------------------------------

    def _service_headers(self):
        return {"Authorization": "Bearer " + self.token}

    def adjust_quota(self, user_id: int, mode: str, units: int) -> CreditResult:
        if mode not in ("add", "subtract"):
            # Never override: it would erase spending that happened in between.
            raise ValueError("mode must be add or subtract")
        payload = {"id": int(user_id), "action": "add_quota", "mode": mode, "value": int(units)}
        try:
            resp = httpc.post_json(self.base + "/api/user/manage", payload,
                                   headers=self._service_headers(), timeout=self.timeout)
        except httpc.NotSent as exc:
            return CreditResult("refused", f"not sent: {exc}")
        except httpc.Unknown as exc:
            return CreditResult("unknown", f"no answer: {exc}")
        body = resp.json()
        snippet = _snippet(body if body is not None else resp.body)
        if resp.status >= 500:
            return CreditResult("unknown", f"HTTP {resp.status}: {snippet}")
        if resp.status == 200 and isinstance(body, dict):
            if body.get("success") is True:
                return CreditResult("ok", snippet)
            message = str(body.get("message") or "")
            return CreditResult("refused", f"refused: {message[:200]}",
                                gone=("does not exist" in message.lower()))
        if resp.status == 200:
            # A 200 that is not the envelope: the handler ran, so treat it as maybe committed.
            return CreditResult("unknown", f"unreadable 200: {snippet}")
        # 4xx: auth, scope, rate limit and routing refusals all happen before the handler.
        return CreditResult("refused", f"HTTP {resp.status}: {snippet}")

    # Log lookup ------------------------------------------------------------------------------

    def find_quota_log(self, username: str, user_id: int, units: int, since: int,
                       action: str = "user.quota_add") -> list:
        """Type-1 log rows that prove a balance change by the service account.

        Returns a list of (log_id, created_at). Raises GatewayDown when the log cannot be read,
        so the caller can tell "not found" from "could not look".
        """
        found = []
        for page in range(1, 6):
            query = {"type": 1, "username": username, "start_timestamp": int(since),
                     "p": page, "page_size": 100}
            try:
                resp = httpc.get_json(self.base + "/api/log/", headers=self._service_headers(),
                                      query=query, timeout=self.timeout)
            except (httpc.NotSent, httpc.Unknown) as exc:
                raise GatewayDown(str(exc)) from None
            body = resp.json()
            if resp.status != 200 or not isinstance(body, dict) or body.get("success") is not True:
                raise GatewayDown(f"log read failed: HTTP {resp.status} {_snippet(body)}")
            data = body.get("data") or {}
            items = data.get("items") if isinstance(data, dict) else data
            items = items or []
            for item in items:
                if _matches(item, user_id, units, self.service_username, action):
                    found.append((int(item.get("id") or 0), int(item.get("created_at") or 0)))
            total = int(data.get("total") or 0) if isinstance(data, dict) else 0
            if len(items) < 100 or page * 100 >= total:
                break
        return found

    def check_token(self) -> dict:
        """Non-secret facts about the service token, for the operator status page."""
        out = {"configured": bool(self.token), "ok": False}
        if not self.token:
            return out
        try:
            resp = httpc.get_json(self.base + "/api/user/self", headers=self._service_headers(), timeout=8)
            body = resp.json() or {}
            if resp.status == 200 and body.get("success") is True:
                data = body.get("data") or {}
                out.update(ok=True, username=data.get("username"), role=data.get("role"),
                           matches_config=(data.get("username") == self.service_username))
                return out
            out["self_check"] = body.get("code") or f"HTTP {resp.status}"
            # A token scoped to user:write + log:read may not be allowed to read /api/user/self.
            resp = httpc.get_json(self.base + "/api/log/", headers=self._service_headers(),
                                  query={"type": 1, "p": 1, "page_size": 1}, timeout=8)
            body = resp.json() or {}
            if resp.status == 200 and body.get("success") is True:
                out.update(ok=True, username=self.service_username, role=None, log_read=True)
            else:
                out["error"] = body.get("code") or body.get("message") or f"HTTP {resp.status}"
        except (httpc.NotSent, httpc.Unknown) as exc:
            out["error"] = f"gateway unreachable: {exc}"
        return out


def _matches(item, user_id, units, service_username, action) -> bool:
    other = item.get("other")
    if isinstance(other, str):
        try:
            other = json.loads(other)
        except ValueError:
            return False
    if not isinstance(other, dict):
        return False
    op = other.get("op") or {}
    params = op.get("params") or {}
    admin = other.get("admin_info") or {}
    try:
        return (op.get("action") == action
                and int(params.get("target_user_id")) == int(user_id)
                and int(params.get("quota")) == int(units)
                and admin.get("admin_username") == service_username)
    except (TypeError, ValueError):
        return False


def _snippet(value) -> str:
    if isinstance(value, bytes):
        text = value[:300].decode("utf-8", "replace")
    elif isinstance(value, (dict, list)):
        text = json.dumps(value, ensure_ascii=False)[:300]
    else:
        text = str(value)[:300]
    return logs.scrub_text(text)
