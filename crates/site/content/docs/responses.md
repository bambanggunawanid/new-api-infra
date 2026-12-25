+++
title = "Responses"
summary = "POST /v1/responses is OpenAI's newer format. Use it for OpenAI models, above all with tools and reasoning."
group = "API reference"
order = 9
updated = 2026-12-23
+++

This format works with OpenAI models only. For another model it answers 400 and names the formats that work. The [model list](/docs/models#models) names the endpoints of each model.

## Request

`POST {{ api }}/v1/responses`

```bash curl
curl {{ api }}/v1/responses \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_openai_model }}",
    "max_output_tokens": 2048,
    "input": "Write one sentence about the sea."
  }'
```

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

response = client.responses.create(
    model="{{ example_openai_model }}",
    max_output_tokens=2048,
    input="Write one sentence about the sea.",
)
print(response.output_text)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const response = await client.responses.create({
  model: "{{ example_openai_model }}",
  max_output_tokens: 2048,
  input: "Write one sentence about the sea.",
});
console.log(response.output_text);
```

## Fields

| Field | Type | What it does |
|---|---|---|
| `model` | string, required | An OpenAI model ID from the price list |
| `input` | string or array, required | One text, or the items of a conversation |
| `instructions` | string | Instructions for the model |
| `max_output_tokens` | integer | The most tokens the answer may have, reasoning included. A number above the model's maximum answers 400. Without it we use the model's usual limit and name it in `x-blance-max-tokens`. |
| `tools`, `tool_choice`, `parallel_tool_calls` | | Functions the model may call. See [Tools](#tools). |
| `reasoning` | object | `effort`, `summary`, `generate_summary` and `context` |
| `text` | object | `format` for JSON that follows a schema, `verbosity` |
| `include` | array | For example `reasoning.encrypted_content` |
| `stream` | boolean | Sends the answer as events. See [Streaming](/docs/streaming#responses). |
| `temperature`, `top_p`, `top_logprobs`, `truncation` | | Reach the model as you send them |
| `prompt_cache_key`, `prompt_cache_options`, `prompt_cache_retention` | | Hints for the model's own prompt cache |
| `metadata`, `user` | | Your own notes |
| `store` | boolean | Only `false`. We always send `false`. |
| `service_tier` | string | `auto` and `default` |
| `stream_options`, `safety_identifier`, `client_metadata`, `personality`, `image` | | Accepted. Coding tools such as Codex send some of them. In `stream_options` only `include_obfuscation` is allowed. |

`max_tool_calls` is accepted and has no effect.

## Answer

`output_text` in the SDKs joins the text of the answer. `output` holds all items: reasoning, messages and tool calls.

| `status` | Meaning |
|---|---|
| `completed` | The answer is complete. |
| `incomplete` | The answer is cut. `incomplete_details.reason` says why. For `max_output_tokens` see [Lowered answer limit](/docs/limits#lowered-answer-limit). |
| `failed` | The model stopped with an error, named in `error`. |

`usage.input_tokens` is all input, cached input included. `usage.output_tokens` is all output, reasoning included. You pay for these counts.

## Conversations

Nothing is stored between two requests, so `previous_response_id` and `conversation` are refused. Send the whole conversation each time. To let the model go on from its earlier reasoning, ask for `reasoning.encrypted_content` and send the items of `output` back as they are:

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

items = [{"role": "user", "content": "Name a volcano on Java."}]
first = client.responses.create(
    model="{{ example_openai_model }}",
    max_output_tokens=2048,
    input=items,
    include=["reasoning.encrypted_content"],
)
print(first.output_text)

items += first.output
items.append({"role": "user", "content": "How high is it?"})
second = client.responses.create(
    model="{{ example_openai_model }}",
    max_output_tokens=2048,
    input=items,
    include=["reasoning.encrypted_content"],
)
print(second.output_text)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const items = [{ role: "user", content: "Name a volcano on Java." }];
const first = await client.responses.create({
  model: "{{ example_openai_model }}",
  max_output_tokens: 2048,
  input: items,
  include: ["reasoning.encrypted_content"],
});
console.log(first.output_text);

items.push(...first.output);
items.push({ role: "user", content: "How high is it?" });
const second = await client.responses.create({
  model: "{{ example_openai_model }}",
  max_output_tokens: 2048,
  input: items,
  include: ["reasoning.encrypted_content"],
});
console.log(second.output_text);
```

## Tools

In this format the name of a function stands directly in the tool, not inside `function`:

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
        "name": "get_weather",
        "description": "Current weather for a city",
        "parameters": {
            "type": "object",
            "properties": {"city": {"type": "string"}},
            "required": ["city"],
            "additionalProperties": False,
        },
        "strict": True,
    }
]


def get_weather(city):
    return f"31 degrees and sunny in {city}"


items = [{"role": "user", "content": "What is the weather in Jakarta?"}]

while True:
    response = client.responses.create(
        model="{{ example_openai_model }}",
        max_output_tokens=2048,
        input=items,
        tools=tools,
        include=["reasoning.encrypted_content"],
    )
    items += response.output
    calls = [item for item in response.output if item.type == "function_call"]
    if not calls:
        print(response.output_text)
        break
    for call in calls:
        arguments = json.loads(call.arguments)
        items.append(
            {
                "type": "function_call_output",
                "call_id": call.call_id,
                "output": get_weather(arguments["city"]),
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
    name: "get_weather",
    description: "Current weather for a city",
    parameters: {
      type: "object",
      properties: { city: { type: "string" } },
      required: ["city"],
      additionalProperties: false,
    },
    strict: true,
  },
];

const getWeather = (city) => `31 degrees and sunny in ${city}`;

const items = [{ role: "user", content: "What is the weather in Jakarta?" }];

while (true) {
  const response = await client.responses.create({
    model: "{{ example_openai_model }}",
    max_output_tokens: 2048,
    input: items,
    tools,
    include: ["reasoning.encrypted_content"],
  });
  items.push(...response.output);
  const calls = response.output.filter((item) => item.type === "function_call");
  if (calls.length === 0) {
    console.log(response.output_text);
    break;
  }
  for (const call of calls) {
    const { city } = JSON.parse(call.arguments);
    items.push({
      type: "function_call_output",
      call_id: call.call_id,
      output: getWeather(city),
    });
  }
}
```

Accepted tool types are `function`, `custom`, `namespace`, and `tool_search` with `"execution": "client"`. The calls of these tools and their results, reasoning items and items of type `additional_tools` are accepted in `input`.

## Refused fields and tools

Each of these answers 400. The field `param` of the error names the place, for example `tools[2].type`. Nothing is sent to the model and nothing is charged.

| Refused | Why |
|---|---|
| `previous_response_id`, `conversation`, `prompt`, `file_id`, items of type `item_reference`, `store` with `true` | They point to data stored under our account, which all customers share |
| `background` | It goes on after the connection has ended, so its cost cannot be settled with the request |
| `web_search`, `file_search`, `code_interpreter`, `image_generation`, `mcp`, `computer_use`, shell tools that run at the maker | They have fees of their own that cannot be known before the start |
| `context_management`, `moderation`, `reasoning.mode` | They cause more model work than the answer limit shows |
| `file_url`, `input_audio` | The size cannot be known, or it is not offered. Send PDF files in base64 as `file_data`. |
| `service_tier` other than `auto` and `default` | It changes the price |
| Any field we do not know | It could be a new way to spend your money |
