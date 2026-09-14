# Dataset tags

Set tags when creating a dataset or registering an object storage URI. To update an existing version, choose **Edit tags** in the row menu or edit its metadata. Separate entries with commas or newlines. Saving an empty list clears the tags.

The catalog shows up to three tags per row and exposes the remainder in a count. Select tags to filter the list. **Match all** is the default. **Match any** and **Untagged** are also available. Tag filters and text search combine, and filters are cleared on reload.

Tags are stored per dataset version in `dataset_versions.tags_json` and returned in the top-level `tags` field. A version accepts up to 20 tags of up to 40 Unicode characters each. The API trims whitespace, drops empty entries, and deduplicates case-insensitively while preserving the first display spelling. Commas and control characters are invalid inside a tag.

Tags can be edited on locked or published versions. Tag edits preserve existing Reader, object, and lineage evidence. Manually created versions inherit tags from the source version. Independently generated artifacts can carry their own tags. Registering a URI again preserves the current tags.

## API

`POST /api/centers/data/items` and `POST /api/datasets/adopt-uri` accept `tags`. To update tags:

```http
PATCH /api/centers/data/items/{datasetId}
Content-Type: application/json

{"tags":["egocentric","indoor"]}
```

Omit `tags` to preserve the current value, or send `[]` or an empty string to clear it. Invalid values return HTTP 400 before the write.

```http
GET /api/centers/data?tags=egocentric,indoor&tagMatch=all
GET /api/centers/data?tags=egocentric,indoor&tagMatch=any
GET /api/centers/data?untagged=true
```

URL-encode query parameters. Matching is case-insensitive and uses complete tag names. Combine `untagged=true` with an empty tag filter.
