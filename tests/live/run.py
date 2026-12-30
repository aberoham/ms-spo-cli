#!/usr/bin/env python3
"""Runs the scenarios with a real `spo` against a tenant made for tests, and records them.

    python3 tests/live/run.py [--spo PATH | --build] [--raw DIR] [SCENARIO ...]

Needs mitmdump, and what `tenant.py` describes. It writes and deletes in that tenant.
Each scenario becomes DIR/<scenario>/: `steps.json`, and one file for each exchange.
Those files hold the tenant's data. `clean.py` makes the public form in `tests/recordings`.
"""

import argparse
import json
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import scenarios
from tenant import DIR, HOST, SETTINGS

ROOT = Path(__file__).resolve().parents[2]


class Run:
    """What a scenario uses: `run("file", "get", path)` gives the parsed JSON output."""

    def __init__(self, spo, raw, env):
        self.spo, self.raw, self.env = spo, raw, env
        self.steps = []
        self.tmp = Path(tempfile.mkdtemp()).resolve()

    def __call__(self, *args, expect=0, files=None):
        number = len(self.steps) + 1
        (self.raw / "step").write_text(f"{number:03}")
        for name, text in (files or {}).items():
            (self.tmp / name).write_text(text)
        # `{digest}` is that of the plan which the step before showed.
        certificate = os.path.abspath(self.env.get("SPO_LIVE_CERTIFICATE", "no certificate"))
        fill = {"{tmp}/app.pem": certificate, "{tmp}": str(self.tmp), "{digest}": self.digest()}
        argv = [*(self.filled(str(arg), fill) for arg in args), "--json"]
        env = {**self.env, "SPO_ACCOUNT": self.account}
        if "SPO_LIVE_CERTIFICATE" in env and self.account.startswith("app-"):
            env["SPO_CLIENT_ID"] = self.account.removeprefix("app-")
        done = subprocess.run([self.spo, *argv], env=env, capture_output=True, text=True, timeout=400)
        try:
            shown = done.stdout.replace(certificate, "{tmp}/app.pem").replace(str(self.tmp), "{tmp}")
            out = json.loads(shown) if shown.strip() else None
        except ValueError:
            out = {"text": done.stdout}
        self.steps.append({"args": [str(arg) for arg in args] + ["--json"], "files": files or {}, "account": self.account,
                           "exit": done.returncode, "stdout": out})
        if self.account == SETTINGS["selected"]:
            # What the token holds is not in a recording, and `doctor` prints it.
            self.steps[-1]["scope"] = "Sites.Selected"
        elif self.graph_scope:
            self.steps[-1]["graphScope"] = self.graph_scope
        if args[:2] == ("auth", "status") and done.returncode == 0:
            # It prints what the stored token holds.
            held = {token["resource"]: token["scope"] for token in out["results"]["tokens"]}
            self.steps[-1]["graphScope"] = held["graph"]
        # `None`: whatever comes is worth recording. Several codes: one of them.
        good = expect is None or done.returncode in (expect if isinstance(expect, tuple) else (expect,))
        mark = "ok " if good else "BAD"
        print(f"  {mark} exit {done.returncode}: spo {' '.join(map(str, args))[:150]}")
        if not good or expect is None:
            self.failed |= not good
            print("      expected", expect, "|", (done.stdout or done.stderr).replace("\n", " ")[:700])
        return out

    @staticmethod
    def filled(arg, fill):
        for name, text in fill.items():
            arg = arg.replace(name, text)
        return arg

    def digest(self):
        try:
            return self.steps[-1]["stdout"]["results"]["plan"]["digest"]
        except (IndexError, KeyError, TypeError):
            return "no plan"

    failed = False
    # What the token for Graph holds, where a scenario depends on it.
    graph_scope = None
    account = SETTINGS["account"]


def same_tenant(spo, env):
    """Stops unless `spo` is signed in to the tenant that the settings name. A plan says which it is."""
    plan = subprocess.run([spo, "folder", "create", "/Shared Documents/which-tenant", "--dry-run", "--json"],
                          env={**env, "HTTPS_PROXY": ""}, capture_output=True, text=True, timeout=120)
    if plan.returncode or json.loads(plan.stdout)["results"]["plan"]["tenant"] != SETTINGS["tenantId"]:
        sys.exit("spo is not signed in to the tenant made for tests, so nothing was run")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--spo", default=shutil.which("spo"))
    parser.add_argument("--build", action="store_true", help="this build, always as the app: see README.md")
    parser.add_argument("--raw", type=Path, default=ROOT / "target/live")
    parser.add_argument("scenarios", nargs="*")
    options = parser.parse_args()
    names = options.scenarios or list(scenarios.ALL)
    known = {**scenarios.ALL, **scenarios.NAMED}
    if unknown := set(names) - set(known):
        sys.exit(f"no such scenario: {', '.join(sorted(unknown))}")
    build = {}
    if options.build:
        subprocess.run(["cargo", "build", "--locked", "--example", "spo_app"], cwd=ROOT, check=True)
        options.spo = str(ROOT / "target/debug/examples/spo_app")
        build = {"SPO_LIVE_CERTIFICATE": str(DIR / "app.pem"), "SPO_CLIENT_ID": SETTINGS["clientId"],
                 "SPO_TENANT_ID": SETTINGS["tenantId"], "SPO_TENANT_HOST": HOST}
    failed = []
    for name in names:
        raw = options.raw.resolve() / name
        shutil.rmtree(raw, ignore_errors=True)
        raw.mkdir(parents=True, mode=0o700)
        (raw / "step").write_text("000")
        with socket.socket() as probe:
            probe.bind(("127.0.0.1", 0))
            port = probe.getsockname()[1]
        conf = options.raw.resolve() / ".proxy"
        proxy = subprocess.Popen(
            ["mitmdump", "-q", "--listen-host", "127.0.0.1", "--listen-port", str(port), "--set", f"confdir={conf}",
             "-s", str(ROOT / "tests/live/addon.py")], env={**os.environ, "SPO_LIVE_RAW": str(raw)})
        try:
            for _ in range(100):
                with socket.socket() as probe:
                    if probe.connect_ex(("127.0.0.1", port)) == 0:
                        break
                time.sleep(0.2)
            env = {**os.environ, **build, "HTTPS_PROXY": f"http://127.0.0.1:{port}", "SPO_NO_INPUT": "true",
                   "SPO_CA_BUNDLE": str(conf / "mitmproxy-ca-cert.pem"), "SPO_ACCOUNT": SETTINGS["account"]}
            print(name)
            run = Run(options.spo, raw, env)
            same_tenant(options.spo, env)
            same_tenant(options.spo, {**env, "SPO_ACCOUNT": SETTINGS["app"]})
            known[name](run)
        finally:
            proxy.terminate()
            proxy.wait()
        (raw / "steps.json").write_text(json.dumps(run.steps, indent=1))
        if run.failed:
            failed.append(name)
    if failed:
        sys.exit(f"not as expected: {', '.join(failed)}")


if __name__ == "__main__":
    main()
