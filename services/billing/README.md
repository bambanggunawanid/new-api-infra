# Billing service

Sells account credit in rupiah (Tripay or Duitku: QRIS, virtual accounts, e-wallets) and,
when switched on, in crypto (OxaPay). It credits the customer's gateway account exactly once
per paid order, and it guards key creation so that every customer key has a spend cap.

Python 3.12, standard library only. It runs on the stock `python:3.12-alpine` image with this
directory mounted read-only at `/app` and its SQLite database in `/data` (compose service
`billing`, address `172.30.0.50`, no published port).

```
browser ─ web door (edge-proxy :8080) ─ /api/pay/*, POST|PUT /api/token/ ─► billing :8090 ─► gateway :3000
provider servers ─ web door ─ /api/pay/webhook/<provider> ─────────────────► billing :8090 ─► provider API (read-back)
operator ─ ops-proxy :8082 (tailnet) ─ /api/billing/* ─────────────────────► billing :8091
```

## How a payment becomes credit

1. The customer's browser calls `POST /api/pay/orders`. The service checks the session with the
   gateway (`GET /api/user/self`), validates the amount and limits, writes the order (`created`),
   then asks the provider for a checkout page (`pending`). Units are computed now and stored:
   `units = (rupiah * 500000 + rate - 1) // rate`.
2. The provider calls `/api/pay/webhook/<provider>`. The signature is checked over the raw
   bytes, then the service reads the transaction back from the provider with its own
   credentials. Only when the read-back says paid, for this order id and this exact amount,
   does the order become `paid`. A webhook alone never moves money.
3. One credit worker moves `paid → crediting` (committed, time T) and calls
   `POST /api/user/manage {"action":"add_quota","mode":"add"}` once with the service account's
   token. A clear success makes it `credited`; a clear refusal puts it back to `paid` with
   backoff (or `needs_review` when the account no longer exists).
4. No clear answer (timeout, 5xx, cut connection): the worker reads the gateway's admin log
   (`GET /api/log/?type=1&username=…&start_timestamp=T-5`) for a row by the service account
   with this customer and this many units. Found: `credited`. Not found: the order stays
   `crediting` and the log is read again after 15 and 45 seconds (a paused gateway can write
   a queued credit after answering the first read); still not found: `needs_review` for the
   operator. The credit call is never repeated automatically.
5. A poller (every `BILLING_POLL_SECONDS`) reads open orders from the provider (callbacks get
   lost), expires overdue ones, keeps checking expired and cancelled orders for 24 hours
   (late payments are credited), settles stuck `crediting` orders and re-checks the log for
   `needs_review` orders whose credit outcome was unknown.

States: `created → pending → paid → crediting → credited`, side exits `failed`, `expired`,
`cancelled`, `needs_review`, `reversed`, `closed`. Every change is a row in `order_events`.

- `cancelled` is the customer's cancel: the provider checkout may still be paid, and a late
  payment is credited. `closed` is an operator's decision (resolve `cancel`): final, never
  polled; a payment reported for it later raises an alert and credits nothing. Only another
  operator decision (resolve `credit` or `mark_credited`) reopens it.
