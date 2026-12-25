+++
title = "Quickstart"
summary = "From an account to your first request: credit, a key and a few lines of code. If you already use an SDK, two settings change."
group = "Get started"
order = 2
updated = 2026-12-23
+++

## Create an account

{% if open.sign_up %}[Create an account](/signup) with your e-mail address. We send a code to that address. Type it in to finish.{% else %}New accounts are created by our team at the moment. Write to [{{ support }}](mailto:{{ support }}) to ask for one.{% endif %}

## Add credit

{% if open.pay %}Open [Money](/app/money), choose an amount and a way to pay. The smallest amount is {{ pay.min }}. You pay exactly the amount you choose, and the same amount is added to your balance. If you have a top-up code, redeem it on the same page.{% else %}Online payment is not available at the moment. Write to [{{ support }}](mailto:{{ support }}) and we tell you how to buy credit. If you have a top-up code, redeem it on the page [Money](/app/money).{% endif %}

## Create a key

Open [Keys](/app/keys) and select **New key**. Give the key a name and a cap, then select **Create key**. The cap is the most this key can ever spend, for example {{ keys.default_cap }}. You can change it later.

Copy the key and put it in an environment variable, not in your code:

```bash macOS and Linux
export BLANCE_API_KEY="YOUR_API_KEY"
```

```powershell Windows PowerShell
$env:BLANCE_API_KEY = "YOUR_API_KEY"
```

You can show the key again later on its page, after you confirm with your password or a code.

## Install an SDK

Skip this step if you use curl.

```bash python openai
pip install openai
```

```bash javascript openai
npm install openai
```

```bash python anthropic
pip install anthropic
```

```bash javascript anthropic
npm install @anthropic-ai/sdk
```

## Send a request

The samples use `{{ example_model }}`. You can put the ID of another chat model from the [price list](/docs/models#prices) in its place. The Anthropic samples need a Claude or an OpenAI model.

```bash curl
curl {{ api }}/v1/chat/completions \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "max_tokens": 2048,
    "messages": [{"role": "user", "content": "Say hello in Indonesian."}]
  }'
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
    max_tokens=2048,
    messages=[{"role": "user", "content": "Say hello in Indonesian."}],
)
print(completion.choices[0].message.content)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const completion = await client.chat.completions.create({
  model: "{{ example_model }}",
  max_tokens: 2048,
  messages: [{ role: "user", content: "Say hello in Indonesian." }],
});
console.log(completion.choices[0].message.content);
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
for block in message.content:
    if block.type == "text":
        print(block.text)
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
for (const block of message.content) {
  if (block.type === "text") console.log(block.text);
}
```

Save the JavaScript samples as a file that ends in `.mjs`, so that Node.js accepts `import` and `await` at the top level.

## Look at what it cost

Open [Requests](/app/requests). The newest row is the request you sent. Its page shows the tokens, the price, the cost, and how much was held while it ran.

## Change code that already works

Keep your code and change two lines, the base URL and the key. You also need a model ID from our [price list](/docs/models#prices).

```diff python openai
 client = OpenAI(
-    api_key=os.environ["OPENAI_API_KEY"],
+    base_url="{{ api }}/v1",
+    api_key=os.environ["BLANCE_API_KEY"],
 )
```

```diff javascript openai
 const client = new OpenAI({
-  apiKey: process.env.OPENAI_API_KEY,
+  baseURL: "{{ api }}/v1",
+  apiKey: process.env.BLANCE_API_KEY,
 });
```

```diff python anthropic
 client = Anthropic(
-    api_key=os.environ["ANTHROPIC_API_KEY"],
+    base_url="{{ api }}",
+    api_key=os.environ["BLANCE_API_KEY"],
 )
```

```diff javascript anthropic
 const client = new Anthropic({
-  apiKey: process.env.ANTHROPIC_API_KEY,
+  baseURL: "{{ api }}",
+  apiKey: process.env.BLANCE_API_KEY,
 });
```

The OpenAI SDKs need `/v1` at the end of the base URL. The Anthropic SDKs need the address without it.

## If the request fails

| Status and code | What to do |
|---|---|
| 401 `invalid_api_key` | The key is missing, mistyped or deleted. Check that the whole key was copied. |
| 402 `credit_balance_exhausted` | The balance is too small for this request. Add credit, or ask for a shorter answer. |
| 402 `api_key_spend_limit_exceeded` | The key has too little left under its cap. Raise the cap. |
| 404 `model_not_found` | Compare the model ID with the [price list](/docs/models#prices). |

You were not charged in any of these cases. All codes are listed in [Errors](/docs/errors).
