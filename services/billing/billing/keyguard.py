"""Key guard: every customer key must carry a spend cap (BUILD 3.5).

The web door sends POST /api/token/ and PUT /api/token/ here. A request that would create or
leave a key without a positive integer cap, or put it in a group other than the default one,
is refused. Anything else is forwarded to the gateway with the customer's own Authorization,
and the gateway's answer is returned unchanged.

What is forwarded is the checked object, serialised again, never the client's bytes. The
gateway reads the body with Go's encoding/json, which matches field names without regard to
case (with Unicode simple folding, so "ſ" is "s" and the Kelvin sign is "k") and lets the last
of two equal names win. A body that Python reads one way could therefore be read another way
by the gateway ("Unlimited_Quota", or "unlimited_quota" twice). Refusing duplicate names and
names that fold onto a field, and sending only the exact field names we checked, means the
gateway sees exactly what was checked.
"""

import json

from . import httpc

REFUSE_CAP = (400, {"success": False, "message": "Every key needs a spend cap.", "code": "KEY_CAP_REQUIRED"})
REFUSE_GROUP = (400, {"success": False, "message": "Keys can only use the default group.",
                      "code": "KEY_GROUP_NOT_ALLOWED"})
BAD_BODY = (400, {"success": False, "message": "The request could not be read.", "code": "BAD_REQUEST"})
BAD_NAMES = (400, {"success": False, "message": "The request names a field twice, or in another spelling.",
                   "code": "BAD_REQUEST"})

# The token fields a customer may send (new-api model.Token and controller tokenRequest json
# tags). Everything else is either ignored by the gateway or not for customers (auto_groups
# only applies to the "auto" group, which is refused).
FIELDS = ("id", "name", "remain_quota", "unlimited_quota", "expired_time", "model_limits_enabled",
          "model_limits", "allow_ips", "group", "cross_group_retry", "status", "allow_user_quota_query")
# A status change (pause, resume) carries only these; the gateway applies only the status.
STATUS_FIELDS = ("id", "status")
# Names the gateway reads, but that we never forward. A name that folds onto one of these is
# refused like one that folds onto a forwarded field, so nothing can be smuggled past the check.
GATEWAY_NAMES = FIELDS + ("auto_groups", "key", "user_id", "used_quota", "created_time",
                          "accessed_time", "deletedat")


def fold(name: str) -> str:
    """A key under which every spelling Go's encoding/json would accept for `name` collides.

    str.casefold covers Go's simple folding (including U+017F and U+212A) and folds a little
    more (for example "ß" to "ss"); folding too much only refuses more, never less.
    """
    return name.casefold()


_FOLDED = {fold(n): n for n in GATEWAY_NAMES}


class _Duplicate(ValueError):
    pass


def _pairs(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise _Duplicate(key)
        out[key] = value
    return out


def guard(body: bytes, status_only: bool, method: str = "POST"):
    """(refusal, None) or (None, the bytes to forward).

    A new key needs a positive cap. An edit may carry 0: the console sends the remaining
    cap unchanged when a customer renames a key that has used all of it, and a zero cap is
    still a cap.
    """
    try:
        data = json.loads(body.decode("utf-8"), parse_constant=_refuse_constant, object_pairs_hook=_pairs)
    except _Duplicate:
        return BAD_NAMES, None
    except (UnicodeDecodeError, ValueError):
        return BAD_BODY, None
    if not isinstance(data, dict):
        return BAD_BODY, None
    for key in data:
        known = _FOLDED.get(fold(key))
        if known is not None and known != key:
            # Another spelling of a field the gateway reads: refused, not guessed at.
            return BAD_NAMES, None
    allowed = STATUS_FIELDS if status_only else FIELDS
    clean = {k: v for k, v in data.items() if k in allowed}
    if not status_only:
        if clean.get("unlimited_quota") not in (None, False):
            return REFUSE_CAP, None
        cap = clean.get("remain_quota")
        floor = 0 if method == "PUT" else 1
        if isinstance(cap, bool) or not isinstance(cap, int) or cap < floor:
            return REFUSE_CAP, None
        if clean.get("group") not in (None, "", "default"):
            return REFUSE_GROUP, None
        # Say it in so many words, whatever the gateway's default is.
        clean["unlimited_quota"] = False
    return None, json.dumps(clean, separators=(",", ":")).encode("ascii")


def check(body: bytes, status_only: bool, method: str = "POST"):
    """None when the request may pass, else (http_status, envelope)."""
    return guard(body, status_only, method)[0]


def _refuse_constant(name):
    raise ValueError(name)


def forward(gateway_url, method, path_qs, body: bytes, headers):
    """Returns (status, content_type, body) from the gateway, or a 502 envelope.

    `body` must be the bytes guard() returned, not the client's."""
    out_headers = {"Content-Type": "application/json"}
    for name in ("Authorization", "X-Forwarded-For", "X-Real-IP", "User-Agent", "Accept-Language"):
        value = headers.get(name)
        if value:
            out_headers[name] = value
    try:
        resp = httpc.request(method, gateway_url + path_qs, body=body, headers=out_headers, timeout=15)
    except (httpc.NotSent, httpc.Unknown):
        payload = {"success": False, "message": "The service is restarting. Try again in a few seconds.",
                   "code": "GATEWAY_UNAVAILABLE"}
        return 502, "application/json", json.dumps(payload).encode("utf-8")
    return resp.status, resp.header("content-type", "application/json"), resp.body
