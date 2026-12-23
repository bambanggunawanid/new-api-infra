+++
title = "Introduction"
summary = "One API for the AI models on our price list, in the OpenAI format and in the Anthropic format, paid from credit in rupiah."
group = "Get started"
order = 1
updated = 2026-12-23
+++

{{ brand }} gives you one key for the AI models on our [price list](/docs/models#prices). You pay in rupiah, from credit that you add before you use it. The API speaks the OpenAI format and the Anthropic format, so you can keep the SDK you already use and change two settings: the base URL and the key.

## Base URL

| Client | Base URL |
|---|---|
| OpenAI SDKs and tools that ask for an OpenAI-compatible address | `{{ api }}/v1` |
| Anthropic SDKs and tools that ask for an Anthropic address | `{{ api }}` |
| curl and other HTTP clients | the full address, for example `{{ api }}/v1/messages` |

The two SDK families add different paths to the base URL. That is why one needs `/v1` and the other does not.

## Before you start

You need three things:

1. An account. {% if open.sign_up %}[Create one](/signup) with your e-mail address.{% else %}New accounts are created by our team at the moment. Write to [{{ support }}](mailto:{{ support }}).{% endif %}
2. Credit on your balance. {% if open.pay %}See [Billing and credit](/docs/billing#add-credit).{% else %}Online payment is not available at the moment. Write to us, and we tell you how to buy credit.{% endif %}
3. An API key. Every key has a cap in rupiah that you set. See [Authentication and keys](/docs/authentication#cap).

The [Quickstart](/docs/quickstart) takes you through all three and your first request.

## Endpoints

| Method | Path | What it does |
|---|---|---|
| GET | `/v1/models` | Lists the models your key can use. [Models and pricing](/docs/models) |
| POST | `/v1/chat/completions` | Answers a conversation, OpenAI chat format. [Chat completions](/docs/chat-completions) |
| POST | `/v1/messages` | Answers a conversation, Anthropic format. [Messages](/docs/messages) |
| POST | `/v1/messages/count_tokens` | Counts input tokens for Claude models, free of charge. [Count tokens](/docs/messages#count-tokens) |
| POST | `/v1/responses` | OpenAI Responses format, for OpenAI models. [Responses](/docs/responses) |
| POST | `/v1/embeddings` | Turns text into vectors. [Embeddings](/docs/embeddings) |

Files, batches, fine-tuning, images as output, audio and realtime connections are not offered. Such a path answers 404.

## Which format to use

One key works for all of them. Choose by the model and by what you build:

| You use | Best choice |
|---|---|
| A Claude model with tools, thinking or the prompt cache | [Messages](/docs/messages). The request reaches the model in its own format. |
| An OpenAI model with tools or reasoning | [Responses](/docs/responses) |
| Code that already uses chat completions, with any chat model | [Chat completions](/docs/chat-completions) |

If the format is not the model's own, we convert the request: chat completions for Claude models, and Messages for OpenAI models. If a model does not work in a format, the answer is 400 and names the format that works.

A part that would change the answer and cannot be converted is refused, and the message names it. Hints that cannot be passed on are named in the header `x-blance-ignored`.

## How you pay

- The cost of a request is its tokens times the price of the model, in rupiah.
- Before a request starts, we hold the most it can cost. When it ends, you pay the real cost and the rest is free again. [What is held](/docs/billing#what-is-held) shows this with numbers.
- A key never spends more than its cap. Your balance never goes below zero.
- A request that fails before the first content of the answer costs nothing.

## Where to go next

- [Quickstart](/docs/quickstart): your first request with curl, Python or Node.js.
- [SDKs and compatibility](/docs/sdks): settings, headers, retries.
- [Coding tools](/docs/coding-tools): Claude Code, Codex and others.
- [Errors](/docs/errors): every code, what it means and what to do.
- [Account API](/docs/account-api): balance, keys and requests for your own programs.

Every page of this documentation also exists as plain Markdown: add `.md` to its address. [llms.txt](/docs/llms.txt) lists them all.
