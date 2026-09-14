"""Local integration tests for the same worker/supervisor shipped over SSH."""
import json
import os
import subprocess
import tempfile
import time
import unittest
import importlib.util
from unittest.mock import patch
from pathlib import Path
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import threading
import contextlib
import io

SOURCES = Path(__file__).resolve().parents[1] / "apps/api/src"
worker_spec = importlib.util.spec_from_file_location("opa_worker", SOURCES / "worker.py")
worker = importlib.util.module_from_spec(worker_spec)
worker_spec.loader.exec_module(worker)

def contract(spec):
    catalog = json.loads((SOURCES / "operators.json").read_text())
    spec["operator"] = next(o for o in catalog["operators"] if o["id"] == spec["task"])
    spec["bundleDigest"] = "test-bundle"
    return spec


class WorkerTests(unittest.TestCase):
    def test_mismatched_operator_is_rejected_before_execution(self):
        spec = contract({"runId":"run-test", "task":"runtime-check", "dataset":{"id":"test"}})
        spec["operator"]["id"] = "other"
        with patch.object(worker.time, "sleep") as sleep, self.assertRaises(ValueError):
            worker.execute(spec)
        sleep.assert_not_called()

    def test_supervisor_enforces_frozen_deadline(self):
        with tempfile.TemporaryDirectory(prefix="opa-deadline-test-") as directory:
            root = Path(directory)
            (root / "worker.py").write_bytes((SOURCES / "worker.py").read_bytes())
            spec = contract({"runId":"run-deadline", "task":"runtime-check", "delaySeconds":30, "timeoutSeconds":5, "dataset":{"id":"test"}})
            (root / "input.json").write_text(json.dumps(spec))
            process = subprocess.run(["python3", str(SOURCES / "ssh_supervisor.py"), directory], timeout=10)
            status = json.loads((root / "status.json").read_text())
            self.assertEqual(status["status"], "failed")
            self.assertEqual(status["reason"], "deadline_exceeded")

    def test_data_access_real_http_is_bounded_cleaned_and_not_inference(self):
        requests = []
        stored = {}
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args): pass
            def do_GET(self):
                requests.append(("GET", self.path, self.headers.get("Range")))
                if self.path == "/source":
                    self.send_response(206)
                    self.end_headers()
                    self.wfile.write(b"sample-header")
                elif self.path == "/redirect":
                    self.send_response(302)
                    self.send_header("Location", "/source")
                    self.end_headers()
                else:
                    self.send_response(200)
                    self.end_headers()
                    self.wfile.write(stored.get("value", b""))
            def do_PUT(self):
                requests.append(("PUT", self.path, None))
                stored["value"] = self.rfile.read(int(self.headers["Content-Length"]))
                self.send_response(200)
                self.end_headers()
            def do_DELETE(self):
                requests.append(("DELETE", self.path, None))
                stored.clear()
                self.send_response(204)
                self.end_headers()
        server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            base = f"http://127.0.0.1:{server.server_port}"
            spec = {"runId":"run-access", "task":"dataset-access-check", "dataset":{"id":"data-access","version":"v1"},
                    "objectGrant":{"readUrl":base+"/source","putUrl":base+"/owned","getUrl":base+"/owned","deleteUrl":base+"/owned"},
                    "accessBinding":{"sourceKey":"video.mp4"}}
            captured = io.StringIO()
            with contextlib.redirect_stdout(captured): result = worker.execute(contract(spec))
            self.assertTrue(result["dataAccess"]["passed"])
            self.assertFalse(result["inferenceExecuted"])
            self.assertFalse(result["dataAccess"]["fullVideoRead"])
            self.assertFalse(stored)
            self.assertEqual(requests, [("GET","/source","bytes=0-31"),("PUT","/owned",None),("GET","/owned",None),("DELETE","/owned",None)])
            self.assertNotIn(base, captured.getvalue())
            requests.clear()
            spec["objectGrant"]["readUrl"] = base + "/redirect"
            with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(ValueError): worker.execute(spec)
            self.assertEqual(requests, [("GET", "/redirect", "bytes=0-31")])
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

    def test_data_access_requires_scoped_grant(self):
        with self.assertRaises(ValueError): worker.check_dataset_access({"runId":"run-test"})

    def test_hawor_check_rejects_unpinned_images_without_docker(self):
        with patch.object(worker.subprocess, "run") as command:
            for image in ["image:latest", "-evil@sha256:" + "a" * 64, "image@sha256:short"]:
                with self.assertRaises(ValueError):
                    worker.check_hawor_runtime({"runId":"run-test", "runtimeImage":image})
            command.assert_not_called()

    def test_hawor_diagnostic_is_not_inference_and_does_not_mount_credentials(self):
        report = {"schema":"openphysicalai.hawor-runtime/v1", "inferenceExecuted":False, "readyForModelValidation":True}
        with patch.object(worker.subprocess, "run", return_value=subprocess.CompletedProcess([], 0, "OPA_HAWOR_RUNTIME="+json.dumps(report), "")) as command:
            result = worker.check_hawor_runtime({"runId":"run-test", "runtimeImage":"private/image@sha256:" + "a" * 64})
            self.assertFalse(result["inferenceExecuted"])
            args = command.call_args_list[0].args[0]
            self.assertIn("--pull=never", args)
            self.assertIn("--network", args)
            self.assertNotIn("--env", args)
            self.assertNotIn("--volume", args)
            self.assertEqual(command.call_args_list[-1].args[0], ["docker", "rm", "--force", "opa-check-run-test"])
    def execute(self, task="runtime-check", source="s3://example/EgoDemo"):
        spec = contract({"runId": "run-test", "task": task, "dataset": {"id": "ds-test", "sourceUri": source}})
        result = subprocess.run(["python3", str(SOURCES / "worker.py")],
                                env={**os.environ, "OPA_INPUT": json.dumps(spec)},
                                capture_output=True, text=True, timeout=5)
        return result

    def test_runtime_check_does_not_claim_dataset_access(self):
        result = self.execute()
        self.assertEqual(result.returncode, 0)
        report = json.loads(result.stdout.split("OPA_RESULT=")[1])
        self.assertFalse(report["datasetRead"])
        self.assertEqual(report["runId"], "run-test")

    def test_s3_is_not_interpreted_as_local_data(self):
        result = self.execute("dataset-inspect")
        self.assertEqual(result.returncode, 1)
        self.assertNotIn("OPA_RESULT=", result.stdout)

    def test_directory_inspection_is_bounded(self):
        with tempfile.TemporaryDirectory(prefix="opa-test-") as directory:
            for i in range(105):
                (Path(directory) / f"sample-{i}.mp4").touch()
            result = self.execute("dataset-inspect", directory)
            self.assertEqual(result.returncode, 0)
            report = json.loads(result.stdout.split("OPA_RESULT=")[1])
            self.assertTrue(report["datasetRead"])
            self.assertEqual(len(report["entries"]), 100)
            self.assertFalse(report["completeListing"])

    def test_supervisor_survives_launcher_and_acknowledges_cancellation(self):
        with tempfile.TemporaryDirectory(prefix="opa-supervisor-test-") as directory:
            root = Path(directory)
            (root / "worker.py").write_bytes((SOURCES / "worker.py").read_bytes())
            (root / "input.json").write_text(json.dumps(contract({"runId": "run-cancel", "task": "runtime-check", "delaySeconds": 30, "dataset": {"id": "ds-test"}})))
            process = subprocess.Popen(["python3", str(SOURCES / "ssh_supervisor.py"), directory])
            try:
                for _ in range(100):
                    if (root / "status.json").exists():
                        break
                    time.sleep(0.03)
                self.assertEqual(json.loads((root / "status.json").read_text())["status"], "running")
                (root / "cancel").touch()
                process.wait(timeout=6)
                status = json.loads((root / "status.json").read_text())
                self.assertEqual(status["status"], "cancelled")
                self.assertIsNotNone(status["exitCode"])
            finally:
                if process.poll() is None:
                    (root / "cancel").touch()
                    process.wait(timeout=6)


if __name__ == "__main__":
    unittest.main()
