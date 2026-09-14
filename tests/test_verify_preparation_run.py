"""Readback verifier transport/allowlist regressions; no real credentials or runs."""
import copy
import hashlib
import importlib.util
import io
import json
from pathlib import Path
import sys
import tempfile
import unittest
from unittest import mock
import urllib.parse

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify_preparation_run as verifier


def fixture():
    source_split = {"train": [10], "validation": [11], "test": [12]}
    output_split = {"train": [0], "validation": [1], "test": [2]}
    split = {"schema": "openphysicalai.dataset-splits/v1", "splitBy": "episode", "splitIsolationVerified": True,
             "sourceEpisodeIndices": source_split, "episodeIndices": output_split}
    payloads = {path: b"{}" for path in ("meta/info.json", "meta/stats.json", "meta/tasks.parquet",
                "meta/episodes/chunk-000/file-000.parquet", "data/chunk-000/file-000.parquet", "quality.json",
                "provenance.json", "loader-report.json", "videos/observation.images.front/chunk-000/file-000.mp4")}
    payloads["splits.json"] = json.dumps(split).encode()
    manifest = {"schema": "openphysicalai.lerobot-training-set/v1", "runId": "run-test", "preparationFingerprint": "a" * 64,
                "bundleDigest": "b" * 64, "format": "lerobot", "formatVersion": "v3.0", "frameCount": 24, "episodeCount": 3,
                "selectedEpisodeIndices": [10, 11, 12, 13], "retainedEpisodeIndices": [10, 11, 12], "excludedEpisodeIndices": [13],
                "sourceDatasetRef": {"id": "fixture", "version": "v1"}, "videoKeys": ["observation.images.front"],
                "files": [{"path": path, "sizeBytes": len(payload), "sha256": hashlib.sha256(payload).hexdigest()} for path, payload in payloads.items()]}
    payloads["manifest.json"] = json.dumps(manifest).encode()
    grants = {path: {"getUrl": f"https://object.example/{path}?token=never-print-secret", "putUrl": "https://unused.example/not-requested"} for path in payloads}
    spec = {"runId": "run-test", "task": "lerobot-prepare", "preparationFingerprint": "a" * 64, "bundleDigest": "b" * 64,
            "preparation": {"schema": "openphysicalai.lerobot-preparation/v1", "outputFiles": list(grants), "output": {"grants": grants},
                            "recipe": {"episodeIndices": [10, 11, 12, 13]}, "source": {"datasetId": "fixture", "version": "v1"}}}
    return spec, grants, manifest, payloads


class Response(io.BytesIO):
    def __init__(self, payload, status=200, headers=None):
        super().__init__(payload)
        self.status = status
        self.headers = {"Content-Length": str(len(payload))} if headers is None else headers


class Opener:
    def __init__(self, payloads):
        self.payloads, self.requests = payloads, []

    def open(self, request, timeout):
        self.requests.append(request)
        return Response(self.payloads[urllib.parse.urlsplit(request.full_url).path.lstrip("/")])


class TransportTest(unittest.TestCase):
    def test_only_get_size_sha_and_redacted_errors(self):
        opener = Opener({"file": b"abcd"})
        result = verifier.fetch("https://object.example/file?token=never-print-secret", 4, verifier.Budget(), expected_size=4,
                                expected_sha=hashlib.sha256(b"abcd").hexdigest(), opener=opener)
        self.assertEqual(result["payload"], b"abcd")
        self.assertEqual(opener.requests[0].get_method(), "GET")
        with self.assertRaisesRegex(verifier.ReadbackError, "object_sha256_mismatch") as caught:
            verifier.fetch("https://object.example/file?token=never-print-secret", 4, verifier.Budget(), expected_sha="f" * 64, opener=opener)
        self.assertNotIn("secret", str(caught.exception))
        class Failure:
            def open(self, *args, **kwargs): raise RuntimeError("https://object.example?token=never-print-secret")
        with self.assertRaisesRegex(verifier.ReadbackError, "object_get_failed") as caught:
            verifier.fetch("https://object.example/file?token=never-print-secret", 4, verifier.Budget(), opener=Failure())
        self.assertNotIn("secret", str(caught.exception))

    def test_bounds_redirects_encoding_and_urls(self):
        for response, expected in ((Response(b"abcd", headers={}), "object_size_limit_exceeded"),
                                   (Response(b"abcd", status=302), "object_get_failed"),
                                   (Response(b"abc", headers={"Content-Encoding": "gzip"}), "unexpected_content_encoding"),
                                   (Response(b"abc", headers={"Content-Length": "huge"}), "object_size_limit_exceeded")):
            class Custom:
                def open(self, *args, **kwargs): return response
            with self.assertRaisesRegex(verifier.ReadbackError, expected):
                verifier.fetch("https://object.example/file", 3, verifier.Budget(), opener=Custom())
        for url in ("file:///secret", "ftp://example/a", "https://user:password@example/a", "https://example/a#fragment", "https://example:bad/a", "https://example/\nprivate", "https://example/\\private"):
            with self.assertRaises(verifier.ReadbackError): verifier.validate_url(url)
        with self.assertRaisesRegex(verifier.ReadbackError, "redirect_rejected"):
            verifier.NoRedirect().redirect_request(None, None, 302, "", {}, "https://other.example/secret")
        with self.assertRaisesRegex(verifier.ReadbackError, "readback_total_budget_exceeded"):
            verifier.fetch("https://object.example/file", 4, verifier.Budget(limit=3), opener=Opener({"file": b"abcd"}))


