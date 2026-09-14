#!/usr/bin/env python3
"""Independent, offline acceptance of a local LeRobot v3 training export.

Uses the unmodified PyPI lerobot==0.4.4 package, actual PyAV video decoding,
and torch.utils.data.DataLoader. It does not run a model or prove policy-level
semantic correctness. This script never downloads a dataset from the Hub.

Example:
  /path/to/training-venv/bin/python tests/verify_training_loader.py \
    --dataset /absolute/path/to/export --expected-video-count 6 --batch-size 2
"""

import argparse
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def require(condition, message):
    if not condition:
        raise ValueError(message)


def package_versions():
    return {name: importlib.metadata.version(name) for name in (
        "lerobot", "torch", "torchvision", "datasets", "pyarrow", "av",
        "numpy", "pandas", "huggingface-hub", "accelerate",
    )}


def verify_manifest(root, path):
    manifest = json.loads(path.read_text())
    require(manifest.get("schema") == "openphysicalai.lerobot-training-set/v1", "Unexpected manifest schema")
    require(manifest.get("format") == "lerobot" and manifest.get("formatVersion") == "v3.0", "Unexpected export format")
    files = manifest.get("files")
    require(isinstance(files, list) and 0 < len(files) <= 256, "Manifest file count is outside the bounded acceptance scope")
    total = 0
    seen = set()
    for entry in files:
        relative = Path(entry["path"])
        require(not relative.is_absolute() and ".." not in relative.parts and str(relative) not in seen, "Unsafe or duplicate manifest path")
        seen.add(str(relative))
        source = (root / relative).resolve()
        require(source.is_relative_to(root) and source.is_file(), f"Missing manifest object: {relative}")
        require(source.stat().st_size == entry["sizeBytes"], f"Size mismatch: {relative}")
        digest = hashlib.sha256()
        with source.open("rb") as handle:
            while chunk := handle.read(1024 * 1024):
                digest.update(chunk)
        require(digest.hexdigest() == entry["sha256"], f"SHA-256 mismatch: {relative}")
        total += source.stat().st_size
    return {"passed": True, "objects": len(files), "bytes": total}


