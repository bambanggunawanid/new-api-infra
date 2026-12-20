"""Provider adapters, built from the configuration."""

from .duitku import Duitku
from .oxapay import OxaPay
from .tripay import Tripay


def build(cfg) -> dict:
    """Every adapter that is configured, keyed by provider name.

    Adapters stay registered even when their method is switched off for new orders, so that
    webhooks and the poller can still finish payments already in flight.
    """
    out = {}
    if cfg.tripay_merchant_code and cfg.tripay_api_key and cfg.tripay_private_key:
        out["tripay"] = Tripay(cfg)
    if cfg.duitku_merchant_code and cfg.duitku_api_key:
        out["duitku"] = Duitku(cfg)
    if cfg.oxapay_merchant_key:
        out["oxapay"] = OxaPay(cfg)
    return out
