"""Exercise the release audit with deterministic scanner responses."""

import contextlib
import io
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import release_security_check as audit  # noqa: E402


class FakeProcess:
    def __init__(self, command, scenario, repo):
        self.pid = 1
        tree = "RUST" if "deny" in command else "UI" if "--prefix" in command else "ROOT"
        self.returncode = scenario.get(f"{tree}_STATUS", 0)
        default = "advisories ok" if tree == "RUST" else "found 0 vulnerabilities"
        self.output = scenario.get(f"{tree}_MESSAGE", default) + "\n"
        self.timed_out = scenario.get(f"{tree}_TIMEOUT", False)
        if scenario.get("DIRTY_DURING_SCAN") and tree == "RUST":
            (repo / "untracked").touch()

    def communicate(self, timeout=None):
        if self.timed_out and timeout is not None:
            raise subprocess.TimeoutExpired("scan", timeout)
        return self.output, None


class ReleaseSecurityCheck(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.repo = Path(temp.name).resolve()
        self.git("init", "-q")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "commit.gpgsign=false", "commit", "--allow-empty", "-qm", "Candidate")
        self.which = {"git": "git", "cargo": "cargo", "cargo-deny": "cargo-deny", "npm": "npm"}
        previous = Path.cwd()
        os.chdir(self.repo)
        self.addCleanup(os.chdir, previous)

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.repo, text=True).strip()

    def scan(self, expected_status, *messages, **scenario):
        out, err = io.StringIO(), io.StringIO()
        status = 0
        popen = lambda command, **_: FakeProcess(command, scenario, self.repo)  # noqa: E731
        with mock.patch.object(audit.shutil, "which", side_effect=lambda t: self.which.get(t)), \
                mock.patch.object(audit, "POPEN", popen), \
                mock.patch.object(audit, "kill_tree"), \
                contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            try:
                audit.main()
            except audit.Failure as error:
                print(error, file=err)
                status = 1
        text = out.getvalue() + err.getvalue()
        self.assertEqual(status, expected_status, text)
        for message in messages:
            self.assertIn(message, text)

    def test_clean(self):
        self.scan(0, self.git("rev-parse", "HEAD"), "RustSec: passed", "npm-root: passed", "npm-ui: passed")
        self.assertEqual(self.git("status", "--porcelain"), "")

    def test_moderate_report_remains_visible(self):
        self.scan(0, "npm-ui: passed", "moderate advisory", UI_MESSAGE="moderate advisory")

    def test_each_advisory_blocks_and_other_checks_are_reported(self):
        scenarios = (
            ("RUST", "RustSec", "RustSec advisory"),
            ("ROOT", "npm-root", "high advisory"),
            ("UI", "npm-ui", "critical advisory"),
        )
        for key, name, finding in scenarios:
            with self.subTest(scanner=name):
                passed = [f"{other}: passed" for _, other, _ in scenarios if other != name]
                self.scan(1, f"{name}: failed", finding, *passed,
                          **{f"{key}_STATUS": 1, f"{key}_MESSAGE": finding})

    def test_service_failure_blocks(self):
        self.scan(1, "npm-ui: failed", "registry unavailable", UI_STATUS=1, UI_MESSAGE="registry unavailable")

    def test_missing_tool_blocks(self):
        del self.which["npm"]
        self.scan(1, "required tool missing: npm")

    def test_timeout_blocks(self):
        self.scan(1, "RustSec: timed out", "npm-ui: passed", RUST_TIMEOUT=True)

    def test_dirty_checkout_blocks(self):
        (self.repo / "untracked").touch()
        self.scan(1, "run from a clean checkout")

    def test_checkout_changed_during_scan_blocks(self):
        self.scan(1, "the checkout changed during the audit", DIRTY_DURING_SCAN=True)


if __name__ == "__main__":
    unittest.main()
