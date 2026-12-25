import os

import anthropic

from loop import plain, serve, tell


def client(ask):
    return anthropic.Anthropic(
        base_url=ask.get("base") or os.environ["CLIENT_BASE"],
        api_key=ask.get("key") or os.environ["CLIENT_KEY"],
        default_headers=ask.get("headers"),
        **ask.get("client", {}),
    )


def create(ask):
    raw = client(ask).messages.with_raw_response.create(**ask["params"])
    return {"message": plain(raw.parse()), "headers": {k.lower(): v for k, v in raw.headers.items()}}


def stream(ask):
    events, text = 0, ""
    with client(ask).messages.stream(**ask["params"]) as stream:
        for event in stream:
            events += 1
            if event.type == "text":
                text += event.text
        return {"message": plain(stream.get_final_message()), "events": events, "text": text}


def raw_stream(ask):
    return {"events": [event.type for event in client(ask).messages.create(stream=True, **ask["params"])]}


def leave(ask):
    with client(ask).messages.stream(**ask["params"]) as stream:
        for event in stream:
            if event.type == "text":
                break
    return {}


def tools(ask):
    """Several turns: every call of a tool gets `result`, until the model is done."""
    own, params, stops = client(ask), dict(ask["params"]), []
    messages = list(params.pop("messages"))
    while True:
        with own.messages.stream(messages=messages, **params) as stream:
            message = stream.get_final_message()
        stops.append(message.stop_reason)
        messages.append({"role": "assistant", "content": message.content})
        calls = [block for block in message.content if block.type == "tool_use"]
        if not calls:
            for more in ask.get("then", []):
                messages.append({"role": "user", "content": more})
                last = own.messages.create(messages=messages, **params)
                messages.append({"role": "assistant", "content": last.content})
                stops.append(last.stop_reason)
                message = last
            return {"stops": stops, "text": "".join(b.text for b in message.content if b.type == "text")}
        results = [{"type": "tool_result", "tool_use_id": call.id, "content": ask["result"]} for call in calls]
        messages.append({"role": "user", "content": results})


def count(ask):
    return {"tokens": client(ask).messages.count_tokens(**ask["params"]).input_tokens}


def models(ask):
    return {"ids": [model.id for model in client(ask).models.list()]}


def model(ask):
    return {"model": plain(client(ask).models.retrieve(ask["id"]))}


def get(ask):
    return {"answer": client(ask).get(ask["path"], cast_to=object)}


def seen(error):
    return tell(error, getattr(error, "error_code", None), getattr(error, "type", None))


serve(
    {f.__name__: f for f in (create, stream, raw_stream, leave, tools, count, models, model, get)},
    seen,
)
