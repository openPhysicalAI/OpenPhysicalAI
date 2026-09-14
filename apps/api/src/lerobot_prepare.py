"""Platform-owned, bounded LeRobot v3 training-set preparation.

Only the platform-frozen recipe and scoped object grants are accepted. Source
Markdown is never executable. Native state/action semantics are preserved, not
guessed. Publication remains a separate server-side, verified operation.
"""
import collections
import hashlib
import importlib.metadata
import io
import json
import math
import os
from pathlib import Path, PurePosixPath
import re
import signal
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

SCHEMA = "openphysicalai.lerobot-preparation/v1"
PROFILE = "lerobot-native-v3"
MAX_DOWNLOAD = 768 * 1024 * 1024
MAX_OBJECT = 128 * 1024 * 1024
MAX_OUTPUT = 512 * 1024 * 1024
BLOCK = 1024 * 1024
MAX_FRAMES = 30000
BASE_FILES = ("meta/info.json", "meta/stats.json", "meta/tasks.parquet",
              "meta/episodes/chunk-000/file-000.parquet", "data/chunk-000/file-000.parquet",
              "quality.json", "splits.json", "provenance.json", "loader-report.json", "manifest.json")
DEFAULT_FEATURES = {"timestamp": {"dtype": "float32", "shape": [1], "names": None},
                    **{key: {"dtype": "int64", "shape": [1], "names": None}
                       for key in ("frame_index", "episode_index", "index", "task_index")}}


class PreparationError(ValueError):
    """Messages are stable codes; never expose URLs, credentials or remote bodies."""


def ensure(condition, message):
    if not condition:
        raise PreparationError(message)


def integer(value, minimum=0, maximum=2 ** 53 - 1):
    return type(value) is int and minimum <= value <= maximum


def finite(value):
    return type(value) in (int, float) and math.isfinite(value)


def same_frozen_timestamp(actual, frozen):
    """Allow one f64 serialization ULP, not frame-clock or alignment tolerance.

    Rust JSON parsing can move the final bit of a Parquet f64 boundary. Object
    ETag, metadata SHA and references are checked independently and exactly.
    """
    if not finite(actual) or not finite(frozen):
        return False
    return actual == frozen or abs(actual - frozen) <= min(1e-9, max(math.ulp(actual), math.ulp(frozen)))


def relative_path(value):
    ensure(isinstance(value, str) and 0 < len(value) <= 512 and "\\" not in value
           and not value.startswith("/") and ":" not in value
           and all(part not in ("", ".", "..") for part in value.split("/")), "invalid_object_path")
    return value


def digest_json(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"),
                                     ensure_ascii=False, allow_nan=False).encode()).hexdigest()


def episode_split(episodes, seed):
    ensure(integer(seed, 0, 2 ** 32 - 1), "invalid_split_seed")
    ensure(3 <= len(episodes) <= 8 and len(set(episodes)) == len(episodes), "split_requires_three_retained_episodes")
    order = sorted(episodes, key=lambda ep: hashlib.sha256(f"{seed}:{ep}".encode()).hexdigest())
    return {"train": sorted(order[2:]), "validation": [order[1]], "test": [order[0]]}


def output_files(video_keys, count):
    return list(BASE_FILES) + [f"videos/{key}/chunk-000/file-{index:03d}.mp4"
                               for key in video_keys for index in range(count)]


