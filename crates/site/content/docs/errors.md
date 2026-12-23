+++
title = "Errors"
summary = "Every error code of the API, what it means, what happened to your money and what to do next."
group = "Guides"
order = 12
updated = 2026-12-23
+++

## What an error looks like

An error has the shape of the format you use, so your SDK can read it. The code is the same in both. The status is the same too, with one exception: [`provider_busy`](#provider_busy) is 529 on `/v1/messages` and 503 elsewhere.

On `/v1/chat/completions`, `/v1/responses` and `/v1/embeddings`:

```json OpenAI shape
{
  "error": {
    "message": "This key has reached its cap.",
    "type": "insufficient_quota",
    "param": null,
    "code": "api_key_spend_limit_exceeded"
  }
}
```

On `/v1/messages`:

```json Anthropic shape
{
  "type": "error",
  "error": {
    "type": "billing_error",
    "message": "This key has reached its cap.",
    "details": {"error_code": "api_key_spend_limit_exceeded"}
  },
  "request_id": "req_7Kq2mXv9Tb4LwZ8e"
}
```

`/v1/models` uses the Anthropic shape when you send the header `anthropic-version`, and the OpenAI shape otherwise.

- Decide by the status first, then by the code. The code is `error.code` in the OpenAI shape and `error.details.error_code` in the Anthropic shape.
- Do not compare the text of `message`. It is written for people and can change.
- When a part of your request is the problem, its place is named, for example `tools[1].type`: in `error.param` in the OpenAI shape, in `error.details.param` in the Anthropic shape.

## Were you charged?

A request that was refused, or that failed before its answer began, is not charged. Three kinds of broken requests cost something:

- a stream that breaks after its first content. See [When a stream breaks](/docs/streaming#when-a-stream-breaks).
- a request that you leave yourself. See [When you leave a stream](/docs/streaming#when-you-leave-a-stream).
- a request that you or we stopped while it ran. You pay for the input and for what was written until then.

The list of [Requests](/app/requests) shows the cost of each one.

## All codes

Each row has its own address, for example `/docs/errors#rate_limited`.

{{ errors_table() }}

## Status codes

| Status | Meaning | Try again? |
|---|---|---|
| 400, 404, 405, 413, 415 | Something in the request is wrong. | No. Change the request. |
| 401, 403 | The key, the account or the place does not allow it. | No. Change the key or its limits. |
| 402 | Not enough money: the cap of the key or the balance. | No. Raise the cap, add credit, or ask for less. |
| 408 | The request did not arrive in time. | Yes. |
| 409 | Account API only: something was changed or exists already. | No. Read it again, or use a new `Idempotency-Key`. |
| 429 | Too much at once. | Yes, after `retry-after`. |
| 500 | A fault on our side. | Yes, a few times. |
| 503, 529 | The model or the service is busy or paused. | Yes, unless `x-should-retry` is `false`. |

529 is Anthropic's number for "overloaded".

## Not enough money

Four codes are about money:

| Code | What it means | What to do |
|---|---|---|
| [`api_key_spend_limit_exceeded`](#api_key_spend_limit_exceeded) | The key has too little left under its cap. | Raise the cap, or wait for the next period |
| [`credit_balance_exhausted`](#credit_balance_exhausted) | The balance is too small. | Add credit |
| [`input_larger_than_reserved`](#input_larger_than_reserved) | The model counted more input than your credit covers. | Add credit or raise the cap, then send it again |
| [`credit_reserved`](#credit_reserved) | There is enough money, but requests that are running now hold it. | Wait. What they do not use is free again when they end. |

`credit_reserved` is 429 with `retry-after`, and the SDKs repeat it by themselves. The others are 402, and the SDKs do not repeat them. None of the four is charged.

A request can be refused although some credit is left. It has to be enough for the input and a short answer. [What is held](/docs/billing#what-is-held) shows the calculation.

## Errors from the maker of the model

When the maker finds a mistake in the request, for example a conversation that is too long, you get the maker's status and its own message and code. We remove only names and IDs of our account.

When the maker refuses the content of the request, you get 403 [`provider_refused`](#provider_refused).

When the maker is overloaded or has a fault, you get one of our codes, such as [`provider_busy`](#provider_busy) or [`model_unavailable`](#model_unavailable).

## Request ID

Every answer has an ID in the headers `x-request-id` and `request-id`. Both are the same. Write it to your log, and quote it when you contact [support](/docs/support).

```bash curl
curl -i {{ api }}/v1/models \
  -H "Authorization: Bearer $BLANCE_API_KEY"
```

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

completion = client.chat.completions.create(
    model="{{ example_model }}",
    messages=[{"role": "user", "content": "Say hello in Indonesian."}],
)
print(completion._request_id)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const completion = await client.chat.completions.create({
  model: "{{ example_model }}",
  messages: [{ role: "user", content: "Say hello in Indonesian." }],
});
console.log(completion._request_id);
```

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

message = client.messages.create(
    model="{{ example_model }}",
    max_tokens=2048,
    messages=[{"role": "user", "content": "Say hello in Indonesian."}],
)
print(message._request_id)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

const message = await client.messages.create({
  model: "{{ example_model }}",
  max_tokens: 2048,
  messages: [{ role: "user", content: "Say hello in Indonesian." }],
});
console.log(message._request_id);
```

An ID that begins with `edge_` comes from the front of the service, before the request was handled. Such a request was not charged.

Requests that were refused, for example for the cap, stand in [Requests](/app/requests) as one row per key, cause and hour. For such a request tell support the key's name, the time and the code.

## Handle errors in code

```python openai
import os
import openai

client = openai.OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

try:
    completion = client.chat.completions.create(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=[{"role": "user", "content": "Say hello in Indonesian."}],
    )
    print(completion.choices[0].message.content)
except openai.APIStatusError as error:
    if error.code == "api_key_spend_limit_exceeded":
        print("Raise the cap of this key.")
    elif error.code == "credit_balance_exhausted":
        print("Add credit.")
    else:
        print(error.status_code, error.code, error.request_id)
except openai.APIConnectionError as error:
    print("No connection:", error)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

try {
  const completion = await client.chat.completions.create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages: [{ role: "user", content: "Say hello in Indonesian." }],
  });
  console.log(completion.choices[0].message.content);
} catch (error) {
  if (error instanceof OpenAI.APIConnectionError) {
    console.log("No connection:", error.message);
  } else if (error instanceof OpenAI.APIError) {
    if (error.code === "api_key_spend_limit_exceeded") {
      console.log("Raise the cap of this key.");
    } else if (error.code === "credit_balance_exhausted") {
      console.log("Add credit.");
    } else {
      console.log(error.status, error.code, error.requestID);
    }
  } else {
    throw error;
  }
}
```

```python anthropic
import os
import anthropic

client = anthropic.Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

try:
    message = client.messages.create(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=[{"role": "user", "content": "Say hello in Indonesian."}],
    )
    print("".join(b.text for b in message.content if b.type == "text"))
except anthropic.APIStatusError as error:
    if error.error_code == "api_key_spend_limit_exceeded":
        print("Raise the cap of this key.")
    elif error.error_code == "credit_balance_exhausted":
        print("Add credit.")
    else:
        print(error.status_code, error.error_code, error.request_id)
except anthropic.APIConnectionError as error:
    print("No connection:", error)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

try {
  const message = await client.messages.create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages: [{ role: "user", content: "Say hello in Indonesian." }],
  });
  for (const block of message.content) {
    if (block.type === "text") console.log(block.text);
  }
} catch (error) {
  if (error instanceof Anthropic.APIConnectionError) {
    console.log("No connection:", error.message);
  } else if (error instanceof Anthropic.APIError) {
    if (error.errorCode === "api_key_spend_limit_exceeded") {
      console.log("Raise the cap of this key.");
    } else if (error.errorCode === "credit_balance_exhausted") {
      console.log("Add credit.");
    } else {
      console.log(error.status, error.errorCode, error.requestID);
    }
  } else {
    throw error;
  }
}
```

## When to try again

The SDKs do this for you, twice for each request. If you write your own client:

1. If the header `x-should-retry` is `false`, do not try again.
2. If `retry-after` is there, wait that many seconds. It is 60 at most. One exception: 401 and 403 on `/v1/messages` carry `3600` together with `x-should-retry: false`.
3. Otherwise try 408, 429, 500, 503 and 529 again after 1 second, then 2, then 4, and stop after a few tries.
4. Do not repeat any other status.

> **Money.** Every try that reaches a model is a new request with its own cost. A try that was refused, or that failed before its answer began, costs nothing.
