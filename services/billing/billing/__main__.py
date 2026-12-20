"""Command line: python -m billing <command>

  serve                 run the service (the container's command)
  selftest              validate the configuration without any network call
  show-config           print the configuration with secrets replaced by (set)/(empty)
  list-orders           recent orders: [--status S[,S]] [--limit N]
  credit-check ORDER    show an order, its events, and the gateway log rows that prove a credit
  credit-audit --since STAMP
                        after the gateway database was restored: every order credited since
                        STAMP (unix seconds, or a backup stamp such as 20261220T031500+0700)
                        whose credit is not in the gateway's log, i.e. is missing from the balance
"""

import json
import os
import sys
import time

from . import config as config_mod
from . import logs


def _print(obj):
    print(json.dumps(obj, indent=2, ensure_ascii=False, default=str))


def cmd_selftest(cfg) -> int:
    report = {"ok": not cfg.errors, "errors": cfg.errors, "warnings": cfg.warnings}
    directory = os.path.dirname(os.path.abspath(cfg.db_path))
    if not os.path.isdir(directory):
        report["warnings"] = report["warnings"] + [f"Database directory {directory} does not exist here."]
    elif not os.access(directory, os.W_OK):
        report["warnings"] = report["warnings"] + [f"Database directory {directory} is not writable here."]
    _print(report)
    return 0 if not cfg.errors else 1


def _db(cfg):
    from .db import Database
    db = Database(cfg.db_path)
    if not os.path.exists(cfg.db_path):
        print(f"No database at {cfg.db_path}.", file=sys.stderr)
        sys.exit(1)
    return db


def cmd_list_orders(cfg, args) -> int:
    status, limit = "", 20
    it = iter(args)
    for a in it:
        if a == "--status":
            status = next(it, "")
        elif a == "--limit":
            limit = int(next(it, "20"))
        else:
            print(f"Unknown option {a}", file=sys.stderr)
            return 2
    db = _db(cfg)
    where, params = "", []
    statuses = [s for s in status.split(",") if s]
    if statuses:
        where = "WHERE status IN (" + ",".join("?" * len(statuses)) + ")"
        params = statuses
    rows = db.query(f"SELECT id, status, username, user_id, provider, method, amount_idr, units, "
                    f"provider_ref, created_at, last_error FROM orders {where} "
                    f"ORDER BY created_at DESC LIMIT ?", (*params, max(1, min(limit, 1000))))
    for r in rows:
        created = time.strftime("%Y-%m-%d %H:%M", time.gmtime(r["created_at"] + 7 * 3600))
        line = (f"{r['id']}  {r['status']:<12} {created} WIB  {r['provider']:<6} {r['method']:<6} "
                f"Rp {r['amount_idr']:>10,}  {r['units']:>12,} units  {r['username']} (#{r['user_id']})")
        if r["last_error"]:
            line += f"  last error: {logs.scrub_text(r['last_error'])[:120]}"
        print(line.replace(",", "."))
    if not rows:
        print("No orders.")
    return 0


def cmd_credit_check(cfg, args) -> int:
    if len(args) != 1:
        print("Usage: python -m billing credit-check <order id>", file=sys.stderr)
        return 2
    from .gateway import Gateway, GatewayDown
    from .orders import for_operator
    db = _db(cfg)
    row = db.one("SELECT * FROM orders WHERE id = ?", (args[0],))
    if not row:
        print("No such order.", file=sys.stderr)
        return 1
    order = dict(row)
    events = [dict(r) for r in db.query("SELECT at, from_status, to_status, actor, note FROM order_events "
                                        "WHERE order_id = ? ORDER BY id", (order["id"],))]
    out = {"order": for_operator(order), "events": events}
    since = int(order["credit_started_at"] or order["paid_at"] or order["created_at"]) - 5
    if not cfg.gateway_token:
        out["gateway_log"] = "BILLING_GATEWAY_TOKEN is empty; cannot read the gateway log."
    else:
        gw = Gateway(cfg.gateway_url, cfg.gateway_token, cfg.service_username)
        try:
            rows = gw.find_quota_log(order["username"], order["user_id"], order["units"], since)
            out["gateway_log"] = {"since": since, "matching_rows": [{"log_id": i, "created_at": t} for i, t in rows],
                                  "claimed_by_this_order": order["credit_log_id"]}
        except GatewayDown as exc:
            out["gateway_log"] = f"could not read the gateway log: {exc}"
    _print(out)
    return 0


