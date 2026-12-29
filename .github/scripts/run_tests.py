#!/usr/bin/env python3
"""Run what `cargo test --all-targets --locked` runs, several programs at once.

Cargo runs one test program after another, and most of ours wait more than they
compute. A program that fails has its whole output printed, and the others still
run. One that hangs is stopped. Without a single test program, or with one that reports no result, this
fails too.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor, as_completed

AT_ONCE = 4
# These start first, so that none of them is left to run alone at the end.
SLOWEST = ["test regressions", "test flows", "test uploads", "test relocations"]
LONGEST = 900  # seconds for one program; the slowest takes about 50 on a Mac
RESULT = re.compile(r"^test result: ok\. (\d+) passed", re.MULTILINE)


def programs(messages):
    """The test programs among cargo's messages, as (name, path, package folder)."""
    found = []
    for line in messages.splitlines():
        if not line.startswith("{"):
            continue
        message = json.loads(line)
        if message.get("reason") == "compiler-artifact" and message.get("executable"):
            if message["profile"]["test"]:
                target = message["target"]
                name = f"{target['kind'][0]} {target['name']}"
                found.append((name, message["executable"], os.path.dirname(message["manifest_path"])))
    return found


def run(program):
    name, path, folder = program
    started = time.monotonic()
    end = None
    # A file and not a pipe: a process that the program leaves behind could
    # hold a pipe open for ever.
    with tempfile.TemporaryFile() as written:
        process = subprocess.Popen([path], cwd=folder, stdin=subprocess.DEVNULL, stdout=written,
                                   stderr=subprocess.STDOUT)
        try:
            process.wait(LONGEST)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
            end = f"stopped after {LONGEST} s"
        written.seek(0)
        output = written.read().decode("utf-8", errors="replace")
    result = RESULT.search(output)
    passed = int(result.group(1)) if process.returncode == 0 and result and not end else None
    return name, passed, time.monotonic() - started, end or f"exit code {process.returncode}", output


def main():
    build = subprocess.run(
        ["cargo", "test", "--all-targets", "--locked", "--no-run",
         "--message-format=json-render-diagnostics"],
        stdout=subprocess.PIPE, text=True, encoding="utf-8")
    if build.returncode != 0:
        return build.returncode
    found = programs(build.stdout)
    if not found:
        print("cargo built no test programs")
        return 1
    found.sort(key=lambda one: SLOWEST.index(one[0]) if one[0] in SLOWEST else len(SLOWEST))
    failed, total = [], 0
    with ThreadPoolExecutor(AT_ONCE) as pool:
        # As they end, so that one that hangs does not hold back a failure.
        for ended in as_completed([pool.submit(run, program) for program in found]):
            name, passed, seconds, end, output = ended.result()
            if passed is None:
                failed.append(name)
                print(f"FAILED {name}, {end}\n{output}", flush=True)
            else:
                total += passed
                print(f"ok     {name}: {passed} passed in {seconds:.1f}s", flush=True)
    print(f"{len(found)} programs, {total} tests passed"
          + (f", FAILED: {', '.join(failed)}" if failed else ""))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8", errors="replace")
    sys.exit(main())
