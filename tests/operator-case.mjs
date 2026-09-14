// Real opt-in execution through platform APIs. No direct SQL, SSH or object-storage calls.
// OPA_DATASET_ID=... OPA_RESOURCE_ID=... node tests/operator-case.mjs --execute
const base = process.env.OPA_API_URL || "http://127.0.0.1:8080";
const datasetId = process.env.OPA_DATASET_ID;
const resourceId = process.env.OPA_RESOURCE_ID;
async function api(path, body) {
  const response = await fetch(base + path, {
    method: body === undefined ? "GET" : "POST",
    headers: {"Content-Type": "application/json"},
    body: body === undefined ? undefined : JSON.stringify(body),
    signal: AbortSignal.timeout(60000)
  });
  if (!response.ok) throw new Error(`Platform API ${path}: HTTP ${response.status}`);
  return response.json();
}

const catalog = await api("/api/execution/operators");
const operator = catalog.operators.find(o => o.id === "dataset-access-check");
if (!operator || operator.publishesDataset !== false) throw new Error("Missing diagnostic operator contract");
if (!process.argv.includes("--execute")) {
  console.log(JSON.stringify({mode:"read_only", operator:operator.id, version:operator.version, message:"Add --execute with explicit dataset/resource IDs to run a scoped data access check."}));
} else {
  if (!datasetId || !resourceId) throw new Error("OPA_DATASET_ID and OPA_RESOURCE_ID are required");
  const evidence = await api(`/api/datasets/${datasetId}/storage-check`, {});
  if (!evidence.sourceFresh || !evidence.sampleRead?.verified || !evidence.outputWrite?.verified) throw new Error("Storage precheck did not pass; no run created");
  let {run} = await api("/api/runs", {
    type:"data", name:"EgoDemo · Operator contract check", resourceId,
    config:{sourceDatasetId:datasetId, executor:{task:operator.id, timeoutSeconds:120}}
  });
  if (run.execution.spec.objectGrant) throw new Error("Object grant must not appear in persisted API snapshots");
  console.log(JSON.stringify({runId:run.id, status:run.status, operator:run.execution.spec.operator.id, version:run.execution.spec.operator.version}));
  ({run} = await api(`/api/runs/${run.id}/actions/start`, {}));
  const until = Date.now() + 150000;
  while (!['completed','failed','cancelled'].includes(run.status) && Date.now() < until) {
    await new Promise(resolve => setTimeout(resolve, 5000));
    ({run} = await api(`/api/runs/${run.id}`));
  }
  const result = run.execution.result;
  const passed = run.status === "completed" && run.execution.resultValidation?.passed === true
    && result?.dataAccess?.passed === true && result?.inferenceExecuted === false
    && result?.operatorVersion === operator.version && !run.outputUri;
  console.log(JSON.stringify({runId:run.id, status:run.status, resultValidation:run.execution.resultValidation,
    dataAccessPassed:result?.dataAccess?.passed, inferenceExecuted:result?.inferenceExecuted,
    acceptanceLevel:"scoped_object_access", passed}));
  if (!passed) process.exitCode = 2;
}
