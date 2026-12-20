"""Integer-only money arithmetic. Floats never touch an amount.

One gateway "USD" is 500 000 quota units. Units are rounded up so the site never shows
less credit than was paid, and they are computed once, when the order is created.
"""

from decimal import Decimal, InvalidOperation

UNITS_PER_USD = 500_000


def units_for(rupiah: int, rate: int) -> int:
    if not isinstance(rupiah, int) or isinstance(rupiah, bool) or rupiah <= 0:
        raise ValueError("rupiah must be a positive integer")
    if not isinstance(rate, int) or isinstance(rate, bool) or rate <= 0:
        raise ValueError("rate must be a positive integer")
    return (rupiah * UNITS_PER_USD + rate - 1) // rate


def rupiah_text(amount: int) -> str:
    """Rp 1.234.567, the Indonesian grouping the site uses everywhere."""
    sign = "-" if amount < 0 else ""
    return "Rp " + sign + f"{abs(int(amount)):,}".replace(",", ".")


def strict_int(value):
    """A JSON integer, or None. Booleans, floats and strings are refused on purpose."""
    if isinstance(value, bool) or not isinstance(value, int):
        return None
    return value


def exact_whole(value):
    """Provider amounts arrive as numbers or strings ("100000", "100000.00", 100000.0).

    Returns the integer when the value is a whole number, else None. Decimal parsing keeps
    "100000.01" from silently matching 100000.
    """
    if isinstance(value, bool) or value is None:
        return None
    if isinstance(value, int):
        return value
    try:
        d = Decimal(str(value).strip())
    except (InvalidOperation, ValueError):
        return None
    if not d.is_finite() or d != d.to_integral_value():
        return None
    return int(d)


def to_decimal(value):
    if isinstance(value, bool) or value is None:
        return None
    try:
        d = Decimal(str(value).strip())
    except (InvalidOperation, ValueError):
        return None
    return d if d.is_finite() else None
