+++
title = "Chat completions"
summary = "POST /v1/chat/completions answers a conversation in the OpenAI chat format, for OpenAI models, Claude models and others."
group = "API reference"
order = 7
updated = 2026-12-23
+++

## Request

`POST {{ api }}/v1/chat/completions`

```bash curl
curl {{ api }}/v1/chat/completions \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "max_tokens": 2048,
    "messages": [
      {"role": "system", "content": "Answer in one sentence."},
      {"role": "user", "content": "What is a prepaid balance?"}
    ]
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
    messages=[
        {"role": "system", "content": "Answer in one sentence."},
        {"role": "user", "content": "What is a prepaid balance?"},
    ],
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
  messages: [
    { role: "system", content: "Answer in one sentence." },
    { role: "user", content: "What is a prepaid balance?" },
  ],
});
console.log(completion.choices[0].message.content);
```

## Fields

| Field | Type | What it does |
|---|---|---|
| `model` | string, required | A model ID from the [price list](/docs/models#prices) |
| `messages` | array, required | The conversation. Each item has a `role` (`system`, `developer`, `user`, `assistant` or `tool`) and `content`. |
| `max_completion_tokens` or `max_tokens` | integer | The most tokens the answer may have, thinking included. Send one of the two. A number above the model's maximum answers 400; for Claude models it is [lowered](#claude-models-in-this-format) instead. Without a limit we use the model's usual one and name it in `x-blance-max-tokens`. |
| `stream` | boolean | Sends the answer in parts. See [Streaming](/docs/streaming#chat-completions). |
| `stream_options` | object | `{"include_usage": true}` adds the token counts at the end of a stream |
| `tools`, `tool_choice`, `parallel_tool_calls` | | Functions the model may call. See [Tools](#tools). |
| `response_format` | object | Asks for JSON. See [JSON answers](#json-answers). |
| `reasoning_effort` | string | How much the model thinks before it answers |
| `stop` | string or array | Text at which the model stops |
| `temperature`, `top_p`, `seed`, `logprobs`, `top_logprobs`, `logit_bias`, `frequency_penalty`, `presence_penalty` | | Reach models other than Claude as you send them. Many reasoning models refuse them. |
| `verbosity` | string | How long the answer is. Reaches models other than Claude. |
| `n` | integer | Only 1 is accepted. For several answers send several requests. |
| `service_tier` | string | `auto` and `default` are accepted. |
| `user`, `metadata`, `safety_identifier`, `prompt_cache_key`, `prompt_cache_options`, `prompt_cache_retention` | | Hints. They do not change the answer. |

For OpenAI models we always send `store` as `false`, so no conversation is stored under our account. Other makers do not get this field.

These fields are refused with 400 [`feature_not_offered`](/docs/errors#feature_not_offered) because their cost cannot be known before the request starts, or because they are not offered: `modalities` with anything but `["text"]`, `audio`, `prediction`, `moderation`, `web_search_options`, `functions` and `function_call`. A field we do not know is refused too. The error names it in `param`.

## Answer

An example:

```json Example answer
{
  "id": "chatcmpl-01Hq7",
  "object": "chat.completion",
  "created": 1790000000,
  "model": "{{ example_model }}",
  "choices": [
    {
      "index": 0,
      "message": {
        "role": "assistant",
        "content": "It is money you pay in before you use a service."
      },
      "finish_reason": "stop"
    }
  ],
  "usage": {
    "prompt_tokens": 24,
    "completion_tokens": 13,
    "total_tokens": 37,
    "prompt_tokens_details": {"cached_tokens": 0},
    "completion_tokens_details": {"reasoning_tokens": 0}
  }
}
```

| `finish_reason` | Meaning |
|---|---|
| `stop` | The answer is complete. |
| `length` | The answer reached its limit and is cut. See [Lowered answer limit](/docs/limits#lowered-answer-limit). |
| `tool_calls` | The model wants you to call a tool. |
| `content_filter` | The model declined to answer. |

`usage` holds the tokens you pay for. `prompt_tokens` is all input, cached input included. `completion_tokens` is all output, thinking included.

Answers can carry more fields than this page shows. Ignore the ones you do not know.

## Tools

You describe functions, the model answers with the call it wants, you run it and send the result back.

```python openai
import json
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

tools = [
    {
        "type": "function",
        "function": {
            "name": "get_weather",
            "description": "Current weather for a city",
            "parameters": {
                "type": "object",
                "properties": {"city": {"type": "string"}},
                "required": ["city"],
            },
        },
    }
]


def get_weather(city):
    return f"31 degrees and sunny in {city}"


messages = [{"role": "user", "content": "What is the weather in Jakarta?"}]

while True:
    completion = client.chat.completions.create(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=messages,
        tools=tools,
    )
    choice = completion.choices[0]
    if choice.finish_reason != "tool_calls":
        print(choice.message.content)
        break
    messages.append(choice.message)
    for call in choice.message.tool_calls:
        arguments = json.loads(call.function.arguments)
        messages.append(
            {
                "role": "tool",
                "tool_call_id": call.id,
                "content": get_weather(arguments["city"]),
            }
        )
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const tools = [
  {
    type: "function",
    function: {
      name: "get_weather",
      description: "Current weather for a city",
      parameters: {
        type: "object",
        properties: { city: { type: "string" } },
        required: ["city"],
      },
    },
  },
];

const getWeather = (city) => `31 degrees and sunny in ${city}`;

const messages = [{ role: "user", content: "What is the weather in Jakarta?" }];

while (true) {
  const completion = await client.chat.completions.create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages,
    tools,
  });
  const choice = completion.choices[0];
  if (choice.finish_reason !== "tool_calls") {
    console.log(choice.message.content);
    break;
  }
  messages.push(choice.message);
  for (const call of choice.message.tool_calls) {
    const { city } = JSON.parse(call.function.arguments);
    messages.push({
      role: "tool",
      tool_call_id: call.id,
      content: getWeather(city),
    });
  }
}
```

Newer OpenAI models do not take tools in this format. Use [Responses](/docs/responses#tools) for them.

> **Money.** Every round is its own request. It sends the whole conversation again and is charged for it.

## JSON answers

Give a JSON schema and the answer follows it:

```python openai
import json
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

completion = client.chat.completions.create(
    model="{{ example_model }}",
    max_tokens=2048,
    messages=[{"role": "user", "content": "Where is the temple Borobudur?"}],
    response_format={
        "type": "json_schema",
        "json_schema": {
            "name": "place",
            "strict": True,
            "schema": {
                "type": "object",
                "properties": {
                    "city": {"type": "string"},
                    "province": {"type": "string"},
                },
                "required": ["city", "province"],
                "additionalProperties": False,
            },
        },
    },
)
print(json.loads(completion.choices[0].message.content))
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
  messages: [{ role: "user", content: "Where is the temple Borobudur?" }],
  response_format: {
    type: "json_schema",
    json_schema: {
      name: "place",
      strict: true,
      schema: {
        type: "object",
        properties: {
          city: { type: "string" },
          province: { type: "string" },
        },
        required: ["city", "province"],
        additionalProperties: false,
      },
    },
  },
});
console.log(JSON.parse(completion.choices[0].message.content));
```

An answer that was cut (`finish_reason` is `length`) is not complete JSON. Check that first.

## Images and PDF files

Put them into the `content` of a user message as parts:

```json User message with an image and a PDF
{
  "role": "user",
  "content": [
    {"type": "text", "text": "What do these show?"},
    {"type": "image_url", "image_url": {"url": "https://example.com/photo.jpg"}},
    {
      "type": "file",
      "file": {
        "filename": "report.pdf",
        "file_data": "data:application/pdf;base64,JVBERi0xLjQK..."
      }
    }
  ]
}
```

- Images: a public http or https address, or a `data:` address with the image in base64. Claude models take PNG, JPEG, GIF and WebP.
- PDF files: only with Claude models that read them, and only inside the request, in base64. An address or a stored file (`file_id`) is refused. OpenAI models take PDF files in [Responses](/docs/responses).
- Sound (`input_audio`) is refused.
- Base64 makes a file about a third larger. The whole request may be up to 32 MB.

## Claude models in this format

A request for a Claude model is converted to the [Messages format](/docs/messages) and the answer is converted back. What is different:

| You send | What happens |
|---|---|
| `response_format` with `json_schema` | Works with `"strict": true`. Without it, and with `json_object`, the request is refused. |
| `reasoning_effort` | `low` to the highest level works. `none` works only with models that can answer without thinking. `minimal` is refused. |
| `tool_choice` with `required` or one function | Some Claude models refuse to be forced to use a tool. You get 400. |
| Tools of type `custom` | Refused. Use `function`. |
| `temperature`, `top_p` | 1 is accepted. Other values work only with older models and are refused otherwise. |
| `seed`, `logprobs`, `top_logprobs`, `logit_bias`, `verbosity`, penalties other than 0 | Refused. |
| `system` or `developer` messages later in the conversation | Some models do not take them there. We then move them to the beginning and say so in `x-blance-ignored`. |
| `user`, `metadata`, `store`, `prompt_cache_key`, `detail` of an image | Accepted, not passed on, and named in `x-blance-ignored`. |
| A last message with the role `assistant` | Refused. The conversation has to end with your turn. |
| An answer limit above the model's maximum | Lowered to the maximum and named in `x-blance-max-tokens`. |

The model's thinking is not returned in this format, because the format has no field for it. It is still part of `completion_tokens` and you pay for it. For agents that work in many steps use [Messages](/docs/messages): there the thinking stays in the conversation.

In a longer conversation we may ask the Claude model to keep the beginning in its prompt cache, because this format has no way for you to ask. The first time costs the cache-write price for that part. The next turns read it at the cached price. `usage.prompt_tokens_details` and the page of the request show both.
