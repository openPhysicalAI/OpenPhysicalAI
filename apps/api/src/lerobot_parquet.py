"""Trusted bounded LeRobot decoder. Range transport never receives paths or URLs."""
import io
import json
import math
import resource
import sys

MAX_OBJECT = 8 * 1024 * 1024
MAX_OUTPUT = 512 * 1024
MAX_FOOTER = 4 * 1024 * 1024
MAX_DECODED = 64 * 1024 * 1024
MAX_READ = 1024 * 1024
MAX_DOWNLOAD = 64 * 1024 * 1024
MAX_REQUESTS = 128
RANGE_MODE = False
DIAGNOSTICS = {}
SAFE_REASONS = {
    "candidate rows exceed series scan limit": "candidate_rows_limit",
    "episode exceeds matched frame limit": "matched_rows_limit",
    "selected columns exceed decoded budget": "selected_columns_limit",
    "range download budget exceeded": "download_budget",
    "range request budget exceeded": "request_budget",
    "invalid or non-contiguous frame identifiers": "frame_identifiers_invalid",
    "non-monotonic timestamps": "timestamps_invalid",
    "invalid global index": "global_index_invalid",
    "non-contiguous global index interval": "global_index_invalid",
    "inconsistent series vector dimensions": "vector_shape_invalid",
    "series exceeds 64 selected dimensions": "dimensions_limit",
    "series identifiers must be numeric": "identifier_type_invalid",
    "required LeRobot episode columns are missing": "required_columns_missing",
    "episode_index, frame_index and timestamp required for series isolation": "required_columns_missing",
    "invalid or oversized footer": "footer_limit",
    "metadata layout exceeds limits": "metadata_layout_limit",
    "external Parquet column references are unsupported": "external_columns_unsupported",
    "response exceeds output budget": "output_limit",
}


def integer(value, low, high):
    return type(value) is int and low <= value <= high


def emit(value):
    sys.stdout.buffer.write(json.dumps(value, ensure_ascii=True, allow_nan=False,
                                     separators=(",", ":")).encode() + b"\n")
    sys.stdout.buffer.flush()


class RangeReader(io.RawIOBase):
    """Seekable file backed only by the parent's verified byte ranges."""
    def __init__(self, size):
        if not integer(size, 12, 64 * 1024 ** 3):
            raise ValueError("invalid object size")
        self.size, self.position, self.downloaded, self.requests = size, 0, 0, 0

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.position

    def seek(self, offset, whence=0):
        if type(offset) is not int or whence not in (0, 1, 2):
            raise ValueError("invalid seek")
        position = offset + (self.position if whence == 1 else self.size if whence == 2 else 0)
        if not 0 <= position <= self.size:
            raise ValueError("seek outside object")
        self.position = position
        return position

    def read(self, size=-1):
        size = self.size - self.position if size is None or size < 0 else size
        size = min(size, self.size - self.position)
        if size > MAX_DECODED or self.downloaded + size > MAX_DOWNLOAD:
            raise ValueError("range download budget exceeded")
        result = bytearray()
        while len(result) < size:
            length = min(MAX_READ, size - len(result))
            self.requests += 1
            if self.requests > MAX_REQUESTS:
                raise ValueError("range request budget exceeded")
            emit({"type": "read", "offset": self.position, "length": length})
            header = sys.stdin.buffer.readline(257)
            if len(header) > 256 or json.loads(header) != {"length": length}:
                raise ValueError("invalid range broker response")
            chunk = sys.stdin.buffer.read(length)
            if len(chunk) != length:
                raise ValueError("incomplete range")
            result.extend(chunk)
            self.position += length
            self.downloaded += length
        return bytes(result)

    def readinto(self, buffer):
        data = self.read(len(buffer))
        buffer[:len(data)] = data
        return len(data)


def selected_bytes(metadata, groups, columns):
    total = 0
    for group_index in groups:
        group = metadata.row_group(group_index)
        for index in range(group.num_columns):
            column = group.column(index)
            if any(column.path_in_schema == name or column.path_in_schema.startswith(name + ".") for name in columns):
                if column.total_uncompressed_size < 0:
                    raise ValueError("invalid column metadata")
                total += column.total_uncompressed_size
    DIAGNOSTICS["selectedDecodedBytes"] = total
    if total > MAX_DECODED:
        raise ValueError("selected columns exceed decoded budget")
    return total


