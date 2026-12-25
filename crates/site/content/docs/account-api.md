+++
title = "Account API"
summary = "Read your balance, usage and requests, and manage keys from your own programs, with a personal token."
group = "Apps and account API"
order = 18
updated = 2026-12-23
+++

The account API is for your account: balance, usage, requests and keys. Requests to models go to a different address with an API key. See [Quickstart](/docs/quickstart).

| What | Address | Sign in with |
|---|---|---|
| Account API | `{{ site }}/api/v1` | A personal token, `blc_pt_…` |
| Models | `{{ api }}/v1` | An API key, `sk-…` |

An API key does not work here, and a personal token does not work for models.

## Create a token

1. Open [Account, Tokens](/app/account/tokens) and create a token. You confirm with your password or your code first.
2. Give it a name and choose what it may do. See [Scopes](#scopes).
3. If it may change keys, choose its allowance. See [Allowance](#allowance).
4. Copy the token. It is shown once. If you lose it, create a new one.

Every token has an end date.

Send it in the `Authorization` header:

```bash curl
export BLANCE_TOKEN="blc_pt_..."

curl {{ site }}/api/v1/balance \
  -H "Authorization: Bearer $BLANCE_TOKEN"
```
```python requests
import os
import requests

answer = requests.get(
    "{{ site }}/api/v1/balance",
    headers={"Authorization": f"Bearer {os.environ['BLANCE_TOKEN']}"},
    timeout=30,
)
answer.raise_for_status()
print(answer.json()["free_idr_micro"] / 1_000_000, "rupiah are free")
```
```javascript fetch
const answer = await fetch("{{ site }}/api/v1/balance", {
  headers: { Authorization: `Bearer ${process.env.BLANCE_TOKEN}` },
});
if (!answer.ok) throw new Error(await answer.text());
const balance = await answer.json();
console.log(balance.free_idr_micro / 1_000_000, "rupiah are free");
```

```json Answer
{
  "balance_idr_micro": 125000000000,
  "held_idr_micro": 2880000000,
  "free_idr_micro": 122120000000,
  "running_requests": 1
}
```

Use the token only on your own server or computer. Never put it into a web page or an app for other people.

> **Money.** Removing a token stops the keys that were made with it.

The [command line](/docs/command-line){% if '/docs/desktop' not in withheld %} and the [desktop app](/docs/desktop) use the same API. They sign in through the browser and get a token of their own.{% else %} uses the same API. It signs in through the browser and gets a token of its own.{% endif %}

## Scopes

| Scope | Allows |
|---|---|
| `account:read` | Your profile, balance, usage, requests, the model list, the floor and the live stream. |
| `keys:read` | The list of keys, and the events about keys in the live stream. |
| `keys:write` | Creating and changing keys, within the allowance. This box is not ticked at first. |

Choose the fewest a program needs. A program that shows your balance needs `account:read` only.

No token can show an existing key, pay, change your password, e-mail address or notices, or manage Telegram, tokens and other devices. Do these on the website.

## Allowance

A token can never let more money be spent than you allowed. The allowance is an amount and a period (total, day, week or month) that you choose when you create a token with `keys:write`. For the command line and the desktop app it is the amount you allowed at sign-in.

- **On every key** the token may pause, delete, rename, lower the cap and add limits.
- **Only on keys it made** the token may raise the cap, resume the key and remove limits.
- Creating, raising and resuming work only while the caps of its keys, plus what its deleted keys spent in the same period, fit into the allowance.

For example, a token has an allowance of Rp 100.000 a month and has made one key with a cap of Rp 60.000 a month. It can make another key with a cap of Rp 40.000 a month, but not with Rp 50.000.

Everything else answers `403` with the code `confirm_in_browser` and the address of the page where you can confirm it.

You get an e-mail when a key is made, raised or resumed with a token. This e-mail cannot be switched off.

## Numbers, times and lists

- **Amounts** are whole numbers in micro-rupiah, in fields that end in `_idr_micro`. One rupiah is 1.000.000 micro-rupiah, so Rp 162.500 is `162500000000`. Do not use decimals: `1.5` is refused.
- **Prices** are whole rupiah per 1.000.000 tokens, in fields that end in `_idr_per_mtok`.
- **Times** are in UTC, for example `2026-12-23T07:00:00.000Z`.
- **IDs** begin with their kind: `usr_`, `key_`, `req_`. Use them as they are.
- **Lists** have the form `{"data": [...], "next_cursor": null}`. When `next_cursor` is not `null`, send it as `?cursor=` to get the next part.
- **New fields** can appear in any answer. Ignore fields and events you do not know.

## Endpoints

| Endpoint | Scope | What it does |
|---|---|---|
| `GET /me` | `account:read` | [Your profile and what the token may do](#profile) |
| `GET /balance` | `account:read` | The balance, as shown above |
| `GET /usage` | `account:read` | [Sums by day, model or key](#usage) |
| `GET /requests` | `account:read` | [Your requests, newest first](#requests) |
| `GET /requests/{id}` | `account:read` | [One request with its receipt](#requests) |
| `GET /models` | `account:read` | [Models and prices](#models) |
| `GET /floor` | `account:read` | [The numbers behind the floor of tiles](#floor) |
| `GET /live` | `account:read` | [Events as they happen](#live-events) |
| `GET /keys` | `keys:read` | [Your keys](#keys) |
| `GET /keys/{id}` | `keys:read` | One key |
| `POST /keys` | `keys:write` | [Creates a key](#create-a-key) |
| `PATCH /keys/{id}` | `keys:write` | [Changes a key](#change-a-key) |
| `DELETE /keys/{id}` | `keys:write` | [Deletes a key](#delete-a-key) |

All paths stand behind `{{ site }}/api/v1`. The values in the examples are examples.

## Profile

`GET /me`

```json Answer
{
  "id": "usr_4Tz9QwErTyUiOp12",
  "username": "budi",
  "display_name": "Budi",
  "email": "budi@example.com",
  "time_zone": "Asia/Jakarta",
  "language": "en",
  "country": "ID",
  "scopes": ["account:read", "keys:read"],
  "device": null
}
```

`device` is `null` for a personal token.

## Usage

`GET /usage?from=2026-12-16&to=2026-12-23&group_by=model`

`group_by` is `day`, `model` or `key`. Days begin at 00:00 in the time zone of your account. The day in `to` is not included: to count today, send the date of tomorrow. `from` and `to` in the answer are the exact times that were counted.

```json Answer
{
  "from": "2026-12-15T17:00:00.000Z",
  "to": "2026-12-22T17:00:00.000Z",
  "time_zone": "Asia/Jakarta",
  "total": {
    "requests": 5114,
    "failed": 15,
    "input_tokens": 4363000,
    "cached_tokens": 1204000,
    "output_tokens": 1143200,
    "cost_idr_micro": 143900000000
  },
  "groups": [
    {
      "id": "example-model-large",
      "name": "Example Large",
      "requests": 1204,
      "failed": 3,
      "input_tokens": 2408000,
      "cached_tokens": 1204000,
      "output_tokens": 361200,
      "cost_idr_micro": 121300000000
    },
    {
      "id": "example-model",
      "name": "Example",
      "requests": 3910,
      "failed": 12,
      "input_tokens": 1955000,
      "cached_tokens": 0,
      "output_tokens": 782000,
      "cost_idr_micro": 22600000000
    }
  ]
}
```

`input_tokens` is all input. `cached_tokens` is the part of it that was read from the prompt cache. `output_tokens` is all output, thinking included.

## Requests

`GET /requests?limit=20` gives a list, newest first. Add `failed=1` to see only requests that failed, and `cursor` for the next part.

`GET /requests/{id}` gives one request with its receipt. Use it when a connection broke and you want to know what the request cost. The ID is in the header `x-request-id` of the answer from the model.

```json Answer
{
  "request": {
    "id": "req_0a1B2c3D4e5F6g7H",
    "at": "2026-12-23T07:00:00.000Z",
    "key_id": "key_7Kq2mZ0aBcDeFgHi",
    "key_name": "my-app",
    "model": "example-model",
    "endpoint": "messages",
    "streamed": true,
    "state": "ok",
    "http_status": 200,
    "error_code": null,
    "input_tokens": 1204,
    "cached_tokens": 0,
    "output_tokens": 312,
    "cost_idr_micro": 5995140,
    "held_idr_micro": 0,
    "first_token_ms": 640,
    "total_ms": 4180,
    "estimated": false
  },
  "lines": [
    { "kind": "input", "tokens": 1204, "rate_idr_per_mtok": 2445, "cost_idr_micro": 2943780 },
    { "kind": "output", "tokens": 312, "rate_idr_per_mtok": 9780, "cost_idr_micro": 3051360 }
  ],
  "long_price": false,
  "thinking_tokens": 0,
  "held_first_idr_micro": 24684720,
  "held_last_idr_micro": 24684720,
  "returned_idr_micro": 18689580,
  "limit_asked": 1024,
  "limit_sent": 1024,
  "stop_reason": "end_turn"
}
```

A list contains only the part `request` of each entry.

- `lines` is the arithmetic: for most lines, tokens × price = cost. All lines add up to `cost_idr_micro`. The kinds are `input`, `cache_write_5m`, `cache_write_1h`, `cache_read` and `output`.
- Three kinds carry only a cost, and their tokens and price are 0. `request` is a fixed price per request. `parts` is what single parts of the answer cost beyond the lines above, when the model's maker prices them one by one. `not_charged` is below zero: tokens that were used, but not charged, because key and balance did not have that much left.
- `held_first_idr_micro` was held when the request started. `returned_idr_micro` is the part that was not used.
- `limit_sent` is lower than `limit_asked` when the answer was shortened to what you could pay.
- `estimated` is `true` when the model's maker did not report the numbers and we counted them.
- `endpoint` is `messages`, `chat`, `responses` or `embeddings`.

`state` says how the request ended, and what that costs:

| `state` | Meaning | Cost |
|---|---|---|
| `running` | It is running. | `cost_idr_micro` is what is held. |
| `ok` | It finished. | The tokens used. |
| `cut` | The model's maker ended it early. | The input, and the output until then. |
| `left` | Your program disconnected. | The input, and the output until then. |
| `stopped` | It was stopped by you or by us. | The input, and the output until then. Nothing, if `error_code` is `input_larger_than_reserved`. |
| `failed` | It ended with an error. | Nothing. |
| `lost` | Our server failed while it ran. | Nothing. |

Requests that were refused before they began are not charged and are not in this list. You see them on the page [Requests](/app/requests).

## Models

`GET /models`

```json Answer
{
  "data": [
    {
      "id": "example-model",
      "name": "Example",
      "maker": "Example Maker",
      "description": "A model for examples.",
      "context_tokens": 200000,
      "max_output_tokens": 32000,
      "input": ["text", "image"],
      "features": ["tools"],
      "endpoints": ["messages", "chat"],
      "price": {
        "input_idr_per_mtok": 2445,
        "output_idr_per_mtok": 9780,
        "cache_write_5m_idr_per_mtok": 3056,
        "cache_write_1h_idr_per_mtok": 4890,
        "cache_read_idr_per_mtok": 245
      },
      "retires_at": null,
      "available": true
    }
  ],
  "next_cursor": null
}
```

- `available` is `false` while the model is paused or its maker does not answer.
- `retires_at` is set when the maker will switch the model off.
- A model with higher prices for long input also has `long_over_tokens` and its own price for each part: `long_input_idr_per_mtok`, `long_output_idr_per_mtok`, `long_cache_write_5m_idr_per_mtok`, `long_cache_write_1h_idr_per_mtok` and `long_cache_read_idr_per_mtok`. When the input is longer than `long_over_tokens`, these prices count for the whole request.
- A model with a fixed price has `per_request_idr_micro`.

## Floor

`GET /floor` gives the numbers behind the picture on the page Home. Add `?key=key_…` for one key.

```json Answer
{
  "start": "2026-12-21T17:00:00.000Z",
  "now": "2026-12-23T07:00:00.000Z",
  "time_zone": "Asia/Jakarta",
  "opening_idr_micro": 100000000000,
  "credits": [
    { "at": "2026-12-22T03:12:00.000Z", "amount_idr_micro": 50000000000 }
  ],
  "before_idr_micro": 0,
  "days": [
    {
      "date": "2026-12-22",
      "starts_at": "2026-12-21T17:00:00.000Z",
      "spent": [{ "key_id": "key_7Kq2mZ0aBcDeFgHi", "amount_idr_micro": 16000000000 }]
    },
    {
      "date": "2026-12-23",
      "starts_at": "2026-12-22T17:00:00.000Z",
      "spent": [{ "key_id": "key_7Kq2mZ0aBcDeFgHi", "amount_idr_micro": 9000000000 }]
    }
  ],
  "held_idr_micro": 2880000000,
  "running_requests": 1,
  "free_idr_micro": 122120000000,
  "pace_idr_micro": 3571428571,
  "lasts_until": null,
  "too_early": true,
  "keys": [{ "id": "key_7Kq2mZ0aBcDeFgHi", "name": "my-app", "tile": 3 }]
}
```

The numbers add up: opening balance + credit = spending + held + free. `before_idr_micro` is spending from before the first day shown. `pace_idr_micro` is the average spending a day over the last 7 days, today included.

`lasts_until` is `null` when nothing was spent lately, when the balance lasts more than 30 days, or when it is too early to say. `too_early` is `true` while your first spending is less than two days old.

## Keys

`GET /keys` gives a list of keys. `GET /keys/{id}` gives one:

```json Answer
{
  "id": "key_7Kq2mZ0aBcDeFgHi",
  "name": "my-app",
  "kind": "normal",
  "tile": 3,
  "prefix": "sk-blc-7Kq2",
  "last4": "9fWx",
  "state": "near_cap",
  "cap_idr_micro": 100000000000,
  "cap_period": "month",
  "spent_idr_micro": 81000000000,
  "held_idr_micro": 2880000000,
  "left_idr_micro": 16120000000,
  "period_started_at": "2026-11-30T17:00:00.000Z",
  "period_ends_at": "2026-12-31T17:00:00.000Z",
  "models": null,
  "addresses": ["203.0.113.0/24"],
  "expires_at": null,
  "last_used_at": "2026-12-23T07:00:00.000Z",
  "created_at": "2026-11-20T04:30:00.000Z",
  "made_by": null,
  "version": 4
}
```

| `state` | Meaning |
|---|---|
| `blocked` | Stopped by us. Contact [support](/docs/support). |
| `paused` | Paused by you. |
| `expired` | The end date has passed. |
| `at_cap` | The key is at its cap. |
| `near_cap` | 80% or more of the cap is spent. |
| `unused` | Never used. |
| `working` | Working. |

If several are true, you see the first one in this order.

- `spent_idr_micro` is what the key spent in the current period. `left_idr_micro` is the cap less spent and held.
- `cap_period` is `total`, `day`, `week` or `month`. `total` never starts again. The others start again at 00:00 WIB, a week on Monday, a month on the 1st.
- `models` and `addresses` are `null` when the key has no such limit.
- `made_by` names the device or personal token that made the key. It is `null` for a key made on the website. `name` is `null` when that device or token ended more than 90 days ago.
- `kind` is `normal`, `playground`, `device` or `telegram`.
- `tile` is the number of the key's pattern and colour.

### Create a key

`POST /keys`

`name` and `cap_idr_micro` are required. `cap_period` is `total` if you leave it out. `models`, `addresses` and `expires_at` are optional.

```bash curl
curl {{ site }}/api/v1/keys \
  -H "Authorization: Bearer $BLANCE_TOKEN" \
  -H "Content-Type: application/json" \
  -H "Idempotency-Key: ci-key-2026-12-23" \
  -d '{"name": "ci", "cap_idr_micro": 50000000000, "cap_period": "month"}'
```
```python requests
import os
import uuid
import requests

answer = requests.post(
    "{{ site }}/api/v1/keys",
    headers={
        "Authorization": f"Bearer {os.environ['BLANCE_TOKEN']}",
        "Idempotency-Key": str(uuid.uuid4()),
    },
    json={"name": "ci", "cap_idr_micro": 50_000 * 1_000_000, "cap_period": "month"},
    timeout=30,
)
answer.raise_for_status()
secret = answer.json()["secret"]
```
```javascript fetch
const answer = await fetch("{{ site }}/api/v1/keys", {
  method: "POST",
  headers: {
    Authorization: `Bearer ${process.env.BLANCE_TOKEN}`,
    "Content-Type": "application/json",
    "Idempotency-Key": crypto.randomUUID(),
  },
  body: JSON.stringify({
    name: "ci",
    cap_idr_micro: 50_000 * 1_000_000,
    cap_period: "month",
  }),
});
if (!answer.ok) throw new Error(await answer.text());
const { secret } = await answer.json();
```

The answer has the status `201`:

```json Answer
{
  "key": {
    "id": "key_9Xb3nV5cLkJhGfDs",
    "name": "ci",
    "kind": "normal",
    "tile": 7,
    "prefix": "sk-blc-4Rt8",
    "last4": "Zq1M",
    "state": "unused",
    "cap_idr_micro": 50000000000,
    "cap_period": "month",
    "spent_idr_micro": 0,
    "held_idr_micro": 0,
    "left_idr_micro": 50000000000,
    "period_started_at": "2026-12-23T07:00:00.000Z",
    "period_ends_at": "2026-12-31T17:00:00.000Z",
    "models": null,
    "addresses": null,
    "expires_at": null,
    "last_used_at": null,
    "created_at": "2026-12-23T07:00:00.000Z",
    "made_by": { "id": "tok_4Hs9Lq2VbN7xKd0R", "name": "deploy script" },
    "version": 1
  },
  "secret": "sk-blc-..."
}
```

`secret` is the API key. Store it now: this answer is the only place where the account API shows it. You can see it again on the key's page on the website.

### Change a key

`PATCH /keys/{id}`

Send the `version` you read last, and the fields to change. Fields you leave out stay as they are. `null` removes a limit. Each change raises `version` by one, however many fields it touches. A field that stands twice in a body is refused.

```bash curl
curl -X PATCH {{ site }}/api/v1/keys/key_7Kq2mZ0aBcDeFgHi \
  -H "Authorization: Bearer $BLANCE_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"version": 4, "switch": "paused"}'
```

| Field | Value |
|---|---|
| `version` | Required. The version you read. |
| `name` | A new name. |
| `cap_idr_micro` | A new cap. |
| `cap_period` | `total`, `day`, `week` or `month`. |
| `switch` | `paused` to pause the key, `working` to resume it. |
| `stop_running` | `true` together with a pause: also stops the requests that are running. |
| `models`, `addresses` | A list, or `null` for no limit. |
| `expires_at` | A time, or `null` for no end date. |

The answer is the changed key. A change works with the next request. A pause without `stop_running` lets running requests finish, and they are charged. For stopped requests you pay for the input and for what was written until then.

If somebody changed the key since you read it, the answer is `409` with the code `version_conflict`. Read the key again and repeat your change.

### Delete a key

`DELETE /keys/{id}` answers `204`. The next request with the key is refused. A deleted key cannot be brought back.

## Create something only once

When a connection breaks, you may not know whether a key was created. Send the header `Idempotency-Key` with `POST /keys`, and a new value for each new key. Then you can send the same request again without making a second key.

| You send again within 24 hours | Answer |
|---|---|
| The same value and the same body | The same key. Its `secret` is included for 10 minutes after it was made. |
| The same, after 10 minutes | `409` with the code `already_created`. Open the key on the website to see it. |
| The same value with another body | `409` with the code `idempotency_conflict`. Nothing was made. |

A value counts only for the token that sent it.

> **Note.** This header works in the account API only. Requests to models ignore it, and each one is charged.

## Live events

`GET /live` stays open and sends events as they happen, in the format of server-sent events.

```bash curl
curl -N {{ site }}/api/v1/live \
  -H "Authorization: Bearer $BLANCE_TOKEN"
```

```text Example
event: progress
data: {"event":"progress","request_id":"req_0a1B2c3D4e5F6g7H","output_tokens":214,"cost_idr_micro":5036700}

event: balance
data: {"event":"balance","balance":{"balance_idr_micro":124994004860,"held_idr_micro":0,"free_idr_micro":124994004860,"running_requests":0}}
```

| Event | When | Fields |
|---|---|---|
| `admitted` | A request was accepted and its highest possible cost is held. | `request` |
| `first_byte` | The model began to answer. | `request_id`, `at`, `input_tokens`, `held_idr_micro` |
| `progress` | While the answer is written, at most once a second. The numbers are estimates. | `request_id`, `output_tokens`, `cost_idr_micro` |
| `settled` | The request ended and its cost is known. | `request` |
| `refused` | A request was refused before it began. It was not charged. | `request_id`, `key_id`, `at`, `code`, `model` |
| `key_state` | A key was made, changed or stopped, or works again. | `key` |
| `key_deleted` | A key was deleted. | `key_id` |
| `balance` | The balance changed. | `balance` |
| `payment_state` | A payment changed its state. | `order_id`, `state`, `amount_idr` in whole rupiah |
| `resync` | You may have missed events. | None |

`request`, `key` and `balance` have the forms shown above.

- After `resync`, and every time you connect again, read what you show again with the other endpoints.
- A comment line, which starts with a colon, comes every 15 seconds. If nothing comes for longer, connect again.
- Every stream ends after 30 minutes. Connect again.
- A token can have 3 streams open, and an account 10.
- When the token is removed, its streams close.

## Limits

| Calls in one minute | For one account |
|---|---|
| Reading: profile, balance, models, keys, one request | 300 |
| Adding up: `GET /usage`, `GET /requests`, `GET /floor` | 120 |
| Changing or deleting a key | 60 |
| Making a key | 20 |
| Connecting to `GET /live` | 30 |

All programs, devices and tokens of an account share these numbers. Over a limit you get 429 [`rate_limited`](/docs/errors#rate_limited), and `retry-after` says how many seconds to wait.

## Errors

An error has a code, a sentence and the request ID:

```json Example
{
  "error": {
    "code": "confirm_in_browser",
    "message": "Raise the cap on the website.",
    "param": "cap_idr_micro",
    "details": {
      "url": "{{ site }}/app/keys/key_7Kq2mZ0aBcDeFgHi"
    }
  },
  "request_id": "req_0a1B2c3D4e5F6g7H"
}
```

Decide by `code`, not by the sentence. `param` names the field, and `details` holds facts for your program. Both can be missing.

What to do for each code is on the page [Errors](/docs/errors#all-codes). These codes come only from the account API:

- About the token: [`token_invalid`](/docs/errors#token_invalid), [`scope_missing`](/docs/errors#scope_missing), [`confirm_in_browser`](/docs/errors#confirm_in_browser), [`too_many_attempts`](/docs/errors#too_many_attempts)
- About a key: [`cap_required`](/docs/errors#cap_required), [`too_many_keys`](/docs/errors#too_many_keys), [`version_conflict`](/docs/errors#version_conflict)
- About `Idempotency-Key`: [`idempotency_conflict`](/docs/errors#idempotency_conflict), [`already_created`](/docs/errors#already_created)
