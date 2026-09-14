"""Bounded recipe tests. Real physics is enabled when MuJoCo is installed."""
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

SOURCES = Path(__file__).resolve().parents[1] / "apps/api/src"
module = importlib.util.spec_from_file_location("indoor", SOURCES / "indoor_capture.py")
indoor = importlib.util.module_from_spec(module)
module.loader.exec_module(indoor)
scene = json.loads((SOURCES / "indoor_scene.json").read_text())


class IndoorTests(unittest.TestCase):
    def test_all_outputs_have_explicit_media_types(self):
        self.assertEqual(set(indoor.FILES), set(indoor.CONTENT_TYPES))
        self.assertEqual(indoor.CONTENT_TYPES["rgb.mp4"], "video/mp4")

    def test_missing_grants_cannot_run_or_upload(self):
        with patch.object(indoor, "capture") as capture:
            with self.assertRaisesRegex(ValueError, "missing output object grants"):
                indoor.execute_capture({"captureGrants": {"unexpected": {}}}, capture_fn=capture)
            capture.assert_not_called()

    def test_upload_failure_does_not_expose_signed_urls_or_claim_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in indoor.FILES:
                (root / name).write_bytes(b"fixture")
            with patch.object(indoor.tempfile, "TemporaryDirectory") as temp, patch.object(indoor, "capture", return_value={}), patch.object(indoor.urllib.request, "build_opener") as opener:
                temp.return_value.__enter__.return_value = directory
                opener.return_value.open.side_effect = ValueError("https://secret?Signature=private")
                grants = {name: {"putUrl": "https://secret?Signature=private", "getUrl": "https://secret?Signature=private"} for name in indoor.FILES}
                with self.assertRaisesRegex(ValueError, "artifact upload/readback failed: rgb.mp4") as error:
                    indoor.execute_capture({"captureGrants": grants}, capture_fn=indoor.capture)
                self.assertNotIn("Signature", str(error.exception))

    @unittest.skipUnless(importlib.util.find_spec("mujoco"), "requires isolated MuJoCo environment")
    def test_real_scene_has_robot_camera_and_physical_wheel_drive(self):
        import mujoco
        import numpy as np
        model = mujoco.MjModel.from_xml_string(indoor.scene_xml(scene))
        data = mujoco.MjData(model)
        self.assertEqual(model.nu, 2)
        self.assertEqual(model.ncam, 1)
        self.assertAlmostEqual(model.opt.timestep, 1 / 240)
        for _ in range(120):
            mujoco.mj_step(model, data)
        start = data.qpos[:3].copy()
        data.ctrl[:] = [.6 / .12, .6 / .12]
        for _ in range(1200):
            mujoco.mj_step(model, data)
        self.assertTrue(np.isfinite(data.qpos).all())
        self.assertGreater(data.qpos[0] - start[0], 2.0)
        self.assertLess(abs(data.qpos[1] - start[1]), .1)
        self.assertLess(abs(data.qpos[2] - start[2]), .03)


if __name__ == "__main__":
    unittest.main()
