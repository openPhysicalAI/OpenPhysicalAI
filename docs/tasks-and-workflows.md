# Tasks and workflows

The workbench stores workflow drafts, validated code versions, and runs. To begin, use a ready template, open an existing version, or write Pipeline JSON. The **Process** action in the Data Center binds the exact selected dataset version.

| Record | Contents | Use |
| --- | --- | --- |
| Draft | Editable JSON, bindings, notes, and source references | Save incomplete work and review assistant proposals |
| Definition | Immutable normalized JSON, code SHA-256, operator bundle digest, and source draft revision | Reuse validated code with different inputs |
| Run | Frozen definition, input version, resource, runtime, child runs, status, and evidence | Inspect one execution attempt |

1. Save edits to a draft. If a revision conflict occurs, reload and reconcile edits.
2. Validate the JSON, then save a definition. Changed code or operator bundles require new validation.
3. Create a run against a selected dataset and compute resource. Review the pinned inputs and runtime before confirming submission.
4. Inspect child runs, logs, results, and validated artifacts. From a completed or failed run, use **Revise and trial-run** to create a draft based on its definition.
5. Publish validated LeRobot output explicitly. A verified publish creates a dataset version.

The workbench executes registered operators. Ready templates include a runtime diagnostic and the bounded [LeRobot preparation operator](roco-training-preparation.md). Pipeline JSON is validated against the operator schemas. Generic Python, shell, unrestricted user images, and generic model training are outside the supported executor contract.

The assistant can propose edits to a bound draft. It reads the current draft revision and run evidence through the same API. Review and apply the proposal before validating or saving a definition. Submission still requires confirmation. The built-in Agent manages its own conversation history and draft binding.

## API

| Endpoint | Behavior |
| --- | --- |
| `GET /api/workflows/catalog` | List templates, operators, and capability limits |
| `GET /api/workflows/drafts?offset=0` | List editable drafts |
| `POST /api/workflows/drafts` | Save `name`, `codeText`, `originCenter`, `binding`, and `notes`, with optional base definition or run |
| `GET /api/workflows/drafts/{id}` | Retrieve a draft and recent related versions and runs |
| `PUT /api/workflows/drafts/{id}` | Save an edit with `expectedRevision`. A conflict returns HTTP 409 |
| `POST /api/workflows/runs/{id}/revise` | Create a draft from a supported run's frozen definition |
| `POST /api/workflows/validate` | Validate `{"code":{}}` and return normalized code, digests, and topological order |
| `GET /api/workflows/definitions?offset=0` | List immutable workflow definitions |
| `GET /api/workflows/definitions/{id}` | Retrieve a specific definition |
| `POST /api/workflows/definitions` | Save `code`, `validatedSha256`, and `originCenter`, optionally tied to a draft revision |
| `POST /api/workflows/definitions/{id}/runs` | Create a run with `sourceDatasetId`, `resourceId`, and `requestId`. LeRobot runs also accept `runtime` |
| `GET /api/workflows/runs?offset=0&datasetId=...` | List runs, with optional version filtering |
| `GET /api/workflows/runs/{id}` | Read the frozen definition, bindings, node map, status, and output |
| `POST /api/workflows/runs/{id}/actions/start` | Confirm submission |
| `POST /api/workflows/runs/{id}/actions/cancel` | Record cancellation intent and reconcile with remote state |
| `GET /api/runs/{childId}` | Inspect a workflow node's execution details |
| `POST /api/dataset-preparations/{childId}/publish` | Validate and publish the node's LeRobot output |

Repeated requests with the same request ID and identical bindings return the same run. Changing a binding while reusing the same request ID returns HTTP 409. New trials use a new request ID.

## Persistence and execution

`workflows` owns drafts and definitions. `task_runs` owns parent and child run state. Simulation, training, and evaluation definitions live in module JSON files. Their runs pin the original definition revision, and simulation runs also pin their runtime when one is selected.

The controller resumes from persisted state after a restart. An uncertain submission is reconciled before another submission is considered. The controller assumes a single API writer. See [deployment and credential boundaries](../SECURITY.md).
