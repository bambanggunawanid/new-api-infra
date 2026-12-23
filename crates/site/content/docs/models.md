+++
title = "Models and pricing"
summary = "The models you can use, what each one costs in rupiah per one million tokens, and how to read the list from your code."
group = "API reference"
order = 6
updated = 2026-12-23
+++

## Models

{{ models_list() }}

Send the model ID exactly as it stands here, in the field `model`. There are no short names, and we never answer with another model than the one you asked for.

Some makers do not allow their models in every country. A model that is not available to you is not in the list that your key gets.

## Prices

Prices are in rupiah per one million tokens.

{{ prices_table() }}

| Column | What it counts |
|---|---|
| Input | The text, images and tool definitions you send |
| Output | What the model writes. Thinking counts as output, also when the answer does not show it. |
| Cached input | Input that the model reads from its prompt cache. It never costs more than plain input. |
| Cache write | Input that the model stores in its prompt cache. It can cost more than plain input. Input that is kept for one hour can have a price of its own. |

- Some models have higher prices for long prompts. When the whole input, cache included, is above the size named in the table, those prices count for the whole request, for all its parts.
- A model with a price per request costs the same for every request, whatever its length.
- The price that applies when a request starts is the price you pay for it. A later change does not touch it.

[Billing and credit](/docs/billing#an-example) works through an example.{% if '/docs/changelog' not in withheld %} The [Changelog](/docs/changelog) lists changes of models and prices.{% endif %}

## Estimate your cost

{{ estimator() }}

## List models

`GET {{ api }}/v1/models`

```bash curl
curl {{ api }}/v1/models \
  -H "Authorization: Bearer $BLANCE_API_KEY"
```

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

for model in client.models.list():
    print(model.id)
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

for await (const model of client.models.list()) {
  console.log(model.id);
}
```

```python anthropic
import os
from anthropic import Anthropic

client = Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

for model in client.models.list():
    print(model.id)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

for await (const model of client.models.list()) {
  console.log(model.id);
}
```

The answer has the fields of both formats, so both SDK families can read it. An example with one model:

```json Example answer
{
  "object": "list",
  "data": [
    {
      "id": "{{ example_model }}",
      "object": "model",
      "created": 1797811200,
      "owned_by": "{{ example.maker }}",
      "type": "model",
      "display_name": "{{ example_model }}",
      "created_at": "2026-12-21T00:00:00Z",
      "max_input_tokens": {{ example.context }},
      "max_tokens": {{ example.max_output }},
      "capabilities": null,
      "lifecycle": "active"
    }
  ],
  "has_more": false,
  "first_id": "{{ example_model }}",
  "last_id": "{{ example_model }}"
}
```

- `max_tokens` is the longest answer the model can write.
- `max_input_tokens` is the largest input it takes.
- The list holds only the models that this key may use. It also answers when the balance is empty.

## Get one model

`GET {{ api }}/v1/models/{model}`

```bash curl
curl {{ api }}/v1/models/{{ example_model }} \
  -H "Authorization: Bearer $BLANCE_API_KEY"
```

The answer is one item of the list above. An unknown ID answers 404 [`model_not_found`](/docs/errors#model_not_found).

## When a model goes away

Makers retire their models from time to time. A request for a model that is no longer offered answers 404 [`model_not_found`](/docs/errors#model_not_found). Keep the model ID in a setting, not in many places of your code.

A model that is only paused answers 503 [`model_paused`](/docs/errors#model_paused).

## Where your data goes

Your request goes to the maker of the model, or to the company that runs the model for it. Some of them keep inputs and answers for 30 days to check them for misuse.{% if '/privacy' not in withheld %} The [privacy policy](/privacy) has the details.{% endif %}