def excluded(group, name, low, high):
    """Only typed numeric min/max can skip a row group; absent stats scan."""
    for index in range(group.num_columns):
        column = group.column(index)
        if column.path_in_schema != name:
            continue
        stats = column.statistics
        if stats is not None and stats.has_min_max:
            minimum, maximum = stats.min, stats.max
            if type(minimum) is int and type(maximum) is int and minimum <= maximum:
                return maximum < low or minimum >= high
    return False


def decode(parquet, request):
    metadata = parquet.metadata
    start, count = request.get("row", 0), request.get("count", 20)
    if not integer(start, 0, metadata.num_rows) or not integer(count, 1, 50):
        raise ValueError("invalid metadata row window")
    columns = request["columns"]
    groups, offset = [], 0
    for i in range(metadata.num_row_groups):
        size = metadata.row_group(i).num_rows
        if offset < start + count and offset + size > start:
            groups.append((i, offset))
        offset += size
    decoded_bytes = selected_bytes(metadata, [i for i, _ in groups], columns)
    result = []
    for group, offset in groups:
        for batch in parquet.iter_batches(batch_size=50, row_groups=[group], columns=columns, use_threads=False):
            end = offset + batch.num_rows
            if end > start and len(result) < count:
                at = max(0, start - offset)
                result.extend(batch.slice(at, min(count - len(result), batch.num_rows - at)).to_pylist())
            offset = end
            if len(result) >= count:
                break
    return {"rows": result, "totalRows": metadata.num_rows, "rowGroups": metadata.num_row_groups,
            "selectedRowGroups": len(groups), "decodedBytesUpperBound": decoded_bytes}


def numeric_type(pa, dtype):
    if pa.types.is_integer(dtype) or pa.types.is_floating(dtype):
        return True
    if pa.types.is_list(dtype) or pa.types.is_large_list(dtype) or pa.types.is_fixed_size_list(dtype):
        return pa.types.is_integer(dtype.value_type) or pa.types.is_floating(dtype.value_type)
    return False


