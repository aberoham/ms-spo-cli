"""mitmproxy addon: writes each exchange with Graph or SharePoint as one JSON file.

It never writes a token. The Authorization and Cookie headers are left out, the
identity platform is not recorded at all, and the secret in a pre-authenticated
address is replaced before anything reaches the disk. The files still hold the
tenant's data: keep them out of the repository. `clean.py` makes the public form.
"""

import base64
import hashlib
import json
import os
import re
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


class Recorder:
    def __init__(self):
        self.count = 0

    def response(self, flow):
        host = flow.request.pretty_host
        if host != "graph.microsoft.com" and not host.endswith(".sharepoint.com"):
            return
        self.count += 1
        step = (OUT / "step").read_text().strip()
        record = {
            "method": flow.request.method,
            "host": host,
            "target": hide(flow.request.path),
            "requestHeaders": kept(flow.request.headers, REQUEST_HEADERS),
            "request": body(flow.request.content),
            "status": flow.response.status_code,
            "headers": kept(flow.response.headers, RESPONSE_HEADERS),
            "response": body(flow.response.content),
        }
        path = OUT / f"{step}-{self.count:05}.json"
        path.write_text(json.dumps(record, indent=1))


addons = [Recorder()]
