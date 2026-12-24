+++
title = "Changelog"
summary = "Changes to models, prices, limits and how the API behaves."
group = "Help"
order = 19
updated = 2026-12-23
+++

{% if moved_on %}Did you use the service before {{ moved_on }}? Read [what changes for you](#the-new-system).

{% endif %}## Models and prices

{{ change_log() }}

## The API and the programs

### First version

The service opened with these parts:

- The API for [chat completions](/docs/chat-completions), [Messages](/docs/messages), [Responses](/docs/responses) and [embeddings](/docs/embeddings)
- An [account API](/docs/account-api) with personal tokens
{% if released.cli %}- A [command line](/docs/command-line), with setup for [coding tools](/docs/coding-tools)
{% endif %}{% if released.telegram %}- A [Telegram bot](/docs/telegram) for balance and notices
{% endif %}{% if released.desktop %}- A [desktop app](/docs/desktop)
{% endif %}{% if moved_on %}
{# Shown only when customers of an earlier system were moved over. "moved_on" is the date of that day. Without it the page
   says nothing about an earlier system. Before the section is used, compare it with the report of the import. #}
## The new system

Since {{ moved_on }} the service runs on a new system. Your code keeps working with the same base URL and the same key. Some answers are different. This entry lists what to check.

### What stays

- **Keys.** Your keys stay valid. You do not need to replace them. New keys begin with `sk-blc-`.
- **Balance.** Your balance was carried over in rupiah. A balance below zero now starts at zero.
- **Caps.** Each key keeps its cap and what it has spent. Limits on models and addresses and end dates stay too. If we could not read the limits of a key, or if it had no cap, the key is paused: look at the page [Keys](/app/keys).
- **Sign-in.** Your user name and password stay the same. User names are now written in lower case.

### What to do once

Sign in to the website. If your account has no e-mail address, you are asked for one. Your keys keep working in the meantime.

You are also asked for your country, because some makers offer their models only in certain countries. Until you answer, requests to their models are refused with [`country_not_supported`](/docs/errors#country_not_supported).

### What was not carried over

Earlier requests, receipts and top-up codes that were not redeemed are not in the new system.

[OWNER: what customers with an unused top-up code, or who need an earlier receipt, should do.]

### Caps and balance are exact

A key can no longer pass its cap, and your balance can no longer go below zero. Before a request starts, the most it can cost is held. When it ends, you pay what it really cost, and the rest is free again.

- A request can be refused although some credit is left, when its highest possible cost does not fit.
- When your balance or cap is too small for the answer you ask for, the output limit can be lowered to what you can pay. The header `x-blance-max-tokens` tells you the limit. See [Lowered answer limit](/docs/limits#lowered-answer-limit).
- A cap can now start again every day, week or month. Your earlier caps stay as they were: they count everything the key spends.

See [What is held](/docs/billing#what-is-held).

### Errors have new codes

If your code checks the status or the code of an error, change it:

| Situation | Before | Now |
|---|---|---|
| The key is at its cap | 401, or 403 `pre_consume_token_quota_failed` | 402 [`api_key_spend_limit_exceeded`](/docs/errors#api_key_spend_limit_exceeded) |
| The balance is too low | 403 `insufficient_user_quota` | 402 [`credit_balance_exhausted`](/docs/errors#credit_balance_exhausted) |
| Running requests hold the credit | Did not exist | 429 [`credit_reserved`](/docs/errors#credit_reserved) |
| The key is paused | 401 | 403 [`key_paused`](/docs/errors#key_paused) |
| The key has expired | 401 | 401 [`key_expired`](/docs/errors#key_expired) |
| The key is wrong or deleted | 401 | 401 [`invalid_api_key`](/docs/errors#invalid_api_key) |
| The key may not use this address | 403 `access_denied` | 403 [`ip_not_allowed`](/docs/errors#ip_not_allowed) |
| The key may not use this model | 403 without a code | 403 [`model_not_allowed`](/docs/errors#model_not_allowed) |
| Too many requests | 429 `rate_limit_exceeded` | 429 [`rate_limited`](/docs/errors#rate_limited) or [`too_many_running`](/docs/errors#too_many_running) |
| Wrong method | 404 | 405 [`method_not_allowed`](/docs/errors#method_not_allowed) |

`error.type` now has the values of the format you use, OpenAI or Anthropic. Amounts in messages are in rupiah, and messages are always in English.

### Other changes

- **Request ID.** It is in the headers `x-request-id` and `request-id`. The header `X-Oneapi-Request-Id` is gone.
- **Streams that break.** A stream that is cut off now ends with an error event, without `data: [DONE]`. See [When a stream breaks](/docs/streaming#when-a-stream-breaks).
- **Quiet streams.** When an answer that has begun is silent for 15 seconds, a `ping` or a comment line comes.
- **Request size.** A request can be up to 32 MB. It was 25 MB.
- **Limits per account.** There are now limits on requests a minute and on running requests. See [Limits and timeouts](/docs/limits).
- **Key header.** `x-api-key` works on every path, not only on Messages and Models.
- **Token counting.** `POST /v1/messages/count_tokens` works for Claude models and is free.
- **Fields that are refused.** Parts of a request that cannot be priced in advance, such as tools that run at the model's maker, are refused with [`feature_not_offered`](/docs/errors#feature_not_offered). The message names the part.
- **Endpoints that are gone.** `/v1/completions`, images, audio, moderations and rerank answer 404 [`endpoint_not_offered`](/docs/errors#endpoint_not_offered).
{% endif %}
