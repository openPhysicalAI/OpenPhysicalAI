# Maintainer guide

## Repository layout

| Path | Responsibility |
| --- | --- |
| `apps/api/src/lib.rs` | API routing, initialization, and shared business endpoints |
| `apps/api/src/repository.rs` | SQLite and PostgreSQL persistence |
| `apps/api/src/module_files.rs`, `assistant_agent.rs` | Module configuration versions and Agent session recovery |
| `apps/web/` | Browser workbench, previews, localization, and static server |
| `schemas/` | Dataset Card and lineage data contracts |
| `tests/` | Web, worker, and runtime verification |
| `docker/` | Optional execution images and service examples |

See the [architecture](architecture.md) and [database schema](database-modular-schema.md). The platform uses nine SQL tables. Configuration revisions, Agent conversations, and external artifacts have independent storage lifecycles.

## Local development

Follow [Run from source](../README.md) to install. Run `npm run check` after changes to the API or Web UI. For installation, startup, or persistence changes, also run `npm run release:smoke`. Use `npm run test:simulation` for simulation worker tests. Test remote execution and object storage in a separate workspace with resources explicitly selected by the operator.

Run optional Python tests in their corresponding environments.

- Install `pyarrow==23.0.1` in the Reader environment. Run `python -m unittest discover -s tests -p test_lerobot_reader.py` with its interpreter.
- Install the dependencies from the [training data preparation guide](roco-training-preparation.md) and run `python -m unittest discover -s tests -p test_lerobot_prepare.py`.
- Worker tests need permission to listen on loopback. Run `python3 -m unittest discover -s tests -p test_execution_worker.py`.

Before adding a field, identify its authoritative store and the point at which its value becomes immutable. Put stable query, relationship, and status fields in the owning table. Keep operator, adapter, and format-specific fields in their module configuration or JSON fields.

## Back up and restore a workspace

1. Pause writes or take a consistent point-in-time backup. Use SQLite's backup facilities or stop the service before copying the entire workspace. Use database backup tools for PostgreSQL.
2. Include module configurations and immutable revisions, Agent sessions, pending lineage events, service configuration, and any referenced report or execution artifacts. Protect credential backups separately and recreate their bindings after restoring.
3. Restore to an isolated directory. Verify the nine tables, configuration and session files, existing data, and run details. Sample historical runs and check configuration versions and digests. Read back reports and lineage without altering them.
4. Switch to the verified workspace. If recovery is needed, restore SQL and the accompanying files from the same point in time. Keep a separate recovery backup before deploying an update.

Catalog, scene, and configuration saves can be verified without external services. Bind the relevant resources before testing object storage Readers, asset previews, or remote compute. See the [release process](release.md) for source distribution.
