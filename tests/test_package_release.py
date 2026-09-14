import json
from io import BytesIO
from pathlib import Path
import shutil
import subprocess
import sys
import tarfile
from tempfile import TemporaryDirectory
import unittest


PACKAGER = Path(__file__).resolve().parents[1] / "scripts" / "package-release.py"
ARCHIVE = "dist/openphysicalai-0.1.0-source.tar.gz"
PREFIX = "openphysicalai-0.1.0/"


class ReleaseArchiveTest(unittest.TestCase):
    def setUp(self):
        temporary = TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)
        script = self.root / "scripts" / PACKAGER.name
        script.parent.mkdir()
        shutil.copyfile(PACKAGER, script)
        self.git("init", "-q", "--template=")
        for name in (
            ".env.example", ".gitignore", ".github/workflows/check.yml",
            "Cargo.toml", "Cargo.lock", "README.md", "SECURITY.md",
            "THIRD_PARTY_NOTICES.md", "package.json", "package-lock.json",
            "apps/api/Cargo.toml",
        ):
            path = self.root / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text("Committed fixture\n")
        (self.root / "package.json").write_text(json.dumps({"version": "0.1.0"}))
        self.git("add", ".")
        self.commit()
        self.revision = self.git("rev-parse", "HEAD").strip()

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True)

    def commit(self):
        self.git(
            "-c", "user.name=Release Fixture", "-c", "user.email=release@example.com",
            "-c", "commit.gpgsign=false", "-c", "core.hooksPath=/dev/null",
            "commit", "-qm", "Release fixture",
        )

    def package(self, *args):
        return subprocess.run(
            [sys.executable, "scripts/package-release.py", *args],
            cwd=self.root, capture_output=True, text=True,
        )

    def test_packages_the_selected_commit_even_if_head_and_worktree_differ(self):
        (self.root / "README.md").write_text("Later commit\n")
        self.git("add", "README.md")
        self.commit()
        (self.root / "SECURITY.md").write_text("Staged change\n")
        self.git("add", "SECURITY.md")
        (self.root / "package.json").write_text('{"version": "0.9.0"}')
        untracked = self.root / "docs" / "local-notes.json"
        untracked.parent.mkdir()
        untracked.write_text("{}")

        result = self.package(self.revision)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(self.root / ARCHIVE) as archive:
            self.assertNotIn(PREFIX + "docs/local-notes.json", archive.getnames())
            for name in ("README.md", "SECURITY.md"):
                self.assertEqual(archive.extractfile(PREFIX + name).read(), b"Committed fixture\n")
        result = self.package(self.revision, "--verify", ARCHIVE)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotEqual(self.package("HEAD", "--verify", ARCHIVE).returncode, 0)

    def test_verifier_rejects_an_extra_member(self):
        result = self.package(self.revision)
        self.assertEqual(result.returncode, 0, result.stderr)
        with tarfile.open(self.root / ARCHIVE) as archive:
            members = [(m, archive.extractfile(m).read()) for m in archive]
        with tarfile.open(self.root / ARCHIVE, "w:gz") as archive:
            for member, data in members:
                archive.addfile(member, BytesIO(data))
            archive.addfile(tarfile.TarInfo(PREFIX + "docs/local-notes.json"), BytesIO())
        result = self.package(self.revision, "--verify", ARCHIVE)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unexpected or duplicate archive member", result.stderr)

    def test_rejects_a_committed_path_outside_the_release_policy(self):
        forbidden = self.root / "docs" / ".env"
        forbidden.parent.mkdir()
        forbidden.write_text("Synthetic configuration\n")
        self.git("add", "-f", str(forbidden))
        self.commit()

        result = self.package("HEAD")
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("Unexpected entry in release commit", result.stderr)


if __name__ == "__main__":
    unittest.main()
