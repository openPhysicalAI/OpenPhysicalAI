# Desktop integration

The source release contains the web workbench and a desktop runtime adapter. A desktop shell can reuse `apps/web` and inject the bridge defined by `src/runtime-adapter.mjs`.

The adapter defines capability flags for local directory synchronization, ROS connections, local simulation, and GPU preprocessing. A desktop host supplies implementations through an explicitly scoped bridge. Catalog versions, lineage, and execution records remain authoritative in the API.
