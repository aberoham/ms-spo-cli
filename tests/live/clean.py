#!/usr/bin/env python3
"""Turns recordings of `run.py` into the public form: tests/recordings/<scenario>.json.

    python3 tests/live/clean.py [--raw DIR] [SCENARIO ...]

Every name, address and id of the tenant becomes a made-up one, the same one everywhere in a recording, so
that `tests/recordings.rs` can play it back. It stops if anything that it knows to be private is left.
`cargo test --test fixture_lint` checks the result once more.
"""

import argparse
import base64
import json
import re
import sys
from pathlib import Path

from tenant import SETTINGS

ROOT = Path(__file__).resolve().parents[2]
NAME, DOMAIN = SETTINGS["name"], SETTINGS["domain"]
GUID = re.compile(r"(?:(?<![0-9a-fA-F])|(?<=%[0-9a-fA-F]{2}))[0-9a-fA-F]{8}-(?:[0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}(?![0-9a-fA-F])")
BARE_GUID = re.compile(r"(?<![0-9a-zA-Z])[0-9a-f]{32}(?![0-9a-zA-Z])")
DRIVE = re.compile(r"b(!|%21)([A-Za-z0-9_-]{64})(?![A-Za-z0-9_-])")
ITEM = re.compile(r"(?<![A-Z0-9])01[A-Z2-7]{32}(?![A-Z0-9])")
LINK = re.compile(r"(/:\w:/\w/(?:[^/\"\s?]+/)*)([A-Za-z0-9_-]{30,})")
SHARE = re.compile(r"u!([A-Za-z0-9_-]+)")
# The address that tells how a copy goes on holds, encoded, the key of a storage queue, in its path and in its
# query.
OPERATION = re.compile(r"(/operations/)[^\"'\s]+")
# Anything long and encoded that the rules above do not know may hide a secret or a name.
ENCODED = re.compile(r"[A-Za-z0-9+/_=%-]{80,}")
PUID = re.compile(r"(?<![0-9A-Za-z])[0-9a-fA-F]{16}(?![0-9A-Za-z])")
# Ids that Microsoft documents and that are the same in every tenant.
KNOWN = {"00000000-0000-0000-0000-000000000000", "00000003-0000-0000-c000-000000000000",
         "00000003-0000-0ff1-ce00-000000000000"}
# The ends of made-up ids. Each has a letter, so that it has a small and a capital form.
NUMBERS = [f"{number:02x}" for number in range(256) if not f"{number:02x}".isdigit()]


