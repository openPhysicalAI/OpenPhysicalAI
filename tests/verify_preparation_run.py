#!/usr/bin/env python3
"""Read back one platform run's output grants and verify with the official Loader.

Reads --run-dir/input.json or a bounded --spec-stdin stream. The stream may
contain only the frozen identity/recipe/source and output GET grants needed for
readback; it is never saved. Never reads the business database, executes a worker,
uploads objects, or registers datasets. Default downloads are temporary.
Errors use stable codes; signed URLs and remote response bodies are never logged.
"""
import argparse
import contextlib
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

MAX_INPUT = 2 * 1024 * 1024
MAX_MANIFEST = 128 * 1024
MAX_OBJECT = 128 * 1024 * 1024
MAX_TOTAL = 512 * 1024 * 1024
MAX_FILES = 59  # Includes manifest.json.
BLOCK = 1024 * 1024


class ReadbackError(ValueError):
    """Only stable, authored codes may leave the verification boundary."""


def require(condition, code):
    if not condition:
        raise ReadbackError(code)


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, "duplicate_json_key")
        result[key] = value
    return result


def parse_json(payload):
    try:
        result = json.loads(payload, object_pairs_hook=unique_object)
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("invalid_json") from None
    require(isinstance(result, dict), "json_object_required")
    return result


def relative_path(value):
    require(isinstance(value, str) and 0 < len(value) <= 512, "invalid_artifact_path")
    require(bool(re.fullmatch(r"[A-Za-z0-9_./-]+", value)), "invalid_artifact_path")
    path = PurePosixPath(value)
    require(not path.is_absolute() and path.as_posix() == value and all(part not in ("", ".", "..") for part in value.split("/")), "invalid_artifact_path")
    return value


def validate_url(value):
    require(isinstance(value, str) and len(value) <= 16384 and not any(ord(c) < 32 for c in value) and "\\" not in value, "invalid_get_grant")
    try:
        parsed = urllib.parse.urlsplit(value)
        valid = parsed.scheme in ("http", "https") and parsed.hostname and not parsed.username and not parsed.password and not parsed.fragment
        parsed.port  # Malformed ports must fail before the network request.
    except Exception:
        raise ReadbackError("invalid_get_grant") from None
    require(valid, "invalid_get_grant")
    return value


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        raise ReadbackError("redirect_rejected")


class Budget:
    def __init__(self, limit=MAX_TOTAL, seconds=1200):
        self.limit, self.bytes = limit, 0
        self.deadline = time.monotonic() + seconds

    def spend(self, amount):
        require(time.monotonic() <= self.deadline, "readback_deadline_exceeded")
        require(self.bytes + amount <= self.limit, "readback_total_budget_exceeded")
        self.bytes += amount


def fetch(url, limit, budget, destination=None, expected_size=None, expected_sha=None, opener=None):
    """Streaming GET with no redirects; never includes URL text in exceptions."""
    require(type(limit) is int and 0 < limit <= MAX_OBJECT, "invalid_read_limit")
    request = urllib.request.Request(validate_url(url), method="GET", headers={"Accept-Encoding": "identity"})
    opener = opener or urllib.request.build_opener(NoRedirect())
    digest, size, chunks = hashlib.sha256(), 0, []
    try:
        with opener.open(request, timeout=90) as response:
            require(response.status == 200, "object_get_failed")
            require(response.headers.get("Content-Encoding", "identity").lower() in ("", "identity"), "unexpected_content_encoding")
            length = response.headers.get("Content-Length")
            if length is not None:
                require(length.isdigit() and int(length) <= limit, "object_size_limit_exceeded")
                require(expected_size is None or int(length) == expected_size, "object_size_mismatch")
            handle = destination.open("xb") if destination else contextlib.nullcontext(None)
            with handle as output:
                while True:
                    # Read a single extra byte to detect overlong/chunked bodies.
                    chunk = response.read(min(BLOCK, limit - size + 1))
                    if not chunk:
                        break
                    budget.spend(len(chunk))
                    size += len(chunk)
                    require(size <= limit, "object_size_limit_exceeded")
                    digest.update(chunk)
                    if output:
                        output.write(chunk)
                    else:
                        chunks.append(chunk)
        require(expected_size is None or size == expected_size, "object_size_mismatch")
        require(expected_sha is None or digest.hexdigest() == expected_sha, "object_sha256_mismatch")
        return {"sizeBytes": size, "sha256": digest.hexdigest(), "payload": b"".join(chunks) if destination is None else None}
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("object_get_failed") from None


