"""Regression tests for the release artifact contract."""

import base64
import hashlib
import json
import tempfile
import unittest
from pathlib import Path

import release_assets

VERSION = "0.3.1"


class ReleaseAssetsTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        for platform in release_assets.PLATFORMS:
            directory = self.root / f"candidate-packages-{platform}"
            directory.mkdir()
            files, targets = release_assets.package_layout(platform, VERSION)
            for name in set(files) | {f"{name}.sig" for name in targets.values()}:
                (directory / name).write_text(name)
        self.metadata = self.root / "candidate-metadata"
        self.metadata.mkdir()
        self.status = self.root / "draft.json"

    def test_signed_version_reads_the_trusted_comment(self):
        def sig(comment):
            text = f"untrusted comment: x\nRUQ=\ntrusted comment: {comment}\nAA==\n"
            return base64.b64encode(text.encode()).decode()

        self.assertEqual(
            release_assets.signed_version(sig("timestamp:1\tfile:Gall.AppImage\tversion:0.3.6")),
            "0.3.6",
        )
        self.assertIsNone(release_assets.signed_version(sig("timestamp:1\tfile:Gall.AppImage")))

    def test_draft_requires_the_packages_from_the_verified_candidate(self):
        packages, targets = release_assets.collect_packages(VERSION, self.root)
        self.assertEqual(len(targets), 18)
        self.assertEqual(targets["windows-x86_64"], "Gall_0.3.1_x64-setup.exe")
        self.assertEqual(targets["darwin-x86_64"], "Gall_0.3.1_x64.app.tar.gz")
        self.assertEqual(targets["linux-aarch64-deb"], "Gall_0.3.1_arm64.deb")
        manifest = self.metadata / "latest.json"
        manifest.write_text("{}")
        packages[manifest.name] = manifest
        (self.metadata / "SHA256SUMS").write_text(release_assets.checksums(packages))

        draft = self.root / "draft"
        release_assets.prepare_draft(VERSION, self.root, draft)
        for name in packages:
            self.assertEqual((draft / name).read_bytes(), packages[name].read_bytes())

        installer = packages["Gall_0.3.1_x64-setup.exe"]
        installer.write_text("tampered")
        with self.assertRaisesRegex(ValueError, "candidate checksums"):
            release_assets.prepare_draft(VERSION, self.root, self.root / "tampered")

        installer.with_name(f"{installer.name}.sig").unlink()
        with self.assertRaisesRegex(ValueError, "missing.*setup.exe.sig"):
            release_assets.prepare_draft(VERSION, self.root, self.root / "missing")

    def test_uploaded_draft_requires_matching_names_and_digests(self):
        output = self.root / "output"
        output.mkdir()
        (output / "package").write_bytes(b"package")
        digest = hashlib.sha256(b"package").hexdigest()
        draft = {
            "isDraft": True,
            "isPrerelease": False,
            "assets": [{"name": "package", "digest": f"sha256:{digest}"}],
        }
        self.status.write_text(json.dumps(draft))
        release_assets.verify_upload(VERSION, output, self.status)

        draft["assets"].append({"name": "unexpected.txt", "digest": "sha256:0"})
        self.status.write_text(json.dumps(draft))
        with self.assertRaisesRegex(ValueError, "unexpected.txt"):
            release_assets.verify_upload(VERSION, output, self.status)

        draft["assets"] = [{"name": "package", "digest": "sha256:0"}]
        self.status.write_text(json.dumps(draft))
        with self.assertRaisesRegex(ValueError, "mismatched: package"):
            release_assets.verify_upload(VERSION, output, self.status)


    def test_release_notes_link_every_installer_under_its_system(self):
        changelog = f"# Changelog\n\n## Unreleased\n\n- later\n\n## {VERSION} — 2026-12-01\n\n- New thing\n\n## 0.0.1\n\n- old\n"
        notes = release_assets.release_notes(VERSION, "o/r", changelog)
        base = f"https://github.com/o/r/releases/download/v{VERSION}/"
        installers = [
            f"Gall_{VERSION}_aarch64.dmg", f"Gall_{VERSION}_x64.dmg",
            f"Gall_{VERSION}_x64-setup.exe", f"Gall_{VERSION}_x64_en-US.msi",
            f"Gall-{VERSION}-windows-x64-portable.zip",
            f"Gall_{VERSION}_amd64.AppImage", f"Gall_{VERSION}_aarch64.AppImage",
            f"Gall_{VERSION}_amd64.deb", f"Gall_{VERSION}_arm64.deb",
            f"Gall-{VERSION}-1.x86_64.rpm", f"Gall-{VERSION}-1.aarch64.rpm",
        ]
        for name in installers:
            self.assertIn(f"[`{name}`]({base}{name})", notes)
        positions = [notes.index(h) for h in ("### macOS", "### Windows", "### Linux", "## What's new")]
        self.assertEqual(positions, sorted(positions))
        self.assertIn("- New thing", notes)
        self.assertNotIn("- later", notes)
        self.assertNotIn("- old", notes)
        self.assertNotIn("What's new", release_assets.release_notes(VERSION, "o/r", "# Changelog\n"))


if __name__ == "__main__":
    unittest.main()
