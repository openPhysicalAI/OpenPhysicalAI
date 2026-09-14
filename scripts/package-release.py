#!/usr/bin/env python3
"""Create or verify a deterministic source archive from a Git commit."""

import argparse
import gzip
import hashlib
from io import BytesIO
import json
from pathlib import Path, PurePosixPath
import re
import subprocess
import tarfile
from tempfile import TemporaryDirectory


ROOT = Path(__file__).resolve().parents[1]
REQUIRED_FILES = {
    ".env.example", ".gitignore", ".github/workflows/check.yml",
    "Cargo.toml", "Cargo.lock", "README.md", "SECURITY.md",
    "THIRD_PARTY_NOTICES.md", "package.json", "package-lock.json",
    "apps/api/Cargo.toml",
}
OPTIONAL_FILES = {"LICENSE", "LICENSE.md", "NOTICE"}
SOURCE_DIRS = (
    "apps/api/src", "apps/web", "apps/desktop", "packages/shared",
    "docker", "docs", "schemas", "scripts", "tests",
)
SOURCE_SUFFIXES = {
    ".css", ".html", ".js", ".json", ".lock", ".md", ".mjs", ".py",
    ".rs", ".sql", ".toml", ".yaml", ".yml",
}
GENERATED_DIRS = {"__pycache__", "dist", "node_modules", "target", "var"}


def git(*args):
    return subprocess.check_output(["git", "--no-replace-objects", *args], cwd=ROOT)


def source_path_allowed(name):
    if name in REQUIRED_FILES or name in OPTIONAL_FILES:
        return True
    path = PurePosixPath(name)
    return (
        any(name.startswith(directory + "/") for directory in SOURCE_DIRS)
        and all(not part.startswith(".") and part not in GENERATED_DIRS for part in path.parts)
        and "\\" not in name
        and (path.suffix in SOURCE_SUFFIXES or path.name in ("Dockerfile", "Dockerfile.offline"))
    )


def committed_files(commit):
    files = {}
    for entry in git("ls-tree", "-r", "-z", "--full-tree", commit).split(b"\0"):
        if not entry:
            continue
        metadata, path = entry.split(b"\t", 1)
        mode, kind, blob = metadata.decode("ascii").split()
        name = path.decode("utf-8")
        if kind != "blob" or mode not in ("100644", "100755") or not source_path_allowed(name):
            raise ValueError(f"Unexpected entry in release commit: {name!r}")
        files[name] = (int(mode, 8) & 0o777, blob)
    missing = REQUIRED_FILES - files.keys()
    if missing:
        raise ValueError(f"Missing required release files: {', '.join(sorted(missing))}")
    return files


def verify_archive(path, prefix, files):
    remaining = {f"{prefix}/{name}": entry for name, entry in files.items()}
    with tarfile.open(path, mode="r:gz") as archive:
        for member in archive:
            expected = remaining.pop(member.name, None)
            if expected is None or not member.isfile():
                raise ValueError(f"Unexpected or duplicate archive member: {member.name!r}")
            mode, blob = expected
            with archive.extractfile(member) as source:
                if member.mode != mode or source.read() != git("cat-file", "blob", blob):
                    raise ValueError(f"Archive member differs from the Git commit: {member.name!r}")
    if remaining:
        raise ValueError(f"Missing archive members: {', '.join(sorted(remaining))}")


def write_archive(prefix, files):
    destination = ROOT / "dist"
    destination.mkdir(exist_ok=True)
    name = f"{prefix}-source.tar.gz"
    with TemporaryDirectory(dir=destination) as temporary:
        archive_path = Path(temporary) / name
        with archive_path.open("wb") as raw, gzip.GzipFile(
            filename="", fileobj=raw, mode="wb", mtime=0
        ) as compressed, tarfile.open(fileobj=compressed, mode="w|") as archive:
            for file, (mode, blob) in sorted(files.items()):
                data = git("cat-file", "blob", blob)
                info = tarfile.TarInfo(f"{prefix}/{file}")
                info.size = len(data)
                info.mode = mode
                archive.addfile(info, BytesIO(data))

        checksum_path = archive_path.with_suffix(".gz.sha256")
        digest = hashlib.sha256(archive_path.read_bytes()).hexdigest()
        checksum_path.write_text(f"{digest}  {name}\n")
        archive_path.replace(destination / archive_path.name)
        checksum_path.replace(destination / checksum_path.name)
    print(f"dist/{name}\ndist/{checksum_path.name}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("revision", help="Git commit SHA or ref to package or verify")
    parser.add_argument("--verify", type=Path, metavar="ARCHIVE", help="verify an existing archive")
    args = parser.parse_args()
    try:
        commit = git("rev-parse", "--verify", "--end-of-options", args.revision + "^{commit}").decode().strip()
        files = committed_files(commit)
        manifest = json.loads(git("cat-file", "blob", files["package.json"][1]))
        version = manifest.get("version") if isinstance(manifest, dict) else None
        if not isinstance(version, str) or not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:[-+][a-zA-Z0-9.-]+)?", version):
            raise ValueError("Invalid release version")
        prefix = f"openphysicalai-{version}"
        if args.verify:
            verify_archive(args.verify, prefix, files)
            print(f"Verified {len(files)} archive members against commit {commit}")
        else:
            write_archive(prefix, files)
            print(f"Packaged commit {commit}")
    except (OSError, ValueError, subprocess.CalledProcessError, tarfile.TarError) as error:
        parser.exit(1, f"Release archive: {error}\n")


if __name__ == "__main__":
    main()
