"""Run with Python and pyarrow==23.0.1 against generated fixtures."""
import json
from pathlib import Path
import subprocess
import sys
import selectors
import time
import unittest

import pyarrow as pa
import pyarrow.parquet as pq

HELPER = (Path(__file__).resolve().parents[1] / "apps/api/src/lerobot_parquet.py").read_text()


def invoke(header, payload=b""):
    result = subprocess.run([sys.executable, "-I", "-c", HELPER],
                            input=json.dumps(header).encode() + b"\n" + payload,
                            stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            env={"OMP_NUM_THREADS": "1", "OPENBLAS_NUM_THREADS": "1"}, timeout=20)
    assert result.returncode == 0, result.stderr.decode()
    return json.loads(result.stdout)


def invoke_range(header, payload):
    """Model the Rust byte broker without networking or sparse temporary files."""
    request = dict(header, transport="range", objectSize=len(payload))
    ranges = []
    with subprocess.Popen([sys.executable, "-I", "-c", HELPER], stdin=subprocess.PIPE,
                          stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                          env={"OMP_NUM_THREADS": "1", "OPENBLAS_NUM_THREADS": "1"}) as child:
        child.stdin.write(json.dumps(request).encode() + b"\n")
        child.stdin.flush()
        selector = selectors.DefaultSelector()
        selector.register(child.stdout, selectors.EVENT_READ)
        deadline = time.monotonic() + 20
        while True:
            if not selector.select(max(0, deadline - time.monotonic())):
                child.kill()
                raise AssertionError("range helper timed out")
            line = child.stdout.readline(524289)
            assert len(line) <= 524288 and line.endswith(b"\n"), line[:100]
            message = json.loads(line)
            if message.get("type") == "result":
                child.stdin.close()
                assert child.wait(timeout=5) == 0, child.stderr.read()
                selector.close()
                return message["value"], ranges
            assert message.get("type") == "read", message
            start, length = message["offset"], message["length"]
            assert type(start) is int and 0 <= start < len(payload)
            assert type(length) is int and 0 < length <= 1024 * 1024
            assert start + length <= len(payload)
            ranges.append((start, length))
            assert len(ranges) <= 128 and sum(n for _, n in ranges) <= 64 * 1024 * 1024
            child.stdin.write(json.dumps({"length": length}).encode() + b"\n")
            child.stdin.write(payload[start:start + length])
            child.stdin.flush()


def parquet(rows=3):
    sink = pa.BufferOutputStream()
    table = pa.table({"episode_index": list(range(rows)), "length": [125] * rows,
                      "tasks": [["pick up cup"]] * rows,
                      "videos/camera/from_timestamp": [i * 2.5 for i in range(rows)]})
    pq.write_table(table, sink, compression="snappy")
    return sink.getvalue().to_pybytes()


