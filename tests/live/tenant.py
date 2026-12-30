"""Signs in to the test tenant as an app with a certificate, for what `spo` cannot do yet:
making the sites, lists and columns that the scenarios use, and removing them.

SPO_LIVE_DIR holds app.pem (key and certificate) and settings.json:
{"tenantId": ..., "clientId": ..., "name": "<name>", "domain": "<name>.onmicrosoft.com", "owner": ...,
"people": [..., ...], "account": ..., "organisation": ..., "private": [...],
"app": "app-<client id>", "selected": "app-<client id of the app with Sites.Selected>",
"channel": "/sites/<site of a private channel>", "guest": "<address of a guest>",
"names": {"<sign-in address>": ["<full name>", "<given name>", "<family name>"]}}.
`private` lists the words that must never be in a recording, such as the names of people.
"""

import base64
import hashlib
import json
import os
import re
import ssl
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

DIR = Path(os.environ.get("SPO_LIVE_DIR", Path.home() / ".config/spo-test-tenant"))
SETTINGS = json.loads((DIR / "settings.json").read_text())
NAME = SETTINGS["name"]
HOST = f"{NAME}.sharepoint.com"
_tokens = {}


def _b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def _token(host):
    kept = _tokens.get(host)
    if kept and kept[1] > time.time() + 120:
        return kept[0]
    pem = (DIR / "app.pem").read_text()
    certificate = re.search(r"-----BEGIN CERTIFICATE-----(.*?)-----END", pem, re.S)[1]
    thumbprint = _b64(hashlib.sha256(base64.b64decode(certificate)).digest())
    url = f"https://login.microsoftonline.com/{SETTINGS['tenantId']}/oauth2/v2.0/token"
    now, client = int(time.time()), SETTINGS["clientId"]
    claims = {"aud": url, "iss": client, "sub": client, "jti": str(uuid.uuid4()), "nbf": now, "exp": now + 300}
    head = {"alg": "PS256", "typ": "JWT", "x5t#S256": thumbprint}
    signed = f"{_b64(json.dumps(head).encode())}.{_b64(json.dumps(claims).encode())}"
    signature = subprocess.run(
        ["openssl", "dgst", "-sha256", "-sigopt", "rsa_padding_mode:pss", "-sigopt", "rsa_pss_saltlen:32",
         "-sign", str(DIR / "app.pem")], input=signed.encode(), capture_output=True, check=True).stdout
    form = {"client_id": client, "grant_type": "client_credentials", "scope": f"https://{host}/.default",
            "client_assertion_type": "urn:ietf:params:oauth:client-assertion-type:jwt-bearer",
            "client_assertion": f"{signed}.{_b64(signature)}"}
    with urllib.request.urlopen(url, urllib.parse.urlencode(form).encode()) as answer:
        got = json.load(answer)
    _tokens[host] = (got["access_token"], now + got["expires_in"])
    return got["access_token"]


def graph_roles():
    """What the app's token for Graph holds, as `spo` reads it from the same token."""
    body = _token("graph.microsoft.com").split(".")[1]
    return " ".join(json.loads(base64.urlsafe_b64decode(body + "=" * (-len(body) % 4)))["roles"])


def call(method, url, body=None, **headers):
    """Sends one request and gives (status, body). `url` may be a path on the tenant's host."""
    if url.startswith("/"):
        url = f"https://{HOST}{url}"
    host = urllib.parse.urlsplit(url).hostname
    if host != "graph.microsoft.com" and host not in (HOST, f"{NAME}-my.sharepoint.com", f"{NAME}-admin.sharepoint.com"):
        raise SystemExit("not a host of the test tenant")
    kind = "application/json" if host == "graph.microsoft.com" else "application/json;odata=nometadata"
    request = urllib.request.Request(url, method=method, data=None if body is None else json.dumps(body).encode())
    for name, value in {"Authorization": f"Bearer {_token(host)}", "Accept": kind, "Content-Type": kind, **headers}.items():
        request.add_header(name.replace("_", "-"), value)
    if body is None and method != "GET":
        request.add_header("Content-Length", "0")
    try:
        with urllib.request.urlopen(request) as answer:
            status, text = answer.status, answer.read()
    except urllib.error.HTTPError as error:
        status, text = error.code, error.read()
    try:
        return status, json.loads(text) if text else None
    except ValueError:
        return status, text.decode(errors="replace")