def validate_preparation(spec):
    preparation = spec.get("preparation", {})
    ensure(preparation.get("schema") == SCHEMA, "unsupported_preparation_schema")
    source, recipe = preparation.get("source", {}), preparation.get("recipe", {})
    ensure(recipe.get("profile") == PROFILE and recipe.get("splitBy") == "episode", "unsupported_training_profile")
    selected = recipe.get("episodeIndices", [])
    ensure(isinstance(selected, list) and 4 <= len(selected) <= 8 and all(integer(ep) for ep in selected)
           and len(set(selected)) == len(selected), "select_four_to_eight_distinct_episodes")
    excluded = recipe.get("excludeEpisodes", [])
    ensure(isinstance(excluded, list) and len(set(excluded)) == len(excluded)
           and all(ep in selected for ep in excluded), "invalid_excluded_episodes")
    ensure(len(selected) - len(excluded) >= 3, "split_requires_three_retained_episodes")
    ensure(integer(recipe.get("seed"), 0, 2 ** 32 - 1), "invalid_split_seed")
    info = source.get("info", {})
    fps = info.get("fps")
    ensure(info.get("codebase_version") == "v3.0" and finite(fps) and 1 <= fps <= 120, "unsupported_source_format_or_fps")
    video_keys = recipe.get("videoKeys", [])
    features = info.get("features", {})
    ensure(isinstance(features, dict) and isinstance(video_keys, list) and 1 <= len(video_keys) <= 6
           and len(set(video_keys)) == len(video_keys), "select_one_to_six_video_features")
    for key in video_keys:
        ensure(isinstance(key, str) and re.fullmatch(r"[A-Za-z0-9_.-]{1,128}", key)
               and features.get(key, {}).get("dtype") == "video", "invalid_video_feature")
    for key in ("observation.state", "action"):
        ensure(key in features and features[key].get("dtype") in ("float32", "float64"), "state_and_action_required")
    numeric = {}
    for key, feature in features.items():
        if feature.get("dtype") == "video":
            continue
        ensure(re.fullmatch(r"[A-Za-z0-9_.-]{1,128}", key) is not None, "invalid_feature_name")
        shape = feature.get("shape")
        ensure(feature.get("dtype") in ("float32", "float64", "int64", "int32", "bool")
               and isinstance(shape, list) and len(shape) == 1 and integer(shape[0], 1, 128),
               "unsupported_native_feature_shape_or_dtype")
        numeric[key] = feature
    ensure(sum(feature["shape"][0] for feature in numeric.values()) <= 256, "feature_dimension_budget")
    episodes = source.get("episodes", [])
    ensure(len(episodes) == len(selected) and {ep.get("episodeIndex") for ep in episodes} == set(selected),
           "source_episode_selection_mismatch")
    total = 0
    for ep in episodes:
        ensure(integer(ep.get("length"), 2, 12000) and integer(ep.get("indexStart"))
               and ep.get("indexEnd") == ep["indexStart"] + ep["length"], "invalid_episode_bounds")
        total += ep["length"]
        relative_path(ep.get("dataKey"))
        ensure(isinstance(ep.get("tasks"), list) and len(ep["tasks"]) == 1
               and isinstance(ep["tasks"][0], str) and len(ep["tasks"][0]) <= 8192,
               "single_task_per_episode_required")
        streams = {stream.get("name"): stream for stream in ep.get("streams", [])}
        ensure(all(key in streams for key in video_keys), "episode_missing_selected_video")
        for key in video_keys:
            stream = streams[key]
            relative_path(stream.get("key"))
            start, end = stream.get("startSeconds"), stream.get("endSeconds")
            ensure(finite(start) and finite(end) and 0 <= start < end
                   and abs(end - start - ep["length"] / fps) <= .001, "invalid_video_episode_bounds")
    ensure(total <= MAX_FRAMES, "selected_frame_budget")
    objects = source.get("objects", {})
    ensure(isinstance(objects, dict) and 1 <= len(objects) <= 80, "invalid_source_object_count")
    for key, obj in objects.items():
        relative_path(key)
        ensure(integer(obj.get("sizeBytes"), 1, 64 * 1024 ** 3)
               and isinstance(obj.get("etag"), str) and 0 < len(obj["etag"]) <= 256, "missing_source_identity")
    required = {ep["dataKey"] for ep in episodes}
    required |= {stream["key"] for ep in episodes for stream in ep["streams"] if stream["name"] in video_keys}
    ensure(required <= set(objects), "missing_frozen_source_object")
    ensure(isinstance(source.get("metadataDigest"), str) and re.fullmatch("[a-f0-9]{64}", source["metadataDigest"]),
           "missing_metadata_digest")
    return preparation, numeric


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


class Budget:
    def __init__(self, limit=MAX_DOWNLOAD, seconds=1800):
        self.limit, self.downloaded, self.requests = limit, 0, 0
        self.deadline = time.monotonic() + seconds

    def spend(self, length):
        ensure(time.monotonic() < self.deadline, "preparation_time_budget")
        ensure(0 <= length <= BLOCK and self.downloaded + length <= self.limit, "source_download_budget")
        ensure(self.requests < 4096, "source_request_budget")
        self.downloaded += length
        self.requests += 1


class RangeObject(io.RawIOBase):
    """Byte-range-only source transport with identity pinning and bounded cache."""
    def __init__(self, obj, budget, opener=None):
        self.obj, self.budget = obj, budget
        self.position, self.size = 0, obj["sizeBytes"]
        self.opener = opener or urllib.request.build_opener(NoRedirect())
        parsed = urllib.parse.urlsplit(obj.get("readUrl", ""))
        ensure(parsed.scheme in ("http", "https") and parsed.hostname and not parsed.username
               and not parsed.password and not parsed.fragment, "invalid_read_grant")
        self.cache = collections.OrderedDict()
        self.read_bytes, self.ranges = 0, []

    def readable(self): return True
    def seekable(self): return True
    def tell(self): return self.position

    def seek(self, offset, whence=0):
        ensure(type(offset) is int and whence in (0, 1, 2), "invalid_source_seek")
        target = offset + (self.position if whence == 1 else self.size if whence == 2 else 0)
        ensure(0 <= target <= self.size, "source_seek_out_of_bounds")
        self.position = target
        return target

    def _block(self, number):
        if number in self.cache:
            self.cache.move_to_end(number)
            return self.cache[number]
        start, end = number * BLOCK, min((number + 1) * BLOCK, self.size) - 1
        length = end - start + 1
        self.budget.spend(length)
        request = urllib.request.Request(self.obj["readUrl"], headers={
            "Range": f"bytes={start}-{end}", "If-Match": self.obj["etag"]})
        try:
            with self.opener.open(request, timeout=45) as response:
                ensure(response.status == 206 and response.headers.get("Content-Range") == f"bytes {start}-{end}/{self.size}",
                       "source_range_not_honored")
                ensure(response.headers.get("ETag", "").strip('"') == self.obj["etag"].strip('"'), "source_identity_changed")
                payload = response.read(length + 1)
                ensure(len(payload) == length, "source_range_length_mismatch")
        except PreparationError:
            raise
        except Exception:
            raise PreparationError("source_range_read_failed") from None
        self.read_bytes += length
        self.ranges.append({"start": start, "length": length, "sha256": hashlib.sha256(payload).hexdigest()})
        self.cache[number] = payload
        while len(self.cache) > 32:
            self.cache.popitem(last=False)
        return payload

    def read(self, size=-1):
        length = self.size - self.position if size is None or size < 0 else min(size, self.size - self.position)
        ensure(length <= MAX_OBJECT, "single_source_read_budget")
        result = bytearray()
        while len(result) < length:
            block_number, offset = divmod(self.position, BLOCK)
            block = self._block(block_number)
            chunk = block[offset:offset + min(length - len(result), len(block) - offset)]
            ensure(bool(chunk), "empty_source_range")
            result.extend(chunk)
            self.position += len(chunk)
        return bytes(result)

    def readinto(self, buffer):
        data = self.read(len(buffer))
        buffer[:len(data)] = data
        return len(data)