def load_spec(run_dir=None, *, stream=None):
    """Validate either local run input or in-memory input, with the same limits."""
    require((run_dir is None) != (stream is None), "exactly_one_spec_source_required")
    try:
        if stream is not None:
            # One sentinel byte detects oversize input; never drain an unbounded pipe.
            payload = stream.read(MAX_INPUT + 1)
            require(isinstance(payload, bytes), "run_input_unavailable")
        else:
            require(run_dir.is_absolute(), "run_directory_must_be_absolute")
            root = run_dir.resolve(strict=True)
            path = root / "input.json"
            require(root.is_dir() and path.is_file() and not path.is_symlink(), "run_input_unavailable")
            require(0 < path.stat().st_size <= MAX_INPUT, "run_input_size_limit")
            with path.open("rb") as handle:
                payload = handle.read(MAX_INPUT + 1)
        require(0 < len(payload) <= MAX_INPUT, "run_input_size_limit")
        spec = parse_json(payload)
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("run_input_unavailable") from None
    require(spec.get("task") == "lerobot-prepare", "unexpected_run_task")
    require(bool(re.fullmatch(r"run-[A-Za-z0-9_-]{1,80}", str(spec.get("runId", "")))), "invalid_run_identity")
    for key in ("preparationFingerprint", "bundleDigest"):
        require(bool(re.fullmatch(r"[a-f0-9]{64}", str(spec.get(key, "")))), "invalid_frozen_fingerprint")
    preparation = spec.get("preparation", {})
    require(isinstance(preparation, dict) and preparation.get("schema") == "openphysicalai.lerobot-preparation/v1", "invalid_preparation_contract")
    allowed = preparation.get("outputFiles")
    require(isinstance(allowed, list) and 1 <= len(allowed) <= MAX_FILES, "invalid_output_allowlist")
    require(all(isinstance(name, str) for name in allowed) and len(set(allowed)) == len(allowed), "invalid_output_allowlist")
    for name in allowed:
        relative_path(name)
    output = preparation.get("output", {})
    require(isinstance(output, dict), "invalid_output_grants")
    grants = output.get("grants")
    require(isinstance(grants, dict) and set(grants) <= set(allowed) and "manifest.json" in grants, "invalid_output_grants")
    for name, grant in grants.items():
        require(isinstance(grant, dict) and "getUrl" in grant, "invalid_get_grant")
        validate_url(grant["getUrl"])
    return spec, grants


def validate_manifest(manifest, spec, grants, manifest_size):
    require(manifest.get("schema") == "openphysicalai.lerobot-training-set/v1", "invalid_manifest_schema")
    for key in ("runId", "preparationFingerprint", "bundleDigest"):
        require(manifest.get(key) == spec[key], "manifest_identity_mismatch")
    require(manifest.get("format") == "lerobot" and manifest.get("formatVersion") == "v3.0", "invalid_manifest_format")
    files = manifest.get("files")
    require(isinstance(files, list) and 1 <= len(files) < MAX_FILES, "manifest_file_count_limit")
    seen, size = {"manifest.json"}, manifest_size
    for item in files:
        require(isinstance(item, dict), "invalid_manifest_entry")
        name = relative_path(item.get("path"))
        require(name not in seen and name in grants, "manifest_path_not_allowed")
        seen.add(name)
        amount = item.get("sizeBytes")
        require(type(amount) is int and 0 < amount <= MAX_OBJECT, "manifest_object_size_limit")
        require(isinstance(item.get("sha256"), str) and bool(re.fullmatch(r"[a-f0-9]{64}", item["sha256"])), "invalid_manifest_digest")
        size += amount
    require(size <= MAX_TOTAL, "manifest_total_size_limit")
    required = {"meta/info.json", "meta/stats.json", "meta/tasks.parquet", "meta/episodes/chunk-000/file-000.parquet", "data/chunk-000/file-000.parquet", "quality.json", "splits.json", "provenance.json", "loader-report.json"}
    require(required <= seen, "manifest_required_artifacts_missing")
    require(type(manifest.get("episodeCount")) is int and 3 <= manifest["episodeCount"] <= 8, "manifest_episode_count_limit")
    require(type(manifest.get("frameCount")) is int and 0 < manifest["frameCount"] <= 30000, "manifest_frame_count_limit")
    video_keys = manifest.get("videoKeys")
    require(isinstance(video_keys, list) and 1 <= len(video_keys) <= 6 and len(set(video_keys)) == len(video_keys), "manifest_video_count_limit")
    require(manifest.get("selectedEpisodeIndices") == spec["preparation"]["recipe"]["episodeIndices"], "manifest_selection_mismatch")
    source = spec["preparation"]["source"]
    require(manifest.get("sourceDatasetRef") == {"id": source["datasetId"], "version": source["version"]}, "manifest_source_mismatch")
    return files


