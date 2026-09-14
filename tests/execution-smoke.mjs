// Opt-in integration test: creates a 30-second, zero-GPU runtime check and cancels it.
// Usage: node tests/execution-smoke.mjs --run-live <dataset-id> <resource-id>
const [flag, datasetId, resourceId] = process.argv.slice(2);
if (flag !== "--run-live" || !datasetId || !resourceId) {
  throw new Error("Explicit --run-live <dataset-id> <resource-id> is required; this creates a real remote task.");
}
const base = "http://127.0.0.1:8080";
async function api(path, method = "GET", body) {
  const response = await fetch(base + path, { method, headers: { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body), signal: AbortSignal.timeout(90000) });
  const data = await response.json();
  if (!response.ok) throw new Error(data.error);
  return data;
}
const { run } = await api("/api/runs", "POST", { type: "data", name: "EgoDemo · SSH cancellation check", resourceId,
  config: { sourceDatasetId: datasetId, executor: { task: "runtime-check", delaySeconds: 30 } } });
console.log(JSON.stringify({ id: run.id, status: run.status }));
let current = (await api(`/api/runs/${run.id}/actions/start`, "POST", {})).run;
console.log(JSON.stringify({ id: run.id, status: current.status, submitted: current.execution.submitted, error: current.execution.lastError }));
if (!current.execution.submitted) throw new Error("Remote submission not confirmed; inspect the retained Run before retrying.");
current = (await api(`/api/runs/${run.id}/actions/cancel`, "POST", {})).run;
for (let i = 0; i < 10 && current.status === "cancelling"; i++) {
  await new Promise(resolve => setTimeout(resolve, 1000));
  current = (await api(`/api/runs/${run.id}/actions/sync`, "POST", {})).run;
}
console.log(JSON.stringify({ id: run.id, status: current.status, observation: current.execution.observation }));
if (current.status !== "cancelled") throw new Error("Remote cancellation was not confirmed");
console.log("Remote cancellation confirmed. Metadata and isolated remote logs retained for audit.");
