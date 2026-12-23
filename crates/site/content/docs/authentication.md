+++
title = "Authentication and keys"
summary = "Every request carries an API key. Every key has a cap in rupiah, and it can be limited to models, addresses and an end date."
group = "Get started"
order = 3
updated = 2026-12-23
+++

## Send your key

Send the key in a header. Both forms work on every path:

| Header | Who sends it |
|---|---|
| `Authorization: Bearer YOUR_API_KEY` | The OpenAI SDKs, the current Anthropic SDKs, curl |
| `x-api-key: YOUR_API_KEY` | Older Anthropic SDKs and some tools |

If a request carries both headers with two different keys of ours, it is refused with 401. Do not put a key in an address.

A new key starts with `sk-blc-` and has 45 characters. If you scan your code for secrets, this expression finds it:

```text Regular expression
\bsk-blc-[0-9A-Za-z]{38}\b
```

## Create a key

Open [Keys](/app/keys) and select **Create key**. A key needs a name and a cap. Everything else is optional. You can show the key again later on its page, after you type your password or a sign-in code. An account can have up to {{ keys.max }} keys.

The page Try, the command line, the desktop app and the Telegram bot use keys of their own. You see them in the same list, each with its own cap.

## Cap

The cap is the most a key can spend, in rupiah. Every key has one. There is no key without a cap.

A key never spends more than its cap, also when it sends many requests at the same moment. Before a request starts, we hold the most it can cost. If the key does not have that much left, the request gets a lower answer limit or is refused before anything is sent to the model. [What is held](/docs/billing#what-is-held) explains it with an example.

You choose how the cap counts:

| Period | The cap counts | It starts again |
|---|---|---|
| Total (default) | everything the key ever spends | never |
| Day | one day | at 00:00 WIB |
| Week | one week | on Monday at 00:00 WIB |
| Month | one month | on the 1st at 00:00 WIB |

- The periods follow WIB for everybody, also when your account shows another time zone.
- A request belongs to the period in which it started, even if it ends in the next one.
- A new cap works from the next request. You can lower it below what is already spent. The key then stops until you raise the cap or the period starts again.
- From 80% spent the list shows the key as near its cap.

## Other limits on a key

| Limit | What it does | Answer when it does not fit |
|---|---|---|
| Models | Only the chosen models can be used. `GET /v1/models` lists only those. | 403 [`model_not_allowed`](/docs/errors#model_not_allowed) |
| Addresses | Only requests from the listed IP addresses or ranges are accepted, for example `203.0.113.0/24`. Up to 50 entries. | 403 [`ip_not_allowed`](/docs/errors#ip_not_allowed) |
| End date | The key works until the end of that day in your account's time zone. | 401 [`key_expired`](/docs/errors#key_expired) |

We check the address your request arrives from. An `X-Forwarded-For` header that you send has no effect. For IPv6, enter the /64 range of your network, because single addresses change.

## Pause and delete

- **Pause** refuses every new request with 403 [`key_paused`](/docs/errors#key_paused) until you resume the key. Requests that are already running finish, unless you tick the box that stops them too.
- **Delete** cannot be undone. The key answers 401 from then on, and its running requests are stopped. What it has spent stays in your list of requests.

## What a refused key answers

| Status | Code | Cause | What to do |
|---|---|---|---|
| 401 | [`invalid_api_key`](/docs/errors#invalid_api_key) | Missing, mistyped or deleted | Copy the whole key, or create a new one |
| 401 | [`key_expired`](/docs/errors#key_expired) | The end date has passed | Move or remove the end date |
| 402 | [`api_key_spend_limit_exceeded`](/docs/errors#api_key_spend_limit_exceeded) | The key has too little left under its cap | Raise the cap, or wait for the next period |
| 402 | [`credit_balance_exhausted`](/docs/errors#credit_balance_exhausted) | The balance is too small | Add credit |
| 403 | [`key_paused`](/docs/errors#key_paused) | You paused it | Resume it |
| 403 | [`key_blocked`](/docs/errors#key_blocked) | Our team stopped it | Contact support |
| 403 | [`account_on_hold`](/docs/errors#account_on_hold) | The account is on hold | Contact support |

None of these requests is charged. Do not send them again before you have changed something: the answer stays the same.

## Keys and your balance

All keys pay from one balance. A cap does not set money aside for its key. A request needs both: enough left under the cap and enough balance. If the caps of your keys add up to more than your balance, requests stop at whichever runs out first.

The list of models also answers when the balance is empty.

## Keep keys secret

- Call the API from your server. The API accepts requests from browsers, but a key in a web page or a mobile app can be read by every visitor.
- Read the key from an environment variable or a secret store.
- Use one key for each app, with its own cap. You can then stop one app without stopping the others.

> **Money.** Whoever has your key can spend up to its cap, and you pay for it. A cap for a day, a week or a month counts for each period. If a key has leaked, [pause or delete it at once](/docs/support#if-a-key-leaks).
