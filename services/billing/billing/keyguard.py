"""Key guard: every customer key must carry a spend cap (BUILD 3.5).

The web door sends POST /api/token/ and PUT /api/token/ here. A request that would create or
leave a key without a positive integer cap, or put it in a group other than the default one,
is refused; anything else is forwarded byte for byte to the gateway with the customer's own
Authorization, and the gateway's answer is returned unchanged.
"""

import json

from . import httpc

REFUSE_CAP = (400, {"success": False, "message": "Every key needs a spend cap.", "code": "KEY_CAP_REQUIRED"})
REFUSE_GROUP = (400, {"success": False, "message": "Keys can only use the default group.",
                      "code": "KEY_GROUP_NOT_ALLOWED"})
BAD_BODY = (400, {"success": False, "message": "The request could not be read.", "code": "BAD_REQUEST"})


def check(body: bytes, status_only: bool, method: str = "POST"):
    """None when the request may pass, else (http_status, envelope).

    A new key needs a positive cap. An edit may carry 0: the console sends the remaining
    cap unchanged when a customer renames a key that has used all of it, and a zero cap is
    still a cap.
    """
    if status_only:
        # Status changes (pause, resume) carry no cap; the gateway applies only the status.
        return None
    try:
        data = json.loads(body.decode("utf-8"), parse_constant=_refuse_constant)
    except (UnicodeDecodeError, ValueError):
        return BAD_BODY
    if not isinstance(data, dict):
        return BAD_BODY
    if data.get("unlimited_quota") not in (None, False):
        return REFUSE_CAP
    cap = data.get("remain_quota")
    floor = 0 if method == "PUT" else 1
    if isinstance(cap, bool) or not isinstance(cap, int) or cap < floor:
        return REFUSE_CAP
    group = data.get("group")
    if group not in (None, "", "default"):
        return REFUSE_GROUP
    return None


def _refuse_constant(name):
    raise ValueError(name)


def forward(gateway_url, method, path_qs, body: bytes, headers):
    """Returns (status, content_type, body) from the gateway, or a 502 envelope."""
    out_headers = {"Content-Type": headers.get("Content-Type") or "application/json"}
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
