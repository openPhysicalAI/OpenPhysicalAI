# Architecture

The browser workbench uses static ES modules and accesses a Rust/Axum API over HTTP. The launcher shares address and port settings between both services. The API handles validation, persistence, execution, and external access. The Web UI handles interaction and preview.

| Store | Responsibility |
| --- | --- |
| SQLite or PostgreSQL | Catalog, assets, policies, resources, run indexes, workflows, and registered settings |
| Workspace `.modules` directory | Current and immutable JSON revisions for simulators, runtimes, and simulation, training, and evaluation definitions |
| Workspace `.agent` directory | Built-in Agent sessions, conversations, and recovery |
| Object storage | Data, assets, checkpoints, reports, and generated artifacts |
| OpenLineage service | Dataset relationships and externally queryable execution lineage |

SQLite is the default. With PostgreSQL, configure durable workspace directories for module files, Agent sessions, and pending events. See the [database schema](database-modular-schema.md).

The API serves catalog, detail, version, and bounded Reader endpoints. Object URI registration records the authorized backend binding. Browsing and execution check the capabilities needed for the operation. Dataset registration, reports, previews, and lineage have independent availability. A readable sample establishes the evidence for that sample.

Saving a definition, creating a run, submitting execution, and publishing artifacts are separate transitions. Supported executors produce status and artifacts that can be read back. Historical runs retain the versions and digests pinned at launch. Later resource and definition edits apply to new runs.
