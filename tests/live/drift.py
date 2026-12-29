#!/usr/bin/env python3
"""Shows where SharePoint now answers in another way than in `tests/recordings`.

    python3 tests/live/run.py && python3 tests/live/drift.py [--raw DIR]

It compares what `run.py` just recorded with the recordings in the repository, scenario by scenario: how each
command ended, and for each kind of request the statuses, the error codes, and the names and types of the
fields in the answers. Values are not compared, and a request that was sent again counts once. Exits 1 when something differs. A field that comes and goes
with the tenant's data shows up too, so read the list before you believe it.
"""

import argparse
import difflib
import json
import re
import sys
import tempfile
import urllib.parse
from pathlib import Path

import clean

IDS = re.compile(r"b(?:!|%21)made-up-drive-\d+|01MADEUPITEM\d+|00000000-0000-[0-9a-f-]+|u![\w-]+|\(\d+\)|made-up-[\w-]*\d+|aTowaS50[\w-]+",
                 re.I)
KINDS = {dict: "object", list: "list", str: "text", bool: "yes/no", int: "number", float: "number", type(None): "null"}


def route(exchange):
    path = IDS.sub("ID", exchange["target"].partition("?")[0])
    path = re.sub(r"'[^']*'", "'…'", path.replace("%27", "'"))
    path = re.sub(r":/.*?(:/|$)", r":/…\1", path)
    query = IDS.sub("ID", urllib.parse.unquote(exchange["target"].partition("?")[2]))
    # Which rows, and so how many, is not the same twice. `$top` has to fit them.
    rows = len(re.findall(r"Id eq \d+", query))
    if rows:
        query = query.replace(f"$top={rows}&", "$top=N&", 1)
        query = re.sub(r"Id eq \d+(?: or Id eq \d+)*", "Id eq N", query)
    query = "&".join(part for part in query.split("&") if not part.startswith("tempauth="))
    return f"{exchange['method']} {exchange['host']}{path}{'?' if query else ''}{query}"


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


def shape(exchange):
    body = (exchange.get("response") or {}).get("json")
    if exchange["status"] < 400:
        return set(fields(body))
    error = (body.get("error") or body.get("odata.error") or {}) if isinstance(body, dict) else {}
    return {f"the error code {error.get('code')}"}


def told(args):
    """A command without its ids. The number of a row grows with each run."""
    return ["ID" if args[0] == "item" and arg.isdigit() else IDS.sub("ID", arg) for arg in args]


def answered(step):
    """The requests of a step without those that `spo` sent again, because a server was busy or failed."""
    sent = step["exchanges"]
    again = [one["status"] in (429, 500, 502, 503, 504)
             and all(one[part] == after[part] for part in ("method", "host", "target")) for one, after in zip(sent, sent[1:])]
    return {**step, "exchanges": [one for one, repeated in zip(sent, [*again, False]) if not repeated]}


def differences(old, new):
    old, new = [answered(step) for step in old], [answered(step) for step in new]
    for number, (before, now) in enumerate(zip(old, new), 1):
        if told(before["args"]) != told(now["args"]):
            yield f"step {number}: another command. Record this scenario again"
            return
        if before["exit"] != now["exit"]:
            yield f"step {number}, spo {' '.join(now['args'])}: exit {before['exit']} became {now['exit']}"
        asked = [[f"{route(each)}: HTTP {each['status']}" for each in step["exchanges"]] for step in (before, now)]
        if asked[0] != asked[1]:
            yield f"step {number}, spo {' '.join(now['args'][:3])}: {len(asked[0])} requests became {len(asked[1])}, or \
another order or status"
            yield from (f"    {line}" for line in difflib.unified_diff(*asked, lineterm="", n=0) if line[:2] not in ("--", "++", "@@"))
    if len(old) != len(new):
        yield f"{len(old)} steps became {len(new)}"
    # The same difference in many steps is one line.
    lines = {}
    for number, (before, now) in enumerate(zip(old, new), 1):
        for one, other in zip(before["exchanges"], now["exchanges"]):
            if route(one) != route(other):
                break
            for sign, only in (("-", shape(one) - shape(other)), ("+", shape(other) - shape(one))):
                if only:
                    more = f" and {len(only) - 8} more" if len(only) > 8 else ""
                    line = f"{sign} {route(one)}\n      {', '.join(sorted(only)[:8])}{more}"
                    lines.setdefault(line, set()).add(number)
    for line, steps in lines.items():
        yield f"{line} (step {', '.join(map(str, sorted(steps)))})"


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--raw", type=Path, default=clean.ROOT / "target/live")
    raw = parser.parse_args().raw
    found = False
    with tempfile.TemporaryDirectory() as fresh:
        clean.write(raw, Path(fresh))
        paths = sorted(Path(fresh).glob("*.json"))
        if not paths:
            sys.exit(f"no recorded scenario in {raw}")
        for path in paths:
            recorded = clean.ROOT / "tests/recordings" / path.name
            if not recorded.exists():
                print(f"{path.stem}: not in tests/recordings")
                found = True
                continue
            lines = list(differences(json.loads(recorded.read_text()), json.loads(path.read_text())))
            print(f"{path.stem}: {'as recorded' if not lines else ''}")
            print("".join(f"  {line}\n" for line in lines), end="")
            found |= bool(lines)
    sys.exit(found)


if __name__ == "__main__":
    main()