def load_selected_rows(reader, episodes, features):
    import pyarrow as pa
    import pyarrow.compute as pc
    import pyarrow.parquet as pq
    parquet = pq.ParquetFile(reader)
    columns = list(dict.fromkeys(list(features) + list(DEFAULT_FEATURES)))
    ensure(set(columns) <= set(parquet.schema_arrow.names), "required_source_columns_missing")
    ensure(parquet.metadata.num_rows <= 2000000, "source_candidate_row_budget")
    selected_bytes = 0
    for group in range(parquet.metadata.num_row_groups):
        rg = parquet.metadata.row_group(group)
        for index in range(rg.num_columns):
            column = rg.column(index)
            ensure(not column.file_path, "external_parquet_columns_unsupported")
            if any(column.path_in_schema == name or column.path_in_schema.startswith(name + ".") for name in columns):
                selected_bytes += column.total_uncompressed_size
    ensure(selected_bytes <= 384 * 1024 * 1024, "source_decoded_column_budget")
    rows = {episode["episodeIndex"]: [] for episode in episodes}
    selected = pa.array(list(rows))
    for batch in parquet.iter_batches(batch_size=2048, columns=columns, use_threads=False):
        mask = pc.is_in(batch.column(batch.schema.get_field_index("episode_index")), value_set=selected)
        for row in batch.filter(mask).to_pylist():
            target = rows[row["episode_index"]]
            target.append(row)
            ensure(len(target) <= 12000, "matched_episode_frame_budget")
    return rows


def bounded_index_columns(metadata, columns):
    """Reject oversized index payloads before Arrow expands strings or lists."""
    total = 0
    for group_index in range(metadata.num_row_groups):
        group = metadata.row_group(group_index)
        for index in range(group.num_columns):
            column = group.column(index)
            ensure(not column.file_path, "external_parquet_columns_unsupported")
            if any(column.path_in_schema == name or column.path_in_schema.startswith(name + ".") for name in columns):
                ensure(integer(column.total_uncompressed_size), "source_index_column_size_invalid")
                total += column.total_uncompressed_size
                ensure(total <= 64 * 1024 * 1024, "source_index_decoded_column_budget")
    return total


def verify_source_metadata(source, reader):
    """Read the frozen description/index again, not just a trusted-looking plan."""
    import pyarrow as pa
    import pyarrow.compute as pc
    import pyarrow.parquet as pq
    ensure("meta/info.json" in source["objects"], "source_info_object_required")
    info_object = source["objects"]["meta/info.json"]
    ensure(info_object["sizeBytes"] <= 256 * 1024, "source_info_byte_budget")
    payload = reader("meta/info.json").read()
    ensure(hashlib.sha256(payload).hexdigest() == source["metadataDigest"], "source_info_digest_changed")
    try:
        info = json.loads(payload)
    except Exception:
        raise PreparationError("invalid_source_info_json") from None
    ensure(info == source["info"], "source_info_description_changed")
    groups = collections.defaultdict(list)
    for episode in source["episodes"]:
        path = episode.get("indexKey")
        ensure(path in source["objects"] and episode.get("indexEtag") == source["objects"][path]["etag"],
               "source_episode_index_identity_missing")
        groups[path].append(episode)
    for path, episodes in groups.items():
        parquet = pq.ParquetFile(reader(path))
        expected = {episode["episodeIndex"]: episode for episode in episodes}
        columns = ["episode_index", "length", "tasks", "dataset_from_index", "dataset_to_index", "data/chunk_index", "data/file_index"]
        for name in {stream["name"] for episode in episodes for stream in episode["streams"]}:
            columns += [f"videos/{name}/{field}" for field in ("chunk_index", "file_index", "from_timestamp", "to_timestamp")]
        ensure(set(columns) <= set(parquet.schema_arrow.names), "source_episode_index_columns_missing")
        ensure(parquet.metadata.num_rows <= 2000000, "source_episode_index_row_budget")
        bounded_index_columns(parquet.metadata, columns)
        found = {}
        for batch in parquet.iter_batches(batch_size=2048, columns=columns, use_threads=False):
            mask = pc.is_in(batch.column(batch.schema.get_field_index("episode_index")), value_set=pa.array(list(expected)))
            for row in batch.filter(mask).to_pylist():
                ep = row["episode_index"]
                ensure(ep not in found, "duplicate_source_episode_index")
                found[ep] = row
        ensure(set(found) == set(expected), "source_episode_index_selection_missing")
        for ep, episode in expected.items():
            row = found[ep]
            ensure(row["length"] == episode["length"] and row["tasks"] == episode["tasks"]
                   and row["dataset_from_index"] == episode["indexStart"]
                   and row["dataset_to_index"] == episode["indexEnd"], "source_episode_index_changed")
            data_key = info["data_path"].format(chunk_index=row["data/chunk_index"], file_index=row["data/file_index"])
            ensure(data_key == episode["dataKey"], "source_episode_data_reference_changed")
            for stream in episode["streams"]:
                name = stream["name"]
                key = info["video_path"].format(video_key=name, chunk_index=row[f"videos/{name}/chunk_index"],
                                               file_index=row[f"videos/{name}/file_index"])
                ensure(key == stream["key"]
                       and same_frozen_timestamp(row[f"videos/{name}/from_timestamp"], stream["startSeconds"])
                       and same_frozen_timestamp(row[f"videos/{name}/to_timestamp"], stream["endSeconds"]),
                       "source_episode_video_reference_changed")


