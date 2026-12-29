#!/usr/bin/env python3
"""Shows where SharePoint now answers in another way than in `tests/recordings`.

    python3 tests/live/run.py && python3 tests/live/drift.py [--raw DIR]

It compares what `run.py` just recorded with the recordings in the repository, scenario by scenario: how each
command ended, and for each kind of request the statuses, the error codes, and the names and types of the
fields in the answers. Values are not compared. Exits 1 when something differs. A field that comes and goes
with the tenant's data shows up too, so read the list before you believe it.
"""

import argparse
import json
import re
import sys
import tempfile
from pathlib import Path

import clean

IDS = re.compile(r"b!made-up-drive-\d+|01MADEUPITEM\d+|00000000-0000-[0-9a-f-]+|u![\w-]+|\(\d+\)|made-up-[\w-]*\d+",
                 re.I)
KINDS = {dict: "object", list: "list", str: "text", bool: "yes/no", int: "number", float: "number", type(None): "null"}


def route(exchange):
    path = IDS.sub("ID", exchange["target"].partition("?")[0])
    path = re.sub(r"'[^']*'", "'…'", path.replace("%27", "'"))
    path = re.sub(r":/.*?(:/|$)", r":/…\1", path)
    return f"{exchange['method']} {exchange['host']}{path}"


def fields(value, path=""):
    """Each field of an answer with its type, as `value[].name: text`."""
    if isinstance(value, dict):
        for name, inner in value.items():
            yield from fields(inner, f"{path}.{name}" if path else name)
    elif isinstance(value, list):
        for inner in value:
            yield from fields(inner, f"{path}[]")
    if path:
        yield f"{path}: {KINDS[type(value)]}"


def shape(steps):
    routes = {}
    for step in steps:
        for exchange in step["exchanges"]:
            seen = routes.setdefault(route(exchange), set())
            seen.add(f"HTTP {exchange['status']}")
            body = (exchange.get("response") or {}).get("json")
            if exchange["status"] < 400:
                seen.update(fields(body))
            elif isinstance(body, dict):
                error = body.get("error") or body.get("odata.error") or {}
                seen.add(f"HTTP {exchange['status']} with the code {error.get('code')}")
    return routes


def differences(old, new):
    for number, (before, now) in enumerate(zip(old, new), 1):
        if [IDS.sub("ID", arg) for arg in before["args"]] != [IDS.sub("ID", arg) for arg in now["args"]]:
            yield f"step {number}: another command. Record this scenario again"
            return
        if before["exit"] != now["exit"]:
            yield f"step {number}, spo {' '.join(now['args'])}: exit {before['exit']} became {now['exit']}"
    if len(old) != len(new):
        yield f"{len(old)} steps became {len(new)}"
    old, new = shape(old), shape(new)
    for name in sorted(old.keys() | new.keys()):
        if name not in new or name not in old:
            yield f"{'no longer' if name in old else 'newly'} asked: {name}"
            continue
        for sign, only in (("-", old[name] - new[name]), ("+", new[name] - old[name])):
            if only:
                more = f" and {len(only) - 8} more" if len(only) > 8 else ""
                yield f"{sign} {name}\n      {', '.join(sorted(only)[:8])}{more}"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--raw", type=Path, default=clean.ROOT / "target/live")
    raw = parser.parse_args().raw
    found = False
    with tempfile.TemporaryDirectory() as fresh:
        clean.write(raw, Path(fresh))
        for path in sorted(Path(fresh).glob("*.json")):
            recorded = clean.ROOT / "tests/recordings" / path.name
            if not recorded.exists():
                print(f"{path.stem}: not in tests/recordings")
                continue
            lines = list(differences(json.loads(recorded.read_text()), json.loads(path.read_text())))
            print(f"{path.stem}: {'as recorded' if not lines else ''}")
            print("".join(f"  {line}\n" for line in lines), end="")
            found |= bool(lines)
    sys.exit(found)


if __name__ == "__main__":
    main()