def verify_splits(root, manifest):
    path = root / "splits.json"
    require(path.stat().st_size <= MAX_MANIFEST, "split_metadata_size_limit")
    split = parse_json(path.read_bytes())
    require(split.get("schema") == "openphysicalai.dataset-splits/v1", "invalid_split_schema")
    require(split.get("splitBy") == "episode" and split.get("splitIsolationVerified") is True, "invalid_split_contract")
    source = split.get("sourceEpisodeIndices", {})
    output = split.get("episodeIndices", {})
    seen_source, seen_output = set(), set()
    for name in ("train", "validation", "test"):
        left, right = source.get(name), output.get(name)
        require(isinstance(left, list) and isinstance(right, list) and 0 < len(left) == len(right) <= 8, "invalid_split_group")
        require(all(type(value) is int and value >= 0 for value in left + right), "invalid_split_identifier")
        require(len(set(left)) == len(left) and len(set(right)) == len(right), "duplicate_split_identifier")
        require(not seen_source.intersection(left) and not seen_output.intersection(right), "split_leakage_detected")
        seen_source.update(left)
        seen_output.update(right)
    require(seen_output == set(range(manifest["episodeCount"])), "split_coverage_mismatch")
    require(seen_source == set(manifest["retainedEpisodeIndices"]), "split_source_coverage_mismatch")
    return split


def readback(spec, grants, destination, opener=None, loader_verify=None):
    budget = Budget()
    first = fetch(grants["manifest.json"]["getUrl"], MAX_MANIFEST, budget, opener=opener)
    manifest = parse_json(first["payload"])
    files = validate_manifest(manifest, spec, grants, first["sizeBytes"])
    destination = destination.resolve()
    require(destination.is_dir() and not any(destination.iterdir()), "output_directory_must_be_empty")
    (destination / "manifest.json").write_bytes(first["payload"])
    for item in files:
        target = destination / item["path"]
        require(target.resolve().is_relative_to(destination), "artifact_outside_output_directory")
        target.parent.mkdir(parents=True, exist_ok=True)
        fetch(grants[item["path"]]["getUrl"], item["sizeBytes"], budget, target,
              item["sizeBytes"], item["sha256"], opener=opener)
    split = verify_splits(destination, manifest)
    if loader_verify is None:
        from verify_training_loader import verify
        loader_verify = verify
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["HF_DATASETS_OFFLINE"] = "1"
    os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
    os.environ["HF_HUB_DISABLE_PROGRESS_BARS"] = "1"
    results = {}
    try:
        with tempfile.TemporaryDirectory(prefix="opa-readback-loader-cache-") as cache:
            os.environ["HF_DATASETS_CACHE"] = cache
            os.environ["HF_HOME"] = cache
            # Upstream logs must not leak arbitrary metadata, error paths or URLs.
            with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
                results["all"] = loader_verify(destination, None, 2, len(manifest["videoKeys"]), manifest["frameCount"])
                for name, episodes in split["episodeIndices"].items():
                    if name in ("train", "validation", "test"):
                        results[name] = loader_verify(destination, episodes, 2, len(manifest["videoKeys"]))
        for result in results.values():
            require(result.get("passed") is True and result.get("batchValidated") is True and result.get("package") == "lerobot" and result.get("version") == "0.4.4" and result.get("class") == "LeRobotDataset", "official_loader_validation_failed")
        require(sum(results[name]["frames"] for name in ("train", "validation", "test")) == results["all"]["frames"], "loader_split_frame_count_mismatch")
    except ReadbackError:
        raise
    except Exception:
        raise ReadbackError("official_loader_validation_failed") from None
    return {"passed": True, "runId": spec["runId"], "preparationFingerprint": spec["preparationFingerprint"],
            "readback": {"method": "GET", "objects": len(files) + 1, "bytes": budget.bytes, "allArtifactDigestsVerified": True,
                         "manifestSha256": first["sha256"], "redirectsAllowed": False},
            "loader": {name: {key: value[key] for key in ("passed", "package", "version", "class", "frames", "episodes", "sampleCount", "batchSize", "batchValidated", "temporalWindow")}
                       for name, value in results.items()},
            "splitIsolationVerified": True, "datasetPublished": False,
            "limitations": ["Read-only verification; no dataset registration or processing", "Loader decodes first/middle/last samples and training batches, not all encoded frames", "Episode isolation does not establish session/subject isolation or policy semantic correctness"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--run-dir", type=Path)
    source.add_argument("--spec-stdin", action="store_true", help="Read bounded frozen spec JSON from stdin without saving credentials")
    parser.add_argument("--output-dir", type=Path, help="Optional fresh absolute directory; omitted downloads are removed automatically")
    args = parser.parse_args()
    spec, grants = load_spec(stream=sys.stdin.buffer) if args.spec_stdin else load_spec(args.run_dir)
    if args.output_dir:
        require(args.output_dir.is_absolute() and not args.output_dir.exists(), "output_directory_must_be_new_absolute_path")
        args.output_dir.mkdir(parents=False, exist_ok=False)
        result = readback(spec, grants, args.output_dir)
    else:
        with tempfile.TemporaryDirectory(prefix="opa-preparation-readback-") as directory:
            result = readback(spec, grants, Path(directory))
    print(json.dumps(result, allow_nan=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except ReadbackError as error:
        print(json.dumps({"passed": False, "error": str(error)}), file=sys.stderr)
        sys.exit(1)
    except Exception:
        print(json.dumps({"passed": False, "error": "readback_verification_failed"}), file=sys.stderr)
        sys.exit(1)