class ManifestTest(unittest.TestCase):
    def test_paths_identity_counts_and_total(self):
        spec, grants, manifest, _ = fixture()
        verifier.validate_manifest(manifest, spec, grants, 100)
        changes = [lambda value: value.update(runId="run-other"), lambda value: value.update(preparationFingerprint="f" * 64),
                   lambda value: value["files"][0].update(path="../secret"), lambda value: value["files"][0].update(path="unknown"),
                   lambda value: value["files"].append(value["files"][0]), lambda value: value["files"][0].update(sizeBytes=verifier.MAX_OBJECT + 1),
                   lambda value: value["files"][0].update(sha256="bad"), lambda value: value.update(files=value["files"] * 10),
                   lambda value: value.update(selectedEpisodeIndices=[0]), lambda value: value.update(sourceDatasetRef={"id": "other"})]
        for change in changes:
            invalid = copy.deepcopy(manifest); change(invalid)
            with self.assertRaises(verifier.ReadbackError): verifier.validate_manifest(invalid, spec, grants, 100)
        oversized = copy.deepcopy(manifest)
        for file in oversized["files"]: file["sizeBytes"] = verifier.MAX_OBJECT
        with self.assertRaisesRegex(verifier.ReadbackError, "manifest_total_size_limit"):
            verifier.validate_manifest(oversized, spec, grants, 100)
        for path in ("../x", "a/../x", "a//x", "/x", "a\\x", "a/%2e%2e/x", "a/./x"):
            with self.assertRaises(verifier.ReadbackError): verifier.relative_path(path)

    def test_spec_bounded_and_grants_scoped(self):
        spec, grants, _, _ = fixture()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "input.json").write_text(json.dumps(spec))
            self.assertEqual(verifier.load_spec(root)[0]["runId"], "run-test")
            spec["preparation"]["output"]["grants"]["unfrozen.json"] = {"getUrl": "https://example/unfrozen"}
            (root / "input.json").write_text(json.dumps(spec))
            with self.assertRaisesRegex(verifier.ReadbackError, "invalid_output_grants"): verifier.load_spec(root)
        with self.assertRaisesRegex(verifier.ReadbackError, "duplicate_json_key"):
            verifier.parse_json(b'{"key":1,"key":2}')

    def test_stdin_accepts_get_only_spec_and_reuses_file_validation(self):
        spec, grants, _, _ = fixture()
        for grant in grants.values():
            grant.pop("putUrl")
        payload = json.dumps(spec).encode()
        loaded, loaded_grants = verifier.load_spec(stream=io.BytesIO(payload))
        self.assertEqual(loaded["runId"], "run-test")
        self.assertEqual(loaded_grants, grants)
        self.assertTrue(all(set(grant) == {"getUrl"} for grant in loaded_grants.values()))
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "input.json").write_bytes(payload)
            self.assertEqual(verifier.load_spec(root), (loaded, loaded_grants))

    def test_stdin_rejects_oversize_without_draining_input(self):
        stream = io.BytesIO(b"x" * (verifier.MAX_INPUT + 100))
        with self.assertRaisesRegex(verifier.ReadbackError, "run_input_size_limit"):
            verifier.load_spec(stream=stream)
        self.assertEqual(stream.tell(), verifier.MAX_INPUT + 1)
        with self.assertRaisesRegex(verifier.ReadbackError, "run_input_size_limit"):
            verifier.load_spec(stream=io.BytesIO(b""))

    def test_stdin_rejects_missing_identity_wrong_schema_and_unscoped_grants(self):
        spec, _, _, _ = fixture()
        changes = [
            (lambda value: value.pop("runId"), "invalid_run_identity"),
            (lambda value: value.update(task="runtime-check"), "unexpected_run_task"),
            (lambda value: value.update(bundleDigest="not-a-digest"), "invalid_frozen_fingerprint"),
            (lambda value: value["preparation"].update(schema="wrong"), "invalid_preparation_contract"),
            (lambda value: value.update(preparation=[]), "invalid_preparation_contract"),
            (lambda value: value["preparation"].update(output=[]), "invalid_output_grants"),
            (lambda value: value["preparation"]["output"]["grants"].update({"unfrozen.json": {"getUrl": "https://example/unfrozen?token=never-print-secret"}}), "invalid_output_grants"),
        ]
        for change, code in changes:
            invalid = copy.deepcopy(spec)
            change(invalid)
            with self.assertRaisesRegex(verifier.ReadbackError, code) as caught:
                verifier.load_spec(stream=io.BytesIO(json.dumps(invalid).encode()))
            self.assertNotIn("secret", str(caught.exception))
        for payload in (b"{malformed", b'[]', b'{"runId":"a","runId":"b"}'):
            with self.assertRaises(verifier.ReadbackError):
                verifier.load_spec(stream=io.BytesIO(payload))

    def test_spec_sources_are_mutually_exclusive_in_helper_and_cli(self):
        with self.assertRaisesRegex(verifier.ReadbackError, "exactly_one_spec_source_required"):
            verifier.load_spec()
        with self.assertRaisesRegex(verifier.ReadbackError, "exactly_one_spec_source_required"):
            verifier.load_spec(Path("/unused"), stream=io.BytesIO(b"{}"))
        for arguments in (["verify_preparation_run.py"], ["verify_preparation_run.py", "--spec-stdin", "--run-dir", "/unused"]):
            with mock.patch.object(sys, "argv", arguments), mock.patch.object(sys, "stderr", io.StringIO()):
                with self.assertRaises(SystemExit) as caught:
                    verifier.main()
                self.assertEqual(caught.exception.code, 2)

    def test_stdin_cli_does_not_save_or_print_input(self):
        spec, _, _, _ = fixture()
        output = io.StringIO()
        calls = []
        def readback(loaded, grants, destination):
            self.assertEqual(loaded["runId"], "run-test")
            self.assertEqual(list(destination.iterdir()), [])
            calls.append(destination)
            return {"passed": True, "runId": loaded["runId"]}
        with mock.patch.object(sys, "argv", ["verify_preparation_run.py", "--spec-stdin"]), \
             mock.patch.object(sys, "stdin", mock.Mock(buffer=io.BytesIO(json.dumps(spec).encode()))), \
             mock.patch.object(sys, "stdout", output), mock.patch.object(verifier, "readback", side_effect=readback):
            verifier.main()
        self.assertEqual(json.loads(output.getvalue()), {"passed": True, "runId": "run-test"})
        self.assertNotIn("secret", output.getvalue())
        self.assertTrue(calls and all(not path.exists() for path in calls))

    def test_readback_calls_full_and_each_split_without_writes_or_secret_output(self):
        spec, grants, _, payloads = fixture()
        calls = []
        def loader(root, episodes, batch, video_count, expected_frames=None):
            calls.append(episodes)
            return {"passed": True, "package": "lerobot", "version": "0.4.4", "class": "LeRobotDataset", "batchValidated": True,
                    "frames": 24 if episodes is None else 8, "episodes": [0, 1, 2] if episodes is None else episodes,
                    "sampleCount": 9 if episodes is None else 3, "batchSize": batch, "temporalWindow": {"passed": True}}
        opener = Opener(payloads)
        with tempfile.TemporaryDirectory() as directory:
            result = verifier.readback(spec, grants, Path(directory), opener=opener, loader_verify=loader)
            self.assertTrue(result["passed"])
            self.assertEqual(result["readback"]["objects"], len(payloads))
            self.assertEqual(calls, [None, [0], [1], [2]])
            self.assertTrue(all(request.get_method() == "GET" for request in opener.requests))
            self.assertFalse(result["datasetPublished"])
            self.assertNotIn("secret", json.dumps(result))
            self.assertNotIn("getUrl", json.dumps(result))
            self.assertFalse((Path(directory) / "input.json").exists())


if __name__ == "__main__":
    unittest.main()
