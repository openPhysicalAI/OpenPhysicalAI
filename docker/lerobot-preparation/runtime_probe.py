"""Offline runtime sanity check; requires no data, credential, network or GPU."""
import importlib.metadata
import json
import os
import tempfile
from pathlib import Path

import av
import numpy as np
import pyarrow
import torch
from lerobot.datasets.lerobot_dataset import LeRobotDataset

EXPECTED = {"lerobot": "0.4.4", "torch": "2.7.1+cpu", "torchvision": "0.22.1+cpu",
            "datasets": "4.1.1", "pyarrow": "21.0.0", "av": "15.1.0", "numpy": "2.2.6"}
versions = {name: importlib.metadata.version(name) for name in EXPECTED}
assert versions == EXPECTED, "runtime_version_mismatch"
assert os.getuid() != 0, "runtime_must_be_non_root"
assert LeRobotDataset.__module__ == "lerobot.datasets.lerobot_dataset"
with tempfile.TemporaryDirectory(prefix="opa-runtime-probe-") as directory:
    path = Path(directory) / "h264.mp4"
    with av.open(str(path), "w") as container:
        stream = container.add_stream("libx264", rate=30)
        stream.width = stream.height = 32
        stream.pix_fmt = "yuv420p"
        for i in range(3):
            frame = av.VideoFrame.from_ndarray(np.full((32, 32, 3), i * 50, dtype=np.uint8), format="rgb24")
            for packet in stream.encode(frame):
                container.mux(packet)
        for packet in stream.encode():
            container.mux(packet)
    with av.open(str(path)) as container:
        assert len(list(container.decode(video=0))) == 3, "h264_roundtrip_failed"
print(json.dumps({"passed": True, "versions": versions, "uid": os.getuid(),
                  "cudaAvailable": torch.cuda.is_available(), "h264RoundtripFrames": 3,
                  "officialLoaderImport": True, "datasetVerified": False}))
