"""Run with a MuJoCo-enabled Python to include real physics + SSH supervisor tests."""
import contextlib
import importlib.util
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import types
import unittest
from unittest.mock import Mock, patch

SOURCES = Path(__file__).resolve().parents[1] / "apps/api/src"
module = importlib.util.spec_from_file_location("simulation_worker", SOURCES / "worker.py")
worker = importlib.util.module_from_spec(module)
module.loader.exec_module(worker)

def specification(version="3.3.7"):
    operator = next(o for o in json.loads((SOURCES / "operators.json").read_text())["operators"] if o["id"] == "simulation-smoke")
    return {"runId":"run-simulation-test", "task":"simulation-smoke", "operator":operator,
            "bundleDigest":"test-bundle", "timeoutSeconds":600, "runtimeFingerprint":"frozen-config",
            "simulationRuntime":{"id":"simrt-test", "engineId":"mujoco", "engineVersion":version,
                                 "backend":"cpu", "pythonExecutable":sys.executable}}

class SimulationWorkerTests(unittest.TestCase):
    def test_isaac_report_precedes_process_terminating_kit_shutdown(self):
        class Vector(list):
            def tolist(self): return list(self)
        class Cube:
            def __init__(self, **kwargs): self.position = kwargs["position"]
            def get_world_pose(self): return self.position, None
        class World:
            def __init__(self, **kwargs):
                self.current_time = 0
                self.cubes = []
                self.scene = types.SimpleNamespace(add=self.add)
            def add(self, cube): self.cubes.append(cube); return cube
            def reset(self): pass
            def step(self, **kwargs):
                self.current_time += 1/120
                self.cubes[-1].position = Vector([0,0,.1])
        app = Mock()
        modules = {
            "isaacsim":types.SimpleNamespace(SimulationApp=Mock(return_value=app)),
            "isaacsim.core.api":types.SimpleNamespace(World=World),
            "isaacsim.core.api.objects":types.SimpleNamespace(DynamicCuboid=Cube,FixedCuboid=Cube),
            "numpy":types.SimpleNamespace(array=Vector),
        }
        spec = specification("5.1.0"); spec["simulationRuntime"]["engineId"] = "isaac-sim"
        with patch.dict(sys.modules,modules), patch.object(worker,"isaac_version",return_value="5.1.0",create=True), patch.object(worker,"_ISAAC_CAPTURE_APP",None,create=True), contextlib.redirect_stdout(io.StringIO()) as output:
            report = worker.execute(spec)
            self.assertTrue(report["simulation"]["passed"])
            self.assertIn("OPA_RESULT=",output.getvalue())
            app.close.assert_not_called()

    def test_wrong_version_is_rejected_before_simulation(self):
        with patch.object(worker.importlib.metadata, "version", return_value="3.3.6"):
            with self.assertRaisesRegex(ValueError, "version mismatch"):
                worker.check_simulation(specification())

    def test_unknown_engine_and_silent_backend_fallback_are_rejected(self):
        for field, value in [("engineId","untrusted"),("backend","cuda"),("backend","auto")]:
            spec = specification(); spec["simulationRuntime"][field] = value
            with self.assertRaises(ValueError): worker.check_simulation(spec)

    def test_worker_does_not_report_success_when_physics_fails(self):
        with patch.object(worker,"check_simulation",return_value={"passed":False}), contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(ValueError,"physical sanity"):
                worker.execute(specification())

    @unittest.skipUnless(importlib.util.find_spec("mujoco"), "requires isolated MuJoCo environment")
    def test_real_mujoco_physics_drops_cube_and_keeps_scope_honest(self):
        import mujoco
        with contextlib.redirect_stdout(io.StringIO()) as output:
            result = worker.execute(specification(mujoco.__version__))
        report = result["simulation"]
        self.assertTrue(report["passed"])
        self.assertEqual(report["steps"],120)
        self.assertAlmostEqual(report["observedSimulatedSeconds"],1.0)
        self.assertGreater(report["finalPosition"][2],.02)
        self.assertLess(report["finalPosition"][2],.25)
        self.assertFalse(report["datasetGenerated"])
        self.assertFalse(report["renderingVerified"])
        self.assertFalse(report["policyExecuted"])
        self.assertFalse(result["datasetRead"])
        self.assertIsNone(result["datasetId"])
        self.assertEqual(output.getvalue().count("OPA_RESULT="),1)

    @unittest.skipUnless(importlib.util.find_spec("mujoco"), "requires isolated MuJoCo environment")
    def test_real_supervisor_uses_configured_python_and_bounded_simulation(self):
        import mujoco
        with tempfile.TemporaryDirectory(prefix="opa-sim-worker-") as directory:
            root = Path(directory)
            (root / "worker.py").write_bytes((SOURCES / "worker.py").read_bytes())
            (root / "input.json").write_text(json.dumps(specification(mujoco.__version__)))
            process = subprocess.run([sys.executable,str(SOURCES / "ssh_supervisor.py"),str(root)],timeout=30)
            self.assertEqual(process.returncode,0)
            status = json.loads((root / "status.json").read_text())
            self.assertEqual(status["status"],"completed")
            logs = (root / "worker.log").read_text()
            report = json.loads(next(line.removeprefix("OPA_RESULT=") for line in logs.splitlines() if line.startswith("OPA_RESULT=")))
            self.assertTrue(report["simulation"]["passed"])

if __name__ == "__main__": unittest.main()
