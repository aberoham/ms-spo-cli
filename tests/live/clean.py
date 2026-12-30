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
import urllib.parse
from pathlib import Path

from tenant import SETTINGS

ROOT = Path(__file__).resolve().parents[2]
NAME, DOMAIN = SETTINGS["name"], SETTINGS["domain"]
GUID = re.compile(r"(?:(?<![0-9a-fA-F])|(?<=%[0-9a-fA-F]{2}))[0-9a-fA-F]{8}-(?:[0-9a-fA-F]{4}-){3}[0-9a-fA-F]{12}(?![0-9a-fA-F])")
BARE_GUID = re.compile(r"(?<![0-9a-zA-Z])[0-9a-fA-F]{32}(?![0-9a-zA-Z])")
DRIVE = re.compile(r"b(!|%21)([A-Za-z0-9_-]{64})(?![A-Za-z0-9_-])")
ITEM = re.compile(r"(?<![A-Z0-9])01[A-Z2-7]{32}(?![A-Z0-9])")
# When something changed, and its number among all changes there: the end of a change token.
CHANGE = re.compile(r"(?i)(?<=[0-9a-f])(;|%3b)\d{18}(?:;|%3b)\d+")
LINK = re.compile(r"(/:\w:/\w/(?:[^/\"\s?]+/)*)([A-Za-z0-9_-]{30,})")
# A content type's id ends with one of a list or a site.
CONTENT_TYPE = re.compile(r"(0x01(?:[0-9A-F]{2})*?00)([0-9A-F]{32})(?![0-9A-F])")
# Graph gives people, groups and sharing links ids that are encoded names.
TOKEN = re.compile(r"([A-Za-z0-9+/_-]{12,})(={0,2})")
# The address of a shared item. The `21` of an encoded `!` would pass for the start of the token.
SHARE = re.compile(r"(?<![A-Za-z0-9])(u%21)([A-Za-z0-9_-]{12,})")
OPERATION = re.compile(r"(/operations/)(?!\$)[^\"'\s]+")
# Anything long and encoded that the rules above do not know may hide a secret or a name.
ENCODED = re.compile(r"[A-Za-z0-9+/_=%-]{80,}")
PUID = re.compile(r"(?<![0-9A-Za-z])[0-9a-fA-F]{16}(?![0-9A-Za-z])")
# Ids that Microsoft documents and that are the same in every tenant.
KNOWN = {"00000000-0000-0000-0000-000000000000", "268004ae-ef6b-4e9b-8425-127220d84719", "b92aeee2-c92c-4b67-abcc-024e471bc140",
         "00000003-0000-0000-c000-000000000000",
         "00000003-0000-0ff1-ce00-000000000000"}
# The ends of made-up ids. Each has a letter, so that it has a small and a capital form.
NUMBERS = [f"{number:02x}" for number in range(256) if not f"{number:02x}".isdigit()]


def decoded(token):
    """The text that a token holds in base64, or None."""
    try:
        raw = base64.b64decode(token.replace("-", "+").replace("_", "/") + "=" * (-len(token) % 4), validate=True)
        text = raw.decode()
    except ValueError:
        return None
    return text if text and all(c.isprintable() or c.isspace() for c in text) else None


def layers(text):
    """The text, and what is encoded in it, and what is encoded in that. Starts at each part of a path too."""
    yield text
    plain = urllib.parse.unquote(text)
    if plain != text:
        yield from layers(plain)
    for word in set(re.findall(r"[A-Za-z0-9+/_-]{12,}", text)):
        for part in {word, *word.split("/")}:
            inner = decoded(part)
            if inner:
                yield from layers(inner)


