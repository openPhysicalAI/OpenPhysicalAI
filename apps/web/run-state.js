import { datasetRef } from "./dataset-model.js";
const labels = {
  queued: "Queued", submitting: "Submission unconfirmed", submitted: "Submitted",
  running: "Running", cancelling: "Cancelling", unknown: "Unknown status",
  completed: "Completed", failed: "Failed", cancelled: "Cancelled"
};

// Match durable IDs, never names: similarly named versions are different inputs.
export function taskUsesDataset(run, datasetId) {
  if (!datasetId) return true;
  return [run.binding?.sourceDatasetId, run.config?.sourceDatasetId, run.config?.datasetId,
    run.config?.outputDatasetId, (run.config?.sourceSnapshot ? datasetRef(run.config.sourceSnapshot) : null), run.config?.definitionSnapshot?.datasetId]
    .some(id => id === datasetId);
}

export function runStatusLabel(run) {
  // A local cancellation keeps its original ready-mode execution snapshot.
  if (["cancelled", "failed"].includes(run.status)) return labels[run.status];
  if (run.execution?.mode === "ready") return "Pending submission";
  if (run.execution?.mode === "remote") return labels[run.status] || run.status;
  if (run.execution?.mode === "plan") return "To be implemented";
  if (run.execution?.submitted !== true) return "State of history Non-approval";
  return labels[run.status] || run.status;
}

export function pipelineRuns(pipeline, runs) {
  const history = runs.filter(run => run.config?.pipelineId === pipeline.id)
    .sort((a,b) => String(b.createdAt || "").localeCompare(String(a.createdAt || "")));
  const active = history.filter(run => !["completed", "failed", "cancelled"].includes(run.status));
  const representative = active[0] || history[0];
  return { history, latest: history[0], activeCount: active.length,
    status: representative?.status || "unknown",
    label: representative ? runStatusLabel(representative) : "No running record yet" };
}

export function executionRouteLabel(execution) {
  if (execution?.driver === "ssh") return "SSH Direct Company Developer";
  if (execution?.gatewaySnapshot?.id) return `SSH gateway: ${execution.gatewaySnapshot.name || execution.gatewaySnapshot.id}`;
  return "Direct Kubernetes API access";
}

export function resultValidationLabel(execution) {
  if (execution?.resultValidation?.passed === true) {
    const contract = execution.resultValidation.contract;
    if (["indoor_capture","humanoid_capture"].includes(contract)) return "Capture artifact contract verified";
    if (contract === "simulation_physics") return "Physics simulation contract verified";
    return "Diagnostic result contract verified";
  }
  if (execution?.resultValidation?.passed === false) return "Result contract validation failed";
  return execution?.result ? "Historical report · Not validated against the current contract" : "No run report yet";
}

export function availableOperators(catalog, resource, dataset) {
  if (!resource || !dataset || dataset.lifecycle === "archived") return [];
  const source = dataset.sourceUri || "";
  const scheme = source.startsWith("/") ? "absolute_path" : source.split(":")[0];
  return (catalog?.operators || []).filter(operator =>
    // Dedicated workflows freeze domain-specific inputs and runtime settings;
    // the generic diagnostic dialog cannot construct those execution contracts.
    !["simulation", "data_preparation"].includes(operator.domain)
    && operator.resourceTypes.includes(resource.resourceType)
    && (operator.inputAccess === "none" || operator.inputSchemes?.includes(scheme))
    && (scheme !== "file" || source.startsWith("file:///"))
  );
}
