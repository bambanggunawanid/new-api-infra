+++
title = "Streaming"
summary = "Get the answer while the model writes it, see when it was cut short, and know what a stream costs that you leave early."
group = "Guides"
order = 11
updated = 2026-12-23
+++

Set `"stream": true` and the answer arrives in parts, as server-sent events. Stream every answer that can take more than a minute, so that your user can read while the model writes.

## Chat completions

```bash curl
curl -N {{ api }}/v1/chat/completions \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "max_tokens": 2048,
    "stream": true,
    "stream_options": {"include_usage": true},
    "messages": [{"role": "user", "content": "Write a haiku about rain."}]
  }'
```

```python openai
import os
import openai

client = openai.OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

finish_reason = None
try:
    stream = client.chat.completions.create(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=[{"role": "user", "content": "Write a haiku about rain."}],
        stream=True,
        stream_options={"include_usage": True},
    )
    for chunk in stream:
        if chunk.choices:
            choice = chunk.choices[0]
            print(choice.delta.content or "", end="", flush=True)
            finish_reason = choice.finish_reason or finish_reason
        if chunk.usage:
            print("\nTokens:", chunk.usage.total_tokens)
except openai.APIError as error:
    print("\nThe stream broke:", error.message)

if finish_reason != "stop":
    print("\nThis answer is not complete.")
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

let finishReason = null;
try {
  const stream = await client.chat.completions.create({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages: [{ role: "user", content: "Write a haiku about rain." }],
    stream: true,
    stream_options: { include_usage: true },
  });
  for await (const chunk of stream) {
    const choice = chunk.choices[0];
    if (choice) {
      process.stdout.write(choice.delta.content ?? "");
      finishReason = choice.finish_reason ?? finishReason;
    }
    if (chunk.usage) console.log(`\nTokens: ${chunk.usage.total_tokens}`);
  }
} catch (error) {
  console.log(`\nThe stream broke: ${error.message}`);
}

if (finishReason !== "stop") console.log("\nThis answer is not complete.");
```

What arrives, as an example:

```text Example stream
data: {"id":"chatcmpl-01Hq7","object":"chat.completion.chunk","created":1790000000,"model":"{{ example_model }}","choices":[{"index":0,"delta":{"role":"assistant","content":""},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-01Hq7","object":"chat.completion.chunk","created":1790000000,"model":"{{ example_model }}","choices":[{"index":0,"delta":{"content":"Soft rain on the roof"},"finish_reason":null}],"usage":null}

data: {"id":"chatcmpl-01Hq7","object":"chat.completion.chunk","created":1790000000,"model":"{{ example_model }}","choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":null}

data: {"id":"chatcmpl-01Hq7","object":"chat.completion.chunk","created":1790000000,"model":"{{ example_model }}","choices":[],"usage":{"prompt_tokens":14,"completion_tokens":17,"total_tokens":31}}

data: [DONE]
```

- One chunk carries a `finish_reason`. `stop` means the answer is complete, `length` means it reached its limit.
- The chunk with `usage` has an empty `choices` list. It comes only when you ask with `include_usage`.
- Tool calls arrive in pieces in `delta.tool_calls`. Join the pieces by `index`.

## Messages

```bash curl
curl -N {{ api }}/v1/messages \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "anthropic-version: 2026-10-21" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_model }}",
    "max_tokens": 2048,
    "stream": true,
    "messages": [{"role": "user", "content": "Write a haiku about rain."}]
  }'
```

```python anthropic
import os
import anthropic

client = anthropic.Anthropic(
    base_url="{{ api }}",
    api_key=os.environ["BLANCE_API_KEY"],
)

try:
    with client.messages.stream(
        model="{{ example_model }}",
        max_tokens=2048,
        messages=[{"role": "user", "content": "Write a haiku about rain."}],
    ) as stream:
        for text in stream.text_stream:
            print(text, end="", flush=True)
        message = stream.get_final_message()
    print("\nStop reason:", message.stop_reason)
    print("Output tokens:", message.usage.output_tokens)
except anthropic.APIError as error:
    print("\nThe stream broke:", error.message)
```

```javascript anthropic
import Anthropic from "@anthropic-ai/sdk";

const client = new Anthropic({
  baseURL: "{{ api }}",
  apiKey: process.env.BLANCE_API_KEY,
});

try {
  const stream = client.messages.stream({
    model: "{{ example_model }}",
    max_tokens: 2048,
    messages: [{ role: "user", content: "Write a haiku about rain." }],
  });
  stream.on("text", (text) => process.stdout.write(text));
  const message = await stream.finalMessage();
  console.log(`\nStop reason: ${message.stop_reason}`);
  console.log(`Output tokens: ${message.usage.output_tokens}`);
} catch (error) {
  console.log(`\nThe stream broke: ${error.message}`);
}
```

What arrives, as an example:

