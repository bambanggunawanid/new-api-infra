"""Outbound HTTP with explicit timeouts and a clear "was the request sent?" answer.

The credit worker must know whether a failure happened before the request left (safe to
retry) or after (outcome unknown, never retried). urllib hides that difference, so this
module drives http.client directly: connect() is separate from sending.
"""

import http.client
import json
import socket
import ssl
from dataclasses import dataclass
from urllib.parse import urlencode, urlsplit

MAX_RESPONSE = 2 * 1024 * 1024
_ssl_context = ssl.create_default_context()


class NotSent(Exception):
    """The request never reached the server (DNS, refused, connect timeout, TLS failure)."""


class Unknown(Exception):
    """The request was sent; no complete answer came back (timeout, reset, cut body)."""


@dataclass
class Response:
    status: int
    headers: dict
    body: bytes

    def json(self):
        try:
            return json.loads(self.body.decode("utf-8"), parse_constant=_no_constants)
        except (UnicodeDecodeError, ValueError):
            return None

    def header(self, name, default=""):
        return self.headers.get(name.lower(), default)


def _no_constants(name):
    raise ValueError(f"invalid JSON constant {name}")


class _IPv4HTTPSConnection(http.client.HTTPSConnection):
    # Tripay whitelists the server's egress address; an IPv6 route would be refused (critique 2.2).
    def connect(self):
        infos = socket.getaddrinfo(self.host, self.port, socket.AF_INET, socket.SOCK_STREAM)
        last = None
        for family, socktype, proto, _, addr in infos:
            sock = socket.socket(family, socktype, proto)
            sock.settimeout(self.timeout)
            try:
                sock.connect(addr)
            except OSError as exc:
                sock.close()
                last = exc
                continue
            self.sock = self._context.wrap_socket(sock, server_hostname=self.host)
            return
        raise last or OSError("no IPv4 address")


def request(method, url, *, body=None, headers=None, timeout=15.0, query=None,
            force_ipv4=False) -> Response:
    parts = urlsplit(url)
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise NotSent(f"bad URL scheme for {parts.scheme}")
    path = parts.path or "/"
    q = parts.query
    if query:
        extra = urlencode(query)
        q = f"{q}&{extra}" if q else extra
    if q:
        path = f"{path}?{q}"
    port = parts.port
    if parts.scheme == "https":
        cls = _IPv4HTTPSConnection if force_ipv4 else http.client.HTTPSConnection
        conn = cls(parts.hostname, port or 443, timeout=timeout, context=_ssl_context)
    else:
        conn = http.client.HTTPConnection(parts.hostname, port or 80, timeout=timeout)
    if isinstance(body, str):
        body = body.encode("utf-8")
    hdrs = {"Accept": "application/json", "User-Agent": "billing-service/1"}
    hdrs.update(headers or {})
    if body is not None:
        hdrs["Content-Length"] = str(len(body))
    try:
        conn.connect()
    except (OSError, ssl.SSLError, http.client.HTTPException) as exc:
        conn.close()
        raise NotSent(f"{type(exc).__name__}: {exc}") from None
    try:
        conn.request(method, path, body=body, headers=hdrs)
        resp = conn.getresponse()
        data = resp.read(MAX_RESPONSE + 1)
        if len(data) > MAX_RESPONSE:
            raise Unknown("response too large")
        headers_out = {k.lower(): v for k, v in resp.getheaders()}
        return Response(resp.status, headers_out, data)
    except Unknown:
        raise
    except (OSError, http.client.HTTPException) as exc:
        raise Unknown(f"{type(exc).__name__}: {exc}") from None
    finally:
        conn.close()


def get_json(url, *, headers=None, query=None, timeout=15.0, force_ipv4=False) -> Response:
    return request("GET", url, headers=headers, query=query, timeout=timeout, force_ipv4=force_ipv4)


def post_json(url, payload, *, headers=None, timeout=15.0, force_ipv4=False) -> Response:
    body = json.dumps(payload, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
    hdrs = {"Content-Type": "application/json"}
    hdrs.update(headers or {})
    return request("POST", url, body=body, headers=hdrs, timeout=timeout, force_ipv4=force_ipv4)
