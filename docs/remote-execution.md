# SSH and Kubernetes execution

Create a run against an exact dataset version and a registered resource. Review the run and explicitly submit it. The same run detail exposes synchronization, bounded logs, cancellation, and validated results. An assistant can prepare a draft for review.

| Capability | SSH | Kubernetes |
| --- | --- | --- |
| Submission | Transfers the built-in worker and supervisor to an isolated run directory | Creates a namespaced `batch/v1` Job with an ownership label and plan digest |
| Readback | Atomic status file, heartbeat, and exit code | Job conditions, UID, and bounded Pod logs |
| Cancellation | The supervisor terminates the process group it owns | Checks the Job identity and waits for foreground deletion |
| Retry identity | An isolated run directory and launch marker | Deterministic Job name and matching plan digest |

SSH uses `.openphysicalai/runs/<run-id>` below the configured remote work directory and enforces host key checking. Credentials stay in the registered local credential store. The non-container SSH worker runs without cgroup isolation. Use intrinsically trusted resources and worker inputs.

Kubernetes diagnostics use the approved image set in `OPA_EXECUTOR_IMAGE`, defaulting to `python:3.11-slim`. The default diagnostic Job is non-root, uses no GPU, has no automatic service account token, requests bounded CPU and memory, and has a deadline and TTL. Verify namespace access, image pulls, TLS, and Job permissions before submission.

## Kubernetes SSH gateway

A Kubernetes resource can optionally select a registered SSH host in its **SSH gateway** field. The gateway is used for probes, submission, readback, logs, and cancellation. The platform opens a short-lived tunnel bound to `127.0.0.1`. The original API server name and trusted CA are still used by local `kubectl`. Client credentials stay local.

The API stores `sshGatewayResourceId` in the connection settings. Omit it on an edit to keep the value, or clear it to restore a direct connection. New runs pin the current gateway and resource snapshots. A referenced gateway or a resource with an active execution cannot be deleted.

## Diagnostics and recovery

- `runtime-check` reports a real Python, operating system, and CPU environment. The report marks dataset reads as absent.
- `dataset-inspect` lists up to 100 immediate entries of a path accessible to the execution resource. Object storage access needs an independently configured operator and storage binding.
- See the [LeRobot preparation guide](roco-training-preparation.md) and [Simulation Center](simulation-center.md) for the corresponding execution contracts.

The worker progresses from queued through submission to a terminal state confirmed by remote evidence. A restart resumes observation and pending cancellation. An uncertain submission stays pending reconciliation under the same run identity. Use synchronization to resolve it before submitting any replacement. Complete logs remain with the execution resource and a bounded summary is stored in the run record.

See [deployment and credential boundaries](../SECURITY.md).