def verify(root, episodes, batch_size, expected_video_count=None, expected_frames=None, manifest=None):
    import torch
    from lerobot.datasets.lerobot_dataset import LeRobotDataset

    require(importlib.metadata.version("lerobot") == "0.4.4", "This acceptance requires the exact official lerobot==0.4.4 package")
    root = root.resolve(strict=True)
    require(root.is_dir(), "Dataset root must be a directory")
    info = json.loads((root / "meta/info.json").read_text())
    require(info.get("codebase_version") == "v3.0", "Expected LeRobot v3.0 metadata")
    require((root / "meta/stats.json").is_file(), "Missing normalization statistics")
    require((root / "meta/tasks.parquet").is_file(), "LeRobot 0.4.4 requires meta/tasks.parquet")
    require(list((root / "meta/episodes").rglob("*.parquet")), "Missing finalized episode metadata")
    require(list((root / "data").rglob("*.parquet")), "Missing exported Parquet data")
    features = info.get("features", {})
    for key in ("observation.state", "action"):
        require(key in features, f"Required training feature is missing: {key}")
    video_keys = [key for key, feature in features.items() if feature.get("dtype") == "video"]
    require(video_keys, "Expected real video features")
    if expected_video_count is not None:
        require(len(video_keys) == expected_video_count, "Unexpected number of video features")
    torch.set_num_threads(2)
    dataset = LeRobotDataset(
        repo_id="openphysicalai/local-acceptance", root=root, episodes=episodes,
        video_backend="pyav", download_videos=False, tolerance_s=1e-4,
    )
    require(len(dataset) > 0, "The training dataset is empty")
    require(len(dataset) <= 100_000, "Independent acceptance is bounded to 100,000 rows")
    if expected_frames is not None:
        require(len(dataset) == expected_frames, "Loaded frame count differs from expected export")
    # Read only scalar identifiers to select boundaries. Images and low-dimensional
    # features below are then retrieved through the official public __getitem__.
    grouped = {}
    for index, episode in enumerate(dataset.hf_dataset["episode_index"]):
        number = int(episode.item()) if hasattr(episode, "item") else int(episode)
        grouped.setdefault(number, []).append(index)
    require(0 < len(grouped) <= 8, "Independent acceptance is bounded to 8 episodes")
    if episodes is not None:
        require(set(grouped) == set(episodes), "Loader did not return the requested episode selection")
    sample_indices = sorted({point for indices in grouped.values() for point in (indices[0], indices[len(indices) // 2], indices[-1])})

    def validate_sample(sample, batched=False):
        result = {}
        for key in ("observation.state", "action", *video_keys):
            value = sample.get(key)
            require(isinstance(value, torch.Tensor), f"Official Loader did not produce a tensor for {key}")
            require(torch.isfinite(value).all().item(), f"Non-finite values in {key}")
            shape = list(value.shape)
            expected_shape = list(features[key]["shape"])
            if key in video_keys:
                require(len(expected_shape) == 3 and expected_shape[-1] == 3, "Only declared RGB videos are accepted")
                expected_shape = [expected_shape[-1], *expected_shape[:2]]
                require(value.dtype.is_floating_point, f"Unexpected image tensor dtype for {key}")
                require(value.min().item() >= 0 and value.max().item() <= 1, f"Image values outside [0, 1] for {key}")
            if batched:
                require(shape[0] == min(batch_size, len(dataset)), "Unexpected training batch size")
                shape = shape[1:]
            require(shape == expected_shape, f"Tensor shape differs from metadata for {key}")
            result[key] = {"shape": list(value.shape), "dtype": str(value.dtype)}
        return result

    samples = []
    for index in sample_indices:
        item = dataset[index]
        shapes = validate_sample(item)
        samples.append({"index": index, "episodeIndex": int(item["episode_index"].item()), "frameIndex": int(item["frame_index"].item()), "timestamp": float(item["timestamp"].item()), "features": shapes})
    batch = next(iter(torch.utils.data.DataLoader(dataset, batch_size=batch_size, shuffle=False, num_workers=0)))
    batch_shapes = validate_sample(batch, batched=True)
    require(batch["episode_index"].numel() == min(batch_size, len(dataset)), "Batch episode identifiers are missing")
    # A temporal action window is an actual training access pattern, including
    # official boundary padding. No source timestamps are invented or repaired.
    fps = float(info["fps"])
    temporal = LeRobotDataset(
        repo_id="openphysicalai/local-acceptance", root=root, episodes=episodes,
        video_backend="pyav", download_videos=False, tolerance_s=1e-4,
        delta_timestamps={"action": [-1 / fps, 0.0, 1 / fps]},
    )
    window = temporal[0]
    require(list(window["action"].shape) == [3, *features["action"]["shape"]], "Temporal action window shape mismatch")
    require(torch.isfinite(window["action"]).all().item(), "Temporal action window contains non-finite values")
    require("action_is_pad" in window and list(window["action_is_pad"].shape) == [3], "Official boundary padding evidence is missing")
    require(bool(window["action_is_pad"][0].item()), "First-frame negative time offset must be explicitly padded")
    integrity = verify_manifest(root, manifest) if manifest else {"passed": None, "reason": "No independent object manifest was supplied"}
    return {
        "passed": True, "package": "lerobot", "version": "0.4.4", "class": "LeRobotDataset",
        "videoBackend": "pyav", "offline": True, "batchValidated": True,
        "frames": len(dataset), "episodes": sorted(grouped), "videoKeys": video_keys,
        "sampleCount": len(samples), "samples": samples,
        "batchSize": min(batch_size, len(dataset)), "batch": batch_shapes,
        "temporalWindow": {"passed": True, "actionShape": list(window["action"].shape), "padding": window["action_is_pad"].tolist()},
        "objectIntegrity": integrity, "versions": package_versions(),
        "limitations": ["Checks sampled first/middle/last frames of each loaded episode, not every encoded frame", "Does not prove action units, coordinate conventions or target-policy semantic compatibility", "Does not run policy optimization or establish learning performance"],
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--probe", action="store_true")
    mode.add_argument("--dataset", type=Path)
    parser.add_argument("--episodes", help="Comma-separated output episode indices; omit to verify all output episodes")
    parser.add_argument("--batch-size", type=int, default=2)
    parser.add_argument("--expected-video-count", type=int)
    parser.add_argument("--expected-frames", type=int)
    parser.add_argument("--manifest", type=Path)
    args = parser.parse_args()
    require(1 <= args.batch_size <= 16, "Batch size must be between 1 and 16")
    episodes = [int(value) for value in args.episodes.split(",")] if args.episodes else None
    if episodes is not None:
        require(0 < len(episodes) <= 8 and len(set(episodes)) == len(episodes) and all(value >= 0 for value in episodes), "Invalid bounded episode selection")
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["HF_DATASETS_OFFLINE"] = "1"
    os.environ["HF_HUB_DISABLE_TELEMETRY"] = "1"
    os.environ["HF_HUB_DISABLE_PROGRESS_BARS"] = "1"
    with tempfile.TemporaryDirectory(prefix="opa-loader-acceptance-") as cache:
        os.environ["HF_DATASETS_CACHE"] = cache
        from lerobot.datasets.lerobot_dataset import LeRobotDataset
        if args.probe:
            binary = shutil.which("ffmpeg")
            ffmpeg = subprocess.run([binary, "-version"], capture_output=True, text=True, check=True).stdout.splitlines()[0] if binary else None
            result = {"passed": True, "class": LeRobotDataset.__name__, "versions": package_versions(), "ffmpeg": ffmpeg, "videoBackend": "pyav", "offline": True}
        else:
            result = verify(args.dataset, episodes, args.batch_size, args.expected_video_count, args.expected_frames, args.manifest)
        print(json.dumps(result, ensure_ascii=False, allow_nan=False, indent=2))


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        print(json.dumps({"passed": False, "errorType": type(error).__name__, "error": str(error)}, ensure_ascii=False), file=sys.stderr)
        sys.exit(1)
