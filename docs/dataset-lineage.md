# Dataset reports and lineage

Reports and lineage are optional integrations. Catalog, Card, and Reader operations are available independently. A request that requires an unconfigured integration returns a diagnostic. If an individual report cannot be read, dataset details remain accessible and identify the unavailable report.

## Configure report storage

Register an S3-compatible backend in Settings with appropriate read and write permissions. Supply credentials through a trusted runtime path and note the backend ID. Create `var/config/dataset-records.json` or set `OPENPHYSICALAI_RECORD_SERVICES_FILE` to an alternate configuration path. Restart the API after editing the file.

```json
{
  "reportBackendId": "replace-with-storage-backend-id",
  "reportPrefix": "dataset-records/v1/reports"
}
```

SQL stores the backend ID, object key, and SHA-256 for each report. Retain the report objects and their SQL references together in backups.

## Configure OpenLineage

Use a backend that supports OpenLineage events and the Marquez query API. Add `openLineageBase` and `namespace` to the same configuration file. Example values are `http://127.0.0.1:5007` and `openphysicalai-local`, respectively. Use `OPENPHYSICALAI_OPENLINEAGE_TOKEN` for an authentication token if needed.

`docker/lineage/compose.yml` provides a local Marquez example. `docker/lineage/reports.compose.yml` provides a report storage example. Create its referenced credential file before launching it. Configure networking, authentication, and durable storage before connecting a shared service.

Use `GET /api/datasets/{id}/lineage` for the relationship graph and `GET /api/datasets/{id}/impact` for downstream impact. Pending events remain in the workspace and can be retried. Back up pending events and the external service data. Soft deletion retains version identity for reference checks. Object retention is managed by the storage operator.