class Cleaner:
    def __init__(self):
        self.ids = {SETTINGS["tenantId"].lower(): "02"}
        self.others = {}
        people = SETTINGS.get("names", {})
        self.words = []
        for person, public in zip([SETTINGS["owner"], *SETTINGS["people"]],
                                  [("alex.wilber", "Alex Wilber"), ("kim.akers", "Kim Akers"), ("sam.green", "Sam Green")]):
            local, (new, full) = person.split("@")[0], public
            self.words += [(f"{local}@{DOMAIN}", f"{new}@contoso.example"),
                           (f"{local}%40{DOMAIN}", f"{new}%40contoso.example"),
                           (re.sub(r"\W", "_", person), re.sub(r"\W", "_", f"{new}@contoso.example"))]
            self.words += [(name, full if index == 0 else full.split()[min(index - 1, 1)])
                           for index, name in enumerate(people.get(person, []))]
        organisation = SETTINGS.get("organisation", NAME)
        self.words = [(organisation, "Contoso"), (re.sub(r"\W", "", organisation), "Contoso"), *self.words,
                      (DOMAIN, "contoso.example"), (NAME, "contoso")]

    def guid(self, found):
        text = found[0].lower()
        if text in KNOWN:
            return found[0]
        if text not in self.ids:
            if len(self.ids) > len(NUMBERS):
                raise SystemExit("more ids than the lint allows in one recording: split the scenario")
            self.ids[text] = NUMBERS[len(self.ids) - 1]
        new = f"00000000-0000-4000-8000-0000000000{self.ids[text]}"
        # SharePoint writes the same id in small and in capital letters, and for `spo` those can differ.
        return new.upper() if found[0] != text else new

    def number(self, kind, text):
        known = self.others.setdefault(kind, {})
        return known.setdefault(text, len(known) + 1)

    def text(self, text):
        # An address in a sharing id is encoded once more.
        def share(found):
            raw = found[1] + "=" * (-len(found[1]) % 4)
            try:
                address = base64.urlsafe_b64decode(raw).decode()
            except ValueError:
                return found[0]
            return "u!" + base64.urlsafe_b64encode(self.text(address).encode()).decode().rstrip("=")

        text = SHARE.sub(share, text)
        text = LINK.sub(lambda f: f"{f[1]}made-up-sharing-link-{self.number('link', f[2]):02}", text)
        text = OPERATION.sub(lambda f: f"{f[1]}made-up-operation-{self.number('operation', f[0]):02}?tempauth=canary-tempauth-recorded", text)
        text = DRIVE.sub(lambda f: f"b{f[1]}made-up-drive-{self.number('drive', f[2]):02}", text)
        text = ITEM.sub(lambda f: f"01MADEUPITEM{self.number('item', f[0]):04}", text)
        text = GUID.sub(self.guid, text)
        text = BARE_GUID.sub(lambda f: self.guid(re.match(".*", "-".join(
            [f[0][:8], f[0][8:12], f[0][12:16], f[0][16:20], f[0][20:]]))).replace("-", ""), text)
        for old, new in self.words:
            text = re.sub(re.escape(old), new, text, flags=re.IGNORECASE)
        return PUID.sub(lambda f: f"1003000000000{self.number('puid', f[0]):03}" if re.match("(?i)1003", f[0]) else f[0], text)

    def value(self, value):
        if isinstance(value, str):
            return self.text(value)
        if isinstance(value, list):
            return [self.value(item) for item in value]
        if isinstance(value, dict):
            return {self.text(key): self.value(item) for key, item in value.items()}
        return value


def write(recorded, out, scenarios=()):
    """Writes the public form of each scenario in the folder `recorded` to the folder `out`."""
    private = [NAME, DOMAIN, SETTINGS["tenantId"], SETTINGS["clientId"], *SETTINGS.get("private", [])]
    for raw in sorted(recorded.iterdir()):
        if not (raw / "steps.json").exists() or scenarios and raw.name not in scenarios:
            continue
        cleaner, steps = Cleaner(), json.loads((raw / "steps.json").read_text())
        for number, step in enumerate(steps, 1):
            step["exchanges"] = []
            for path in sorted(raw.glob(f"{number:03}-*.json"), key=lambda p: p.name):
                exchange = json.loads(path.read_text())
                exchange["requestHeaders"].pop("accept", None)
                step["exchanges"].append({key: item for key, item in exchange.items() if item not in (None, {})})
        text = json.dumps(cleaner.value(steps), indent=1, ensure_ascii=False) + "\n"
        for word in private:
            if word.lower() in text.lower():
                sys.exit(f"{raw.name}: something private is left; nothing was written for it")
        for found in ENCODED.findall(re.sub("00000000-0000-4000-8000-0000000000..", " ", text)):
            if max(map(len, found.split("/"))) >= 80 and not found.startswith("aHR0cHM6Ly9jb250b3Nv"):
                sys.exit(f"{raw.name}: a long encoded text that no rule knows ({found[:12]}…, {len(found)} characters); nothing was written for it")
        (out / f"{raw.name}.json").write_text(text)
        print(f"{raw.name}: {len(steps)} steps, {sum(len(s['exchanges']) for s in steps)} exchanges, {len(text) // 1024} KiB")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--raw", type=Path, default=ROOT / "target/live")
    parser.add_argument("scenarios", nargs="*")
    options = parser.parse_args()
    write(options.raw, ROOT / "tests/recordings", options.scenarios)


if __name__ == "__main__":
    main()
