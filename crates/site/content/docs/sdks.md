+++
title = "SDKs and compatibility"
summary = "Use the official OpenAI and Anthropic SDKs with our base URL and your key. Headers, retries and timeouts are explained here."
group = "Get started"
order = 4
updated = 2026-12-23
+++

## Base URLs

The OpenAI SDKs and compatible tools need `{{ api }}/v1`. The Anthropic SDKs and compatible tools need `{{ api }}` without `/v1`.

If you mix the two forms up, the request still works: a doubled `/v1/v1` and a missing `/v1` are treated as the right path, for every endpoint. Correct the address anyway.

## Set up a client

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});
```

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});
```

## Environment variables

The SDKs also read their settings from the environment. Existing code then works without a change, apart from the model ID.

```bash openai
export OPENAI_BASE_URL="{{ api }}/v1"
export OPENAI_API_KEY="YOUR_API_KEY"
```

```bash anthropic
export ANTHROPIC_BASE_URL="{{ api }}"
export ANTHROPIC_API_KEY="YOUR_API_KEY"
```

For Claude Code, Codex and other coding tools see [Coding tools](/docs/coding-tools).

## Versions

The samples in this documentation are written for these versions:

| SDK | Version |
|---|---|
| `openai` for Python | 3.76.1 |
| `openai` for Node.js | 7.82.1 |
| `anthropic` for Python | 2.25.0 |
| `@anthropic-ai/sdk` for Node.js | 1.25.0 |

SDKs that speak only Google's Gemini format do not work here.

## Headers you send

| Header | What happens |
|---|---|
| `Authorization`, `x-api-key` | Your key. It is never sent on to the maker of the model. |
| `anthropic-version` | Reaches Claude models. If it is missing, we send `2023-06-01`. |
| `anthropic-beta` | Reaches Claude models with all its values. We can add `thinking-token-count-2026-05-13`, so that we know how much an answer cost that breaks while the model thinks. Thinking deltas of a stream then carry `estimated_tokens`. |
| `openai-beta` | Reaches OpenAI models. |
| `Content-Encoding` | `gzip` is accepted for request bodies. |
| `x-blance-receipt: 1` | Asks for the cost with the answer. See [Cost with the answer](#cost-with-the-answer). |
| `OpenAI-Organization`, `OpenAI-Project`, `Idempotency-Key` and others | No effect. |

## Headers you get back

| Header | Meaning |
|---|---|
| `request-id`, `x-request-id` | The ID of this request. Both hold the same value, because each SDK family reads another one. |
| `x-blance-max-tokens` | The answer limit that was really used. It is there when the limit is lower than you asked, and when you did not send one. See [Lowered answer limit](/docs/limits#lowered-answer-limit). |
| `x-blance-ignored` | Names of fields that we accepted but could not pass on, for example `prompt_cache_key`. |
| `retry-after` | How many seconds to wait before you try again. |
| `x-should-retry` | `false` when trying again cannot help. The SDKs follow it. |
| `server-timing` | How long our own steps and the model took, in milliseconds. |

Headers of the model's maker, such as its rate limits, are not passed on. They would describe our account, not yours.

This is how you read our headers with an SDK:

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

raw = client.chat.completions.with_raw_response.create(
    model="{{ example_model }}",
    messages=[{"role": "user", "content": "Say hello in Indonesian."}],
)
print("Request:", raw.headers.get("x-request-id"))
print("Answer limit:", raw.headers.get("x-blance-max-tokens"))
completion = raw.parse()
print(completion.choices[0].message.content)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const { data, response } = await client.chat.completions
  .create({
    model: "{{ example_model }}",
    messages: [{ role: "user", content: "Say hello in Indonesian." }],
  })
  .withResponse();
console.log("Request:", response.headers.get("x-request-id"));
console.log("Answer limit:", response.headers.get("x-blance-max-tokens"));
console.log(data.choices[0].message.content);
```

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

raw = client.messages.with_raw_response.create(
    model="{{ example_model }}",
    max_tokens=2048,
    messages=[{"role": "user", "content": "Say hello in Indonesian."}],
)
print("Request:", raw.headers.get("request-id"))
# None when the limit you asked for was used.
print("Answer limit:", raw.headers.get("x-blance-max-tokens"))
message = raw.parse()
print(message.stop_reason)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

const { data, response } = await client.messages
  .create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages: [{ role: "user", content: "Say hello in Indonesian." }],
  })
  .withResponse();
console.log("Request:", response.headers.get("request-id"));
// null when the limit you asked for was used.
console.log("Answer limit:", response.headers.get("x-blance-max-tokens"));
console.log(data.stop_reason);
```

## Cost with the answer

Send the header `x-blance-receipt: 1` and an answer without streaming carries these headers:

| Header | Meaning |
|---|---|
| `x-blance-cost-idr-micro` | What this request cost |
| `x-blance-key-left-idr-micro` | What the key has left under its cap |
| `x-blance-input-tokens` | Input tokens, cache included |
| `x-blance-output-tokens` | Output tokens, thinking included |

Amounts are whole numbers in millionths of a rupiah: `1500000` is Rp 1,50. Your balance is not in these headers, because everybody who holds the key could read it.

A stream sends the same facts as one more event at its normal end, `event: blance_receipt`. It is the last event, on `/v1/chat/completions` behind `data: [DONE]`. Read it with your own event reader; the SDKs do not know this event. An answer that takes longer than 90 seconds without streaming comes without these headers. The [Account API](/docs/account-api) has the cost of every request.

## Retries

The official SDKs send a failed request up to two more times: after a connection error and after 408, 409, 429 and 5xx. They wait as long as `retry-after` says.

> **Money.** There is no idempotency key for model requests. Every request that reaches a model is a new request with its own cost. If your client gives up on a slow request and sends it again, both can be charged.

To avoid paying twice:

- [Stream](/docs/streaming) long answers, so that your client sees that something happens.
- Set the timeout of your client above the time your longest answer needs. The SDKs wait 600 seconds by default. For streams see [Silence](/docs/streaming#silence).
- To turn retries off, set `max_retries=0` in Python or `maxRetries: 0` in Node.js.

## Large answers without streaming

The Anthropic SDKs refuse to send a request without streaming when `max_tokens` is above about 21.000. The error comes from the SDK, not from us: "Streaming is required for operations that may take longer than 10 minutes." Use `client.messages.stream(...)` for such requests.