def check_episode(rows, episode, features, fps):
    issues = []
    def add_issue(issue):
        # Bound the report, never the validation coverage. Every matched row and
        # every feature is still checked after the first twenty issue details.
        if len(issues) < 20:
            issues.append(issue)
    if len(rows) != episode["length"]:
        add_issue({"code": "frame_count_mismatch", "expected": episode["length"], "actual": len(rows)})
    tolerance = min(.001, .05 / fps)
    for at, row in enumerate(rows):
        if row.get("episode_index") != episode["episodeIndex"] or row.get("frame_index") != at or row.get("index") != episode["indexStart"] + at:
            add_issue({"code": "frame_identity_invalid", "frameIndex": at})
        timestamp = row.get("timestamp")
        if not finite(timestamp) or abs(timestamp - at / fps) > tolerance:
            add_issue({"code": "timestamp_invalid", "frameIndex": at})
        for key, feature in features.items():
            value = row.get(key)
            values = value if isinstance(value, list) else [value]
            valid = len(values) == feature["shape"][0]
            if feature["dtype"] == "bool":
                valid = valid and all(type(number) is bool for number in values)
            elif feature["dtype"].startswith("int"):
                valid = valid and all(type(number) is int for number in values)
            else:
                valid = valid and all(finite(number) for number in values)
            if not valid:
                add_issue({"code": "numeric_shape_or_value_invalid", "feature": key, "frameIndex": at})
    return issues


def numeric_stats(rows, features):
    import numpy as np
    result = {}
    for key, feature in features.items():
        values = np.asarray([row[key] for row in rows], dtype=np.float64).reshape(len(rows), feature["shape"][0])
        result[key] = {"min": values.min(0).tolist(), "max": values.max(0).tolist(),
                       "mean": values.mean(0).tolist(), "std": values.std(0).tolist(), "count": [len(rows)]}
    return result


class BoundedVideoOutput(io.RawIOBase):
    """Enforce the remaining byte budget before any encoded write reaches disk."""
    def __init__(self, path, limit):
        ensure(integer(limit, 1, 64 * 1024 * 1024), "export_video_byte_budget")
        self.file, self.limit, self.extent = open(path, "w+b"), limit, 0

    def writable(self): return True
    def seekable(self): return True
    def tell(self): return self.file.tell()
    def flush(self):
        if not self.file.closed: self.file.flush()

    def seek(self, offset, whence=0):
        ensure(type(offset) is int and whence in (0, 1, 2), "invalid_video_output_seek")
        target = offset + (self.tell() if whence == 1 else self.extent if whence == 2 else 0)
        ensure(0 <= target <= self.limit, "export_video_byte_budget")
        return self.file.seek(target)

    def write(self, data):
        ensure(self.tell() + len(data) <= self.limit, "export_video_byte_budget")
        count = self.file.write(data)
        self.extent = max(self.extent, self.tell())
        return count

    def close(self):
        try:
            super().close()
        finally:
            self.file.close()