def series(parquet, request, pa):
    import pyarrow.compute as pc
    metadata, features = parquet.metadata, request["columns"]
    episode, limit = request.get("episodeIndex"), request.get("maxPoints", 256)
    if not integer(episode, 0, 2 ** 53 - 1) or not integer(limit, 2, 512) or not 1 <= len(features) <= 2:
        raise ValueError("invalid series request")
    names = set(parquet.schema_arrow.names)
    if not {"episode_index", "frame_index", "timestamp"}.issubset(names):
        raise ValueError("episode_index, frame_index and timestamp required for series isolation")
    low, high = request.get("indexStart"), request.get("indexEnd")
    interval = low is not None or high is not None
    if interval and (not integer(low, 0, 2 ** 53 - 1) or not integer(high, low + 1, 2 ** 53 - 1) or "index" not in names):
        raise ValueError("invalid global index interval")
    for name in features:
        if not numeric_type(pa, parquet.schema_arrow.field(name).type):
            raise ValueError("series feature must be numeric scalar or vector")
    identifiers = [name for name in ("episode_index", "frame_index", "timestamp", "index") if name in names]
    for name in identifiers:
        dtype = parquet.schema_arrow.field(name).type
        if not (pa.types.is_integer(dtype) or (name == "timestamp" and pa.types.is_floating(dtype))):
            raise ValueError("series identifiers must be numeric")
    columns = list(dict.fromkeys(identifiers + features))
    groups = [i for i in range(metadata.num_row_groups)
              if not excluded(metadata.row_group(i), "episode_index", episode, episode + 1)
              and not (interval and excluded(metadata.row_group(i), "index", low, high))]
    candidate_rows = sum(metadata.row_group(i).num_rows for i in groups)
    DIAGNOSTICS["candidateRows"] = candidate_rows
    decoded_bytes = selected_bytes(metadata, groups, columns)
    if candidate_rows > 2000000:
        raise ValueError("candidate rows exceed series scan limit")
    def selected_batch(batch):
        # Filter in Arrow before converting to Python. Large row groups do not turn
        # unrelated frame vectors into Python objects or expand the episode budget.
        mask = pc.equal(batch.column(batch.schema.get_field_index("episode_index")), episode)
        if interval:
            indexes = batch.column(batch.schema.get_field_index("index"))
            mask = pc.and_(mask, pc.and_(pc.greater_equal(indexes, low), pc.less(indexes, high)))
        return batch.filter(mask)
    # First pass reads only narrow identifier columns: validate every frame and count
    # matches, then choose exact uniform sample positions without retaining all vectors.
    scanned, matched, previous_time, previous_index = 0, 0, None, None
    # Clock evidence is computed over every matching frame before sampling. It
    # enables metadata-based playback without inventing or shifting timestamps.
    fps = request.get("fps")
    has_fps = type(fps) in (int, float) and math.isfinite(fps) and 0 < fps <= 10000
    first_time, max_frame_time_error = None, 0.0
    for batch in parquet.iter_batches(batch_size=1024, row_groups=groups, columns=identifiers, use_threads=False):
        scanned += batch.num_rows
        for row in selected_batch(batch).to_pylist():
            timestamp, frame = row["timestamp"], row["frame_index"]
            if type(frame) is not int or frame != matched or type(timestamp) not in (int, float) or not math.isfinite(timestamp) or timestamp < 0:
                raise ValueError("invalid or non-contiguous frame identifiers")
            if previous_time is not None and timestamp <= previous_time:
                raise ValueError("non-monotonic timestamps")
            if first_time is None:
                first_time = timestamp
            if has_fps:
                max_frame_time_error = max(max_frame_time_error, abs(timestamp - frame / fps))
            if "index" in row:
                index = row["index"]
                if type(index) is not int or index < 0 or (previous_index is not None and index <= previous_index):
                    raise ValueError("invalid global index")
                if interval and index != low + matched:
                    raise ValueError("non-contiguous global index interval")
                previous_index = index
            previous_time = timestamp
            matched += 1
            if matched > 200000:
                raise ValueError("episode exceeds matched frame limit")
    point_count = min(limit, matched)
    positions = {round(i * (matched - 1) / (point_count - 1)) for i in range(point_count)} if point_count > 1 else {0}
    result, offset, null_values, feature_lengths = [], 0, 0, {}
    for batch in parquet.iter_batches(batch_size=1024, row_groups=groups, columns=columns, use_threads=False):
        for row in selected_batch(batch).to_pylist():
            dimensions = 0
            for name in features:
                value = row[name]
                values = value if isinstance(value, list) else [value]
                if name in feature_lengths and len(values) != feature_lengths[name]:
                    raise ValueError("inconsistent series vector dimensions")
                feature_lengths[name] = len(values)
                dimensions += len(values)
                if dimensions > 64:
                    raise ValueError("series exceeds 64 selected dimensions")
                clean = []
                for number in values:
                    if number is not None and type(number) not in (float, int):
                        raise ValueError("non-numeric series value")
                    if number is None or not math.isfinite(number):
                        number = None
                        null_values += 1
                    clean.append(number)
                row[name] = clean if isinstance(value, list) else clean[0]
            for name in identifiers:
                if isinstance(row[name], float) and not math.isfinite(row[name]):
                    row[name] = None
            if offset in positions:
                result.append(row)
            offset += 1
    if offset != matched:
        raise ValueError("inconsistent series scan")
    return {"rows": result, "totalRows": metadata.num_rows, "rowGroups": metadata.num_row_groups,
            "selectedRowGroups": len(groups), "scannedRows": scanned, "matchedRows": matched,
            "sampled": len(result) < matched, "sampling": "uniform" if len(result) < matched else "full",
            "nullValues": null_values, "decodedBytesUpperBound": decoded_bytes,
            "clock": {"validatedFrames": matched, "firstTimestamp": first_time,
                      "lastTimestamp": previous_time, "fps": fps,
                      "maxFrameTimeErrorSeconds": max_frame_time_error} if has_fps else None}