def _parse_stamp(text):
    """Unix seconds, or the stamp in a backup file name (YYYYmmddTHHMMSS+zzzz)."""
    import datetime
    text = (text or "").strip()
    if text.isdigit():
        return int(text)
    for fmt in ("%Y%m%dT%H%M%S%z", "%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%d %H:%M:%S%z"):
        try:
            return int(datetime.datetime.strptime(text, fmt).timestamp())
        except ValueError:
            continue
    return None


def cmd_credit_audit(cfg, args) -> int:
    """Orders credited since a restored gateway snapshot, checked against the gateway's log.

    A restored one-api.db no longer holds the credits added after its snapshot, but billing.db
    still says "Credit added" for those orders and nothing credits them again. This lists
    them; add each missing credit by hand (operator console, Customers, Add credit) with the
    order id in the note. Exit code 1 when any credit is missing or could not be checked.
    """
    since = None
    it = iter(args)
    for a in it:
        if a == "--since":
            since = _parse_stamp(next(it, ""))
        else:
            print(f"Unknown option {a}", file=sys.stderr)
            return 2
    if since is None:
        print("Usage: python -m billing credit-audit --since <unix seconds | YYYYmmddTHHMMSS+zzzz>", file=sys.stderr)
        return 2
    if not cfg.gateway_token:
        print("BILLING_GATEWAY_TOKEN is empty; cannot read the gateway log.", file=sys.stderr)
        return 2
    from .gateway import Gateway, GatewayDown
    db = _db(cfg)
    gw = Gateway(cfg.gateway_url, cfg.gateway_token, cfg.service_username)
    # A minute of margin: a credit whose call started just before the snapshot may have been
    # written just after it.
    rows = db.query("SELECT * FROM orders WHERE status IN ('credited', 'reversed') AND credited_at >= ? "
                    "ORDER BY credited_at, id", (since - 60,))
    missing = unknown = 0
    used = set()
    for r in rows:
        order = dict(r)
        when = time.strftime("%Y-%m-%d %H:%M", time.gmtime(order["credited_at"] + 7 * 3600))
        head = (f"{order['id']}  credited {when} WIB  {order['units']:>12,} units  "
                f"Rp {order['amount_idr']:>10,}  {order['username']} (#{order['user_id']})").replace(",", ".")
        hand = db.one("SELECT 1 FROM order_events WHERE order_id = ? AND to_status = 'credited' "
                      "AND actor LIKE 'operator:%' LIMIT 1", (order["id"],))
        if hand:
            unknown += 1
            print(f"{head}  CHECK BY HAND: recorded as credited by an operator; look in the customer's history")
            continue
        start = int(order["credit_started_at"] or order["paid_at"] or order["credited_at"]) - 5
        try:
            found = gw.find_quota_log(order["username"], order["user_id"], order["units"], start)
        except GatewayDown as exc:
            unknown += 1
            print(f"{head}  NOT CHECKED: {exc}")
            continue
        # One log row proves one credit: two orders of the same size for the same customer
        # need two rows.
        free = sorted({i for i, _ in found} - used)
        pick = order["credit_log_id"] if order["credit_log_id"] in free else (free[0] if free else None)
        if pick is not None:
            used.add(pick)
            print(f"{head}  ok (gateway log row {pick})")
        else:
            missing += 1
            print(f"{head}  MISSING: add {order['units']} units by hand, note \"re-credit {order['id']} after restore\"")
    print(f"{len(rows)} credited since the stamp; {missing} missing, {unknown} to check by hand.")
    return 1 if missing or unknown else 0


def main(argv=None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv or argv[0] in ("-h", "--help", "help"):
        print(__doc__)
        return 0
    command, args = argv[0], argv[1:]
    cfg = config_mod.load()
    logs.set_level(cfg.log_level)
    if command == "selftest":
        return cmd_selftest(cfg)
    if command == "show-config":
        _print({"config": cfg.redacted(), "errors": cfg.errors, "warnings": cfg.warnings})
        return 0
    if command == "list-orders":
        return cmd_list_orders(cfg, args)
    if command == "credit-check":
        return cmd_credit_check(cfg, args)
    if command == "credit-audit":
        return cmd_credit_audit(cfg, args)
    if command == "serve":
        if cfg.errors:
            logs.error("config_invalid", errors=cfg.errors)
            return 2
        from .app import run
        return run(cfg)
    print(f"Unknown command {command!r}.\n{__doc__}", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