def transcode_episode(reader, stream_info, episode, fps, destination, collect_stats, byte_limit=64 * 1024 * 1024):
    """Decode verified source PTS, re-encode only this episode, then decode output."""
    import av
    import numpy as np
    from fractions import Fraction
    destination.parent.mkdir(parents=True, exist_ok=True)
    expected = episode["length"]
    start = stream_info["startSeconds"]
    count, sums, squares, pixels = 0, np.zeros(3), np.zeros(3), 0
    minimum, maximum, dark_frames = np.ones(3), np.zeros(3), 0
    output, output_file, encoder, shape = None, None, None, None
    try:
        with av.open(reader, mode="r") as source:
            ensure(len(source.streams.video) == 1, "source_video_stream_count")
            video = source.streams.video[0]
            ensure(video.time_base and video.width <= 1920 and video.height <= 1080, "source_video_shape_budget")
            source.seek(max(0, int(start / float(video.time_base))), stream=video, backward=True, any_frame=False)
            scanned = 0
            for frame in source.decode(video):
                scanned += 1
                ensure(scanned <= expected + 1200, "video_decode_frame_budget")
                ensure(time.monotonic() < reader.budget.deadline, "preparation_time_budget")
                ensure(frame.pts is not None, "source_video_pts_missing")
                timestamp = float(frame.pts * frame.time_base)
                if timestamp < start - .5 / fps:
                    continue
                ensure(abs(timestamp - (start + count / fps)) <= max(.001, .05 / fps), "source_video_pts_mismatch")
                rgb = frame.to_ndarray(format="rgb24")
                if output is None:
                    shape = list(rgb.shape)
                    ensure(shape[0] % 2 == 0 and shape[1] % 2 == 0, "video_even_dimensions_required")
                    output_file = BoundedVideoOutput(destination, byte_limit)
                    output = av.open(output_file, mode="w", format="mp4")
                    encoder = output.add_stream("libx264", rate=Fraction(str(fps)))
                    encoder.width, encoder.height, encoder.pix_fmt = shape[1], shape[0], "yuv420p"
                    encoder.options = {"crf": "18", "preset": "veryfast", "threads": "2"}
                ensure(list(rgb.shape) == shape, "video_shape_changed")
                encoded_frame = av.VideoFrame.from_ndarray(rgb, format="rgb24")
                encoded_frame.pts = count
                encoded_frame.time_base = Fraction(1, 1) / Fraction(str(fps))
                for packet in encoder.encode(encoded_frame): output.mux(packet)
                if float(rgb.mean()) < 2: dark_frames += 1
                count += 1
                if count == expected: break
            ensure(count == expected, "source_video_shorter_than_episode")
            for packet in encoder.encode(): output.mux(packet)
    finally:
        try:
            if output is not None: output.close()
        finally:
            if output_file is not None: output_file.close()
    decoded = 0
    with av.open(str(destination)) as saved:
        for frame in saved.decode(video=0):
            ensure(frame.pts is not None and abs(float(frame.pts * frame.time_base) - decoded / fps) <= .001,
                   "export_video_pts_mismatch")
            decoded += 1
            # Normalization describes the actual exported, lossy-encoded pixels,
            # never the uncompressed input frames or held-out episodes.
            if collect_stats:
                values = frame.to_ndarray(format="rgb24").reshape(-1, 3).astype(np.float64) / 255
                sums += values.sum(0)
                squares += (values * values).sum(0)
                minimum, maximum = np.minimum(minimum, values.min(0)), np.maximum(maximum, values.max(0))
                pixels += len(values)
    ensure(decoded == expected and destination.stat().st_size <= byte_limit, "export_video_frame_or_size_mismatch")
    return {"frames": decoded, "shape": shape, "darkFrames": dark_frames,
            "sum": sums, "sumSquares": squares, "pixels": pixels, "min": minimum, "max": maximum}


