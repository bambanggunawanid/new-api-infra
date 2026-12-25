"""Reads one question as JSON from each line of the input, answers with one line of JSON."""

import json
import sys
import time


def tell(error, code, kind):
    """What a program sees of an error."""
    return {
        "ok": False,
        "class": type(error).__name__,
        "status": getattr(error, "status_code", None),
        "code": code,
        "type": kind,
        "message": str(getattr(error, "message", error)),
        "request_id": getattr(error, "request_id", None),
    }


def plain(value):
    return value.model_dump(mode="json") if hasattr(value, "model_dump") else value


def serve(tasks, seen):
    for line in sys.stdin:
        ask = json.loads(line)
        begin = time.monotonic()
        try:
            answer = {"ok": True, **tasks[ask["do"]](ask)}
        except Exception as error:  # every kind is an answer of its own
            answer = seen(error)
        answer["seconds"] = time.monotonic() - begin
        print(json.dumps(answer), flush=True)
