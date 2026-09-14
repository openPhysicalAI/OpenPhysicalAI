# Dataset Card

A Dataset Card describes one dataset version, including its format, robot, tasks, modalities, statistics, and resources. Its ID, name, version, source URI, storage backend, and revision come from structured `dataset_versions` columns. Format-specific attributes live in `metadata_json`. Markdown and tags are stored in `readme` and `tags_json`.

- Edit the Card, README, and tags from the dataset details. On a revision conflict, reload the Card and reconcile the edits before saving.
- Use `resources` to describe documentation, metadata, and preview entry points. The API checks storage authorization and format support when accessing a resource.
- Preserve the distinction between declared metadata and observed evidence. Reader and run checks record the source and the scope inspected.
- A dataset assistant can propose Card changes. Review them before applying them through the UI or API.

Use `GET /api/datasets/{id}/card` to retrieve a Card and `PATCH /api/datasets/{id}/card` to edit it. See the [Dataset Card JSON Schema](../schemas/dataset-card-v4.schema.json) and [database schema](database-modular-schema.md).
