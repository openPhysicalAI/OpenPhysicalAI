"""Docker launch and owned-container cleanup tests; no Docker/GPU required."""
import importlib.util
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

source = Path(__file__).resolve().parents[1] / "apps/api/src/simulation_container.py"
module = importlib.util.spec_from_file_location("simulation_container", source)
container = importlib.util.module_from_spec(module)
module.loader.exec_module(container)


class ContainerTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="opa-container-test-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "worker.py").touch()
        self.spec = {"runId":"run-test", "bundleDigest":"frozen-code", "simulationRuntime":{
            "containerImage":"sha256:"+"a"*64, "engineId":"isaac-sim", "acceptIsaacLicense":True,
            "pythonExecutable":"/isaac-sim/python.sh", "cpu":6, "memoryGiB":32, "gpuCount":1}}

    def test_launch_is_bounded_and_credentials_are_not_mounted(self):
        args = container.command(self.spec, self.root)
        self.assertIn("--read-only", args)
        self.assertIn("--pull=never", args)
        self.assertIn("PRIVACY_CONSENT=N", args)
        self.assertIn("ACCEPT_EULA=Y", args)
        self.assertIn("OPA_INPUT", args)
        self.assertEqual(args.count("--mount"), 1)
        self.assertNotIn("input.json", " ".join(args))
        for path in ("kit/cache", "kit/logs", "kit/data"):
            self.assertIn(f"/isaac-sim/{path}:rw,uid=1234,gid=1234,size=2g", args)
        self.assertEqual((self.root / "worker.py").stat().st_mode & 0o777, 0o444)

    def test_untrusted_configuration_is_rejected(self):
        for key, value in [("containerImage","image:latest"),("containerImage","--privileged"),
                           ("acceptIsaacLicense",False),("cpu",True),("gpuCount",2),
                           ("memoryGiB",0),("pythonExecutable","/bin/../sh")]:
            spec = json.loads(json.dumps(self.spec))
            spec["simulationRuntime"][key] = value
            with self.subTest(key=key), self.assertRaises(ValueError): container.command(spec,self.root)

    def test_cleanup_checks_both_ownership_labels(self):
        cid = "b"*64
        (self.root / "container.cid").write_text(cid)
        labels = {"openphysicalai-run":"run-test", "openphysicalai-bundle":"frozen-code"}
        response = subprocess.CompletedProcess([],0,json.dumps([{"Config":{"Labels":labels}}]))
        with patch.object(container.subprocess,"run",return_value=response) as run:
            container.stop(self.spec,self.root)
            self.assertEqual(run.call_args_list[1].args[0],["docker","stop","-t","3",cid])
        for key in labels:
            mismatch = {**labels,key:"someone-else"}
            response.stdout = json.dumps([{"Config":{"Labels":mismatch}}])
            with patch.object(container.subprocess,"run",return_value=response) as run:
                with self.assertRaises(ValueError): container.stop(self.spec,self.root)
                self.assertEqual(run.call_count,1)

    def test_cleanup_does_not_guess_a_missing_container(self):
        with patch.object(container.subprocess,"run") as run:
            container.stop(self.spec,self.root)
            run.assert_not_called()
        (self.root / "container.cid").write_text("not-a-container-id")
        with self.assertRaises(ValueError): container.stop(self.spec,self.root)

    def test_docker_unavailable_is_not_misreported_as_cancelled(self):
        (self.root / "container.cid").write_text("b"*64)
        response = subprocess.CompletedProcess([],1,"","Cannot connect to Docker daemon")
        with patch.object(container.subprocess,"run",return_value=response):
            with self.assertRaises(RuntimeError): container.stop(self.spec,self.root)
        response.stderr = "Error: No such object: " + "b"*64
        with patch.object(container.subprocess,"run",return_value=response) as run:
            container.stop(self.spec,self.root)
            self.assertEqual(run.call_count,1)


if __name__ == "__main__": unittest.main()