```text Example stream
event: message_start
data: {"type":"message_start","message":{"id":"msg_01Hq7","type":"message","role":"assistant","content":[],"model":"{{ example_model }}","stop_reason":null,"stop_sequence":null,"usage":{"input_tokens":14,"output_tokens":1}}}

event: content_block_start
data: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}}

event: ping
data: {"type":"ping"}

event: content_block_delta
data: {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Soft rain on the roof"}}

event: content_block_stop
data: {"type":"content_block_stop","index":0}

event: message_delta
data: {"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null},"usage":{"output_tokens":17}}

event: message_stop
data: {"type":"message_stop"}
```

- The stream of a complete answer ends with `message_stop`. There is no `[DONE]` line.
- `message_delta` carries the `stop_reason` and the final counts. They replace earlier counts. Do not add them up.
- `ping` can come at any place. Ignore it, and ignore event types you do not know.

## Responses

```bash curl
curl -N {{ api }}/v1/responses \
  -H "Authorization: Bearer $BLANCE_API_KEY" \
  -H "Content-Type: application/json" \
  -d '{
    "model": "{{ example_openai_model }}",
    "max_output_tokens": 2048,
    "stream": true,
    "input": "Write a haiku about rain."
  }'
```

```python openai
import os
import openai

client = openai.OpenAI(
    base_url="{{ api }}/v1",
    api_key=os.environ["BLANCE_API_KEY"],
)

complete = False
try:
    stream = client.responses.create(
        model="{{ example_openai_model }}",
        max_output_tokens=2048,
        input="Write a haiku about rain.",
        stream=True,
    )
    for event in stream:
        if event.type == "response.output_text.delta":
            print(event.delta, end="", flush=True)
        elif event.type == "response.completed":
            complete = True
            print("\nTokens:", event.response.usage.total_tokens)
except openai.APIError as error:
    print("\nThe stream broke:", error.message)

if not complete:
    print("\nThis answer is not complete.")
```

```javascript openai
import OpenAI from "openai";

const client = new OpenAI({
  baseURL: "{{ api }}/v1",
  apiKey: process.env.BLANCE_API_KEY,
});

let complete = false;
try {
  const stream = await client.responses.create({
    model: "{{ example_openai_model }}",
    max_output_tokens: 2048,
    input: "Write a haiku about rain.",
    stream: true,
  });
  for await (const event of stream) {
    if (event.type === "response.output_text.delta") {
      process.stdout.write(event.delta);
    } else if (event.type === "response.completed") {
      complete = true;
      console.log(`\nTokens: ${event.response.usage.total_tokens}`);
    }
  }
} catch (error) {
  console.log(`\nThe stream broke: ${error.message}`);
}

if (!complete) console.log("\nThis answer is not complete.");
```

The events have names, from `response.created` to `response.completed`. `response.incomplete` comes instead when the answer reached its limit, and `response.failed` when it broke.

## Is the answer complete?

| Format | Complete when you see | Cut at its limit when you see |
|---|---|---|
| Chat completions | `finish_reason` is `stop` or `tool_calls` | `finish_reason` is `length` |
| Messages | `message_stop`, and `stop_reason` is `end_turn`, `stop_sequence` or `tool_use` | `stop_reason` is `max_tokens` or `model_context_window_exceeded` |
| Responses | `response.completed` | `response.incomplete` |

`content_filter` in chat completions and `refusal` in Messages mean that the model declined to answer. If none of these arrives, the stream broke. Do not store such an answer as a whole one.

## When a stream breaks

If the model or its connection fails in the middle of an answer, the stream ends with an error and without the usual end mark:

| Format | What you get |
|---|---|
| Chat completions | `data: {"error": {"message": "…", "type": "…", "param": null, "code": "…"}}`, and no `[DONE]` |
| Messages | `event: error` with the same body as other errors, and no `message_stop` |
| Responses | `event: response.failed` with the error inside the `response`, then a `data:` line with the error |

The SDKs raise an error in all three cases. The status stays 200, because it was sent at the beginning.

An error before the first part of the answer is usually a normal JSON error with its own status. See [Errors](/docs/errors). Only when the model needs more than 90 seconds to begin, we send status 200 first to keep the connection open. A later error then arrives inside the stream.

> **Money.** An answer that breaks after its first content costs its input and the output written so far. If it breaks before any content, it costs nothing.

## When you leave a stream

Close the connection and we stop the request at the model. You pay for the input and for everything written until then, thinking included.

- Sometimes the model has not told us its count yet. We then count the tokens ourselves, and the page of the request says **estimated**.
- With chat completions and Responses for OpenAI models the count comes at the very end. After you leave, we keep listening for up to 60 seconds to get the exact number. What the model writes in that time is charged. The same is true for requests without streaming.

To stop a request that runs on another machine, pause its key and tick the box that stops running requests too.

## Silence

Before the answer begins, up to 90 seconds can pass without any byte. After that, we send a sign of life whenever nothing has come for 15 seconds: a `ping` event in Messages, a comment line that begins with `:` in the other formats. The SDKs ignore both. If you read the stream yourself, skip lines that begin with a colon.

Set your read timeout to at least 120 seconds. With a shorter one your program gives up on requests that are still running. You pay for them, and an SDK sends them again.

If the model sends nothing for 300 seconds, the stream ends with an error.

If your program does not read for 60 seconds, we treat it as gone and stop the request.
