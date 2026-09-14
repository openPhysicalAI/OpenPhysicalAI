"""Bounded preparation regression; no production credentials, datasets or writes."""
import copy
import hashlib
import importlib.util
import io
import json
import math
import os
import signal
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

MODULE = Path(__file__).resolve().parents[1] / "apps/api/src/lerobot_prepare.py"
SPEC = importlib.util.spec_from_file_location("lerobot_prepare", MODULE)
worker = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(worker)


def fixture_spec():
    features = {"observation.state": {"dtype": "float32", "shape": [2], "names": ["x", "y"]},
                "action": {"dtype": "float32", "shape": [2], "names": ["dx", "dy"]},
                "observation.images.front": {"dtype": "video", "shape": [48, 64, 3],
                                             "names": ["height", "width", "channels"]},
                **copy.deepcopy(worker.DEFAULT_FEATURES)}
    episodes = [{"episodeIndex": ep, "length": 8, "indexStart": 1000 + (ep - 10) * 8,
                 "indexEnd": 1000 + (ep - 9) * 8, "dataKey": "data/source.parquet", "tasks": ["native fixture task"],
                 "indexKey": "meta/episodes/source.parquet", "indexEtag": "fixture",
                 "streams": [{"name": "observation.images.front", "key": "videos/source.mp4",
                              "startSeconds": (ep - 10) * 8 / 8, "endSeconds": (ep - 9) * 8 / 8}]}
                for ep in range(10, 14)]
    return {"runId": "run-fixture", "bundleDigest": "b" * 64, "preparationFingerprint": "c" * 64,
            "preparation": {"schema": worker.SCHEMA,
                            "source": {"datasetId": "fixture", "version": "v1", "sourceUri": "s3://fixture/data/",
                                       "metadataDigest": "a" * 64,
                                       "info": {"codebase_version": "v3.0", "fps": 8, "features": features, "robot_type": "unknown-native",
                                                "data_path": "data/source.parquet", "video_path": "videos/source.mp4"},
                                       "episodes": episodes,
                                       "objects": {"data/source.parquet": {"etag": '"fixture"', "sizeBytes": 100},
                                                   "meta/info.json": {"etag": "fixture", "sizeBytes": 100},
                                                   "meta/episodes/source.parquet": {"etag": "fixture", "sizeBytes": 100},
                                                   "videos/source.mp4": {"etag": '"fixture"', "sizeBytes": 100}}},
                            "recipe": {"episodeIndices": [10, 11, 12, 13], "excludeEpisodes": [], "seed": 42,
                                       "splitBy": "episode", "profile": worker.PROFILE,
                                       "videoKeys": ["observation.images.front"]}}}


def fixture_rows():
    return [{"episode_index": ep, "frame_index": frame, "index": 1000 + (ep - 10) * 8 + frame,
             "timestamp": frame / 8, "task_index": 9,
             "observation.state": [float(ep), float(frame)], "action": [float(ep * 2), float(-frame)]}
            for ep in range(10, 14) for frame in range(8)]


class Response(io.BytesIO):
    def __init__(self, payload, status, headers):
        super().__init__(payload)
        self.status, self.headers = status, headers


