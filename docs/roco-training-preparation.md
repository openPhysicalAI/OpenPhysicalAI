# LeRobot training data preparation

The `lerobot-prepare@1` workflow operator exports a bounded LeRobot v3 training subset from a readable source such as ROCO. It checks selected episodes, isolates unusable episodes, creates deterministic data splits, exports the original representation, and verifies the output with the official Loader. Source objects are read-only.

## Prepare and run a workflow

1. Open a LeRobot v3 dataset in the Data Center. Confirm that the Reader can load it.
2. Choose **Process** and open the LeRobot preparation template. Select 4 to 8 complete episodes and leave at least 3 after intentional exclusions. Every exclusion must be within the selected range.
3. Save a draft and validate the JSON. Save the immutable definition. Select an authorized SSH or Kubernetes resource and review the frozen source, recipe, output, and runtime.
4. Create the run, then confirm submission separately. Use the run detail to observe status, resynchronize, cancel, or create a new revision for another trial.
5. Inspect the quality, split, export, and Loader reports. Publish explicitly after verification. The API reads the output objects back before registering the dataset and lineage.

Use the [workflow API](tasks-and-workflows.md#api) to validate and save the definition. For example:

```json
{
  "apiVersion": "openphysicalai.pipeline/v1",
  "name": "ROCO LeRobot subset",
  "input": {"dataset": "DatasetVersion"},
  "maxParallelism": 1,
  "nodes": [{
    "id": "prepare",
    "operator": "lerobot-prepare@1",
    "needs": [],
    "parameters": {"episodeIndices": [10, 11, 12, 13], "excludeEpisodes": [], "seed": 42}
  }],
  "outputs": {"trainingSet": "prepare.report"}
}
```

`GET /api/datasets/{datasetRef}/preparation` reports supported inputs and blockers. Use the exact version reference returned by the API. Submit and cancel from the parent workflow. To publish verified output, call `POST /api/dataset-preparations/{child_run_id}/publish`. Repeated publication returns the existing output.

## Data and evidence

The operator pins source `meta/info.json`, episode indexes, and object identities. It checks the selected episode rows for shape, finite values, timestamps, and indexes. The retained episodes keep the source features, FPS, numeric values, and camera channels. Videos are cut by episode, encoded to H.264, and decoded again to validate the output frames and timing.

The split orders retained episodes by `SHA256("seed:episodeIndex")`. The first goes to test, the second to validation, and the remainder to train. Splits are disjoint at the episode level. Use additional grouping constraints if your evaluation requires separation by subject, session, or near-duplicate group. `meta/stats.json` uses train frames only, including video statistics decoded from the exported RGB files.

| Output | Contents |
| --- | --- |
| `meta/`, `data/`, `videos/` | Native LeRobot v3 metadata, Parquet, and indexed videos |
| `quality.json` | Observed checks and retention decisions for each selected episode |
| `splits.json` | Seed, split algorithm, source and output episode indexes |
| `provenance.json` | Source version, object identity, and source-to-output ranges |
| `loader-report.json` | Official Reader version, batch shapes, and sampled boundary and action-window checks |
| `manifest.json` | Frozen plan and per-file size and SHA-256 |

Readability does not establish policy quality, semantic equivalence between robots, or inferred action units. Maintainers should preserve source task and observation semantics when selecting inputs.

## Runtime and storage

For SSH, select an already configured absolute Python path with `lerobot==0.4.4` and the matching PyTorch, PyAV, PyArrow, NumPy, and pandas stack. SSH run bindings include `runtime.pythonExecutable`. Kubernetes bindings include the interpreter inside the image, CPU and memory, and a trusted `registry/repository@sha256:<64-hex-digest>` image. This preparation uses CPU.

The [Dockerfile](../docker/lerobot-preparation/Dockerfile), [requirements lock](../docker/lerobot-preparation/requirements.lock), and [runtime probe](../docker/lerobot-preparation/runtime_probe.py) target Linux x86-64 with Python 3.11. Prepare the matching wheelhouse and load the pinned base image before the offline build. The probe checks the runtime, import, and a small H.264 encode/decode exercise.

Bind the source data and writable output storage before creating the run. Short-lived object grants are restricted to selected paths. Kubernetes Job and Pod readers may see active scoped grants, so limit RBAC and protect workload audit records.

## Verify the export independently

Download the files named in the manifest, preserving their relative paths. Pass the exported train episode IDs explicitly:

```python
import json
from pathlib import Path
import torch
from lerobot.datasets.lerobot_dataset import LeRobotDataset

root = Path("/absolute/path/to/published-export")
split = json.loads((root / "splits.json").read_text())
dataset = LeRobotDataset(
    repo_id="openphysicalai/local-training",
    root=root,
    episodes=split["episodeIndices"]["train"],
    video_backend="pyav",
    download_videos=False,
)
batch = next(iter(torch.utils.data.DataLoader(
    dataset, batch_size=2, num_workers=0, shuffle=False
)))
print(batch["observation.state"].shape)
print(batch["action"].shape)
```

The standalone verifier checks manifest digests, sampled episode boundaries, real DataLoader batches, and action windows. Run it with the pinned LeRobot environment:

```bash
/path/to/training-venv/bin/python tests/verify_training_loader.py \
  --dataset /absolute/path/to/published-export \
  --expected-video-count 6 --batch-size 2 \
  --manifest /absolute/path/to/published-export/manifest.json
```

For a Kubernetes run, `tests/verify_kubernetes_preparation.py` provides independent readback against the selected run and namespace.