class LeRobotReaderTest(unittest.TestCase):
    def test_probe_requires_pinned_runtime(self):
        self.assertEqual(invoke({"operation": "probe"})["pyarrowVersion"], "23.0.1")

    def test_selected_window_only_returns_selected_columns(self):
        result = invoke({"operation": "decode", "columns": ["episode_index", "tasks", "videos/camera/from_timestamp"], "row": 1, "count": 1}, parquet())
        self.assertEqual(result["totalRows"], 3)
        self.assertEqual(len(result["rows"]), 1)
        self.assertEqual(result["rows"][0]["episode_index"], 1)
        self.assertEqual(result["rows"][0]["videos/camera/from_timestamp"], 2.5)
        self.assertNotIn("length", result["rows"][0])

    def test_malformed_and_oversized_metadata_are_rejected(self):
        header = {"operation": "decode", "columns": ["episode_index"], "row": 0, "count": 1}
        for data in [b"PAR1/private/secrets/filePAR1", b"X" * (8 * 1024 * 1024 + 1)]:
            result = invoke(header, data)
            self.assertFalse(result["available"])
            self.assertNotIn("/private", json.dumps(result))

    def test_large_remote_object_reads_only_selected_columns_and_rowgroups(self):
        sink = pa.BufferOutputStream()
        table = pa.table({"episode_index": list(range(12)), "length": [125] * 12,
                          "unused_images": [b"X" * (1024 * 1024)] * 12})
        pq.write_table(table, sink, compression=None, use_dictionary=False, row_group_size=3)
        payload = sink.getvalue().to_pybytes()
        self.assertGreater(len(payload), 8 * 1024 * 1024)
        result, ranges = invoke_range({"operation": "decode", "columns": ["episode_index", "length"], "row": 7, "count": 2}, payload)
        self.assertEqual([row["episode_index"] for row in result["rows"]], [7, 8])
        self.assertEqual(result["selectedRowGroups"], 1)
        self.assertLess(sum(length for _, length in ranges), 100000)
        self.assertLess(result["decodedBytesUpperBound"], 1000)

    def test_remote_footer_budget_and_external_column_files_rejected(self):
        payload = parquet()
        oversized = payload[:-8] + (4 * 1024 * 1024 + 1).to_bytes(4, "little") + b"PAR1"
        result, ranges = invoke_range({"operation": "decode", "columns": ["episode_index"]}, oversized)
        self.assertIn("error", result)
        self.assertEqual(sum(length for _, length in ranges), 8)
        metadata = pq.read_metadata(pa.BufferReader(payload))
        metadata.set_file_path("../private/secret.parquet")
        sink = pa.BufferOutputStream()
        metadata.write_metadata_file(sink)
        result, _ = invoke_range({"operation": "decode", "columns": ["episode_index"]}, sink.getvalue().to_pybytes())
        self.assertIn("error", result)
        self.assertNotIn("secret", json.dumps(result))

    @staticmethod
    def series_file(frame_overrides=None, time_overrides=None, state_overrides=None):
        frame = list(range(6)) * 2
        timestamp = [i / 30 for i in range(6)] * 2
        state = [[float(i), float(-i)] for i in range(12)]
        for values, overrides in [(frame, frame_overrides), (timestamp, time_overrides), (state, state_overrides)]:
            for index, value in (overrides or {}).items():
                values[index] = value
        sink = pa.BufferOutputStream()
        pq.write_table(pa.table({"episode_index": [7] * 6 + [8] * 6, "frame_index": frame,
                                 "timestamp": timestamp, "index": list(range(1000, 1012)),
                                 "observation.state": state, "action": [[i / 2] for i in range(12)],
                                 "unused_images": [b"Y" * 1024] * 12}), sink, row_group_size=6)
        return sink.getvalue().to_pybytes()

    def test_global_index_is_not_file_row_offset_and_uniform_samples_preserve_endpoints(self):
        result, _ = invoke_range({"operation": "series", "columns": ["observation.state", "action"],
                                  "episodeIndex": 7, "indexStart": 1000, "indexEnd": 1006, "maxPoints": 3}, self.series_file())
        self.assertEqual(result["matchedRows"], 6)
        self.assertEqual(result["scannedRows"], 6)
        self.assertEqual(result["selectedRowGroups"], 1)
        self.assertEqual(result["sampling"], "uniform")
        self.assertEqual(len(result["rows"]), 3)
        self.assertEqual(result["rows"][0]["index"], 1000)
        self.assertEqual(result["rows"][-1]["index"], 1005)
        self.assertEqual(result["rows"][-1]["observation.state"], [5.0, -5.0])
        self.assertNotIn("unused_images", result["rows"][0])

    def test_invalid_unsampled_identifiers_and_oversized_dimensions_rejected(self):
        request = {"operation": "series", "columns": ["observation.state"], "episodeIndex": 7, "maxPoints": 2}
        for payload in [self.series_file(frame_overrides={2: 1}), self.series_file(time_overrides={3: float("nan")}),
                        self.series_file(time_overrides={3: 0.01}), self.series_file(state_overrides={2: [1.] * 65})]:
            result, _ = invoke_range(request, payload)
            self.assertIn("error", result)

    def test_clock_evidence_validates_all_frames_without_shifting_or_fabricating_times(self):
        request = {"operation": "series", "columns": ["observation.state"], "episodeIndex": 7,
                   "maxPoints": 2, "fps": 30}
        result, _ = invoke_range(request, self.series_file())
        self.assertEqual(result["clock"]["validatedFrames"], 6)
        self.assertEqual(result["clock"]["firstTimestamp"], 0.0)
        self.assertEqual(result["clock"]["lastTimestamp"], 5 / 30)
        self.assertEqual(result["clock"]["maxFrameTimeErrorSeconds"], 0.0)
        # The clock deviation is on a frame omitted from the two-point preview.
        result, _ = invoke_range(request, self.series_file(time_overrides={3: 3 / 30 + 0.01}))
        self.assertAlmostEqual(result["clock"]["maxFrameTimeErrorSeconds"], 0.01)
        self.assertEqual([row["frame_index"] for row in result["rows"]], [0, 5])
        self.assertEqual(result["rows"][-1]["timestamp"], 5 / 30)
        result, _ = invoke_range(request, self.series_file(time_overrides={i: i / 30 + 1 for i in range(6)}))
        self.assertEqual(result["clock"]["firstTimestamp"], 1.0)
        self.assertEqual(result["rows"][0]["timestamp"], 1.0)
        for fps in [None, 0, -1, "30", True]:
            result, _ = invoke_range(dict(request, fps=fps), self.series_file())
            self.assertIsNone(result["clock"])

    def test_large_rowgroup_filters_identifiers_before_materializing_feature_vectors(self):
        rows = 250000
        sink = pa.BufferOutputStream()
        table = pa.table({"episode_index": [i // 1000 for i in range(rows)],
                          "frame_index": [i % 1000 for i in range(rows)],
                          "timestamp": [(i % 1000) / 30 for i in range(rows)],
                          "index": list(range(1000, rows + 1000)),
                          "observation.state": [[1.0, -1.0]] * rows})
        pq.write_table(table, sink, row_group_size=rows)
        result, _ = invoke_range({"operation": "series", "columns": ["observation.state"],
                                  "episodeIndex": 10, "indexStart": 11000, "indexEnd": 12000, "maxPoints": 64}, sink.getvalue().to_pybytes())
        self.assertEqual(result["scannedRows"], rows)
        self.assertEqual(result["matchedRows"], 1000)
        self.assertEqual(len(result["rows"]), 64)
        self.assertEqual(result["rows"][0]["index"], 11000)
        self.assertEqual(result["rows"][-1]["frame_index"], 999)

    def test_nonfinite_values_are_explicit_null_gaps_and_oversized_column_rejected(self):
        result, _ = invoke_range({"operation": "series", "columns": ["observation.state"], "episodeIndex": 7, "maxPoints": 6},
                                  self.series_file(state_overrides={2: [float("nan"), None]}))
        self.assertEqual(result["rows"][2]["observation.state"], [None, None])
        self.assertEqual(result["nullValues"], 2)
        sink = pa.BufferOutputStream()
        pq.write_table(pa.table({"large": [b"A" * (65 * 1024 * 1024)]}), sink, compression="snappy")
        result, _ = invoke_range({"operation": "decode", "columns": ["large"], "row": 0, "count": 1}, sink.getvalue().to_pybytes())
        self.assertIn("error", result)
    def test_unknown_columns_and_unbounded_windows_are_rejected(self):
        for columns, row, count in [(["missing"], 0, 1), (["episode_index"], -1, 1), (["episode_index"], 0, 51)]:
            result = invoke({"operation": "decode", "columns": columns, "row": row, "count": count}, parquet())
            self.assertFalse(result["available"])


if __name__ == "__main__":
    unittest.main()
