# OpenPhysicalAI

OpenPhysicalAI is a local workbench for embodied AI research and development. It links datasets, assets, scenes, compute resources, task definitions, and runs so you can inspect inputs and trace experimental results.

- **Data Center** registers dataset versions in local catalogs or object storage. Dataset Cards describe their contents, and format-specific readers expose verified files, samples, and time series.
- **Assets and Scenes** manages versions of robots, environments, props, and scenes. Supported formats and storage locations can be previewed in the browser.
- **Experiment Workbench** saves simulation, training, evaluation, and workflow configurations. Each run records the input and configuration versions it used. Available execution options depend on the configured resources and executors.
- **Resources and Settings** manages object storage, SSH and Kubernetes resources, and optional reporting, lineage, and assistant integrations.

## Run from source

Install Node.js 22 or later with npm and Rust 1.91 or later. Packaging and release checks require Python 3.9 or later. See the relevant guides for the LeRobot Reader and remote execution dependencies.

```bash
npm ci --ignore-scripts
npm start
```

Open the [workbench](http://127.0.0.1:4173). The API exposes a [health endpoint](http://127.0.0.1:8080/api/health). First launch initializes the SQLite database, module configurations, and Agent session storage. Press `Ctrl+C` to stop both services.

Copy `.env.example` to `.env` to override the default ports, database, or object storage settings. The default workspace is `var/data/`. To try example records, set `OPENPHYSICALAI_DEMO=1` in a separate empty workspace.

```bash
npm run build
npm run start:release
```

These commands build and launch the optimized API binary. The workbench is designed for a trusted single-user machine and binds to loopback by default. See [security and deployment boundaries](SECURITY.md).

## Documentation

| Topic | Guides |
| --- | --- |
| Development, maintenance, backup, and recovery | [Maintainer guide](docs/DEVELOPMENT-HANDOFF.md), [architecture](docs/architecture.md), [database schema](docs/database-modular-schema.md) |
| Dataset registration, search, preview, and preparation | [Data catalog and Reader](docs/dataset-catalog.md), [Dataset Card](docs/dataset-card.md), [tags](docs/dataset-tags.md), [LeRobot training data preparation](docs/roco-training-preparation.md) |
| Assets, scenes, and simulation | [Assets and scenes](docs/asset-scene-library-v2.md), [Simulation Center](docs/simulation-center.md) |
| Experiment configuration and runs | [Tasks and workflows](docs/tasks-and-workflows.md), [remote execution](docs/remote-execution.md) |
| External integrations | [Reports and OpenLineage](docs/dataset-lineage.md), [public dataset registration example](docs/datasets/droid.md) |
| Development and distribution | [Interface languages](docs/interface-language.md), [release process](docs/release.md), [third-party notices](THIRD_PARTY_NOTICES.md) |

Run `npm run check` for formatting, JavaScript syntax, and Rust and Web regression tests. Run `npm run release:smoke` to verify startup, API access, and restart persistence in an isolated workspace.
