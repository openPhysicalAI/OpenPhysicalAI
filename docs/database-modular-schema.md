# Database schema

The API uses nine application tables. Refer to the [SQLite DDL](database-schema-sqlite.sql) and [PostgreSQL DDL](database-schema-postgresql.sql) for the complete columns, indexes, and constraints.

| Table | Owning module and scope | Key fields |
| --- | --- | --- |
| `activity_log` | Workbench activity feed | `domain`, `title`, `tone`, `created_at` |
| `asset_versions` | Asset library models, environments, props, scene templates, and scene instances | `id`, `name`, `version`, `asset_type`, `lifecycle`, `native_format`, `source_uri`, `storage_backend_id`, `revision` |
| `compute_resources` | Resource Center entries for SSH, Kubernetes, and other compute | `id`, `name`, `resource_type`, `status`, `credential_ref`, `checked_at` |
| `dataset_versions` | Data Center versions, public registrations, storage bindings, deletion markers, and report references | `id`, `name`, `version`, `lifecycle`, `source_uri`, `storage_backend_id`, `readme`, `tags_json`, `revision`, `deleted_at`, `report_refs_json` |
| `platform_settings` | Execution, plugin, and assistant runtime settings | `key`, `value_json`, `updated_at` |
| `policy_versions` | Training policies and evidence of their creation | `id`, `name`, `version`, `availability`, `producer_run_id`, `definition_id`, `checkpoint_uri`, `dataset_id`, `scene_id` |
| `storage_backends` | Object storage registration and probe settings | `provider`, `endpoint`, `bucket`, `region`, `prefix`, `credential_ref`, `is_default`, `status`, `checked_at` |
| `task_runs` | Shared run lifecycle and parent/child relationships | `run_type`, `status`, `progress`, `definition_id`, `resource_id`, `parent_run_id`, `node_key`, input/output references, attempts, and timestamps |
| `workflows` | Workflow drafts, immutable definitions, and data pipelines | `kind`, `logical_id`, `origin_domain`, `version_number`, `draft_id`, `source_draft_revision`, `code_sha256`, `bundle_digest`, bindings |

SQL columns are authoritative for stable filters, status, and relationships. JSON holds resource-specific metadata such as Dataset Card attributes, scene instances, extended task parameters, and execution evidence. The API validates external references at module boundaries.

Dataset versions have stable IDs and unique active name/version pairs. `deleted_at` marks soft deletion and leaves the version available for reference checks. `legacy_deleted_ref` holds an imported deletion identity when present. `lineage_pending` tracks pending deletion events. A report reference holds a backend ID, object key, and content digest. Reading a report can fail independently of loading its dataset.

Database connection settings are configured at startup. Module definitions and Agent conversations are workspace files. Storage and compute credentials use external references. Back up SQL and the associated files together as described in the [maintainer guide](DEVELOPMENT-HANDOFF.md).