def write_json(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def verify_loader(root, split, features, episodes):
    """Actual upstream LeRobotDataset and torch DataLoader; no compatibility shim."""
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["HF_DATASETS_OFFLINE"] = "1"
    os.environ["HF_HOME"] = str(root.parent / "hf-cache")
    os.environ["HF_DATASETS_CACHE"] = str(root.parent / "hf-cache/datasets")
    ensure(importlib.metadata.version("lerobot") == "0.4.4", "official_lerobot_version_mismatch")
    import torch
    from lerobot.datasets.lerobot_dataset import LeRobotDataset
    torch.set_num_threads(2)
    batch_shapes, checked = {}, []
    for split_name, indices in split.items():
        dataset = LeRobotDataset(repo_id="openphysicalai/prepared", root=root, episodes=indices,
                                 video_backend="pyav", tolerance_s=.001)
        ensure(len(dataset) == sum(episodes[index]["length"] for index in indices), "loader_split_length_mismatch")
        batch = next(iter(torch.utils.data.DataLoader(dataset, batch_size=2, num_workers=0, shuffle=False)))
        ensure(set(batch["episode_index"].tolist()) <= set(indices), "loader_split_leakage")
        for key in features:
            ensure(key in batch and isinstance(batch[key], torch.Tensor) and torch.isfinite(batch[key]).all().item(),
                   "loader_batch_feature_invalid")
        batch_shapes[split_name] = {key: list(batch[key].shape) for key in features}
        relative = 0
        for index in indices:
            length = episodes[index]["length"]
            for point in sorted({relative, relative + length // 2, relative + length - 1}):
                sample = dataset[point]
                ensure(sample["episode_index"].item() == index, "loader_episode_boundary_mismatch")
                for key in features:
                    ensure(torch.isfinite(sample[key]).all().item(), "loader_boundary_feature_invalid")
                checked.append({"split": split_name, "episodeIndex": index, "frameIndex": sample["frame_index"].item()})
            relative += length
    # A temporal-window batch verifies action windows stay in their episode and
    # exposes padding flags instead of leaking a neighbouring episode's actions.
    fps = json.loads((root / "meta/info.json").read_text())["fps"]
    windowed = LeRobotDataset(repo_id="openphysicalai/prepared", root=root, episodes=split["train"],
                              video_backend="pyav", tolerance_s=.001,
                              delta_timestamps={"action": [0.0, 1 / fps]})
    window_batch = next(iter(torch.utils.data.DataLoader(windowed, batch_size=2, num_workers=0)))
    ensure(window_batch["action"].shape[1] == 2 and "action_is_pad" in window_batch, "loader_temporal_window_invalid")
    return {"schema": "openphysicalai.training-loader-check/v1", "package": "lerobot", "version": "0.4.4",
            "class": "LeRobotDataset", "passed": True, "batchValidated": True,
            "splitIsolationVerified": True, "normalizationTrainOnly": True,
            "videoBackend": "pyav", "batchSize": 2, "batchShapes": batch_shapes,
            "boundarySamples": checked, "temporalWindowShape": list(window_batch["action"].shape),
            "modelTrained": False, "genericPolicySemanticsVerified": False}


def prepare(spec, root, reader_factory=None, loader_check=verify_loader):
    import numpy as np
    import pandas as pd
    import pyarrow as pa
    import pyarrow.parquet as pq
    preparation, numeric = validate_preparation(spec)
    source, recipe = preparation["source"], preparation["recipe"]
    fps, video_keys = source["info"]["fps"], recipe["videoKeys"]
    budget, readers = Budget(), {}
    root = Path(root)
    ensure(not root.exists() or not any(root.iterdir()), "output_directory_must_be_empty")
    root.mkdir(parents=True, exist_ok=True)

    def reader(key):
        if key not in readers:
            readers[key] = reader_factory(key) if reader_factory else RangeObject(source["objects"][key], budget)
        readers[key].seek(0)
        return readers[key]

    print("OPA_PHASE=verify_frozen_source_metadata", flush=True)
    verify_source_metadata(source, reader)
    checks, retained, source_rows = [], [], {}
    print("OPA_PHASE=quality_scan: selected_episode_all_frames", flush=True)
    groups = collections.defaultdict(list)
    for episode in source["episodes"]:
        groups[episode["dataKey"]].append(episode)
    candidate_rows = {}
    for key, episodes in groups.items():
        candidate_rows.update(load_selected_rows(reader(key), episodes, numeric))
    for episode in sorted(source["episodes"], key=lambda item: item["episodeIndex"]):
        ep = episode["episodeIndex"]
        rows = candidate_rows[ep]
        issues = check_episode(rows, episode, numeric, fps)
        explicit = ep in recipe["excludeEpisodes"]
        checks.append({"episodeIndex": ep, "framesChecked": len(rows), "issues": issues,
                       "decision": "excluded_by_user" if explicit else "quarantined" if issues else "retained"})
        if not explicit and not issues:
            retained.append(episode)
            source_rows[ep] = rows
    ensure(len(retained) >= 3, "quality_gate_fewer_than_three_retained_episodes")
    source_split = episode_split([ep["episodeIndex"] for ep in retained], recipe["seed"])
    mapping = {ep["episodeIndex"]: index for index, ep in enumerate(retained)}
    split = {name: sorted(mapping[ep] for ep in indices) for name, indices in source_split.items()}
    tasks = list(dict.fromkeys(ep["tasks"][0] for ep in retained))
    exported_rows, metadata, training_rows, image_stats = [], [], [], {}
    video_checks, video_output_bytes = [], 0
    features = dict(numeric, **DEFAULT_FEATURES)
    for index, episode in enumerate(retained):
        original = episode["episodeIndex"]
        from_index = len(exported_rows)
        output_rows = []
        for at, row in enumerate(source_rows[original]):
            changed = {key: row[key][0] if feature["shape"] == [1] and isinstance(row[key], list) else row[key]
                       for key, feature in numeric.items()}
            changed.update(episode_index=index, frame_index=at, index=from_index + at, task_index=tasks.index(episode["tasks"][0]))
            output_rows.append(changed)
        exported_rows.extend(output_rows)
        if original in source_split["train"]: training_rows.extend(output_rows)
        meta = {"episode_index": index, "tasks": episode["tasks"], "length": episode["length"],
                "dataset_from_index": from_index, "dataset_to_index": len(exported_rows),
                "data/chunk_index": 0, "data/file_index": 0,
                "meta/episodes/chunk_index": 0, "meta/episodes/file_index": 0}
        streams = {stream["name"]: stream for stream in episode["streams"]}
        for key in video_keys:
            print(f"OPA_PHASE=video_export: episode={original} camera={key}", flush=True)
            path = f"videos/{key}/chunk-000/file-{index:03d}.mp4"
            stats = transcode_episode(reader(streams[key]["key"]), streams[key], episode, fps,
                                      root / path, original in source_split["train"],
                                      min(64 * 1024 * 1024, MAX_OUTPUT - video_output_bytes))
            video_output_bytes += (root / path).stat().st_size
            ensure(video_output_bytes <= MAX_OUTPUT, "output_byte_budget")
            source_shape = source["info"]["features"][key].get("shape")
            ensure(stats["shape"] == source_shape, "source_video_feature_shape_mismatch")
            features[key] = dict(source["info"]["features"][key], info={
                "video.fps": fps, "video.codec": "h264", "video.pix_fmt": "yuv420p",
                "video.height": stats["shape"][0], "video.width": stats["shape"][1],
                "video.channels": 3, "video.is_depth_map": False, "has_audio": False})
            meta.update({f"videos/{key}/chunk_index": 0, f"videos/{key}/file_index": index,
                         f"videos/{key}/from_timestamp": 0.0, f"videos/{key}/to_timestamp": episode["length"] / fps})
            video_checks.append({"episodeIndex": original, "feature": key, "decodedFrames": stats["frames"],
                                 "darkFrames": stats["darkFrames"], "outputPath": path, "ptsVerified": True})
            if stats["pixels"]:
                if key not in image_stats:
                    image_stats[key] = stats
                else:
                    accumulated = image_stats[key]
                    for field in ("sum", "sumSquares", "pixels", "frames"): accumulated[field] += stats[field]
                    accumulated["min"] = np.minimum(accumulated["min"], stats["min"])
                    accumulated["max"] = np.maximum(accumulated["max"], stats["max"])
        metadata.append(meta)
    print("OPA_PHASE=write_lerobot_v3_and_train_only_stats", flush=True)
    arrow_types = {"float32": pa.float32(), "float64": pa.float64(), "int64": pa.int64(), "int32": pa.int32(), "bool": pa.bool_()}
    fields = [pa.field(key, arrow_types[value["dtype"]] if value["shape"] == [1]
                       else pa.list_(arrow_types[value["dtype"]], value["shape"][0]))
              for key, value in features.items() if value["dtype"] != "video"]
    data_path = root / "data/chunk-000/file-000.parquet"
    data_path.parent.mkdir(parents=True, exist_ok=True)
    pq.write_table(pa.Table.from_pylist(exported_rows, schema=pa.schema(fields)), data_path, compression="snappy", row_group_size=2048)
    episode_path = root / "meta/episodes/chunk-000/file-000.parquet"
    episode_path.parent.mkdir(parents=True, exist_ok=True)
    pq.write_table(pa.Table.from_pylist(metadata), episode_path, compression="snappy")
    pd.DataFrame({"task_index": list(range(len(tasks)))}, index=tasks).to_parquet(root / "meta/tasks.parquet")
    stats = numeric_stats(training_rows, {key: feature for key, feature in features.items() if feature["dtype"] != "video"})
    for key, value in image_stats.items():
        mean = value["sum"] / value["pixels"]
        std = np.sqrt(np.maximum(0, value["sumSquares"] / value["pixels"] - mean * mean))
        stats[key] = {"min": value["min"].reshape(3, 1, 1).tolist(), "max": value["max"].reshape(3, 1, 1).tolist(),
                      "mean": mean.reshape(3, 1, 1).tolist(), "std": std.reshape(3, 1, 1).tolist(), "count": [value["frames"]]}
    info = {"codebase_version": "v3.0", "robot_type": source["info"].get("robot_type"), "fps": fps,
            "features": features, "total_episodes": len(retained), "total_frames": len(exported_rows),
            "total_tasks": len(tasks), "total_videos": len(retained) * len(video_keys), "total_chunks": 1,
            "chunks_size": 1000, "data_files_size_in_mb": 100, "video_files_size_in_mb": 200,
            "data_path": "data/chunk-{chunk_index:03d}/file-{file_index:03d}.parquet",
            "video_path": "videos/{video_key}/chunk-{chunk_index:03d}/file-{file_index:03d}.mp4",
            "splits": {name: indices for name, indices in split.items()}}
    write_json(root / "meta/info.json", info)
    write_json(root / "meta/stats.json", stats)
    quality = {"schema": "openphysicalai.dataset-quality/v1", "passed": True,
               "coverage": "selected_episodes_all_frames", "datasetWide": False,
               "selectedEpisodeCount": len(source["episodes"]), "retainedEpisodeCount": len(retained),
               "checkedFrameCount": sum(check["framesChecked"] for check in checks),
               "retainedFrameCount": len(exported_rows), "episodes": checks, "videos": video_checks,
               "rules": ["native_numeric_shape_finite", "contiguous_identifiers", "timestamp_matches_fps",
                         "selected_video_complete_decode", "source_and_output_video_pts"],
               "notChecked": ["action_units_and_coordinate_semantics", "session_level_leakage", "near_duplicates",
                              "human_task_success", "unselected_episodes_and_cameras"],
               "normalizationTrainOnly": True, "normalizationSourceEpisodeIndices": source_split["train"]}
    split_report = {"schema": "openphysicalai.dataset-splits/v1", "seed": recipe["seed"], "splitBy": "episode",
                    "algorithm": "sha256(seed:sourceEpisodeIndex); first test, second validation, remainder train",
                    "sourceEpisodeIndices": source_split, "episodeIndices": split,
                    "splitIsolationVerified": True, "sessionIsolationVerified": False,
                    "normalizationTrainOnly": True, "normalizationFrameCount": len(training_rows)}
    # Root split arrays are source episode IDs for the server's frozen-recipe
    # verification; episodeIndices are the compact IDs consumed by the loader.
    split_report.update(source_split)
    provenance = {"schema": "openphysicalai.dataset-provenance/v1", "sourceDatasetRef": {"id": source["datasetId"], "version": source["version"]},
                  "sourceUri": source["sourceUri"], "metadataDigest": source["metadataDigest"], "recipe": recipe,
                  "profile": {"id": PROFILE, "semanticConversion": False, "unknownUnitsPreserved": True,
                              "genericPolicyReady": False, "selectedVideoKeys": video_keys,
                              "omittedVideoKeys": [key for key, value in source["info"]["features"].items()
                                                   if value["dtype"] == "video" and key not in video_keys]},
                  "episodeMapping": [{"sourceEpisodeIndex": ep["episodeIndex"], "episodeIndex": index,
                                      "sourceDataKey": ep["dataKey"], "sourceFromIndex": ep["indexStart"],
                                      "sourceToIndex": ep["indexEnd"], "outputFromIndex": metadata[index]["dataset_from_index"],
                                      "outputToIndex": metadata[index]["dataset_to_index"], "sourceStreams": ep["streams"]}
                                     for index, ep in enumerate(retained)],
                  "sourceObjects": [{"path": key, "etag": source["objects"][key]["etag"],
                                     "sizeBytes": source["objects"][key]["sizeBytes"],
                                     "downloadedBytes": getattr(value, "read_bytes", 0),
                                     "ranges": getattr(value, "ranges", [])} for key, value in readers.items()],
                  "sourceDownloadBytes": budget.downloaded}
    for name, value in (("quality.json", quality), ("splits.json", split_report), ("provenance.json", provenance)):
        write_json(root / name, value)
    print("OPA_PHASE=official_lerobot_loader_validation", flush=True)
    loader = loader_check(root, split, features, metadata)
    ensure(loader.get("passed") is True and loader.get("batchValidated") is True, "official_loader_gate_failed")
    write_json(root / "loader-report.json", loader)
    files = []
    total = 0
    for name in output_files(video_keys, len(retained)):
        if name == "manifest.json": continue
        path = root / name
        size = path.stat().st_size
        total += size
        ensure(0 < size <= 128 * 1024 * 1024 and total <= MAX_OUTPUT, "output_byte_budget")
        files.append({"path": name, "sizeBytes": size, "sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
    manifest = {"schema": "openphysicalai.lerobot-training-set/v1", "runId": spec["runId"],
                "bundleDigest": spec.get("bundleDigest"), "preparationFingerprint": spec.get("preparationFingerprint"),
                "sourceDatasetRef": provenance["sourceDatasetRef"], "format": "lerobot", "formatVersion": "v3.0",
                "profile": PROFILE, "selectedEpisodeIndices": recipe["episodeIndices"],
                "retainedEpisodeIndices": [ep["episodeIndex"] for ep in retained],
                "excludedEpisodeIndices": [ep for ep in recipe["episodeIndices"] if ep not in mapping],
                "frameCount": len(exported_rows), "episodeCount": len(retained), "videoKeys": video_keys,
                "files": files, "qualityPassed": True, "loaderPassed": True,
                "sourceDownloadBytes": budget.downloaded, "outputBytes": total,
                "semanticConversion": False, "genericPolicyReady": False}
    write_json(root / "manifest.json", manifest)
    return {"passed": True, "uploaded": False, "datasetPublished": False, "manifest": manifest,
            "quality": quality, "loader": loader, "split": split_report}


def upload_outputs(root, report, grants, opener=None):
    opener = opener or urllib.request.build_opener(NoRedirect())
    objects = {}
    files = report["manifest"]["files"] + [{"path": "manifest.json"}]
    ensure({item["path"] for item in files} <= set(grants), "missing_output_grants")
    for item in files:
        name = relative_path(item["path"])
        payload = (root / name).read_bytes()
        digest = hashlib.sha256(payload).hexdigest()
        if name != "manifest.json":
            ensure(digest == item["sha256"] and len(payload) == item["sizeBytes"], "output_changed_before_upload")
        content_type = "video/mp4" if name.endswith(".mp4") else "application/json" if name.endswith(".json") else "application/octet-stream"
        print("OPA_PHASE=upload_and_readback: " + name, flush=True)
        try:
            for key in ("putUrl", "getUrl"):
                url = urllib.parse.urlsplit(grants[name][key])
                ensure(url.scheme in ("http", "https") and url.hostname and not url.username and not url.password
                       and not url.fragment, "invalid_output_grant")
            request = urllib.request.Request(grants[name]["putUrl"], data=payload, method="PUT", headers={"Content-Type": content_type})
            with opener.open(request, timeout=90) as response:
                ensure(response.status in (200, 201, 204), "output_upload_failed")
            with opener.open(grants[name]["getUrl"], timeout=90) as response:
                ensure(response.status == 200, "output_readback_failed")
                returned = response.read(len(payload) + 1)
            ensure(len(returned) == len(payload) and hashlib.sha256(returned).hexdigest() == digest, "output_readback_mismatch")
        except PreparationError:
            raise
        except Exception:
            raise PreparationError("output_upload_or_readback_failed") from None
        objects[name] = {"sha256": digest, "sizeBytes": len(payload)}
    report.update(objects=objects, uploaded=True)
    return report


def execute_preparation(spec):
    validate_preparation(spec)
    def cancelled(signum, frame):
        # Give this run's TemporaryDirectory a chance to clean up on supervisor
        # SIGTERM. SIGKILL or machine loss cannot provide that guarantee.
        signal.signal(signal.SIGTERM, signal.SIG_IGN)
        raise PreparationError("preparation_cancelled")
    previous = signal.signal(signal.SIGTERM, cancelled)
    try:
        with tempfile.TemporaryDirectory(prefix="opa-lerobot-prepare-") as directory:
            root = Path(directory) / "dataset"
            report = prepare(spec, root)
            return upload_outputs(root, report, spec["preparation"]["output"]["grants"])
    finally:
        signal.signal(signal.SIGTERM, previous)
