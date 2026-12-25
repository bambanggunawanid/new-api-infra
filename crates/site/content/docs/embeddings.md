+++
title = "Embeddings"
summary = "POST /v1/embeddings turns text into vectors of numbers, for search, grouping and comparison."
group = "API reference"
order = 10
updated = 2026-12-23
+++

## Request

`POST {{ api }}/v1/embeddings`

The samples use `{{ example_embedding_model }}`. You can put the ID of another embedding model from the [price list](/docs/models#prices) in its place. A chat model does not work here.

```bash curl
curl {{ api }}/v1/embeddings \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_embedding_model }}",
    "input": ["Nasi goreng", "Fried rice"]
  }'
```

```python openai
import os
from openai import OpenAI

client = OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

result = client.embeddings.create(
    model="{{ example_embedding_model }}",
    input=["Nasi goreng", "Fried rice"],
)
for item in result.data:
    print(item.index, len(item.embedding))
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

const result = await client.embeddings.create({
  model: "{{ example_embedding_model }}",
  input: ["Nasi goreng", "Fried rice"],
});
for (const item of result.data) {
  console.log(item.index, item.embedding.length);
}
```

The Anthropic SDKs have no embeddings. Use an OpenAI SDK or plain HTTP.

## Fields

| Field | Type | What it does |
|---|---|---|
| `model` | string, required | The ID of an embedding model |
| `input` | string or array, required | One text, or a list of texts. Lists of token numbers are accepted too. |
| `dimensions` | integer | The length of each vector, where the model lets you choose |
| `encoding_format` | string | `float` or `base64`. The SDKs choose one and give you numbers in both cases. |
| `user` | string | Accepted. The maker gets an ID that stands for your account instead. |

## Answer

An example with shortened vectors:

```json Example answer
{
  "object": "list",
  "data": [
    {"object": "embedding", "index": 0, "embedding": [0.0123, -0.0456, 0.0789]},
    {"object": "embedding", "index": 1, "embedding": [0.0119, -0.0431, 0.0802]}
  ],
  "model": "{{ example_embedding_model }}",
  "usage": {"prompt_tokens": 7, "total_tokens": 7}
}
```

`index` is the place of the text in your list. Compare vectors only when they come from the same model and have the same length.

## Cost

Only input tokens are charged. One short text can cost less than Rp 1. The list of requests then shows `< Rp 1`, and the page of the request shows the exact amount.

Several texts in one request cost the same as one request for each text, and save you the extra round trips.