class RangeTransportTest(unittest.TestCase):
    def test_encoded_output_budget_is_enforced_before_write(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "bounded.mp4"
            with worker.BoundedVideoOutput(path, 8) as output:
                self.assertEqual(output.write(b"12345678"), 8)
                with self.assertRaisesRegex(worker.PreparationError, "export_video_byte_budget"):
                    output.write(b"9")
                self.assertEqual(output.tell(), 8)
                output.seek(0)
                output.write(b"AB")
                output.seek(0, 2)
                self.assertEqual(output.tell(), 8)
                with self.assertRaises(worker.PreparationError): output.seek(9)
            self.assertEqual(path.read_bytes(), b"AB345678")

    def test_sigterm_cleans_only_run_scratch_and_restores_previous_handler(self):
        previous = signal.getsignal(signal.SIGTERM)
        scratch = []
        def interrupted_prepare(spec, root):
            root.mkdir(parents=True)
            (root / "partial-video.mp4").write_bytes(b"partial")
            scratch.append(root.parent)
            os.kill(os.getpid(), signal.SIGTERM)
            self.fail("SIGTERM must interrupt this task")
        with mock.patch.object(worker, "prepare", interrupted_prepare):
            with self.assertRaisesRegex(worker.PreparationError, "preparation_cancelled"):
                worker.execute_preparation(fixture_spec())
        self.assertEqual(signal.getsignal(signal.SIGTERM), previous)
        self.assertEqual(len(scratch), 1)
        self.assertFalse(scratch[0].exists())

    def test_ranges_identity_cache_and_budget(self):
        payload = b"0123456789" * 200000
        requests = []
        class Opener:
            def open(self, request, timeout):
                requests.append(request)
                start, end = [int(n) for n in request.get_header("Range").removeprefix("bytes=").split("-")]
                return Response(payload[start:end + 1], 206, {"Content-Range": f"bytes {start}-{end}/{len(payload)}", "ETag": '"frozen"'})
        reader = worker.RangeObject({"readUrl": "https://object.example/data?secret=hidden", "etag": '"frozen"', "sizeBytes": len(payload)}, worker.Budget(), Opener())
        self.assertEqual(reader.read(12), payload[:12])
        reader.seek(0)
        self.assertEqual(reader.read(12), payload[:12])
        self.assertEqual(len(requests), 1)
        self.assertEqual(requests[0].get_header("If-match"), '"frozen"')
        reader.seek(-20, 2)
        self.assertEqual(reader.read(), payload[-20:])
        self.assertEqual(len(requests), 2)
        self.assertEqual(reader.read_bytes, len(payload))
        self.assertNotIn("hidden", json.dumps(reader.ranges))
        with self.assertRaisesRegex(worker.PreparationError, "source_download_budget"):
            worker.Budget(limit=1).spend(2)

    def test_ignored_range_changed_etag_and_redirect_are_fail_closed(self):
        for status, headers in [(200, {}), (206, {"Content-Range": "bytes 0-3/4", "ETag": "changed"}), (302, {})]:
            class Opener:
                def open(self, request, timeout): return Response(b"data", status, headers)
            reader = worker.RangeObject({"readUrl": "https://object.example/data?secret=hidden", "etag": "frozen", "sizeBytes": 4}, worker.Budget(), Opener())
            with self.assertRaises(worker.PreparationError) as caught:
                reader.read(4)
            self.assertNotIn("hidden", str(caught.exception))

    def test_url_path_and_output_guards(self):
        for value in ("../secret", "/secret", "a//b", "a\\b", "s3://x"):
            with self.assertRaises(worker.PreparationError): worker.relative_path(value)
        for value in ("file:///secret", "https://user:pass@object.example/data", "https://example/data#fragment"):
            with self.assertRaises(worker.PreparationError):
                worker.RangeObject({"readUrl": value, "etag": "frozen", "sizeBytes": 4}, worker.Budget())


class QualityAndSplitTest(unittest.TestCase):
    def test_validation_continues_to_last_frame_and_bounds_only_issue_details(self):
        spec = fixture_spec()
        _, features = worker.validate_preparation(spec)
        episode = spec["preparation"]["source"]["episodes"][0]
        rows = fixture_rows()[:8]
        rows[0]["action"] = [float("nan"), 0.]
        rows[-1]["observation.state"] = [float("nan"), 0.]
        issues = worker.check_episode(rows, episode, features, 8)
        self.assertEqual({issue["frameIndex"] for issue in issues}, {0, 7})
        visited = []
        class ObservedRow(dict):
            def get(self, key, default=None):
                visited.append((self["frame_index"], key))
                return super().get(key, default)
        invalid = []
        for at in range(40):
            row = copy.deepcopy(fixture_rows()[0])
            row.update(frame_index=at, index=1000 + at, timestamp=at / 8, action=[float("nan"), 0.])
            invalid.append(ObservedRow(row))
        issues = worker.check_episode(invalid, dict(episode, length=40), features, 8)
        self.assertEqual(len(issues), 20)
        self.assertIn((39, "action"), visited)
        self.assertIn((39, "task_index"), visited)

    def test_index_decoded_budget_is_checked_before_arrow_materialization(self):
        def metadata(size, path="tasks.list.element", external=None):
            column = SimpleNamespace(total_uncompressed_size=size, path_in_schema=path, file_path=external)
            group = SimpleNamespace(num_columns=1, column=lambda _: column)
            return SimpleNamespace(num_row_groups=1, row_group=lambda _: group)
        self.assertEqual(worker.bounded_index_columns(metadata(4096), ["tasks"]), 4096)
        self.assertEqual(worker.bounded_index_columns(metadata(128 * 1024 * 1024, "unused"), ["tasks"]), 0)
        with self.assertRaisesRegex(worker.PreparationError, "source_index_decoded_column_budget"):
            worker.bounded_index_columns(metadata(64 * 1024 * 1024 + 1), ["tasks"])
        with self.assertRaisesRegex(worker.PreparationError, "source_index_column_size_invalid"):
            worker.bounded_index_columns(metadata(-1), ["tasks"])
        with self.assertRaisesRegex(worker.PreparationError, "external_parquet_columns_unsupported"):
            worker.bounded_index_columns(metadata(4096, external="../private"), ["tasks"])

    def test_frozen_timestamp_allows_only_single_serialization_ulp(self):
        # Real ROCO index boundary versus its Rust JSON-frozen representation.
        actual, frozen = 403.09999999999997, 403.1
        self.assertEqual(abs(actual - frozen), math.ulp(frozen))
        self.assertTrue(worker.same_frozen_timestamp(actual, frozen))
        self.assertTrue(worker.same_frozen_timestamp(frozen, actual))
        self.assertTrue(worker.same_frozen_timestamp(0.0, 0.0))
        self.assertFalse(worker.same_frozen_timestamp(actual, math.nextafter(frozen, math.inf)))
        self.assertFalse(worker.same_frozen_timestamp(frozen, frozen + 1e-8))
        self.assertFalse(worker.same_frozen_timestamp(1e10, math.nextafter(1e10, math.inf)))
        for invalid in (float("nan"), float("inf"), None, True):
            self.assertFalse(worker.same_frozen_timestamp(invalid, frozen))

    def test_frozen_recipe_and_bounds(self):
        spec = fixture_spec()
        preparation, features = worker.validate_preparation(spec)
        self.assertIn("action", features)
        for change in (lambda s: s["preparation"]["recipe"].update(episodeIndices=[10, 11]),
                       lambda s: s["preparation"]["recipe"].update(excludeEpisodes=[10, 11]),
                       lambda s: s["preparation"]["recipe"].update(videoKeys=["../../private"]),
                       lambda s: s["preparation"]["source"]["episodes"][0].update(indexEnd=10),
                       lambda s: s["preparation"]["source"]["info"]["features"]["action"].update(shape=[16, 2])):
            invalid = copy.deepcopy(spec)
            change(invalid)
            with self.assertRaises(worker.PreparationError): worker.validate_preparation(invalid)

    def test_all_frames_numeric_timestamp_and_identity_are_checked(self):
        spec = fixture_spec()
        _, features = worker.validate_preparation(spec)
        episode = spec["preparation"]["source"]["episodes"][0]
        rows = fixture_rows()[:8]
        self.assertEqual(worker.check_episode(rows, episode, features, 8), [])
        for key, value in (("action", [float("nan"), 0]), ("observation.state", [0]),
                           ("timestamp", .12345), ("frame_index", 99), ("index", 99)):
            invalid = copy.deepcopy(rows)
            invalid[4][key] = value
            self.assertTrue(worker.check_episode(invalid, episode, features, 8), key)
        self.assertEqual(worker.check_episode(rows[:-1], episode, features, 8)[0]["code"], "frame_count_mismatch")

    def test_split_is_reproducible_disjoint_complete_and_episode_level(self):
        split = worker.episode_split([10, 11, 12, 13], 42)
        self.assertEqual(split, worker.episode_split([13, 12, 11, 10], 42))
        self.assertEqual(len(split["train"]), 2)
        self.assertEqual(sorted(sum(split.values(), [])), [10, 11, 12, 13])
        self.assertFalse(set(split["train"]) & set(split["validation"]))
        with self.assertRaises(worker.PreparationError): worker.episode_split([10, 11], 42)


HAS_RUNTIME = all(importlib.util.find_spec(name) is not None for name in ("numpy", "pyarrow", "pandas", "av"))


@unittest.skipUnless(HAS_RUNTIME, "Run export tests in the pinned training runtime (numpy, pyarrow, pandas, av)")
class RealExportTest(unittest.TestCase):
    def test_actual_encoder_cannot_exceed_small_disk_budget(self):
        with tempfile.TemporaryDirectory() as temporary:
            directory = Path(temporary)
            source = self.create_sources(directory)["videos/source.mp4"]
            class LocalReader(io.BytesIO):
                def __init__(self, payload):
                    super().__init__(payload)
                    self.budget = worker.Budget()
            ep = fixture_spec()["preparation"]["source"]["episodes"][0]
            destination = directory / "limited.mp4"
            with self.assertRaises(Exception):
                worker.transcode_episode(LocalReader(source.read_bytes()), ep["streams"][0], ep, 8,
                                         destination, False, byte_limit=128)
            self.assertLessEqual(destination.stat().st_size, 128)

    def create_sources(self, directory, corrupt=False):
        import av
        import numpy as np
        import pyarrow as pa
        import pyarrow.parquet as pq
        from fractions import Fraction
        rows = fixture_rows()
        if corrupt: rows[10]["action"] = [float("nan"), 0.]
        data = directory / "source.parquet"
        pq.write_table(pa.Table.from_pylist(rows), data, row_group_size=8)
        video = directory / "source.mp4"
        with av.open(str(video), "w") as container:
            encoder = container.add_stream("libx264", rate=8)
            encoder.width, encoder.height, encoder.pix_fmt = 64, 48, "yuv420p"
            encoder.options = {"crf": "18", "threads": "1"}
            for at in range(32):
                image = np.full((48, 64, 3), 20 + at * 5, dtype=np.uint8)
                frame = av.VideoFrame.from_ndarray(image, format="rgb24")
                frame.pts, frame.time_base = at, Fraction(1, 8)
                for packet in encoder.encode(frame): container.mux(packet)
            for packet in encoder.encode(): container.mux(packet)
        return {"data/source.parquet": data, "videos/source.mp4": video}

    @staticmethod
    def fake_loader(root, split, features, metadata):
        return {"package": "test_double", "passed": True, "batchValidated": True,
                "episodeLengths": [episode["length"] for episode in metadata]}

    def export_fixture(self, directory, corrupt=False, exclude=None, official=False, cameras=1):
        sources = self.create_sources(directory, corrupt)
        spec = fixture_spec()
        if cameras == 2:
            features = spec["preparation"]["source"]["info"]["features"]
            features["observation.images.wrist"] = copy.deepcopy(features["observation.images.front"])
            spec["preparation"]["recipe"]["videoKeys"].append("observation.images.wrist")
            for episode in spec["preparation"]["source"]["episodes"]:
                episode["streams"].append(dict(episode["streams"][0], name="observation.images.wrist"))
        import pyarrow as pa
        import pyarrow.parquet as pq
        info_path = directory / "info.json"
        payload = json.dumps(spec["preparation"]["source"]["info"]).encode()
        info_path.write_bytes(payload)
        spec["preparation"]["source"]["metadataDigest"] = hashlib.sha256(payload).hexdigest()
        sources["meta/info.json"] = info_path
        index_path = directory / "index.parquet"
        index_rows = []
        for ep in spec["preparation"]["source"]["episodes"]:
            row = {"episode_index": ep["episodeIndex"], "length": ep["length"], "tasks": ep["tasks"],
             "dataset_from_index": ep["indexStart"], "dataset_to_index": ep["indexEnd"],
             "data/chunk_index": 0, "data/file_index": 0}
            for stream in ep["streams"]:
                key = stream["name"]
                row.update({f"videos/{key}/chunk_index": 0, f"videos/{key}/file_index": 0,
                            f"videos/{key}/from_timestamp": stream["startSeconds"], f"videos/{key}/to_timestamp": stream["endSeconds"]})
            index_rows.append(row)
        pq.write_table(pa.Table.from_pylist(index_rows), index_path)
        sources["meta/episodes/source.parquet"] = index_path
        spec["preparation"]["recipe"]["excludeEpisodes"] = exclude or []
        for key, path in sources.items(): spec["preparation"]["source"]["objects"][key]["sizeBytes"] = path.stat().st_size
        class LocalReader(io.BytesIO):
            def __init__(self, payload):
                super().__init__(payload)
                self.budget = worker.Budget()
        root = directory / "output"
        report = worker.prepare(spec, root, lambda key: LocalReader(sources[key].read_bytes()),
                                worker.verify_loader if official else self.fake_loader)
        return root, report, sources

    def test_real_video_export_train_only_stats_metadata_and_hashes(self):
        import pyarrow.parquet as pq
        with tempfile.TemporaryDirectory() as temporary:
            root, report, sources = self.export_fixture(Path(temporary))
            self.assertEqual(report["manifest"]["episodeCount"], 4)
            self.assertEqual(report["manifest"]["frameCount"], 32)
            episodes = pq.read_table(root / "meta/episodes/chunk-000/file-000.parquet").to_pylist()
            self.assertEqual([row["episode_index"] for row in episodes], [0, 1, 2, 3])
            self.assertEqual([row["dataset_from_index"] for row in episodes], [0, 8, 16, 24])
            self.assertTrue(all(row["videos/observation.images.front/from_timestamp"] == 0 for row in episodes))
            stats = json.loads((root / "meta/stats.json").read_text())
            source_train = report["split"]["train"]
            self.assertAlmostEqual(stats["observation.state"]["mean"][0], sum(source_train) / len(source_train))
            self.assertEqual(stats["action"]["count"], [16])
            self.assertEqual(stats["observation.images.front"]["count"], [16])
            self.assertEqual(len(report["quality"]["videos"]), 4)
            for item in report["manifest"]["files"]:
                payload = (root / item["path"]).read_bytes()
                self.assertEqual(hashlib.sha256(payload).hexdigest(), item["sha256"])
            self.assertNotEqual((root / "videos/observation.images.front/chunk-000/file-000.mp4").read_bytes(), sources["videos/source.mp4"].read_bytes())
            self.assertFalse(report["manifest"]["genericPolicyReady"])

    def test_invalid_episode_is_quarantined_and_indices_are_compacted(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, report, _ = self.export_fixture(Path(temporary), corrupt=True)
            self.assertEqual(report["manifest"]["retainedEpisodeIndices"], [10, 12, 13])
            self.assertEqual(report["manifest"]["excludedEpisodeIndices"], [11])
            self.assertEqual(report["quality"]["episodes"][1]["decision"], "quarantined")
            self.assertFalse((root / "videos/observation.images.front/chunk-000/file-003.mp4").exists())

    def test_explicit_exclusion_is_reported_not_silently_dropped(self):
        with tempfile.TemporaryDirectory() as temporary:
            _, report, _ = self.export_fixture(Path(temporary), exclude=[12])
            self.assertEqual(report["manifest"]["excludedEpisodeIndices"], [12])
            self.assertEqual(report["quality"]["episodes"][2]["decision"], "excluded_by_user")

    def test_multiple_cameras_are_exported_without_silent_feature_loss(self):
        with tempfile.TemporaryDirectory() as temporary:
            root, report, _ = self.export_fixture(Path(temporary), cameras=2)
            info = json.loads((root / "meta/info.json").read_text())
            self.assertIn("observation.images.wrist", info["features"])
            self.assertEqual(info["total_videos"], 8)
            self.assertEqual(len(report["quality"]["videos"]), 8)

    def test_source_metadata_digest_and_index_reference_mismatch_block_output(self):
        import pyarrow as pa
        import pyarrow.parquet as pq
        spec = fixture_spec()["preparation"]["source"]
        payload = json.dumps(spec["info"]).encode()
        spec["objects"]["meta/info.json"]["sizeBytes"] = len(payload)
        with self.assertRaisesRegex(worker.PreparationError, "source_info_digest_changed"):
            worker.verify_source_metadata(spec, lambda key: io.BytesIO(payload))
        spec["metadataDigest"] = hashlib.sha256(payload).hexdigest()
        # An index object cannot silently be replaced just by keeping its path.
        spec["episodes"][0]["indexEtag"] = "changed"
        with self.assertRaisesRegex(worker.PreparationError, "source_episode_index_identity_missing"):
            worker.verify_source_metadata(spec, lambda key: io.BytesIO(payload))

    @unittest.skipUnless(importlib.util.find_spec("lerobot") is not None, "Official LeRobot runtime required")
    def test_official_loader_batches_videos_windows_and_all_split_boundaries(self):
        with tempfile.TemporaryDirectory() as temporary:
            _, report, _ = self.export_fixture(Path(temporary), official=True)
            self.assertEqual(report["loader"]["package"], "lerobot")
            self.assertEqual(report["loader"]["version"], "0.4.4")
            self.assertEqual(len(report["loader"]["boundarySamples"]), 12)
            self.assertEqual(report["loader"]["temporalWindowShape"], [2, 2, 2])


if __name__ == "__main__":
    unittest.main()
