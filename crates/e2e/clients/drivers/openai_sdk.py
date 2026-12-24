import os

import openai

from loop import plain, serve, tell


def client(ask):
    return openai.OpenAI(
        base_url=ask.get("base") or os.environ["CLIENT_BASE"] + "/v1",
        api_key=ask.get("key") or os.environ["CLIENT_KEY"],
        default_headers=ask.get("headers"),
        **ask.get("client", {}),
    )


def chat(ask):
    raw = client(ask).chat.completions.with_raw_response.create(**ask["params"])
    return {"message": plain(raw.parse()), "headers": {k.lower(): v for k, v in raw.headers.items()}}


def chat_stream(ask):
    text, finish, usage, chunks = "", None, None, 0
    for chunk in client(ask).chat.completions.create(stream=True, **ask["params"]):
        chunks += 1
        for choice in chunk.choices:
            text += choice.delta.content or ""
            finish = choice.finish_reason or finish
        usage = plain(chunk.usage) or usage
    return {"text": text, "finish": finish, "usage": usage, "chunks": chunks}


def respond(ask):
    raw = client(ask).responses.with_raw_response.create(**ask["params"])
    return {"message": plain(raw.parse()), "headers": {k.lower(): v for k, v in raw.headers.items()}}


def respond_stream(ask):
    text, last, events = "", None, []
    for event in client(ask).responses.create(stream=True, **ask["params"]):
        events.append(event.type)
        if event.type == "response.output_text.delta":
            text += event.delta
        last = plain(getattr(event, "response", None)) or last
    return {"text": text, "message": last, "events": events}


def leave(ask):
    if "messages" in ask["params"]:
        with client(ask).chat.completions.create(stream=True, **ask["params"]) as stream:
            for chunk in stream:
                if chunk.choices and chunk.choices[0].delta.content:
                    break
    else:
        with client(ask).responses.create(stream=True, **ask["params"]) as stream:
            for event in stream:
                if event.type == "response.output_text.delta":
                    break
    return {}


def tools(ask):
    """Several turns through chat completions: every call of a tool gets `result`, until the model is done."""
    own, params, stops = client(ask), dict(ask["params"]), []
    messages = list(params.pop("messages"))
    more = list(ask.get("then", []))
    while True:
        choice = own.chat.completions.create(messages=messages, **params).choices[0]
        stops.append(choice.finish_reason)
        messages.append(choice.message)
        for call in choice.message.tool_calls or []:
            messages.append({"role": "tool", "tool_call_id": call.id, "content": ask["result"]})
        if not choice.message.tool_calls:
            if not more:
                return {"stops": stops, "text": choice.message.content}
            messages.append({"role": "user", "content": more.pop(0)})


def respond_tools(ask):
    own, params, turns = client(ask), dict(ask["params"]), 0
    items = list(params.pop("input"))
    more = list(ask.get("then", []))
    while True:
        response = own.responses.create(input=items, **params)
        turns += 1
        items += response.output
        calls = [item for item in response.output if item.type == "function_call"]
        for call in calls:
            items.append({"type": "function_call_output", "call_id": call.call_id, "output": ask["result"]})
        if not calls:
            if not more:
                return {"turns": turns, "text": response.output_text}
            items.append({"role": "user", "content": more.pop(0)})


def embed(ask):
    result = client(ask).embeddings.create(**ask["params"])
    return {"vectors": [item.embedding for item in result.data], "usage": plain(result.usage)}


def models(ask):
    return {"ids": [model.id for model in client(ask).models.list()]}


def model(ask):
    return {"model": plain(client(ask).models.retrieve(ask["id"]))}


def get(ask):
    return {"answer": client(ask).get(ask["path"], cast_to=object)}


def seen(error):
    return tell(error, getattr(error, "code", None), getattr(error, "type", None))


serve(
    {
        f.__name__: f
        for f in (
            chat, chat_stream, respond, respond_stream, leave, tools, respond_tools, embed, models, model, get,
        )
    },
    seen,
)
