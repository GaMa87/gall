#!/usr/bin/env python3
"""Check the locked release dependencies without installing or building Gall.

Runs on Linux, macOS and Windows. Needs git, cargo, cargo-deny and npm on PATH.
"""

import os
import shutil
import subprocess
import sys
import threading

DEADLINE_SECONDS = 60
POPEN = subprocess.Popen
NPM_AUDIT = [
    "audit", "--package-lock-only", "--include=dev", "--include=optional", "--include=peer",
    "--audit-level=high", "--offline=false", "--prefer-offline=false", "--fetch-retries=0",
    "--fetch-timeout=20000",
]


class Failure(Exception):
    pass


def fail(message):
    raise Failure(f"Release security check: {message}")


def git(*args):
    return subprocess.check_output(["git", *args], text=True, encoding="utf-8").strip()


def porcelain():
    return git("status", "--porcelain", "--untracked-files=normal")


def run_check(command, results, name):
    """Run one scanner with a hard deadline and store (status, output)."""
    kwargs = {"start_new_session": True} if os.name != "nt" else {
        "creationflags": subprocess.CREATE_NEW_PROCESS_GROUP}
    process = POPEN(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                               text=True, encoding="utf-8", errors="replace", **kwargs)
    try:
        output, _ = process.communicate(timeout=DEADLINE_SECONDS)
        results[name] = ("passed" if process.returncode == 0 else f"failed (exit {process.returncode})", output)
    except subprocess.TimeoutExpired:
        kill_tree(process)
        output, _ = process.communicate()
        results[name] = (f"timed out ({DEADLINE_SECONDS} seconds)", output or "")


def kill_tree(process):
    if os.name == "nt":
        subprocess.run(["taskkill", "/F", "/T", "/PID", str(process.pid)],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    else:
        import signal
        try:
            os.killpg(process.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def main():
    tools = {}
    for tool in ("git", "cargo", "cargo-deny", "npm"):
        found = shutil.which(tool)
        if not found:
            fail(f"required tool missing: {tool}")
        tools[tool] = found

    os.chdir(git("rev-parse", "--show-toplevel"))
    if porcelain():
        fail("run from a clean checkout of the release candidate")
    candidate = git("rev-parse", "HEAD")
    print(f"Checking release candidate {candidate}")

    checks = [
        ("RustSec", [tools["cargo"], "deny", "--locked", "--all-features", "check",
                     "advisories", "--hide-inclusion-graph"]),
        ("npm-root", [tools["npm"], "--color=false", *NPM_AUDIT]),
        ("npm-ui", [tools["npm"], "--color=false", "--prefix", "ui", *NPM_AUDIT]),
    ]
    results = {}
    threads = [threading.Thread(target=run_check, args=(command, results, name)) for name, command in checks]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()

    failed = False
    for name, _ in checks:
        status, output = results[name]
        print(f"\n{name}: {status}")
        print(output, end="" if output.endswith("\n") or not output else "\n")
        failed = failed or status != "passed"

    if git("rev-parse", "HEAD") != candidate or porcelain():
        fail("the checkout changed during the audit; rerun on the release candidate")
    if failed:
        fail("resolve the failed checks before tagging")
    print("Dependency checks passed. Review reported advisories and complete the release code review before tagging.")


if __name__ == "__main__":
    try:
        main()
    except Failure as error:
        print(error, file=sys.stderr)
        sys.exit(1)