def spellings(word):
    """How a word looks as it is, in hex, and inside a longer text in base64, wherever it starts there."""
    yield word.lower()
    for raw in {form.encode(code) for form in (word, word.lower()) for code in ("utf-8", "utf-16-le")}:
        yield raw.hex()
        for before in range(3):
            code = base64.b64encode(b"\0" * before + raw).decode()
            # Leaves out the characters that depend on what is before and after.
            inside = code[(0, 2, 3)[before]:(len(raw) + before) // 3 * 4]
            if len(inside) >= 8:
                yield inside.lower()
                yield inside.replace("+", "-").replace("/", "_").lower()


class Cleaner:
    def __init__(self):
        self.ids = {SETTINGS["tenantId"].lower(): "02"}
        self.others = {}
        people = SETTINGS.get("names", {})
        self.words = []
        if len(SETTINGS["people"]) > 2:
            sys.exit("there are made-up names for two people only")
        for person, public in zip([SETTINGS["owner"], *SETTINGS["people"]],
                                  [("alex.wilber", "Alex Wilber"), ("kim.akers", "Kim Akers"), ("sam.green", "Sam Green")]):
            local, (new, full) = person.split("@")[0], public
            self.words += [(f"{local}@{DOMAIN}", f"{new}@contoso.example"),
                           (f"{local}%40{DOMAIN}", f"{new}%40contoso.example"),
                           (re.sub(r"\W", "_", person), re.sub(r"\W", "_", f"{new}@contoso.example"))]
            self.words += [(name, full if index == 0 else full.split()[min(index - 1, 1)])
                           for index, name in enumerate(people.get(person, []))]
        outside = SETTINGS["guest"]
        self.words += [(outside, "pat.guest@contoso.example"),
                       (outside.replace("@", "_"), "pat.guest_contoso.example"),
                       (re.sub(r"\W", "_", outside), "pat_guest_contoso_example")]
        organisation = SETTINGS.get("organisation", NAME)
        self.words += [(organisation, "Contoso"), (re.sub(r"\W", "", organisation), "Contoso"),
                       (DOMAIN, "contoso.example"), (NAME, "contoso")]
        # A long name first: a shorter one can be a part of it.
        self.words.sort(key=lambda pair: -len(pair[0]))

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
        def again(token, padding):
            old = decoded(token) if len(token) >= 12 else None
            if old is None:
                # A slash is a base64 character, and also parts a path.
                parts = token.split("/")
                if len(parts) == 1:
                    return token + padding
                return "/".join([*(again(part, "") for part in parts[:-1]), again(parts[-1], padding)])
            new = self.text(old)
            if new == old:
                return token + padding
            code = base64.b64encode(new.encode()).decode()
            if "+" not in token and "/" not in token:
                code = code.replace("+", "-").replace("/", "_")
            return code if padding else code.rstrip("=")

        text = SHARE.sub(lambda f: f[1] + again(f[2], ""), text)
        text = TOKEN.sub(lambda f: again(f[1], f[2]), text)
        text = CHANGE.sub(lambda f: f"{f[1]}639000000000000000{f[1]}1", text)
        # A site that Microsoft makes and deletes by itself.
        text = re.sub(r"entra-temp-m365-[0-9a-f]{8}\b", "entra-temp-m365-00000000", text)
        text = re.sub(r"(?<=Job\n)639\d{15}(?=\n)", "639000000000000000", text)
        text = LINK.sub(lambda f: f"{f[1]}made-up-sharing-link-{self.number('link', f[2]):02}", text)
        text = OPERATION.sub(lambda f: f"{f[1]}made-up-operation-{self.number('operation', f[0]):02}?tempauth=canary-tempauth-recorded", text)
        text = DRIVE.sub(lambda f: f"b{f[1]}made-up-drive-{self.number('drive', f[2]):02}", text)
        text = ITEM.sub(lambda f: f"01MADEUPITEM{self.number('item', f[0]):04}", text)
        text = CONTENT_TYPE.sub(lambda f: f"{f[1]}{self.number('content type', f[2]):032}", text)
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
            whole = decoded(value["base64"]) if list(value) == ["base64"] else None
            if whole is not None:
                # Another length may need the padding that the body did not have.
                return {"base64": base64.b64encode(self.text(whole).encode()).decode()}
            return {self.text(key): self.value(item) for key, item in value.items()}
        return value


def write(recorded, out, scenarios=()):
    """Writes the public form of each scenario in the folder `recorded` to the folder `out`."""
    private = [NAME, DOMAIN, SETTINGS["tenantId"], SETTINGS["clientId"], SETTINGS["owner"], *SETTINGS["people"],
               SETTINGS.get("organisation", NAME), re.sub(r"\W", "", SETTINGS.get("organisation", NAME)),
               *(re.sub(r"\W", "_", person) for person in [SETTINGS["owner"], *SETTINGS["people"]]),
               *(name for names in SETTINGS.get("names", {}).values() for name in names if len(name) > 4),
               *SETTINGS.get("private", [])]
    outside = SETTINGS["guest"]
    if outside != "pat.guest@contoso.example":
        private += [outside, outside.replace("@", "_"), re.sub(r"\W", "_", outside)]
    needles = {spelling for word in private for spelling in spellings(word)}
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
        for layer in layers(text):
            if any(needle in layer.lower() for needle in needles):
                sys.exit(f"{raw.name}: something private is left; nothing was written for it")
            if any(found[0].lower() not in KNOWN and not found[0].startswith("00000000-0000-4000-8000-")
                   for found in GUID.finditer(layer)) or any(
                    not found[0].startswith("0000000000004000") for found in BARE_GUID.finditer(layer)
                    if not found[0].startswith("0" * 20)):
                sys.exit(f"{raw.name}: a real id is left; nothing was written for it")
        # The administration's list of sites has the same address in every tenant, and is sent with `%5F` for `_`.
        known = r"00000000-0000-4000-8000-0000000000..|%2FLists%2FDO%5FNOT%5FDELETE%5FSPLIST%5FTENANTADMIN%5FAGGREGATED%5FSITECOLLECTIONS"
        # Several rows or groups by number, and nothing but numbers.
        known += r"|filter=Id%20eq%20\d+(?:%20or%20Id%20eq%20\d+)*(?![A-Za-z0-9+/_=%-])"
        for found in ENCODED.findall(re.sub(known, " ", text)):
            if any(len(part) >= 80 and not decoded(part.removeprefix("u%21")) for part in found.split("/")):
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