- `failed`: the payment page could not be made, or the provider reported the payment itself
  as failed (Tripay `FAILED`; Duitku `02` before the order's deadline). Customers see which
  (`failure`: `start` or `payment`). `expired`: time ran out.
- `reversed`: some or all of the credit was taken back; `reversed_units` adds up every
  take-back, up to the order's units.
- The daily maximum counts every order that is or may become credit, and cancelled, expired
  or failed orders while their checkout can still be paid (until 15 minutes after
  `expires_at`). The per-customer creation limit is used only by orders that pass every check.

Crypto: invoices are priced in rupiah. `paid` with a shortfall or excess of at most 1 % is
credited in full; anything else (larger difference, `underpaid` after expiry, accepted by hand
in the OxaPay dashboard) goes to `needs_review` with what arrived recorded. Crypto is refused
for visitors whose `CF-IPCountry` is in `CRYPTO_BLOCK_COUNTRIES`, or is unknown, and needs the
notice to be accepted. Nothing personal is sent to OxaPay.

## Endpoints

Answers use the gateway's envelope: `{"success":true,"data":…}` or
`{"success":false,"message":"…","code":"UPPER_SNAKE"}`. 401 means only "session not valid".

Public port 8090 (the web door proxies these):

| Method, path | Auth | Notes |
|---|---|---|
| `GET /api/pay/config` | none | packs, limits, rate, methods (`bank` with `picker`, `crypto` with `allowed`, `notice`), `needs_email`; signed in: `email_hint`, `daily_left_idr` |
| `GET /api/pay/channels?amount_idr=` | customer | Tripay channels usable for that amount (cached 10 min): `code, name, group, icon_url, min_idr, max_idr, needs_phone`; `[]` for other providers |
| `POST /api/pay/orders` | customer | `{amount_idr, method:"bank"\|"crypto", channel?, email?, phone?, accept_crypto_notice?, rate?}` |
| `GET /api/pay/orders?page=&size=` | customer | own orders, newest first |
| `GET /api/pay/orders/{id}` | customer | own order; a pending order is re-read from the provider when the last read is older than 15 s |
| `POST /api/pay/orders/{id}/cancel` | customer | `created`/`pending` only; a later valid payment is still credited |
| `POST /api/pay/webhook/tripay\|duitku\|oxapay` | signature | answers: Tripay `{"success":true}`, Duitku `OK`, OxaPay `ok`; bad signature: Tripay 200 `{"success":false}`, Duitku 401, OxaPay 400 |
| `POST /api/token/`, `PUT /api/token/` | customer (checked by the gateway) | key guard: refuses `unlimited_quota`, a missing or non-integer cap (a new key needs a cap above 0), groups other than `""`/`default`, duplicate field names and other spellings of a field (`Unlimited_Quota`: the gateway's Go JSON reader ignores case); otherwise forwards the checked fields only, serialised again, never the client's bytes |
| `GET /healthz` | none | `{"ok":true}` when the database opens |

Error codes a page may see: `AUTH_UNAUTHORIZED`, `ACCOUNT_DISABLED`, `RATE_MISMATCH` (409),
`METHOD_INVALID`, `METHOD_UNAVAILABLE`, `AMOUNT_INVALID`, `AMOUNT_TOO_LOW`, `AMOUNT_TOO_HIGH`,
`DAILY_LIMIT`, `TOO_MANY_OPEN_ORDERS` (409), `CHANNEL_REQUIRED`, `CHANNEL_INVALID`,
`EMAIL_REQUIRED`, `EMAIL_INVALID`, `PHONE_REQUIRED` (a channel with `needs_phone`), `PHONE_INVALID`,
`CRYPTO_NOT_ALLOWED` (403),
`CRYPTO_NOTICE_REQUIRED`, `NOT_FOUND`, `NOT_CANCELLABLE` (409), `RATE_LIMITED` (429),
`PROVIDER_UNAVAILABLE` (502), `GATEWAY_UNAVAILABLE` (503), `KEY_CAP_REQUIRED`,
`KEY_GROUP_NOT_ALLOWED`, `BAD_REQUEST`, `REQUEST_TOO_LARGE` (413).

Operator port 8091 (ops-proxy only; the caller's gateway session must have role 10 or more):

| Method, path | Notes |
|---|---|
| `GET /api/billing/summary?days=` | totals, by day (WIB), by provider and method, counts by status, `needs_review`, `alerts`. Totals and days carry `units` (paid for), `credited_units` (credit customers hold from payments: added less taken back), `reversed_units` and `uncredited_units` (paid, not on the balance) |
| `GET /api/billing/orders?status=&q=&provider=&page=&size=` | `status` may be a comma list, or `alert`; `q` matches order id, username, provider reference, user id |
| `GET /api/billing/orders/{id}` | order, `events`, stored provider `payloads` (personal data masked) |
| `POST /api/billing/orders/{id}/recheck` | provider read-back now (or the log lookup for an unknown credit) |
| `POST /api/billing/orders/{id}/resolve` | `{action:"credit"\|"mark_credited"\|"cancel", note}` for `needs_review`, `paid`, `expired` (`cancel` makes the order `closed`), and `credit`/`mark_credited` for `closed`. `credit` on an order whose earlier credit call got no answer first reads the gateway log again: a late credit found there settles the order as `credited` without a second call; an unreadable log gives 503 `GATEWAY_UNAVAILABLE` |
| `POST /api/billing/orders/{id}/reverse` | `{units, current_balance_units, note}`: subtracts `min(units, current_balance_units)` from a `credited` or partly `reversed` order, at most what is left of its units; clears a refund alert |
| `POST /api/billing/orders/{id}/clear-alert` | `{note}`: the operator handled the order's alert; status unchanged, recorded in the trail. The same cause does not raise the alert again |
| `GET /api/billing/status` | modes, providers, rate, token check, poller and worker times, queue sizes; never a secret |

## Environment

| Variable | Default | Meaning |
|---|---|---|
| `BILLING_GATEWAY_TOKEN` | | Service account's access token (`nap_…`, scopes `user:write` and `log:read` only). Secret |
| `BILLING_SERVICE_USERNAME` | | Username of that role-10 account (used to recognise its log rows) |
| `BILLING_GATEWAY_URL` | `http://172.30.0.10:3000` | Gateway on the bridge |
| `BILLING_DB_PATH` | `/data/billing.db` | SQLite file (WAL) |
| `BILLING_BIND`, `BILLING_PUBLIC_PORT`, `BILLING_OPERATOR_PORT` | `0.0.0.0`, `8090`, `8091` | Listeners |
| `BILLING_POLL_SECONDS` | `60` | Poller interval |
| `BILLING_LOG_LEVEL` | `info` | `debug`, `info`, `warning`, `error` |
| `BILLING_FORCE_IPV4` | `true` | Provider calls over IPv4 only (Tripay whitelists the egress address) |
| `WEB_HOSTNAME` | | Apex host; provider URLs are `https://<host>/api/pay/webhook/<provider>` and `https://<host>/pay/return/?o=<id>` |
| `PAY_IDR_PER_USD` | `16300` | Rupiah per gateway dollar; must equal `web/config.js currency.rate` |
| `PAY_PROVIDER` | `none` | `none`, `tripay` or `duitku` |
| `PAY_PACKS_IDR` | `50000,100000,250000,500000` | Pack buttons |
| `PAY_MIN_IDR`, `PAY_MAX_IDR` | `20000`, `5000000` | Per order |
| `PAY_DAILY_MAX_IDR` | `10000000` | Per customer, rolling 24 hours (open and paid orders count) |
| `PAY_MAX_OPEN_ORDERS` | `3` | Unpaid orders per customer |
| `PAY_ORDER_TTL_MIN` | `60` | Order lifetime (15 to 1440; Tripay channels accept exactly 60 at both ends) |
| `PAY_TERMS_VERSION` | `1` | Echoed by `/api/pay/config` |
| `TRIPAY_MODE`, `TRIPAY_MERCHANT_CODE`, `TRIPAY_API_KEY`, `TRIPAY_PRIVATE_KEY` | `sandbox` | Keys are secrets |
| `TRIPAY_CHANNELS` | `QRIS,QRIS2,BRIVA,BNIVA,MANDIRIVA,BCAVA,PERMATAVA,OVO,DANA,SHOPEEPAY` | Offered when active at Tripay |
| `DUITKU_MODE`, `DUITKU_MERCHANT_CODE`, `DUITKU_API_KEY` | `sandbox` | Key is a secret |
| `DUITKU_SIGNATURE_VERSION` | `1` | `1` or `2`; stored per order, callbacks are checked with the order's version |
| `CRYPTO_ENABLED` | `false` | Off: no crypto method, the OxaPay webhook answers 404 |
| `CRYPTO_PROVIDER`, `OXAPAY_MODE`, `OXAPAY_MERCHANT_KEY` | `oxapay`, `sandbox` | Key is a secret (it also signs webhooks) |
| `CRYPTO_MIN_IDR` | `50000` | Crypto minimum |
| `CRYPTO_BLOCK_COUNTRIES` | `ID` | Two-letter codes, comma separated |
| `CRYPTO_ALLOW_UNKNOWN_COUNTRY` | `false` | Allow crypto when `CF-IPCountry` is missing, `XX` or `T1` (sandbox only) |
| `CRYPTO_NOTICE_VERSION` | `1` | Stored with each crypto order with the acceptance time |
| `BILLING_TEST_BASE_URLS` | | Sandbox only: JSON map of provider base URLs (mock providers). Refused unless every provider mode is `sandbox` |
| `PAY_SANDBOX_SKIP_READBACK` | `false` | Sandbox only: trust callbacks without a read-back (Tripay's callback tester). Refused unless every mode is `sandbox` |

The service refuses to start while the configuration has an error. Values are trimmed and
surrounding quotes removed, because a stray newline in a key breaks every signature.

## Command line

```sh
python -m billing serve                 # what the container runs
python -m billing selftest              # configuration check, no network; exit 1 on an error
python -m billing show-config           # configuration with every secret shown as (set)/(empty)
python -m billing list-orders [--status needs_review,paid] [--limit 50]
python -m billing credit-check TU-20261220-7K3QF9   # order, events, matching gateway log rows
python -m billing credit-audit --since 20261220T031500+0700   # after a gateway restore: credits missing from it
```

On the server: `docker exec newapi-billing python -m billing list-orders --status needs_review`.

## Tests

```sh
cd services/billing
python -m unittest discover            # about 90 tests, no network, about a minute
```

They cover the signature vectors published in the provider briefs (Tripay request and callback,
Duitku v1 and v2 request and callback, OxaPay webhook), unit arithmetic, the state table,
exactly-once credit with repeated callbacks, forged callbacks, read-backs that disagree on
amount, status or order id, unknown outcomes settled from the log or sent to review, the key
guard, configuration rules and amount limits. They start the real service against
`mocks/fake_gateway.py` and `mocks/mock_providers.py` on loopback ports.

## Running against the mocks

```sh
cd services/billing
python mocks/fake_gateway.py &                       # :3999, service token nap_service_token_for_tests
MOCK_PORT=18099 MOCK_CALLBACK_BASE=http://127.0.0.1:18090 python mocks/mock_providers.py &
BILLING_GATEWAY_URL=http://127.0.0.1:3999 BILLING_GATEWAY_TOKEN=nap_service_token_for_tests \
BILLING_SERVICE_USERNAME=billing-svc BILLING_DB_PATH=/tmp/billing.db BILLING_BIND=127.0.0.1 \
BILLING_PUBLIC_PORT=18090 BILLING_OPERATOR_PORT=18091 WEB_HOSTNAME=example.com PAY_PROVIDER=tripay \
TRIPAY_MERCHANT_CODE=T0001 TRIPAY_API_KEY=DEV-mock-api-key TRIPAY_PRIVATE_KEY=mock-private-key \
BILLING_TEST_BASE_URLS='{"tripay":"http://127.0.0.1:18099/tripay"}' python -m billing serve &

curl -s -X POST localhost:3999/_fake/users -d '{"username":"demo","token":"tok-demo"}'
curl -s -X POST localhost:18090/api/pay/orders -H 'Authorization: Bearer tok-demo' \
  -d '{"amount_idr":100000,"method":"bank","channel":"QRIS2","email":"demo@example.com"}'
curl -s -X POST localhost:18099/_mock/orders/<order id>/set -d '{"status":"paid","times":2}'
curl -s localhost:3999/_fake/state        # one credit, one log row
```

In the compose sandbox, run the mock as its own container on the bridge with
`MOCK_CALLBACK_BASE=http://172.30.0.50:8090` and set `BILLING_TEST_BASE_URLS` to its address.
The mock's control endpoints (`/_mock/...`) are documented at the top of
`mocks/mock_providers.py`; they can mark an order paid, expired, underpaid, failed or refunded,
fire or replay its callback, forge one, or make the provider fail.

## Before going live with a provider

- Tripay: whitelist the server's egress IPv4 address; register the callback URL
  `https://<WEB_HOSTNAME>/api/pay/webhook/tripay`; set fees to "merchant pays"; make one
  authenticated `transaction/create` in sandbox.
- Duitku: run the first-hour checks in `duitku.md` section 17; keep signature version 1 until
  version 2 is confirmed in the sandbox.
- OxaPay: accept USDT and USDC only; run the test plan in `crypto.md` section 4.14 and check
  that the read-back of an IDR invoice has `amount` and `currency` as expected.
- All: a Cloudflare WAF skip rule for `/api/pay/webhook/`; one real payment of the smallest
  amount per method.
