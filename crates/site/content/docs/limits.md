+++
title = "Limits and timeouts"
summary = "How many requests you can send, how large they may be, when an answer limit is lowered, and how long the API waits."
group = "Guides"
order = 13
updated = 2026-12-23
+++

## Requests per minute

| Limit | For one account | Code when you are over it |
|---|---|---|
| Requests per minute | {{ limits.per_minute }} | 429 [`rate_limited`](/docs/errors#rate_limited) |
| Requests running at the same time | {{ limits.running }} | 429 [`too_many_running`](/docs/errors#too_many_running) |
| Calls of [`count_tokens`](/docs/messages#count-tokens) per minute | {{ limits.count_per_minute }} | 429 [`rate_limited`](/docs/errors#rate_limited) |

- **Before your first payment** the limits are lower: {{ limits.new_per_minute }} requests per minute and {{ limits.new_running }} running.
- The limits count for the whole account. More keys do not raise them.
- A stream counts as running until it ends.
- There is also a limit on tokens per minute, so that one account cannot use up a model for everybody. It depends on the maker of the model and answers with [`rate_limited`](/docs/errors#rate_limited).
- Very many requests from one network can be refused with 429 before they reach the API.
- A 429 carries `retry-after`, the number of seconds to wait. The SDKs follow it. A refused request is not charged.

Follow `retry-after` in your code and do not build on fixed numbers. The limits can change. If you need more, contact [support](/docs/support).

## Lowered answer limit

Before a request starts, we hold the most it can cost. The larger part is often the answer: a model may write up to the limit you set with `max_tokens`, `max_completion_tokens` or `max_output_tokens`. If the money left does not cover a long answer, we lower the limit and send the request anyway.

The rules:

1. A limit of up to 8.192 tokens is not lowered as long as the money left can pay for it.
2. A longer limit is lowered to a third of the output that the money left could pay for, but not below 8.192 tokens as long as these can be paid. That leaves room for your other requests.
3. The limit is never set below 4.096 tokens, or below your own limit if that is smaller. If not even that can be paid, the request is refused with 402 before it is sent.
4. A thinking budget (`budget_tokens`) is never changed. The limit always covers the budget plus 4.096 tokens, or your own limit if that is smaller. If that cannot be paid, the request is refused.

"The money left" is the smaller of two amounts: what the key has left under its cap, and your balance. What running requests hold is already taken off both.

[Billing and credit](/docs/billing#a-long-answer-limit) shows a lowered limit with numbers.

### How you notice it

- The header `x-blance-max-tokens` has the limit that was used.
- If the answer reaches that limit, it ends like every answer at its limit: `finish_reason` is `length`, `stop_reason` is `max_tokens`, or `status` is `incomplete`.
- The page of the request then says from which number to which number the limit was lowered, and why.

### Never twice in a row

If an answer was cut because we had lowered its limit, and the next request of the same key within two minutes would have to be lowered again, that request is refused with 402. The message says where the last answer was cut, and whether the key or the account has too little left. A request that fits without lowering runs as usual. Without this rule a tool could ask for the rest again and again and pay for each try.

### If you set no limit

Every request has an answer limit. If you do not send one, we use the model's usual limit and name it in `x-blance-max-tokens`. On `/v1/messages` you have to send `max_tokens` yourself.

Set the limit to what you need. A smaller limit holds less money, so more requests can run side by side. For coding tools that ask for very long answers see [Coding tools](/docs/coding-tools).

## Request size

| Limit | Value |
|---|---|
| Body of a request | 32 MB. For a body sent with gzip the unpacked size counts. It may be at most 20 times as large as the packed body, plus 1 MB. |
| Time for the body to arrive | 60 seconds, plus 1 second for every 256 KB |
| Tools in one request | 2.000 |
| Fields at the top level | 100 |

A larger body answers 413 [`request_too_large`](/docs/errors#request_too_large). A body that arrives too slowly answers 408 [`request_timeout`](/docs/errors#request_timeout). If you upload several very large bodies at the same moment, some can get 503 [`busy`](/docs/errors#busy). Try those again after a second.

Base64 makes a file about a third larger. A file of 23 MB fills nearly the whole body. Send images by address when you can.

How long a conversation may be depends on the model. The [price list](/docs/models#prices) and `GET /v1/models` name the size. When it is too long, you get 400 with the message of the model's maker.

## Timeouts

| Case | What happens |
|---|---|
| A stream has not begun after 90 seconds | We send status 200, and then a sign of life every 15 seconds. See [Silence](/docs/streaming#silence). |
| A stream that has begun is silent for 15 seconds | We send a sign of life. |
| The model sends nothing for 300 seconds during a stream | The stream ends with an error. |
| A request without streaming | The model has up to 15 minutes to answer. If we convert the request to another format, it ends with an error when the model sends nothing for 300 seconds. |
| Any request | It ends after 60 minutes at the latest. You pay for the input and for what was written until then. |
| Your program takes nothing from us for 60 seconds | We treat it as gone and stop the request. |

### Long answers without streaming

An answer without streaming comes in one piece at the end. If it takes longer than 90 seconds, we send the status 200 and then one space every 15 seconds, so that no connection on the way is closed for silence. The spaces stand before the JSON. Every JSON reader ignores them, the SDKs included.

If the model fails after that point, we close the connection without a complete answer. Your client sees a connection error, or in Node.js a `TypeError` with the text `terminated`, and the request costs nothing. With [streaming](/docs/streaming) you see such an error as a clear message, so stream long answers.

Set the timeout of your client to at least 600 seconds, the default of the SDKs. If your client gives up earlier, you pay for the input and for what the model wrote until then.

## Connections

Keep connections open and use them again. A new connection costs time at every request. The SDKs do this as long as you use one client object for all requests.
