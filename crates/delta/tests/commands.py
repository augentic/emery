#!/usr/bin/env python3
"""Two scripted CLI peers for the native companion tests."""

import json
import os
from pathlib import Path
import signal
import sys
import time

root = Path(os.environ["CASE"])
scenario = os.environ["SCENARIO"]
args = sys.argv[1:]
signal.alarm(30)


def emit(**value):
    print(json.dumps(value), flush=True)


def log(name, text):
    with (root / name).open("a") as f:
        print(text, file=f)


if Path(sys.argv[0]).name == "emery":
    assert args == ["show", "amendment", "--format", "json"]
    cwd = Path.cwd()
    assert cwd in [root / "first", root / "second"]
    log("calls", cwd.name)
    if scenario == "nothing-staged":
        print("tracing line {not an envelope}", file=sys.stderr)
        print(json.dumps({"error": "nothing-staged", "message": "no proposal",
                          "hint": "run specify", "exit-code": 2}, indent=2), file=sys.stderr)
        print("runtime stopped {after the envelope}", file=sys.stderr)
        sys.exit(2)
    if scenario in ("takeover", "detached-during-read"):
        signal.pause()
    if scenario == "oversize":
        # Below the wire limit as text, but over it once JSON-escaped.
        emit(body="\n" * (8 * 1024 * 1024))
        sys.exit(0)
    emit(revision="P1", body=f"review for {cwd.name}", document={"target": cwd.name})
    sys.exit(0)

assert args[:2] == ["--json", "thread"]
verb = args[2]
if verb == "contract":
    assert len(args) == 3
    emit(operation="contract", min=9 if scenario == "contract" else 8, max=13)
    sys.exit(0)

external = args[6]
assert args[3:] == ["--source", "emery-delta", "--external-id", external, "--", "thread-link"]
path = root / f"record-{external}"
producer = dict(source="emery-delta", external_id=external, next_sequence=2 if path.exists() else 1)
checkouts = ["first", "second"] if scenario == "multiple" else ["second" if scenario == "wrong-path" else "first"]
if verb == "status":
    replaced = scenario == "replaced" or (scenario == "rebound-after-read" and (root / "calls").exists())
    unavailable = scenario == "no-checkouts" or (scenario == "unavailable-after-read" and (root / "calls").exists())
    emit(operation="status", thread_id="canonical", producer=producer,
         access={"state": "local_only" if scenario == "denied" else "granted"},
         worktrees={"status": "unavailable"} if unavailable else {"status": "available", "items": [
             {"reference": "replacement" if replaced else c, "checkouts": [
                 {"directory": str(root / c), "state": "attached", "active": True}]}
             for c in checkouts]})
elif verb == "watch":
    emit(type="ready", thread_id="canonical", producer=producer)
    emit(type="item", item={"kind": "user_message", "content": {"text": "/emery build"}})
    if scenario == "detached-before-live":
        emit(type="worktrees", worktrees=[])
    emit(type="live")
    emit(type="turn", state="running" if scenario == "busy" else "idle")
    if scenario == "takeover-before-read":
        emit(type="turn", state="running")
    emit(type="worktrees", worktrees=[{"reference": c, "name": c} for c in checkouts])
    if scenario in ("takeover", "detached-during-read"):
        while not (root / "calls").exists():
            time.sleep(.01)
        if scenario == "takeover":
            emit(type="turn", state="running")
        else:
            emit(type="worktrees", worktrees=[])
    signal.pause()
elif verb == "append":
    raw = sys.stdin.buffer.read()
    record = json.loads(raw)
    assert record["sequence"] == record["schemaVersion"] == 1
    assert "turnSequence" not in record
    assert record["update"]["sessionUpdate"] == "agent_message" and record["update"]["messageId"] == external
    log("appends", external)
    if scenario == "refused":
        emit(error={"code": "invalid_record", "message": "Delta rejected the record", "retryable": False})
        sys.exit(1)
    if scenario == "fence":
        disposition = "fenced"
    elif path.exists():
        assert path.read_bytes() == raw
        disposition = "duplicate"
    else:
        path.write_bytes(raw)
        if scenario == "lost":
            emit(error={"code": "disconnected", "message": "disconnected", "retryable": True})
            sys.exit(1)
        disposition = "recorded"
    emit(operation="appended", thread_id="canonical", sequence=1, turn_sequence=None,
         next_sequence=2, disposition=disposition, version="actor.42", duplicate=disposition == "duplicate")
else:
    raise AssertionError(verb)
