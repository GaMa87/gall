"""Regression tests for Linux .deb/.rpm desktop entry normalization."""

import stat
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import normalize_linux_packages as norm  # noqa: E402


class NormalizeLinuxPackagesTests(unittest.TestCase):
    def test_normalize_md5sums_rewrites_only_legacy_desktop_path(self):
        original = (
            "dfd7ae808efb454492a91a9c41cab324  usr/bin/gall\n"
            "0a64a14fc2984c543c0f91b3517e36f7  usr/share/applications/Gall.desktop\n"
            "0ae2b2a0e6b026f7cda38d427e9884e2  usr/share/metainfo/org.gall.app.metainfo.xml\n"
        )
        updated = norm.normalize_md5sums_text(original)
        self.assertIn("0a64a14fc2984c543c0f91b3517e36f7  usr/share/applications/gall.desktop\n", updated)
        self.assertNotIn("Gall.desktop", updated)
        self.assertIn("dfd7ae808efb454492a91a9c41cab324  usr/bin/gall\n", updated)
        # Idempotent when already lowercase.
        self.assertEqual(norm.normalize_md5sums_text(updated), updated)

    def test_normalize_md5sums_handles_leading_dot_slash(self):
        original = "0a64a14fc2984c543c0f91b3517e36f7  ./usr/share/applications/Gall.desktop\n"
        self.assertEqual(
            norm.normalize_md5sums_text(original),
            "0a64a14fc2984c543c0f91b3517e36f7  ./usr/share/applications/gall.desktop\n",
        )

    def test_normalize_desktop_in_tree_renames_and_is_idempotent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apps = root / "usr/share/applications"
            apps.mkdir(parents=True)
            (apps / "Gall.desktop").write_text("[Desktop Entry]\nName=Gall\n", encoding="utf-8")

            self.assertTrue(norm.normalize_desktop_in_tree(root, "test.deb"))
            self.assertFalse((apps / "Gall.desktop").exists())
            self.assertTrue((apps / "gall.desktop").is_file())

            # Second run is a clean no-op.
            self.assertFalse(norm.normalize_desktop_in_tree(root, "test.deb"))

    def test_normalize_desktop_in_tree_rejects_both_or_neither(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            apps = root / "usr/share/applications"
            apps.mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "missing"):
                norm.normalize_desktop_in_tree(root, "empty.deb")

            (apps / "Gall.desktop").write_text("a", encoding="utf-8")
            (apps / "gall.desktop").write_text("b", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "contains both"):
                norm.normalize_desktop_in_tree(root, "dup.deb")

    def test_verify_deb_listing_requires_canonical_lowercase_desktop(self):
        good = (
            "-rwxr-xr-x root/root 100 2026-12-06 10:00 ./usr/bin/gall\n"
            "-rw-r--r-- root/root 200 2026-12-06 10:00 ./usr/share/applications/gall.desktop\n"
        )
        norm.verify_deb_listing(good, "good.deb")

        bad = (
            "-rwxr-xr-x root/root 100 2026-12-06 10:00 ./usr/bin/gall\n"
            "-rw-r--r-- root/root 200 2026-12-06 10:00 ./usr/share/applications/Gall.desktop\n"
        )
        with self.assertRaisesRegex(ValueError, "Gall.desktop"):
            norm.verify_deb_listing(bad, "bad.deb")

    def test_normalize_rpm_file_entries_and_spec_generation(self):
        files = [
            (stat.S_IFREG | 0o755, "/usr/bin/gall"),
            (stat.S_IFDIR | 0o755, "/usr/lib/Gall"),
            (stat.S_IFREG | 0o644, "/usr/share/applications/Gall.desktop"),
        ]
        normalized, changed = norm.normalize_rpm_file_entries(files, "Gall.rpm")
        self.assertTrue(changed)
        self.assertEqual(
            normalized,
            [
                (stat.S_IFREG | 0o755, "/usr/bin/gall"),
                (stat.S_IFDIR | 0o755, "/usr/lib/Gall"),
                (stat.S_IFREG | 0o644, "/usr/share/applications/gall.desktop"),
            ],
        )

        # Already normalized -> unchanged.
        again, changed_again = norm.normalize_rpm_file_entries(normalized, "Gall.rpm")
        self.assertFalse(changed_again)
        self.assertEqual(again, normalized)

        meta = norm.RpmMetadata(
            name="gall",
            version="0.3.4",
            release="1",
            epoch="0",
            arch="x86_64",
            summary="Keyboard-first file manager",
            license="MIT AND GPL-3.0-only",
            url="https://github.com/GaMa87/gall",
            group="Unspecified",
            description="Long description",
            requires=["libgtk-3.so.0()(64bit)", "libwebkit2gtk-4.1.so.0()(64bit)"],
            files=normalized,
        )
        spec = norm.build_rpm_spec(meta, Path("/tmp/payload"))
        self.assertIn("Name:           gall\n", spec)
        self.assertIn("Epoch:          0\n", spec)
        self.assertIn("AutoReqProv:    no\n", spec)
        self.assertIn("Requires:        libgtk-3.so.0()(64bit)\n", spec)
        self.assertIn('%dir "/usr/lib/Gall"\n', spec)
        self.assertIn('"/usr/share/applications/gall.desktop"\n', spec)
        self.assertNotIn("Gall.desktop", spec)


if __name__ == "__main__":
    unittest.main()
