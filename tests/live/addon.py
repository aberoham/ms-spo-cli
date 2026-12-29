"""mitmproxy addon: writes each exchange with Graph or SharePoint as one JSON file.

It never writes a token. The Authorization and Cookie headers are left out. Of the
identity platform only the token endpoint is recorded, and there only what `sign_in`
names: every other field of the form and of the answer is left out or replaced. The secret in a pre-authenticated
address is replaced before anything reaches the disk. The files still hold the
tenant's data: keep them out of the repository. `clean.py` makes the public form.
"""

import base64
import hashlib
import json
import os
import re
import urllib.parse
from pathlib import Path

OUT = Path(os.environ["SPO_LIVE_RAW"])
REQUEST_HEADERS = ["content-type", "if-match", "content-range", "accept", "x-http-method"]
RESPONSE_HEADERS = ["content-type", "location", "etag", "retry-after", "content-range"]
SECRET = re.compile(r"((?:tempauth|access_token|sig|prooftoken)=)[^&\"'\s\\]+", re.IGNORECASE)
CANARY = "canary-tempauth-recorded"
# The address that tells how a copy goes on holds, encoded, the key of a storage queue, in its path and query.
OPERATION = re.compile(r"(/operations/)[^\"'\s]+")


def hide(value):
    if isinstance(value, str):
        value = OPERATION.sub(lambda found: found[1] + hashlib.sha256(found[0].encode()).hexdigest()[:20], value)
        return SECRET.sub(lambda found: found[1] + CANARY, value)
    if isinstance(value, list):
        return [hide(item) for item in value]
    if isinstance(value, dict):
        return {key: hide(item) for key, item in value.items()}
    return value


def body(content):
    if not content:
        return None
    try:
        return {"json": hide(json.loads(content))}
    except ValueError:
        pass
    try:
        content = hide(content.decode()).encode()
    except UnicodeDecodeError:
        pass
    return {"base64": base64.b64encode(content).decode()}


def kept(headers, names):
    return {name: hide(headers[name]) for name in names if name in headers}


FORM = ["grant_type", "client_id", "scope", "client_assertion_type"]
ANSWER = ["token_type", "expires_in", "ext_expires_in", "scope", "error", "error_codes"]


def sign_in(content, answer):
    """What was asked for a token, and an answer with a made-up token that holds the same permissions."""
    asked = dict(urllib.parse.parse_qsl(content.decode()))
    form = {name: asked[name] for name in FORM if name in asked}
    reply = {name: answer[name] for name in ANSWER if name in answer}
    if "access_token" in answer:
        host = urllib.parse.urlsplit(asked["scope"].split(" ")[0]).hostname
        name = "graph" if host == "graph.microsoft.com" else re.search(r"(-my|-admin|)\.sharepoint\.com$", host)[1][1:] or "tenant"
        claims = answer["access_token"].split(".")[1]
        claims = json.loads(base64.urlsafe_b64decode(claims + "=" * (-len(claims) % 4)))
        held = json.dumps({key: claims[key] for key in ("roles", "scp") if key in claims}, separators=(",", ":"))
        reply["access_token"] = f"canary-{name}-access.{base64.urlsafe_b64encode(held.encode()).decode().rstrip('=')}.x"
    return {"form": form}, {"json": reply}


class Recorder:
    def __init__(self):
        self.count = 0

    def response(self, flow):
        host = flow.request.pretty_host
        # A renewal comes in any scenario, whenever a token is old. Only this one is about it.
        identity = OUT.name == "sign_in" and host == "login.microsoftonline.com" and flow.request.path.endswith("/oauth2/v2.0/token")
        if not identity and host != "graph.microsoft.com" and not host.endswith(".sharepoint.com"):
            return
        if identity:
            asked, answered = sign_in(flow.request.content, json.loads(flow.response.content))
        else:
            asked, answered = body(flow.request.content), body(flow.response.content)
        self.count += 1
        step = (OUT / "step").read_text().strip()
        record = {
            "method": flow.request.method,
            "host": host,
            "target": hide(flow.request.path),
            "requestHeaders": kept(flow.request.headers, REQUEST_HEADERS),
            "request": asked,
            "status": flow.response.status_code,
            "headers": kept(flow.response.headers, RESPONSE_HEADERS),
            "response": answered,
        }
        path = OUT / f"{step}-{self.count:05}.json"
        path.write_text(json.dumps(record, indent=1))


addons = [Recorder()]
