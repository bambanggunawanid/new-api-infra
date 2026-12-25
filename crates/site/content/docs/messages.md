+++
title = "Messages"
summary = "POST /v1/messages answers a conversation in the Anthropic format. It is the native format of the Claude models."
group = "API reference"
order = 8
updated = 2026-12-23
+++

A request for a Claude model goes to the model as you wrote it. We do not rewrite your messages, tools or system text, so the prompt cache, thinking and beta features work as Anthropic describes them. What we change or refuse is listed on this page.

## Request

`POST {{ api }}/v1/messages`

```bash curl
curl {{ api }}/v1/messages \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "anthropic-version: 2026-10-21" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "max_tokens": 2048,
    "system": "Answer in one sentence.",
    "messages": [{"role": "user", "content": "What is a prepaid balance?"}]
  }'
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
    system="Answer in one sentence.",
    messages=[{"role": "user", "content": "What is a prepaid balance?"}],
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
  system: "Answer in one sentence.",
  messages: [{ role: "user", content: "What is a prepaid balance?" }],
});
for (const block of message.content) {
  if (block.type === "text") console.log(block.text);
}
```

The base URL for the Anthropic SDKs has no `/v1` at the end. The SDK adds `/v1/messages` itself.

## Fields

| Field | Type | What it does |
|---|---|---|
| `model` | string, required | A model ID from the [price list](/docs/models#prices) |
| `max_tokens` | integer, required | The most tokens the answer may have, thinking included. A number above the model's maximum answers 400 for a Claude model. For an OpenAI model it is lowered to the maximum and named in `x-blance-max-tokens`. |
| `messages` | array, required | The conversation, with the roles `user` and `assistant`, and `system` where the model allows it |
| `system` | string or array | Instructions for the model |
| `stream` | boolean | Sends the answer as events. See [Streaming](/docs/streaming#messages). |
| `tools`, `tool_choice` | | Tools the model may use. See [Tools](#tools). |
| `thinking` | object | How the model thinks. What is allowed depends on the model. |
| `output_config` | object | `effort`, and `format` for JSON that follows a schema |
| `cache_control` | object | Keeps the beginning of the request in the prompt cache. See [Prompt cache](#prompt-cache). |
| `stop_sequences` | array | Texts at which the model stops |
| `metadata` | object | `user_id` for your own end user. If you send no `metadata`, we add an ID that stands for your account. It holds no name, address or phone number. |
| `temperature`, `top_p`, `top_k` | number | Only with older models and `anthropic-version: 2023-06-01` |

Images can be sent in base64 or as a public address. PDF files have to be sent in base64.

A top-level field that we do not know yet is passed on to the Claude model. It is refused when it holds the ID of an object stored at the maker.

## Answer

An example:

```json Example answer
{
  "id": "msg_01Hq7",
  "type": "message",
  "role": "assistant",
  "model": "{{ example_model }}",
  "content": [
    {"type": "text", "text": "It is money you pay in before you use a service."}
  ],
  "stop_reason": "end_turn",
  "stop_sequence": null,
  "usage": {
    "input_tokens": 24,
    "cache_creation_input_tokens": 0,
    "cache_read_input_tokens": 0,
    "output_tokens": 13
  }
}
```

`content` is a list. A block of type `thinking` can stand before the text, so look for the blocks of type `text` and do not take the first block for granted.

| `stop_reason` | Meaning |
|---|---|
| `end_turn`, `stop_sequence` | The answer is complete. |
| `max_tokens` | The answer reached its limit and is cut. See [Lowered answer limit](/docs/limits#lowered-answer-limit). |
| `tool_use` | The model wants you to call a tool. |
| `refusal` | The model declined to answer. |
| `model_context_window_exceeded` | The conversation has reached the size the model can take. |

Other values can appear. Treat one you do not know as an answer that may be incomplete.

All input is `input_tokens` + `cache_creation_input_tokens` + `cache_read_input_tokens`. The three do not overlap, and each has its own price. `output_tokens` includes thinking.

## Tools

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

tools = [
    {
        "name": "get_weather",
        "description": "Current weather for a city",
        "input_schema": {
            "type": "object",
            "properties": {"city": {"type": "string"}},
            "required": ["city"],
        },
    }
]


def get_weather(city):
    return f"31 degrees and sunny in {city}"


messages = [{"role": "user", "content": "What is the weather in Jakarta?"}]

while True:
    message = client.messages.create(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=messages,
        tools=tools,
    )
    if message.stop_reason != "tool_use":
        print("".join(b.text for b in message.content if b.type == "text"))
        break
    # Send the whole answer back unchanged, thinking included.
    messages.append({"role": "assistant", "content": message.content})
    results = [
        {
            "type": "tool_result",
            "tool_use_id": block.id,
            "content": get_weather(block.input["city"]),
        }
        for block in message.content
        if block.type == "tool_use"
    ]
    messages.append({"role": "user", "content": results})
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

const tools = [
  {
    name: "get_weather",
    description: "Current weather for a city",
    input_schema: {
      type: "object",
      properties: { city: { type: "string" } },
      required: ["city"],
    },
  },
];

const getWeather = (city) => `31 degrees and sunny in ${city}`;

const messages = [{ role: "user", content: "What is the weather in Jakarta?" }];

while (true) {
  const message = await client.messages.create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages,
    tools,
  });
  if (message.stop_reason !== "tool_use") {
    for (const block of message.content) {
      if (block.type === "text") console.log(block.text);
    }
    break;
  }
  // Send the whole answer back unchanged, thinking included.
  messages.push({ role: "assistant", content: message.content });
  const results = message.content
    .filter((block) => block.type === "tool_use")
    .map((block) => ({
      type: "tool_result",
      tool_use_id: block.id,
      content: getWeather(block.input.city),
    }));
  messages.push({ role: "user", content: results });
}
```

Your own tools and Anthropic's tools that run on your side are accepted: `bash`, `text_editor`, `memory`, `computer`, `browser` and `wait`. Tools that run at Anthropic are not. See [Refused fields and tools](#refused-fields-and-tools).

Send thinking blocks back exactly as you got them. They are bound to the account they came from, so a conversation that began at another service cannot continue here with its thinking blocks. Start a new conversation in that case.

## Prompt cache

If you send the same long beginning again and again, mark its end with `cache_control`. The model stores that part and reads it at the cached price the next time.

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

rules = "You are the help desk of a small shop. " * 200  # stands for your own long text

message = client.messages.create(
    model="{{ example_model }}",
    max_tokens=2048,
    system=[
        {"type": "text", "text": rules, "cache_control": {"type": "ephemeral"}}
    ],
    messages=[{"role": "user", "content": "Can I return a shirt?"}],
)
print("Written:", message.usage.cache_creation_input_tokens)
print("Read:", message.usage.cache_read_input_tokens)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

// Stands for your own long text.
const rules = "You are the help desk of a small shop. ".repeat(200);

const message = await client.messages.create({
  model: "{{ example_model }}",
  max_tokens: 2048,
  system: [{ type: "text", text: rules, cache_control: { type: "ephemeral" } }],
  messages: [{ role: "user", content: "Can I return a shirt?" }],
});
console.log("Written:", message.usage.cache_creation_input_tokens);
console.log("Read:", message.usage.cache_read_input_tokens);
```

- The cache keeps the text for 5 minutes and starts again with every use. `"ttl": "1h"` keeps it for one hour and has its own, higher write price.
- The beginning has to be the same to the last character, in the order tools, system, messages.
- A beginning that is too short is not cached. The two counts are then 0. The smallest size depends on the model.
- Nobody can read cached text of another customer. A cached read can show that somebody has recently sent the same beginning.

## Count tokens

`POST {{ api }}/v1/messages/count_tokens` tells you how many input tokens a request has, before you send it. It works for Claude models, costs nothing and needs a balance above 0. You can call it {{ limits.count_per_minute }} times a minute.

```bash curl
curl {{ api }}/v1/messages/count_tokens \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "anthropic-version: 2026-10-21" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "messages": [{"role": "user", "content": "What is a prepaid balance?"}]
  }'
```

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

count = client.messages.count_tokens(
    model="{{ example_model }}",
    messages=[{"role": "user", "content": "What is a prepaid balance?"}],
)
print(count.input_tokens)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

const count = await client.messages.countTokens({
  model: "{{ example_model }}",
  messages: [{ role: "user", content: "What is a prepaid balance?" }],
});
console.log(count.input_tokens);
```

The number is an estimate by the model's maker. The real count can differ a little.

## Refused fields and tools

Each of these answers 400 and names the part in the message. Nothing is sent to the model and nothing is charged.

| Refused | Why |
|---|---|
| `web_search`, `web_fetch`, `code_execution`, `tool_search_tool`, `advisor` and MCP tools, `mcp_servers` | They run at the maker and can cost more than can be known before the start |
| `fallbacks`, `fallback_credit_token`, `compaction`, `context_management` with `compact` edits | They start further model calls that are paid separately |
| `thread`, `resumption`, `container`, blocks of type `container_upload`, any source of type `file` | They point to data stored under our account, which all customers share |
| `speed` with `fast`, `inference_geo` other than `global`, `billing_policy` | They change the price |
| A PDF by address | Its size cannot be known. Send it in base64. |
| The same field twice, a field name that differs from a known one only in capital letters, a limit written as text, a negative number or a number with a point | The request would not be clear |

`context_management` with `clear` edits works.

## OpenAI models in this format

You can also call an OpenAI model here, for example from a tool that speaks only the Anthropic format. We convert the request to the [Responses format](/docs/responses) and the answer back. What is different:

- `stop_sequences`, `top_k`, `temperature` and `top_p` other than 1, and `thinking` with `budget_tokens` are refused.
- `cache_control` has no effect. OpenAI models use their cache by themselves. `x-blance-ignored` names what was left out.
- Thinking blocks of a Claude model are left out, because an OpenAI model cannot read them.
- `count_tokens` answers 400.

For models of other makers the answer to a request in this format can be 400. The message names the format that works.

## Errors in this format

Every error on this path has Anthropic's shape, also errors about your key or your balance. Our code stands in `error.details.error_code`:

```json Example error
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

See [Errors](/docs/errors) for all codes.
