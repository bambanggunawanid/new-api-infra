"""The one interface every payment provider adapter fills.

  list_methods(amount)                -> list of channels, or [] when the provider's own page picks
  create_payment(order, channel, contact) -> Created
  read_status(order)                  -> Status  (authenticated, server-to-server)
  verify_callback(raw_body, headers, version_for) -> Callback  (raises SignatureError)

Nothing here credits anything: the order module decides, and only after read_status agrees.
"""

from dataclasses import dataclass, field

# Normalised provider states.
PENDING = "pending"
PAID = "paid"
EXPIRED = "expired"
FAILED = "failed"
REFUNDED = "refunded"
UNDERPAID = "underpaid"
MANUAL = "manual"
UNKNOWN = "unknown"


class ProviderError(Exception):
    """A provider call failed. `sent` tells whether the request may have reached the provider."""

    def __init__(self, message, *, sent=True, status=None):
        super().__init__(message)
        self.sent = sent
        self.status = status


class SignatureError(Exception):
    pass


@dataclass
class Created:
    provider_ref: str
    checkout_url: str
    expires_at: int
    raw: dict = field(default_factory=dict)


@dataclass
class Status:
    state: str
    order_id: str
    amount: object  # int when the provider's amount is a whole rupiah figure, else None
    provider_ref: str
    raw_status: str
    raw: dict = field(default_factory=dict)
    received: dict = None
    currency_ok: bool = True


@dataclass
class Callback:
    order_id: str
    provider_ref: str
    status: str
    raw: dict = field(default_factory=dict)
    received: dict = None
    ignore: bool = False  # authentic but not about an invoice (for example an OxaPay payout)


class Provider:
    name = ""
    picker = False

    def list_methods(self, amount: int) -> list:
        return []

    def create_payment(self, order: dict, channel, contact: dict) -> Created:
        raise NotImplementedError

    def read_status(self, order: dict) -> Status:
        raise NotImplementedError

    def verify_callback(self, raw_body: bytes, headers, version_for) -> Callback:
        raise NotImplementedError

    def callback_from_body(self, cb: Callback, order: dict) -> Status:
        """Sandbox-only shortcut (PAY_SANDBOX_SKIP_READBACK): the callback itself as the status."""
        raise NotImplementedError

    # How to answer the provider's server.
    def ack(self):
        raise NotImplementedError

    def nack_signature(self):
        raise NotImplementedError

    def nack_retry(self):
        raise NotImplementedError

    def nack_ignore(self):
        """Authentic but nothing for us to do; stop the provider from retrying."""
        return self.ack()


def headers_get(headers, name, default=""):
    if headers is None:
        return default
    value = headers.get(name)
    if value is None:
        lname = name.lower()
        for k, v in headers.items():
            if k.lower() == lname:
                return v
        return default
    return value