def main():
    global RANGE_MODE
    resource.setrlimit(resource.RLIMIT_CPU, (12, 12))
    resource.setrlimit(resource.RLIMIT_NOFILE, (64, 64))
    resource.setrlimit(resource.RLIMIT_FSIZE, (0, 0))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    if sys.platform == "linux":
        resource.setrlimit(resource.RLIMIT_AS, (1024 * 1024 * 1024, 1024 * 1024 * 1024))
    # macOS rejects RLIMIT_DATA; the Rust launcher monitors RSS instead.
    header = sys.stdin.buffer.readline(16385)
    if len(header) > 16384:
        raise ValueError("request header exceeds limit")
    request = json.loads(header)
    RANGE_MODE = request.get("transport") == "range"
    import pyarrow as pa
    import pyarrow.parquet as pq

    if pa.__version__ != "23.0.1":
        return {"available": False, "error": "runtime_version_mismatch"}

    if request.get("operation") == "probe":
        return {"available": True, "pyarrowVersion": pa.__version__}
    if request.get("operation") not in ("decode", "series"):
        raise ValueError("unsupported operation")
    columns = request.get("columns")
    if not isinstance(columns, list) or not 1 <= len(columns) <= 140 or any(not isinstance(c, str) or not 1 <= len(c) <= 512 for c in columns):
        raise ValueError("invalid metadata column selection")
    if RANGE_MODE:
        source = RangeReader(request.get("objectSize"))
        source.seek(source.size - 8)
        footer = source.read(8)
        if footer[-4:] != b"PAR1" or not 0 < int.from_bytes(footer[:4], "little") <= min(MAX_FOOTER, source.size - 12):
            raise ValueError("invalid or oversized footer")
        source.seek(0)
        if source.read(4) != b"PAR1":
            raise ValueError("invalid Parquet header")
        source.seek(0)
    else:
        payload = sys.stdin.buffer.read(MAX_OBJECT + 1)
        if not 8 <= len(payload) <= MAX_OBJECT or payload[:4] != b"PAR1" or payload[-4:] != b"PAR1":
            raise ValueError("invalid or oversized Parquet object")
        source = pa.BufferReader(payload)
    parquet = pq.ParquetFile(source, pre_buffer=False, buffer_size=0,
                             thrift_string_size_limit=MAX_FOOTER, thrift_container_size_limit=100000,
                             arrow_extensions_enabled=False)
    metadata = parquet.metadata
    if metadata.num_rows > 10000000 or metadata.num_row_groups > 512 or metadata.num_columns > 2048:
        raise ValueError("metadata layout exceeds limits")
    for group_index in range(metadata.num_row_groups):
        group = metadata.row_group(group_index)
        for column_index in range(group.num_columns):
            if group.column(column_index).file_path:
                raise ValueError("external Parquet column references are unsupported")
    if not set(columns).issubset(set(parquet.schema_arrow.names)):
        raise ValueError("required LeRobot episode columns are missing")
    response = decode(parquet, request) if request["operation"] == "decode" else series(parquet, request, pa)
    response["pyarrowVersion"] = pa.__version__
    if RANGE_MODE:
        response["rangeRequests"], response["downloadedBytes"] = source.requests, source.downloaded
    return response


if __name__ == "__main__":
    try:
        response = main()
        encoded = json.dumps(response, ensure_ascii=True, allow_nan=False, separators=(",", ":")).encode()
        if len(encoded) > MAX_OUTPUT - 64:
            raise ValueError("response exceeds output budget")
    except ModuleNotFoundError:
        response = {"error": "parquet_runtime_missing", "available": False}
    except Exception as error:
        # Never return filesystem paths, signed URLs or a traceback to the browser.
        response = {"error": "invalid_or_over_budget_metadata", "available": False,
                    "reason": SAFE_REASONS.get(str(error), "invalid_metadata"), "diagnostics": DIAGNOSTICS}
    emit({"type": "result", "value": response} if RANGE_MODE else response)
