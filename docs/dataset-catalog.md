# Data catalog and Reader

The Data Center registers data by version. Create an entry manually, register a known object storage URI, or import a reference from the public catalog. For an `s3://bucket/prefix` URI, register the matching backend in Settings, then use the Web UI or `POST /api/datasets/adopt-uri`.

1. Select a version and verify its source URI, backend, format, and Dataset Card.
2. Run the storage check and open the preview. File, document, media, and Reader controls depend on format support and access.
3. For the LeRobot v3 Parquet Reader, install `pyarrow==23.0.1` in a trusted Python environment. Set `OPENPHYSICALAI_READER_PYTHON` to its absolute interpreter path. Episode details can show videos, states, actions, and corresponding time series.
4. Choose **Process** to open the workflow for the selected version. Verified artifacts can be explicitly published as a separate dataset version.

Use an AWS S3, MinIO, or S3-compatible backend with its endpoint, bucket, signing region, and credential reference. Directory and Reader access use signed S3 ListObjectsV2 and object reads. Configure the source backend in Settings before previewing a dataset. If storage moves, copy the objects to the destination and register the verified S3 URI and binding before starting new runs.

Relevant endpoints include `GET /api/datasets`, `GET /api/datasets/{id}/reader`, `GET /api/datasets/{id}/reader/samples`, `POST /api/datasets/{id}/reader/sample`, and `POST /api/datasets/{id}/reader/series`. Catalog searches use registered metadata and bounded summaries. Preview fetches on demand and reports the scope of the data inspected.
