import { datasetRef, datasetMatches, lifecycleLabel, descriptionExcerpt, renderDatasetMarkdown } from "./dataset-model.js";
import { fromCard, cardPatch, cardEditors, parseResources, resourcesFromArtifacts } from './dataset-card.js';
import { catalogEditors, parseCatalogFields, renderCatalogSummary, renderCatalogFilter, createDatasetDirectory, renderCatalogPagination, renderCatalogProposal } from "./dataset-catalog.js";
import { html, markup, ui as msg, t, setText } from './i18n.js';
import { initializeI18n, getLocale, setLocale, translate } from './i18n.js';
import { assetSearchTerms } from './locales/zh-CN.js';
import { runStatusLabel, executionRouteLabel, resultValidationLabel, availableOperators, pipelineRuns, taskUsesDataset } from "./run-state.js";
import { renderStorageEvidence, evidenceLabel } from "./storage-evidence.js";
import { mountEpisodeViewer } from "./episode-viewer.js";
import { mountDatasetReader } from "./dataset-reader.js";
import { mountPlugins } from "./plugins.js";
import { datasetReference, insertDatasetMention, addReference } from "./assistant-context.js";
import { mountWorkflows } from "./workflows.js";
import { mountDatasetPreparation } from "./dataset-preparation.js";
import { mountSimulation, renderSimulationRegistry, renderCaptureResult } from "./simulation.js";
import { renderDatasetName, renderDatasetActions, mountDatasetMenu } from "./dataset-actions.js";
import { mountLineage } from "./lineage.js";
import { datasetTags, tagKey, renderTagFilter, renderDatasetTags } from "./dataset-tags.js";
import {mountAssetLibrary} from './asset-library.js';

initializeI18n();
let episodeViewer = null;
let previewGeneration = 0, previewController = null;
let pluginManager = null;
let assetLibrary=null;

const state = {
  model: null,
  page: window.location.hash === "#workflows" ? "workflows" : "overview",
  centerId: "data",
  selectedItem: null,
  search: "",
  datasetTagFilter: { tags: [], mode: "all", untagged: false },
  datasetCatalogFilter: {},
  mediaUrl: null,
  openDatasetCatalog: null,
  openDatasetSearch: "",
  previewDatasetId: null,
  editingResourceId: null,
  pendingResourceDelete: null,
  editingItem: null,
  selectedDetailItem: null,
  selectedRun: null,
  pendingItemDelete: null,
  assistantCenter: "data",
  assistantSession: null,
  assistantReferences: [],
  assistantWorkflowDraftId: null,
  workflowProposals: new Map(),
  assistantEpoch: 0,
  assistantPendingRequest: null,
  reusingPipelineId: null,
  pipelineDrafts: new Map(),
  resourceMatches: new Map(),
  operationDrafts: new Map()
};

const page = document.querySelector("#page");
const navHost = document.querySelector("#center-navigation");
const breadcrumb = document.querySelector("#breadcrumb-current");
const datasetMethodDialog = document.querySelector("#dataset-method-dialog");
const datasetUriDialog = document.querySelector("#dataset-uri-dialog");
const datasetUriForm = document.querySelector("#dataset-uri-form");
const openDatasetDialog = document.querySelector("#open-dataset-dialog");
const publicDatasetDialog = document.querySelector("#public-dataset-dialog");
const publicDatasetForm = document.querySelector("#public-dataset-form");
const dialog = document.querySelector("#create-dialog");
const createForm = document.querySelector("#create-form");
const resourceDialog = document.querySelector("#resource-dialog");
const resourceForm = document.querySelector("#resource-form");
const resourceDeleteDialog = document.querySelector("#resource-delete-dialog");
const storageBackendDialog = document.querySelector("#storage-backend-dialog");
const storageBackendForm = document.querySelector("#storage-backend-form");
const metadataDatabaseDialog = document.querySelector("#metadata-database-dialog");
const metadataDatabaseForm = document.querySelector("#metadata-database-form");
const datasetPreviewDialog = document.querySelector("#dataset-preview-dialog");
const datasetPipelineDialog = document.querySelector("#dataset-pipeline-dialog");
const datasetPipelineForm = document.querySelector("#dataset-pipeline-form");
const itemDetailDialog = document.querySelector("#item-detail-dialog");
const runDetailDialog = document.querySelector("#run-detail-dialog");
const itemDeleteDialog = document.querySelector("#item-delete-dialog");
const simulatorDialog = document.querySelector("#simulator-dialog");
const simulatorForm = document.querySelector("#simulator-form");
const agentDrawer = document.querySelector("#agent-drawer");
const agentBackdrop = document.querySelector("#drawer-backdrop");
const API_BASE = window.OPENPHYSICALAI_API_BASE || document.querySelector('meta[name="api-base"]')?.content || "http://127.0.0.1:8080";

const escapeHtml = (value = "") => String(value)
  .replaceAll("&", "&amp;")
  .replaceAll("<", "&lt;")
  .replaceAll(">", "&gt;")
  .replaceAll('"', "&quot;")
  .replaceAll("'", "&#039;");

const defaultStoragePrefixes = { datasets: "datasets", assets: "assets", scenarios: "scenarios", simulation: "runs/simulation", training: "runs/training", evaluation: "runs/evaluation", previews: "previews" };
const workflowUI = mountWorkflows({ api, escapeHtml, toast, getModel: () => state.model, isActive: () => state.page === "workflows", getSearch: () => state.search, openRunDetail, navigate, renderLegacyPlans: renderLegacyProcessingPlans, onProcessingIntent: openProcessingAssistant, onOptimizeDraft: openWorkflowAssistant, onPreparationResult: id => preparationUI.openForRun(id) });
const simulationUI = mountSimulation({api, escapeHtml, toast, getModel:()=>state.model, refresh, openRunDetail, openDataset:id=>openItemDetail("data",id)});
const datasetMenu = mountDatasetMenu();
const datasetDirectory = createDatasetDirectory(api, () => { if(state.page === 'center' && state.centerId === 'data') renderCenter(); });
document.querySelector('#data-create-fields .form-grid').insertAdjacentHTML('beforeend', cardEditors(html));
datasetUriForm.querySelector('.form-grid').insertAdjacentHTML('beforeend', cardEditors(html));
const lineageUI = mountLineage({api,toast,openRunDetail});
const preparationUI = mountDatasetPreparation({api, escapeHtml, toast, getModel:()=>state.model, refresh, openRunDetail, onPreview:openDatasetPreview, onLineage:id=>lineageUI.show(id), onRevise:id=>workflowUI.reviseRun(id)});

function storagePrefixes(config = {}) {
  if (config.prefixes) return { ...defaultStoragePrefixes, ...config.prefixes };
  return { ...defaultStoragePrefixes, datasets: "" };
}

function storageRoute(config, purpose) {
  return [config?.prefix, storagePrefixes(config)[purpose]].map((part) => String(part || "").replace(/^\/+|\/+$/g, "")).filter(Boolean).join("/") || "/";
}

async function api(path, options = {}) {
  const response = await fetch(`${API_BASE}${path}`, {
    ...options,
    headers: { "content-type": "application/json", ...(options.headers || {}) }
  });
  const payload = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(payload.error || `Request failed: ${response.status}`);
  if(payload.item?.card) payload.item=fromCard(payload.item);
  return payload;
}

async function uploadKubeconfig(file) {
  const body = new FormData();
  body.append("file", file, file.name);
  const response = await fetch(`${API_BASE}/api/resource-credentials/kubeconfig`, { method: "POST", body });
  const payload = await response.json().catch(() => ({}));
  if (!response.ok) throw new Error(payload.error || `Kubeconfig upload failed: ${response.status}`);
  return payload;
}

function formatTime(iso) {
  const seconds = Math.floor((Date.now() - new Date(iso).getTime()) / 1000);
  if (seconds < 60) return "Just now";
  if (seconds < 3600) return `${Math.floor(seconds / 60)} minutes ago`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)} hours ago`;
  return `${Math.floor(seconds / 86400)} days ago`;
}

function statusLabel(status) {
  return { queued: "Queued", submitting: "Submitting", submitted: "Submitted", running: "Running", cancelling: "Cancelling", unknown: "Awaiting status sync", completed: "Completed", failed: "Failed", cancelled: "Cancelled" }[status] || status || "Unknown status";
}

function toast(message, type = "normal") {
  const node = document.createElement("div");
  node.className = `toast ${type}`;
  setText(node, message);
  document.querySelector("#toast-region").append(node);
  setTimeout(() => node.remove(), 3600);
}

function renderNavigation() {
  navHost.innerHTML = state.model.centers.filter(center=>center.id!=='scenario').map((center) => html`
    <button class="nav-item" data-page="center" data-center="${center.id}" style="--center-color:${center.color}">
      <span class="nav-icon">${escapeHtml(center.icon)}</span><span>${center.id==='asset'?msg('Assets & Scenes'):msg(center.name)}</span>
    </button>${center.id === "data" ? html`
    <button class="nav-item" data-page="workflows" style="--center-color:#8b9fff"><span class="nav-icon">WF</span><span>Tasks & Workflows</span></button>` : ""}`).join("");
  syncNavigation();
}

function syncNavigation() {
  document.querySelectorAll(".nav-item").forEach((button) => {
    const active = state.page === "overview"
      ? button.dataset.page === "overview"
      : state.page === "settings"
        ? button.dataset.page === "settings"
        : state.page === "workflows"
          ? button.dataset.page === "workflows"
        : button.dataset.page === "center" && button.dataset.center === (state.centerId==='scenario'?'asset':state.centerId);
    button.classList.toggle("active", active);
  });
}

function metricCard(label, value, hint, color = "#2563eb", warning = false) {
  return html`<article class="metric-card" style="--metric-color:${color}"><label>${msg(label)}</label><strong>${msg(value)}</strong><small class="${warning ? "warning" : ""}">${msg(hint)}</small></article>`;
}

function renderOverview() {
  setText(breadcrumb, "Workspace");
  const { summary, pipeline, centers, runs, activities, items } = state.model;
  const managedResources = (items.resource || []).filter((resource) => resource.resourceType);
  page.innerHTML = html`
    <div class="page-head">
      <div><span class="eyebrow">Overview</span><h1>Embodied AI Workspace</h1><p>Connect data, assets, scenes, simulation, training, evaluation and resources with traceable lineage.</p></div>
      <div class="head-actions"><button class="ghost-button" data-action="open-agent" data-center="data">Ask Data Assistant</button><button class="primary-button" data-action="demo-run">Plan indoor driving simulation</button></div>
    </div>
    <section class="metric-grid">
      ${metricCard("Datasets", summary.datasets, "Traceable versions", "#2563eb")}
      ${metricCard("Episode", summary.episodes, "Multimodal streams", "#0891b2")}
      ${metricCard("Asset versions", summary.assets, "Robots and scene assets", "#7c3aed")}
      ${metricCard("Active runs", summary.running, "Simulation / training / evaluation", "#059669")}
      ${metricCard("Pending alerts", summary.alerts, "Needs attention", "#e11d48", true)}
    </section>
    <div class="dashboard-grid">
      <div class="stack">
        <section class="card">
          <div class="card-head"><div><h2>Development lifecycle</h2><p>Versioned inputs and artifacts, with resources bound to each run</p></div><span class="tag blue">Versioned</span></div>
          <div class="pipeline">${pipeline.map((step) => {
            const center = centers.find((item) => item.id === step.id);
            const count = items[step.id]?.length || runs.filter((run) => run.type === step.id).length;
            return html`<button class="pipeline-node" data-page="center" data-center="${step.id}"><span style="--node-color:${center.color}">${center.icon}</span><b>${msg(step.label)}</b><small>${count} objects</small></button>`;
          }).join("")}</div>
        </section>
        <section class="card">
          <div class="card-head"><div><h2>Runs</h2><p>Define tasks in business centers, bind resources and execute on the platform</p></div><button class="ghost-button" data-action="refresh">Refresh status</button></div>
          <div class="run-list">${renderRuns(runs)}</div>
        </section>
      </div>
      <aside class="stack">
        <section class="card">
          <div class="card-head"><div><h2>Runtime resources</h2><p>${summary.clusters} registered K8s clusters</p></div><button class="row-link" data-page="center" data-center="resource">Open Resource Center</button></div>
          <div class="resource-bars">${managedResources.length ? managedResources.map((resource) => managedResourceSummary(resource)).join("") : html`<div class="empty-state">Not yet connected to running resources</div>`}</div>
        </section>
        <section class="card">
          <div class="card-head"><div><h2>Recent activity</h2><p>Cross-center events and pending actions</p></div><span class="tag">Live</span></div>
          <div class="activity-list">${activities.slice(0, 6).map((activity) => html`<div class="activity"><span class="${activity.tone}"></span><div><b>${escapeHtml(activity.title)}</b><small>${formatTime(activity.createdAt)}</small></div></div>`).join("")}</div>
        </section>
      </aside>
    </div>`;
}

function renderRuns(runs, { summaryOnly = false, limit = 7 } = {}) {
  if (!runs.length) return html`<div class="empty-state">No runs</div>`;
  return runs.slice(0, limit).map((run) => html`
    <div class="run-row">
      <div><b>${escapeHtml(run.name)}</b><small>${escapeHtml(run.resource)}</small><small>${run.execution?.mode === "plan" ? msg("Executor not connected, not produced") : ""}</small></div>
      <div><small>${run.execution?.submitted === true ? `${run.progress}%` : "—"}</small></div>
      <span class="status-pill ${escapeHtml(run.status)}">${msg(runStatusLabel(run))}</span>
      <small>${formatTime(run.createdAt)}</small>
      <div class="run-actions"><button class="row-link" data-action="run-detail" data-run-id="${escapeHtml(run.id)}">Details</button>${run.config?.workflowRunId ? html`<button class="row-link" data-action="workflow-parent" data-workflow-id="${escapeHtml(run.config.workflowRunId)}">Owning workflow</button>` : summaryOnly ? "" : `${run.status === "queued" ? html`<button class="row-link primary-inline" data-action="run-start" data-run-id="${escapeHtml(run.id)}">${run.config?.executor ? msg("Submit run") : msg("Check readiness")}</button>` : ""}${["queued", "running", "submitted", "submitting", "cancelling", "unknown"].includes(run.status) ? html`<button class="row-link danger-inline" data-action="run-cancel" data-run-id="${escapeHtml(run.id)}">Cancel</button>` : ""}${["failed", "cancelled"].includes(run.status) ? html`<button class="row-link" data-action="run-retry" data-run-id="${escapeHtml(run.id)}">Retry</button>` : ""}`}</div>
    </div>`).join("");
}

function managedResourceSummary(resource) {
  const capacity = resource.capacity || {};
  const detected = capacity.source === "system_probe";
  const detail = detected
    ? `${capacity.gpuCount || 0} GPU · ${capacity.cpuCores || 0} CPU · ${capacity.memoryGb || 0} GB`
    : "Waiting for automatic detection";
  return html`<div class="resource-bar"><div><b>${escapeHtml(resource.name)}</b><span>${msg(resource.status)} · ${escapeHtml(detail)}</span></div></div>`;
}

const capabilities = {
  data: [["01", "Multiple sources & object storage", "S3, MINIO, OBS, COS, and ROS Bag, MCAP, HDF5, LeRobot and RLDS"], ["02", "In-place registration & previews", "Register an explicit dataset URI and preview videos, states and actions supported by its Reader."], ["03", "Versions & lineage", "Track URIs, ETags, schemas, and derived dataset lineage while keeping the source objects in place."]],
  asset: [["01", "Multi-format assets", "USD, URDF, MJCF, meshes, materials, sensors, and 3DGS"], ["02", "Dependencies & compatibility", "Inspect external references, coordinate frames, physical properties, and simulator compatibility."], ["03", "Online preview", "A preview of robotic joints, scene structure, collision bodies and dependency relationships"]],
  scenario: [["01", "Asset composition", "Locking robotics, sensors, scenes and object asset versions"], ["02", "Task definition", "Observation, manoeuvre, reward, termination conditions, route and initial state"], ["03", "Randomization", "Light, material, friction, barriers, noise and course learning"]],
  simulation: [["01", "Simulator adapters", "Isaac Sim · MuJoCo · Genesis"], ["02", "Digital twins", "Play back Episode and match the body, scene, coordinates and time stamp"], ["03", "Synthetic data", "Batch generation of RGB, depth, cloud, status, actions and labels"]],
  training: [["01", "Reproducible experiments", "Data, scenes, codes, mirrors, parameters and resources are fully available"], ["02", "Training method", "Enhanced learning, imitation, Offline RL and VLA"], ["03", "Policy registration", "Manage Checkpoint, Policy Card and Candidate Policy"]],
  evaluation: [["01", "Benchmarks & robustness", "Success rate, collision, trajectory, delay, noise and disturbance assessment"], ["02", "Failure analysis", "Cluster failed Episode and creates verifiable root cause assumptions"], ["03", "Acceptance decisions", "Adopt, restrict publication, reject or roll back the version of the policy"]],
  resource: [["01", "Compute resources", "Remote developer, GPU server, K8s cluster and nodal pool"], ["02", "Storage resources", "S3-compatible storage with prefixes and credential references"], ["03", "Capacity & cost", "GPU utilization, quotas, queues, malfunctions and cost aggregation"]]
};

const prompts = {
  data: "Create a quality-filtering pipeline for the indoor warehouse driving dataset. Check for anomalies and duplicate episodes.",
  asset: "Check AMR-02 compatibility with Isaac Sim and suggest fixes for USD conversion and physical properties.",
  scenario: "Create an indoor patrol scenario using Warehouse-A and AMR-02. Randomize obstacles and use 20 routes.",
  simulation: "Run a physics check on the MuJoCo runtime.",
  training: "Compare PPO and behavioral cloning with fixed dataset and scene versions. Propose a resource budget.",
  evaluation: "Evaluate low light, moving obstacles, and sensor delay. Group failed episodes by cause.",
  resource: "Find a healthy SSH machine with at least 500 GiB of workspace disk for a data processing task.",
  settings: "Plan object storage paths for source data, simulation output, previews, and training artifacts. Check credential references and retention."
};

const englishStatus = status => translate(String(status || ''), 'en');
const statusClassName = status => ({
  Running: 'running', Processing: 'running', Validating: 'running',
  Completed: 'completed', Published: 'published', Passed: 'completed', Managed: 'completed',
  Healthy: 'completed', Warning: 'failed', 'Not passed': 'failed', Cancelled: 'cancelled',
  'Capture cancelled': 'cancelled',
})[englishStatus(status)] || status;

function centerStats(centerId, items) {
  const attention = items.filter((item) => ["Warning", "Not passed", "Pending review"].includes(englishStatus(item.status))).length;
  const running = items.filter((item) => ["Running", "Processing", "Validating"].includes(englishStatus(item.status))).length;
  const labels = {
    data: ["Dataset versions", "Available episodes", "With source URI", "Draft"],
    asset: ["Asset versions", "Robot model", "Scene assets", "Dependency issues"],
    scenario: ["Scene versions", "Task templates", "Randomization profiles", "Pending validation"],
    simulation: ["Simulation definitions", "Runtimes", "Physics check passed", "Checks awaiting submission"],
    training: ["Experiments", "Candidate policies", "GPUs in use", "Failed experiments"],
    evaluation: ["Evaluation runs", "Benchmark", "Failure cases", "Pending approval"],
    resource: ["Compute resources", "SSH machine", "K8s cluster", "Storage resources"]
  }[centerId];
  const values = {
    data: [items.length, "Unverified", items.filter(item => item.sourceUri).length, items.filter(item => item.lifecycle === "draft").length],
    asset: [items.length, items.filter((item) => item.assetType === "robot").length, items.filter((item) => item.assetType === "scene").length, "Unverified"],
    scenario: [items.length, "Not counted", "Not counted", "Unverified"],
    simulation: [items.length, state.model.simulationRuntimes?.length || 0, state.model.simulationRuntimes?.filter(r=>r.verification?.passed).length || 0, state.model.runs.filter(r=>r.config?.executor?.task==='simulation-smoke' && r.status==='queued').length],
    training: [items.length, state.model.policies?.length || 0, "Unverified", attention],
    evaluation: [items.length, "Not counted", "Unverified", attention],
    resource: [items.length, items.filter((item) => item.resourceType === "ssh_machine").length, items.filter((item) => item.resourceType === "kubernetes_cluster").length, state.model.storageBackends?.length || 0]
  }[centerId];
  return labels.map((label, index) => ({ label, value: values[index] }));
}

function filteredItems(items) {
  const query = state.search.trim().toLowerCase();
  if (!query) return items;
  return items.filter((item) => Object.values(item).some((value) => String(value).toLowerCase().includes(query)));
}

function readerStrategyLabel(strategy) {
  return {
    assistant_generated: "Assistant-generated",
    agent_generated: "Assistant-generated",
    declared: "Declared",
    inferred: "Inferred"
  }[strategy] || strategy || "Reader pending";
}

function renderItemActions(centerId, item) {
  if (centerId === "data") {
    return renderDatasetActions(item);
  }
  if (centerId === "resource") {
    return html`<div class="row-actions">${item.resourceType ? html`<button class="row-link" data-action="resource-check" data-resource-id="${escapeHtml(item.id)}">Rediscover</button>` : ""}<button class="row-link" data-action="item-agent" data-center="resource" data-item="${escapeHtml(item.name)}">Assistant</button></div>`;
  }
  const executable = ["simulation", "training", "evaluation"].includes(centerId);
  const launched = Boolean(item.runId) || ["In queue", "Running", "Completed"].includes(englishStatus(item.status));
  return html`<div class="row-actions"><button class="row-link" data-action="item-detail" data-center="${centerId}" data-item-id="${escapeHtml(item.id)}">Details</button>${["asset", "scenario", "simulation", "training", "evaluation"].includes(centerId) ? html`<button class="row-link" data-action="item-validate" data-center="${centerId}" data-item-id="${escapeHtml(item.id)}">Validate</button>` : ""}${executable ? html`<button class="row-link primary-inline" data-action="item-launch" data-center="${centerId}" data-item-id="${escapeHtml(item.id)}" ${launched ? "disabled" : ""}>${launched ? msg("Plan registered") : msg("Register plan")}</button>` : ""}<button class="row-link" data-action="item-edit" data-center="${centerId}" data-item-id="${escapeHtml(item.id)}">Edit</button><button class="row-link danger-inline" data-action="item-delete" data-center="${centerId}" data-item-id="${escapeHtml(item.id)}" data-item-name="${escapeHtml(item.name)}">Delete</button><button class="row-link" data-action="item-agent" data-center="${centerId}" data-item="${escapeHtml(item.name)}">Assistant</button></div>`;
}

function renderSimulatorRegistry() {
  return renderSimulationRegistry(state.model, escapeHtml);
}

function renderPolicyRegistry() {
  const policies = state.model.policies || [];
  return html`<section class="card"><div class="card-head"><div><h2>Policy registry</h2><p>Training start-up registration strategy version, CHeckpoint location and input blood, for evaluation centre stable reference</p></div><span class="tag blue">PolicyVersion</span></div>
    <div class="pipeline-run-list">${policies.length ? policies.map((policy) => html`<article class="pipeline-run">
      <div class="pipeline-run-head"><div><b>${escapeHtml(policy.name)}</b><small>${escapeHtml(policy.version)} · ${escapeHtml(policy.algorithm)} · ${escapeHtml(policy.framework)}</small></div><span class="status-pill ${escapeHtml(statusClassName(policy.status))}">${escapeHtml(policy.status)}</span></div>
      <div class="lineage-flow"><span>${escapeHtml(policy.datasetId || policy.scenarioId || "Training Inputs")}</span><i>→</i><strong>${escapeHtml(policy.id)}</strong></div>
      <div class="item-property-grid"><div class="wide"><span>Checkpoint URI</span><code>${escapeHtml(policy.checkpointUri || "Waiting for generation")}</code></div><div><span>Training Run</span><b>${escapeHtml(policy.trainingRunId || "-")}</b></div><div><span>Expected use</span><b>${escapeHtml(policy.policyCard?.intendedUse || "Not specified")}</b></div></div>
    </article>`).join("") : html`<div class="source-empty">There is no strategy version. Once training definitions are created, validated and started, the platform automatically registers its candidate strategy.</div>`}</div>
  </section>`;
}

function renderDomainReadiness(centerId, items) {
  if (!["asset", "scenario", "training", "evaluation"].includes(centerId)) return "";
  const valid = items.filter((item) => item.validation?.valid).length;
  const title = { asset: "Asset readiness", scenario: "Scene dependency readiness", training: "Training readiness", evaluation: "Evaluation coverage" }[centerId];
  const hint = { asset: "Registered version of the asset by type, format and compulsor compatibility", scenario: "Robotics, environment, data and mission rules form enforceable scenarios", training: "Enter, algorithm, code, mirror, hyperparametric and output policy to create replicable experiments", evaluation: "Policy, assessment and measurement, indicators and access threshold agreements" }[centerId];
  return html`<section class="card domain-readiness"><div class="card-head"><div><h2>${msg(title)}</h2><p>${hint}</p></div><span class="tag blue">${valid} / ${items.length} verified</span></div><div class="readiness-flow"><span>Versioned definition</span><i>→</i><span>Resolve references</span><i>→</i><span>Validate rules</span><i>→</i><strong>Executable</strong></div></section>`;
}

function renderResourceInventory(items) {
  return html`<section class="card resource-inventory">
    <div class="card-head"><div><h2>Compute resources</h2><p>SSH machines and Kubernetes clusters with automatic capacity and environment discovery</p></div><span class="tag blue">ComputeResource</span></div>
    <div class="resource-endpoint-list">${items.length ? items.map((item) => {
      const isSsh = item.resourceType === "ssh_machine";
      const typed = Boolean(item.resourceType);
      const endpoint = isSsh ? `${item.connection?.username || "user"}@${item.connection?.host || "host"}:${item.connection?.port || 22}` : item.resourceType === "kubernetes_cluster" ? `${item.connection?.context || "current-context"} · ${item.connection?.namespace || "default"}` : item.scope;
      const capacity = item.capacity || {};
      const typeLabel = isSsh ? "SSH machine" : item.resourceType === "kubernetes_cluster" ? "Kubernetes" : "Example pool";
      const statusClass = ["Healthy", "ready"].includes(englishStatus(item.status)) ? "completed" : ["unchecked", "Awaiting discovery", "Credentials unresolved"].includes(englishStatus(item.status)) ? "queued" : "failed";
      const hasCapacity = !["pending_probe", "probe_failed", undefined].includes(capacity.source);
      const capacityText = hasCapacity
        ? `${capacity.gpuCount || 0} × ${escapeHtml(capacity.gpuModel || capacity.gpuModels?.[0] || "GPU")} · ${capacity.cpuCores || 0} CPU · ${capacity.memoryGb || 0} GB${capacity.source === "manual_override" ? " :: Manual amendments" : ""}`
        : "Waiting for automatic system detection";
      const workspaceStorage = capacity.workspaceStorage || {};
      const workspaceDiskText = workspaceStorage.allocatableBytes
        ? `${(workspaceStorage.allocatableBytes / 1024 / 1024 / 1024).toFixed(1)} GiB Scheduler . ${workspaceStorage.mountPoint || workspaceStorage.path || "Working directory"}`
        : "Waiting for disk detection.";
      const discovery = item.discovery || {};
      const discoveryText = isSsh
        ? [discovery.hostname, discovery.os].filter(Boolean).join(" · ")
        : discovery.nodeCount !== undefined ? `${discovery.readyNodeCount || 0} / ${discovery.nodeCount || 0} Node Ready` : "To connect clusters";
      const gateway = items.find((candidate) => candidate.id === item.connection?.sshGatewayResourceId);
      return html`<article class="resource-endpoint-card ${typed ? "managed" : "legacy"}">
        <div class="resource-endpoint-head"><span class="resource-type-icon ${isSsh ? "ssh" : "k8s"}">${isSsh ? "SSH" : item.resourceType === "kubernetes_cluster" ? "K8s" : "GPU"}</span><div><h3>${escapeHtml(item.name)}</h3><p>${escapeHtml(endpoint || "Connection parameters not yet configured")}</p></div><span class="status-pill ${statusClass}">${escapeHtml(item.status === "unchecked" ? "Unchecked" : item.status)}</span></div>
        <div class="resource-endpoint-facts"><span><small>Type</small><b>${msg(typeLabel)}</b></span><span><small>Resource allocation</small><b>${typed ? capacityText : escapeHtml(item.detail)}</b></span>${isSsh ? html`<span><small>Workspace disk</small><b>${escapeHtml(workspaceDiskText)}</b></span>` : ""}<span><small>Discovery summary</small><b>${escapeHtml(typed ? discoveryText || "Waiting for automatic system detection" : item.scope)}</b></span><span><small>Authentication reference</small><code>${escapeHtml(item.credentialRef || "Example data, no connection configuration")}</code></span></div>
        ${typed ? html`<p class="form-help">Last detected: ${escapeHtml(item.lastCheckedAt ? formatTime(item.lastCheckedAt) : "Not yet detected")} (not real-time) ${!isSsh ? ` • Access modalities: ${escapeHtml(gateway ? `SSH Gateway ${gateway.name}` : "Direct Kubernetes API access")}` : ""}</p>` : ""}
        ${item.resourceType === "kubernetes_cluster" ? html`<p class="form-help"><button class="ghost-button" data-action="resource-prepare" data-resource-id="${escapeHtml(item.id)}">Prepare execution namespace</button> Only the configuration ${escapeHtml(item.connection?.namespace || "default")} namespace is created; no changes are made to existing namespaces or RBACs.</p>` : ""}
        <div class="resource-endpoint-actions">${typed ? html`<button data-action="resource-edit" data-resource-id="${escapeHtml(item.id)}">Edit</button><button data-action="resource-check" data-resource-id="${escapeHtml(item.id)}">${englishStatus(item.status) === "Awaiting discovery" ? msg("Discover") : msg("Rediscover")}</button><button class="danger-inline" data-action="resource-delete" data-resource-id="${escapeHtml(item.id)}" data-resource-name="${escapeHtml(item.name)}">Delete</button>` : html`<span>Create a connected resource through access to computing resources</span>`}<button data-action="item-agent" data-center="resource" data-item="${escapeHtml(item.name)}">Ask Resource Assistant</button></div>
      </article>`;
    }).join("") : html`<div class="source-empty">No computing resources have been added. You can access the SSH developer or Kubernetes cluster.</div>`}</div>
  </section>`;
}

function renderStorageResourceInventory(backends) {
  const providerNames = new Map((state.model.storageProviders || []).map((provider) => [provider.id, provider.name]));
  return html`<section class="card">
    <div class="card-head"><div><h2>Storage resources</h2><p>S3-compatible object storage for datasets, assets, and run artifacts</p></div><button class="ghost-button" data-action="open-storage-backend">Add storage resource</button></div>
    <div class="storage-backend-list">${backends.length ? backends.map((backend) => {
      const statusLabel = { ready: "Configuration valid", ready_with_warning: "Credentials unresolved", unchecked: "Unchecked" }[backend.status] || backend.status;
      const performance = backend.profile?.observed?.performance || {};
      const performanceLabel = performance.status === "measured"
        ? `${performance.readThroughputMbps || 0} Mbps Read. ${performance.latencyMs || 0} ms`
        : "Not benchmarked";
      return html`<article class="storage-backend-card ${backend.isDefault ? "active" : ""}">
        <div class="storage-backend-head"><div class="source-icon">OBJ</div><div><h3>${escapeHtml(backend.name)} ${backend.isDefault ? html`<span class="tag green">Default</span>` : ""}</h3><p>${escapeHtml(providerNames.get(backend.provider) || backend.provider)} · ${escapeHtml(backend.endpoint)}</p></div><span class="status-pill ${backend.status === "ready" ? "Healthy" : backend.status === "unchecked" ? "queued" : "Warning"}">${msg(statusLabel)}</span></div>
        <div class="storage-backend-meta"><div><span>Resource type</span><b>Object Storage. ${escapeHtml(backend.provider)}</b></div><div><span>Bucket</span><code>${escapeHtml(backend.bucket)}</code></div><div><span>Dataset path</span><code>${escapeHtml(storageRoute(backend, "datasets"))}</code></div><div><span>Asset path</span><code>${escapeHtml(storageRoute(backend, "assets"))}</code></div><div><span>Region</span><b>${escapeHtml(backend.region || "-")}</b></div><div><span>Performance</span><b>${escapeHtml(performanceLabel)}</b></div></div>
        <button data-action="storage-backend-credentials" data-backend-id="${escapeHtml(backend.id)}">Configure credentials</button>
        <div class="storage-backend-actions"><button data-action="storage-backend-check" data-backend-id="${escapeHtml(backend.id)}">Check configuration</button><button class="danger-inline" data-action="storage-backend-delete" data-backend-id="${escapeHtml(backend.id)}" data-backend-name="${escapeHtml(backend.name)}" data-backend-default="${backend.isDefault ? "true" : "false"}">Delete</button><button class="primary-inline" data-action="storage-backend-activate" data-backend-id="${escapeHtml(backend.id)}" ${backend.isDefault ? "disabled" : ""}>${backend.isDefault ? msg("Current default") : msg("Set as default")}</button></div>
      </article>`;
    }).join("") : html`<div class="source-empty">No S3-compatible storage resources have been added.</div>`}</div>
  </section>`;
}

function renderCenter() {
  if(['asset','scenario'].includes(state.centerId)){
    assetLibrary?.dispose();setText(breadcrumb,'Assets & Scenes');
    page.innerHTML='<div class="asset-library-root"></div>';
    assetLibrary=mountAssetLibrary(page.firstElementChild,{api,apiBase:API_BASE,escapeHtml,initialTab:state.centerId==='scenario'?'scene':'asset',onTabChange:tab=>{state.centerId=tab==='scene'?'scenario':'asset';syncNavigation();},onChanged:async()=>{state.model=await api('/api/bootstrap');},openAssistant:center=>openAgent(center)});
    return;
  }
  const center = state.model.centers.find((item) => item.id === state.centerId);
  const allItems = state.model.items[center.id] || [];
  const directory = center.id === 'data' ? datasetDirectory.read(state.datasetCatalogFilter,state.search,state.datasetTagFilter) : null;
  const items = directory ? directory.items : filteredItems(allItems);
  setText(breadcrumb, center.name);
  const stats = centerStats(center.id, allItems);
  page.innerHTML = html`
    <div class="page-head">
      <div><span class="eyebrow">${escapeHtml(center.objectType)}</span><h1>${msg(center.name)}</h1><p>${msg(center.description)}</p></div>
      <div class="head-actions">${center.id === "resource" ? html`<button class="ghost-button" data-action="open-execution">New execution task</button>` : ""}${center.id === "data" ? html`<button class="ghost-button" data-action="browse-workflows">Tasks & Workflows →</button>` : ""}${center.id === "simulation" ? html`<button class="ghost-button" data-action="open-simulator">Add runtime</button>` : ""}<button class="primary-button" data-action="create" data-center="${center.id}">${msg(center.actionLabel)}</button></div>
    </div>
    <section class="center-stats">${stats.map((stat) => html`<article class="mini-stat"><span>${msg(stat.label)}</span><b>${msg(stat.value)}</b></article>`).join("")}</section>
    ${center.id === "simulation" ? html`<div class="sim-registry-stack">${renderSimulatorRegistry()}</div>` : ""}
    <div class="center-layout">
      <div class="stack">
        ${center.id === "resource" ? `${renderResourceInventory(items)}${renderStorageResourceInventory(state.model.storageBackends || [])}` : html`<section class="card">
          <div class="card-head"><div><h2>${center.id === "data" ? msg("Datasets") : msg("Recent objects and runs")}</h2><p>${center.id === "data" ? msg("Click a name for details, preview data, or choose Process to open Tasks & Workflows.") : msg("Manage definitions, validation and run status")}</p></div><span class="tag" style="color:${center.color}">${escapeHtml(center.objectType)}</span></div>
          ${center.id === "data" ? renderTagFilter(allItems, state.datasetTagFilter, directory.total) + renderCatalogFilter(state.datasetCatalogFilter) : ""}
          <div class="table-wrap">
            <table aria-label="${center.id === "data" ? "Dataset catalog" : "Object catalog"}"><thead><tr><th>Name</th><th>Version / ID</th><th>${center.id === "data" ? msg("Lifecycle") : msg("Status")}</th><th>${center.id === "data" ? msg("Description") : msg("Details")}</th><th>${center.id === "data" ? msg("Source URI") : msg("Scope")}</th><th>Updated</th><th>${center.id === "data" ? msg("Actions") : ""}</th></tr></thead>
            <tbody>${items.length ? items.map((item) => html`<tr><td>${center.id === "data" ? html`${renderDatasetName(item)}<small class="dataset-row-meta">${escapeHtml(item.id)}</small>${renderDatasetTags(item)}` : html`<b>${escapeHtml(item.name)}</b>`}</td><td>${escapeHtml(item.version)}</td><td><span class="status-pill ${escapeHtml(center.id === "data" ? item.lifecycle : item.status)}">${msg(center.id === "data" ? lifecycleLabel(item) : item.status)}</span></td><td>${escapeHtml(center.id === "data" ? descriptionExcerpt(item) : item.detail)}</td><td class="dataset-source-cell">${escapeHtml(center.id === "data" ? item.sourceUri : item.scope)}</td><td>${formatTime(item.updatedAt)}</td><td>${renderItemActions(center.id, item)}</td></tr>`).join("") : html`<tr><td colspan="7"><div class="empty-state">No matching objects</div></td></tr>`}</tbody></table>
          </div>
          ${directory ? renderCatalogPagination(directory) : ''}
        </section>`}
        ${center.id === "resource" ? html`<section class="card"><div class="card-head"><div><h2>Execution tasks</h2><p>Remote status syncs in the background; open details for logs and reports</p></div></div>${renderRuns(state.model.runs.filter(run => run.config?.executor))}</section>` : ""}
        ${center.id === "data" ? renderMediaCard() : ""}
        ${center.id === "training" ? renderPolicyRegistry() : ""}
        ${renderDomainReadiness(center.id, allItems)}
        ${["simulation", "training", "evaluation"].includes(center.id) ? html`<section class="card"><div class="card-head"><div><h2>Linked runs</h2><p>Refresh to load the latest server-side run status</p></div><button class="ghost-button" data-action="refresh">Refresh</button></div><div class="run-list">${renderRuns(state.model.runs.filter((run) => run.type === center.id))}</div></section>` : ""}
      </div>
      <aside class="stack">
        <section class="card agent-card">
          <div class="card-head"><div><span class="eyebrow">AI Assistant</span><h2>${msg(center.assistantName)}</h2></div><span class="tag">Controlled tools</span></div>
          <p>${msg(center.assistantIntro)}</p><div class="prompt-example">“${escapeHtml(prompts[center.id])}”</div>
          <button data-action="open-agent" data-center="${center.id}">Open ${msg(center.assistantName)}</button>
        </section>
        <section class="card">
          <div class="card-head"><div><h2>Main capabilities</h2><p>Planned capabilities (not all implemented)</p></div></div>
          <div class="capability-list">${capabilities[center.id].map(([number, title, text]) => html`<div class="capability"><span>${number}</span><div><b>${msg(title)}</b><small>${escapeHtml(text)}</small></div></div>`).join("")}</div>
        </section>
      </aside>
    </div>`;
}

function renderPipelinePreflight(preflight) {
  if (!preflight) return "";
  const labels = { passed: "It's through.", blocked: "Block.", unverified: "Unverified" };
  return html`<section class="reader-plan"><b>Pre-execution. ${preflight.ready ? msg("Ready") : msg("Not yet.")}</b><small>${escapeHtml(preflight.checkedAt || "")} Unexecuted reasoning</small><ul>${(preflight.checks || []).map((c) => html`<li><b>${escapeHtml(labels[c.status] || c.status)}</b> · ${escapeHtml(c.message)}</li>`).join("")}</ul><span>Sampling scheme: Up to ${Number(preflight.sample?.maxClips || 1)} segment video, each ${Number(preflight.sample?.maxSeconds || 10)} second, ${Number(preflight.sample?.maxFrames || 300)} frame</span><button type="button" data-action="preview-dataset" data-dataset-id="${escapeHtml(preflight.sourceDatasetId)}">Check source / preview sample</button></section>`;
}

function renderLegacyProcessingPlans(datasetId = "") {
  const pipelines = filteredItems(state.model.dataPipelines || []).filter(pipeline => !datasetId || pipeline.sourceDatasetId === datasetId || pipeline.outputDatasetId === datasetId || (state.model.runs || []).some(run => run.config?.pipelineId === pipeline.id && taskUsesDataset(run, datasetId)));
  return html`<section class="card"><div class="card-head"><div><h2>Legacy processing drafts</h2><p>The original descriptive scheme is kept here, is not enforceable Pipeline, nor does it represent the generation of data sets.</p></div><span class="tag">${pipelines.length} Division</span></div>
    <div class="pipeline-run-list">${pipelines.length ? pipelines.map((pipeline) => { const summary = pipelineRuns(pipeline, state.model.runs || []); const runs = summary.history; const latest = summary.latest; return html`<article class="pipeline-run">
      <div class="pipeline-run-head"><div><b>${escapeHtml(pipeline.name)}</b><small>${escapeHtml(pipeline.templateName)}</small></div><span class="status-pill ${escapeHtml(summary.status)}">${escapeHtml(summary.label)}</span></div>
      <div class="lineage-flow"><span>${escapeHtml(pipeline.sourceDatasetName)}</span><i>→</i><strong>${escapeHtml(pipeline.outputDatasetName)}</strong></div>
      ${pipeline.modelSpec?.name ? html`<div class="reader-plan"><b>${escapeHtml(pipeline.modelSpec.name)} · ${escapeHtml(pipeline.modelSpec.task)}</b><span>${escapeHtml(pipeline.resourceBinding?.resourceName || "Waiting for computing resources to match")} · ${(pipeline.modelSpec.outputs || []).map(escapeHtml).join("、")}</span></div>` : ""}
      <div class="pipeline-steps">${(pipeline.steps || []).map((step, index) => html`<span><i>${index + 1}</i>${escapeHtml(step)}</span>`).join("")}</div>
      <div data-pipeline-check-result="${escapeHtml(pipeline.id)}">${renderPipelinePreflight(pipeline.preflight)}</div>
      <div class="run-actions"><button class="row-link" data-action="pipeline-reuse" data-pipeline-id="${escapeHtml(pipeline.id)}">Convert to code draft</button><button class="row-link" data-action="pipeline-check" data-pipeline-id="${escapeHtml(pipeline.id)}">Check missing capabilities</button><button class="row-link" data-action="run-detail" data-run-id="${escapeHtml(latest?.id || pipeline.runId)}">Historical task details</button></div>
      <details class="pipeline-history"><summary>Define v ${Number(pipeline.definition?.revision || 1)} . ${runs.length} Run / Try again . ${summary.activeCount} Unfinished</summary>${runs.map(run => html`<button class="row-link" data-action="run-detail" data-run-id="${escapeHtml(run.id)}">${escapeHtml(run.id)} · ${msg(runStatusLabel(run))} · ${escapeHtml(run.createdAt || "")}</button>`).join("")}</details>
    </article>`; }).join("") : html`<div class="source-empty">There is no matching historical processing draft. Natural language is only an intermediate process to generate code.</div>`}</div>
  </section>`;
}

function renderMediaCard() {
  return html`<section class="card"><div class="card-head"><div><h2>Local image / video preview</h2><p>Preview local files without uploading; the desktop client shares this viewer</p></div><button class="ghost-button" data-action="pick-media">Choose file</button></div><div class="media-preview" id="media-preview"><div class="media-placeholder"><div>▧</div><b>Choose an image or video to preview</b><small>Supports the browser decodeable image/* and video/*</small></div></div></section>`;
}

function renderSettings() {
  setText(breadcrumb, "Settings");
  const backends = state.model.storageBackends || [];
  const active = state.model.activeStorageBackend;
  const runtime = state.model.objectStorage || {};
  const metadataDatabase = state.model.activeMetadataDatabase || {};
  const metadataDatabases = state.model.metadataDatabases || [];
  const providerNames = new Map((state.model.storageProviders || []).map((provider) => [provider.id, provider.name]));
  const ready = backends.filter((backend) => backend.status === "ready").length;
  page.innerHTML = html`
    <div class="page-head">
      <div><span class="eyebrow">Platform Configuration</span><h1>Settings</h1><p>Configure default storage, purpose-specific paths and credential references for datasets, assets and artifacts.</p></div>
      <div class="head-actions"><button class="ghost-button" data-action="open-agent" data-center="settings">Ask Settings Assistant</button><button class="primary-button" data-action="open-storage-backend">Add storage backend</button></div>
    </div>
    <section class="card language-settings"><div><span class="eyebrow">Preferences</span><h2>Interface language</h2><p>English is the default. Changes are saved automatically in this browser and retained after reopening.</p><small>Dataset names, user descriptions and pipeline code stay unchanged.</small></div><label class="field"><span>Language preference</span><select data-locale-select aria-label="Interface language"><option value="en" ${getLocale() === 'en' ? 'selected' : ''}>English</option><option value="zh-CN" ${getLocale() === 'zh-CN' ? 'selected' : ''}>Simplified Chinese</option></select><small>This browser</small></label></section>
    <section class="center-stats">
      <article class="mini-stat"><span>Configured backends</span><b>${backends.length}</b></article>
      <article class="mini-stat"><span>Checks passed</span><b>${ready}</b></article>
      <article class="mini-stat"><span>Default storage</span><b class="compact-value">${escapeHtml(active?.name || "Environment fallback")}</b></article>
      <article class="mini-stat"><span>Runtime credentials</span><b class="compact-value ${runtime.configured ? "healthy-text" : "warning-text"}">${runtime.configured ? msg("Resolved") : msg("Unresolved")}</b></article>
    </section>
    <div class="settings-layout">
      <div class="stack">
        <div id="plugin-management-root"></div>
        <section class="card assistant-runtime-card"><div class="card-head"><div><span class="eyebrow">Assistant Runtime</span><h2>Shared assistant runtime</h2><p>Domain assistants share a runtime with independent instructions, skills and context policies</p></div><button data-action="open-assistant-runtime">Configure assistant runtime</button></div><div class="assistant-runtime-summary"><div><span>Current runtime</span><b>${escapeHtml(state.model.assistantRuntime?.runtimeName || "Built-in assistant")}</b><small>${escapeHtml(state.model.assistantRuntime?.provider || "builtin")}${state.model.assistantRuntime?.model ? ` · ${escapeHtml(state.model.assistantRuntime.model)}` : ""}</small></div><div><span>Domain profiles</span><b>${Object.keys(state.model.assistantRuntime?.profiles || {}).length} configured</b><small>Independent instructions, skills and context scope</small></div><div><span>Online execution</span><b>${state.model.assistantRuntime?.remoteExecutionImplemented ? msg("Enabled") : msg("Not enabled")}</b><small>Configuring an endpoint does not send business data</small></div></div></section>
        <section class="card"><div class="card-head"><div><h2>Execution environment</h2><p>Images are persisted and frozen when tasks are created; arbitrary assistant-generated commands are not accepted</p></div><button data-action="open-execution-runtime">Configure execution images</button></div><div class="reader-plan"><b>K8s worker image</b><code>${escapeHtml(state.model.executionRuntime?.workerImage || "Not configured")}</code><b>HaWoR diagnostic image</b><code>${escapeHtml(state.model.executionRuntime?.haworImage || "Not configured")}</code><small>Source of configuration: ${escapeHtml(state.model.executionRuntime?.source || "Default")} . Mirror availability still needs to be validated in specific resources</small></div></section>
        <section class="card"><div class="card-head"><div><h2>Operator catalog</h2><p>Executable capabilities come from the operator catalog. Diagnostics are not inference and do not publish derived datasets.</p></div></div><div class="reader-plan">${(state.model.executionOperators?.operators || []).map(operator => html`<article><b>${escapeHtml(operator.name)} · v${escapeHtml(operator.version)}</b><p>${escapeHtml(operator.description)}</p><code>${escapeHtml(operator.id)}</code><p>${escapeHtml(operator.resourceTypes.map(type => type === "ssh_machine" ? "SSH machine" : "K8s cluster").join(" / "))} . Maximum ${escapeHtml(operator.timeoutSeconds)} seconds ${msg(operator.publishesDataset ? 'Output: capture artifacts, explicitly published after verification' : 'Output: diagnostic report')}</p></article>`).join("") || "The algorithm directory has not been loaded"}</div></section>
        <section class="card metadata-database-card">
          <div class="card-head"><div><h2>Metadata database</h2><p>Structured metadata for dataset cards, asset indexes, lineage, settings and runs</p></div><button class="ghost-button" data-action="open-metadata-database">Configure database</button></div>
          <div class="metadata-active"><span class="source-icon">SQL</span><div><b>${escapeHtml(metadataDatabase.name || "SQLite Default Metadata")}</b><code>${escapeHtml(metadataDatabase.location || "var/data/openphysicalai.db")}</code></div><span class="tag green">Active · ${escapeHtml(metadataDatabase.provider || "sqlite")}</span></div>
          <div class="routing-note"><b>Startup source</b><span>${escapeHtml(metadataDatabase.source || "default")}. SQLite default location is <code>var/data/openphysicalai.db</code>; a production environment can be configured for PostgreSQL.</span></div>
          ${metadataDatabases.length ? html`<div class="metadata-pending-list">${metadataDatabases.map((database) => html`<div><span><b>${escapeHtml(database.name)}</b><small>${escapeHtml(database.provider === "sqlite" ? database.sqlitePath : `${database.host}:${database.port}/${database.database}`)}</small></span><span class="tag ${database.status === "active" ? "green" : "orange"}">${msg(database.status === "active" ? "Active" : database.status === "environment_override" ? "Environment override" : "Effective after restart")}</span></div>`).join("")}</div>` : ""}
        </section>
        <section class="card active-storage-card">
          <div class="card-head"><div><h2>Default platform storage</h2><p>Route datasets, assets and simulation, training and evaluation outputs by purpose</p></div><span class="tag ${active ? "green" : "orange"}">${active ? msg("Settings") : "Environment fallback"}</span></div>
          <div class="active-storage-grid"><div><span>Provider</span><b>${escapeHtml(providerNames.get(runtime.provider) || runtime.provider || "Not configured")}</b></div><div><span>Endpoint</span><code>${escapeHtml(runtime.endpoint || "-")}</code></div><div><span>Dataset prefix</span><code>${escapeHtml(runtime.bucket || "-")} / ${escapeHtml(storageRoute(runtime, "datasets"))}</code></div><div><span>Asset prefix</span><code>${escapeHtml(runtime.bucket || "-")} / ${escapeHtml(storageRoute(runtime, "assets"))}</code></div><div><span>Region</span><b>${escapeHtml(runtime.region || "-")}</b></div><div><span>Signing / addressing</span><b>${escapeHtml(runtime.signingProtocol || "aws-sigv4")} · ${escapeHtml(runtime.addressingStyle || "path")}</b></div></div>
          <div class="routing-note"><b>Security boundary</b><span>SQL stores endpoints, buckets, prefixes and credential references. Secrets are resolved by the service runtime.</span></div>
        </section>
        <section class="card">
          <div class="card-head"><div><h2>Storage backend configuration</h2><p>Configure multiple backends with one active platform default</p></div><button class="ghost-button" data-action="open-storage-backend">Add configuration</button></div>
          <div class="storage-backend-list">${backends.length ? backends.map((backend) => {
            const statusLabel = { ready: "Configuration valid", ready_with_warning: "Credentials unresolved", unchecked: "Unchecked" }[backend.status] || backend.status;
            return html`<article class="storage-backend-card ${backend.isDefault ? "active" : ""}">
              <div class="storage-backend-head"><div class="source-icon">OBJ</div><div><h3>${escapeHtml(backend.name)} ${backend.isDefault ? html`<span class="tag green">Default</span>` : ""}</h3><p>${escapeHtml(providerNames.get(backend.provider) || backend.provider)} · ${escapeHtml(backend.endpoint)}</p></div><span class="status-pill ${backend.status === "ready" ? "Healthy" : backend.status === "unchecked" ? "queued" : "Warning"}">${msg(statusLabel)}</span></div>
              <div class="storage-backend-meta"><div><span>Dataset path</span><code>${escapeHtml(backend.bucket)} / ${escapeHtml(storageRoute(backend, "datasets"))}</code></div><div><span>Asset path</span><code>${escapeHtml(backend.bucket)} / ${escapeHtml(storageRoute(backend, "assets"))}</code></div><div><span>Region · Signing</span><b>${escapeHtml(backend.region)} · ${escapeHtml(backend.signingProtocol || "aws-sigv4")}</b></div><div><span>Credential reference</span><code>${escapeHtml(backend.credentialRef || "Run-time IAM")}</code></div></div>
              <button data-action="storage-backend-credentials" data-backend-id="${escapeHtml(backend.id)}">Configure credentials</button>
              <div class="storage-backend-actions"><button data-action="storage-backend-check" data-backend-id="${escapeHtml(backend.id)}">Check configuration</button><button class="danger-inline" data-action="storage-backend-delete" data-backend-id="${escapeHtml(backend.id)}" data-backend-name="${escapeHtml(backend.name)}" data-backend-default="${backend.isDefault ? "true" : "false"}">Delete</button><button class="primary-inline" data-action="storage-backend-activate" data-backend-id="${escapeHtml(backend.id)}" ${backend.isDefault ? "disabled" : ""}>${backend.isDefault ? msg("Current default") : msg("Set as default")}</button></div>
            </article>`;
          }).join("") : html`<div class="source-empty">No storage backend has been created at the configuration centre. The service-end environment variable continues to be used as a back-up configuration.</div>`}</div>
        </section>
      </div>
      <aside class="stack">
        <section class="card">
          <div class="card-head"><div><h2>Storage routing</h2><p>Separate objects and lifecycles within a bucket</p></div><span class="tag blue">Routing</span></div>
          <div class="storage-routing-list"><div><code>${escapeHtml(storageRoute(runtime, "datasets"))}/</code><span>Source and pipeline-derived datasets</span></div><div><code>${escapeHtml(storageRoute(runtime, "assets"))}/</code><span>Robots, scenes, USD, URDF and 3DGS</span></div><div><code>${escapeHtml(storageRoute(runtime, "simulation"))}/</code><span>Simulation data and videos</span></div><div><code>${escapeHtml(storageRoute(runtime, "training"))}/</code><span>Training checkpoints and logs</span></div><div><code>${escapeHtml(storageRoute(runtime, "evaluation"))}/</code><span>Evaluation results and reports</span></div><div><code>${escapeHtml(storageRoute(runtime, "previews"))}/</code><span>Thumbnails, video proxies and indexes</span></div></div>
        </section>
        <section class="card agent-card"><div class="card-head"><div><span class="eyebrow">AI Assistant</span><h2>Settings Assistant</h2></div><span class="tag">Controlled tools</span></div><p>Check capacity, paths, lifecycles and security, and propose auditable storage routing.</p><div class="prompt-example">“${escapeHtml(prompts.settings)}”</div><button data-action="open-agent" data-center="settings">Open Settings Assistant</button></section>
      </aside>
    </div>`;
  pluginManager = mountPlugins(document.querySelector('#plugin-management-root'), {api, escapeHtml});
}

function render() {
  assetLibrary?.dispose();assetLibrary=null;
  datasetMenu.close();
  pluginManager?.dispose(); pluginManager = null;
  syncNavigation();
  if (state.page === "overview") renderOverview();
  else if (state.page === "settings") renderSettings();
  else if (state.page === "workflows") workflowUI.render();
  else renderCenter();
}

function isInteracting() {
  return Boolean(document.querySelector("dialog[open], details[open]"))
    || agentDrawer.classList.contains("open") || datasetMenu.isOpen();
}

async function refresh({ quiet = false, background = false } = {}) {
  try {
    state.model = await api("/api/bootstrap");
    // A menu may have opened while the request was in flight. Keep its focus and state.
    if (background && isInteracting()) return;
    document.querySelector("#server-dot").classList.add("online");
    setText(document.querySelector("#server-label"), "Running");
    if (!navHost.children.length) renderNavigation();
    if (state.page === "workflows") await workflowUI.load();
    datasetDirectory.invalidate();
    render();
    if (!quiet) toast("Data refreshed");
  } catch (error) {
    setText(document.querySelector("#server-label"), "Offline");
    toast(error.message, "error");
    if (!state.model) page.innerHTML = html`<div class="loading-state"><p>Cannot connect to the local service</p><button class="primary-button" data-action="refresh">Retry</button></div>`;
  }
}

function navigate(pageName, centerId) {
  state.page = pageName;
  const hash = pageName === "workflows" ? "#workflows" : "";
  if (window.location.hash !== hash) window.history.replaceState(null, "", `${window.location.pathname}${window.location.search}${hash}`);
  if (centerId) state.centerId = centerId;
  state.search = "";
  document.querySelector("#global-search").value = "";
  state.selectedItem = null;
  document.querySelector("#sidebar").classList.remove("open");
  render();
}

function openCreate(centerId) {
  if (centerId === "data") {
    datasetMethodDialog.showModal();
    return;
  }
  if (centerId === "resource") {
    openResourceDialog();
    return;
  }
  openManualCreate(centerId);
}

function openResourceDialog(resource = null) {
  resourceForm.reset();
  state.editingResourceId = resource?.id || null;
  resourceForm.elements.resourceType.disabled = false;
  resourceForm.elements.resourceType.value = resource?.resourceType || "ssh_machine";
  resourceForm.elements.port.value = "22";
  resourceForm.elements.workspaceRoot.value = "/workspace";
  resourceForm.elements.sshGatewayResourceId.innerHTML = html`<option value="">Direct connection (no gateway)</option>` + (state.model.items.resource || []).filter((r) => r.resourceType === "ssh_machine").map((r) => html`<option value="${escapeHtml(r.id)}">${escapeHtml(r.name)}</option>`).join("");
  toggleResourceType();
  setText(document.querySelector("#resource-dialog-title"), resource ? "Edit compute resource" : "Add compute resource");
  if (resource) {
    const connection = resource.connection || {};
    const capacity = resource.capacityOverride || resource.capacity || {};
    resourceForm.elements.name.value = resource.name || "";
    if (resource.resourceType === "ssh_machine") {
      resourceForm.elements.host.value = connection.host || "";
      resourceForm.elements.port.value = connection.port || 22;
      resourceForm.elements.username.value = connection.username || "";
      resourceForm.elements.workspaceRoot.value = connection.workspaceRoot || "/workspace";
      resourceForm.elements.jumpHost.value = connection.jumpHost || "";
      resourceForm.elements.authMethod.value = !resource.credentialRef || resource.credentialRef === "ssh-config://default"
        ? "ssh_config"
        : resource.credentialRef === "ssh-agent://default" ? "ssh_agent" : "private_key";
    } else {
      resourceForm.elements.apiServer.value = connection.apiServer || "";
      resourceForm.elements.context.value = connection.context || "";
      resourceForm.elements.namespace.value = connection.namespace || "default";
      resourceForm.elements.sshGatewayResourceId.value = connection.sshGatewayResourceId || "";
      resourceForm.elements.imagePullSecrets.value = (connection.imagePullSecrets || []).join(", ");
      resourceForm.elements.authMethod.value = "kubeconfig_reference";
    }
    toggleResourceAuth();
    resourceForm.elements.credentialRef.value = resource.credentialRef || "";
    resourceForm.elements.manualCapacityOverride.checked = Boolean(resource.capacityOverride);
    resourceForm.elements.gpuCount.value = Number.isFinite(Number(capacity.gpuCount)) ? capacity.gpuCount : "";
    resourceForm.elements.gpuModels.value = (capacity.gpuModels || []).join(", ");
    resourceForm.elements.cpuCores.value = Number.isFinite(Number(capacity.cpuCores)) ? capacity.cpuCores : "";
    resourceForm.elements.memoryGb.value = Number.isFinite(Number(capacity.memoryGb)) ? capacity.memoryGb : "";
    resourceForm.elements.resourceType.disabled = true;
  }
  toggleManualCapacityOverride();
  resourceDialog.showModal();
}

function toggleManualCapacityOverride() {
  const enabled = resourceForm.elements.manualCapacityOverride.checked;
  document.querySelector("#manual-capacity-fields").classList.toggle("disabled-fields", !enabled);
  ["gpuCount", "gpuModels", "cpuCores", "memoryGb"].forEach((name) => {
    resourceForm.elements[name].disabled = !enabled;
    resourceForm.elements[name].required = enabled && name !== "gpuModels";
  });
}

function toggleResourceType() {
  const isSsh = resourceForm.elements.resourceType.value === "ssh_machine";
  document.querySelector("#resource-ssh-fields").hidden = !isSsh;
  document.querySelector("#resource-kubernetes-fields").hidden = isSsh;
  ["host", "username"].forEach((name) => { resourceForm.elements[name].required = isSsh; });
  ["namespace"].forEach((name) => { resourceForm.elements[name].required = !isSsh; });
  const auth = resourceForm.elements.authMethod;
  auth.innerHTML = isSsh
    ? html`<option value="ssh_config">Local SSH defaults</option><option value="private_key">SSH private key</option><option value="ssh_agent">System SSH agent</option>`
    : html`<option value="kubeconfig_upload">Upload kubeconfig</option><option value="kubeconfig_reference">Reference kubeconfig</option>`;
  resourceForm.elements.credentialRef.value = isSsh ? "ssh-config://default" : "env://K8S_CLUSTER";
  document.querySelector("#resource-credential-help").textContent = isSsh
    ? "Default use of this machine ~/.ssh/config, SSH Agent and default keys; it can also specify file:// or env://private key references."
    : "Upload a kubeconfig or provide a file:// reference to an absolute path or env://K8S_CLUSTER. The platform discovers node resources.";
  toggleResourceAuth();
}

function toggleResourceAuth() {
  const auth = resourceForm.elements.authMethod.value;
  const credentialField = document.querySelector("#resource-credential-reference-field");
  const uploadField = document.querySelector("#resource-kubeconfig-upload-field");
  const credentialInput = resourceForm.elements.credentialRef;
  const uploadInput = resourceForm.elements.kubeconfigFile;
  const uploadsKubeconfig = auth === "kubeconfig_upload";
  const usesDefaultSshConfig = auth === "ssh_config";
  credentialField.hidden = uploadsKubeconfig || usesDefaultSshConfig;
  uploadField.hidden = !uploadsKubeconfig;
  credentialInput.required = !uploadsKubeconfig && !usesDefaultSshConfig;
  uploadInput.required = uploadsKubeconfig;
  if (usesDefaultSshConfig) resourceForm.elements.credentialRef.value = "ssh-config://default";
  if (auth === "ssh_agent") resourceForm.elements.credentialRef.value = "ssh-agent://default";
  if (auth === "private_key" && (resourceForm.elements.credentialRef.value.startsWith("ssh-agent://") || resourceForm.elements.credentialRef.value.startsWith("ssh-config://"))) resourceForm.elements.credentialRef.value = "env://DEV_MACHINE";
}

function optionHtml(items, emptyLabel = "Select an option") {
  return html`<option value="">${msg(emptyLabel)}</option>${items.map((item) => html`<option value="${escapeHtml(item.id)}">${escapeHtml(item.name)} · ${escapeHtml(item.version || item.kind || item.status || "")}</option>`).join("")}`;
}

function prepareCenterOptions() {
  const assets = state.model.items.asset || [];
  const robots = assets.filter((item) => item.assetType === "robot" || assetSearchTerms.robot.test(`${item.name} ${item.detail}`));
  const environments = assets.filter((item) => item.assetType === "environment" || item.assetType === "3dgs" || assetSearchTerms.environment.test(`${item.name} ${item.detail}`));
  const mappings = {
    "robot-assets": [robots.length ? robots : assets, "Select a robot asset"],
    "environment-assets": [environments.length ? environments : assets, "Select an environment asset"],
    datasets: [state.model.items.data || [], "No dataset"],
    scenarios: [state.model.items.scenario || [], "Select a scene version"],
    simulators: [state.model.simulators || [], "Select a simulator"],
    "simulation-runtimes": [state.model.simulationRuntimes || [], "No runtime binding"],
    resources: [(state.model.items.resource || []).filter((item) => item.resourceType), "Match resources automatically"]
  };
  createForm.querySelectorAll("[data-options]").forEach((select) => {
    const [items, emptyLabel] = mappings[select.dataset.options] || [[], "Select an option"];
    select.innerHTML = optionHtml(select.dataset.options === "datasets" ? items.map(item => ({...item, id: datasetRef(item)})) : items, emptyLabel);
  });
}

function setFormValue(form, name, value) {
  // Shared dialogs have duplicate field names in disabled domain fieldsets.
  for (const input of Array.from(form.elements).filter(input => input.name === name && !input.matches(':disabled'))) {
    if (input.type === "checkbox") input.checked = Boolean(value);
    else input.value = ['catalog','artifacts'].includes(name) ? JSON.stringify(value ?? {},null,2) : Array.isArray(value) ? value.join(", ") : value ?? "";
  }
}

function addDatasetTagFilter(tag) {
  if (!tag || state.datasetTagFilter.tags.some(value => tagKey(value) === tagKey(tag))) return;
  state.datasetTagFilter.tags.push(tag);
  state.datasetTagFilter.untagged = false;
  renderCenter();
  document.querySelector('#dataset-tag-select')?.focus();
}

async function openDatasetTags(itemId) {
  const editor = document.querySelector('#dataset-tags-dialog');
  const form = document.querySelector('#dataset-tags-form');
  try {
    const { item } = await api(`/api/datasets/${encodeURIComponent(itemId)}/card`);
    form.dataset.itemId = datasetRef(item);
    form.dataset.revision = item.revision;
    document.querySelector('#dataset-tags-name').textContent = `${item.name} · ${item.version}`;
    form.elements.tags.value = datasetTags(item).join(', ');
    setText(document.querySelector('#dataset-tags-error'), '');
    editor.showModal();
  } catch (error) { toast(error.message, 'error'); }
}

function openManualCreate(centerId, item = null) {
  const center = state.model.centers.find((item) => item.id === centerId);
  createForm.reset();
  state.editingItem = item ? { centerId, id: centerId === "data" ? datasetRef(item) : item.id, revision:item.revision } : null;
  createForm.dataset.center = centerId;
  document.querySelector("#modal-eyebrow").textContent = center.objectType;
  setText(document.querySelector("#modal-title"), item ? 'Edit {0}' : center.actionLabel, item?.name);
  setText(document.querySelector("#modal-submit"), item ? "Save changes" : center.actionLabel);
  document.querySelectorAll(".center-specific-fields").forEach((fieldset) => {
    const active = fieldset.id === `${centerId}-create-fields`;
    fieldset.hidden = !active;
    fieldset.disabled = !active;
  });
  for (const name of ["status","detail","scope"]) {
    const input=createForm.querySelector(`[name="${name}"]`);
    input.disabled=centerId==="data"; input.closest("label").hidden=centerId==="data";
  }
  createForm.elements.version.readOnly=centerId==="data" && !!item;
  if (centerId==="data" && !item) createForm.elements.version.value="v1";
  prepareCenterOptions();
  if (item) Object.entries(item).forEach(([key, value]) => setFormValue(createForm, key, value));
  if(centerId==='data' && item){
    const {schemaVersion,evidence,...attributes}=item.catalog || {};
    createForm.elements.catalog.value=JSON.stringify(attributes,null,2);
    createForm.elements.resources.value=JSON.stringify(item.resources || resourcesFromArtifacts(item.artifacts),null,2);
  }
  if (centerId === 'simulation') syncSimulationBinding();
  dialog.showModal();
}

function syncSimulationBinding(bindRuntime=false) {
  const fields=document.querySelector('#simulation-create-fields');
  const runtimeSelect=fields.querySelector('[name="runtimeId"]');
  const engineSelect=fields.querySelector('[name="simulatorId"]');
  const resourceSelect=fields.querySelector('[name="resourceId"]');
  const selected=runtimeSelect.value;
  const runtimes=(state.model.simulationRuntimes || []).filter(r=>r.engineId===engineSelect.value);
  runtimeSelect.innerHTML=optionHtml(runtimes,'No runtime binding');
  if(runtimes.some(r=>r.id===selected)) runtimeSelect.value=selected;
  if(bindRuntime) {
    const runtime=runtimes.find(r=>r.id===runtimeSelect.value);
    if(runtime) resourceSelect.value=runtime.resourceId;
  }
}
document.querySelector('#simulation-create-fields').addEventListener('change',event=>{
  if(['simulatorId','runtimeId'].includes(event.target.name)) syncSimulationBinding(event.target.name==='runtimeId');
});

function openDatasetUriDialog() {
  datasetUriForm.reset();
  const backends = state.model.storageBackends || [];
  document.querySelector("#dataset-uri-storage-backend").innerHTML = html`<option value="">Match by bucket / unlinked</option>${backends.map((backend) => html`<option value="${escapeHtml(backend.id)}">${escapeHtml(backend.name)} · ${escapeHtml(backend.bucket)}</option>`).join("")}`;
  datasetUriDialog.showModal();
}

async function submitDatasetUri(event) {
  event.preventDefault();
  const button = document.querySelector("#dataset-uri-submit");
  const payload = Object.fromEntries(new FormData(datasetUriForm).entries());
  button.disabled = true;
  setText(button, "Registering a managed dataset…");
  try {
    parseCatalogFields(payload);
    parseResources(payload);
    const result = await api("/api/datasets/adopt-uri", { method: "POST", body: JSON.stringify(cardPatch(payload)) });
    datasetUriDialog.close();
    toast(result.created ? `${result.item.name} A new version of the data centre record is in place.` : `${result.item.name} has been Narrated, no duplicates created`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Register managed dataset");
  }
}

function openStorageBackendDialog() {
  storageBackendForm.reset();
  document.querySelector("#storage-backend-provider").innerHTML = (state.model.storageProviders || [])
    .map((item) => html`<option value="${item.id}">${msg(item.name)}</option>`)
    .join("");
  storageBackendForm.elements.prefix.value = "openphysicalai";
  storageBackendForm.elements.setDefault.checked = true;
  applyStorageProviderPreset({ resetRegion: true, forceEndpoint: true });
  updateStoragePrefixPreview();
  storageBackendDialog.showModal();
}

const storageCredentialsDialog = document.querySelector("#storage-credentials-dialog");
const executionRuntimeDialog = document.querySelector("#execution-runtime-dialog");
const executionRuntimeForm = document.querySelector("#execution-runtime-form");
const assistantRuntimeDialog = document.querySelector("#assistant-runtime-dialog");
const assistantRuntimeForm = document.querySelector("#assistant-runtime-form");
const assistantProfileCenter = document.querySelector("#assistant-profile-center");
const assistantOnlineFields = document.querySelector("#assistant-online-fields");
let editingAssistantProfiles = {};
function openExecutionRuntime() {
  executionRuntimeForm.reset();
  executionRuntimeForm.elements.workerImage.value = state.model.executionRuntime?.workerImage || "";
  executionRuntimeForm.elements.haworImage.value = state.model.executionRuntime?.haworImage || "";
  executionRuntimeDialog.showModal();
}
const assistantCenterNames = {data:"Data Assistant",asset:"Asset Assistant",scenario:"Scene Assistant",simulation:"Simulation Assistant",training:"Training Assistant",evaluation:"Evaluation Assistant",resource:"Resource Assistant",settings:"Settings Assistant"};
function listFromInput(value) { return String(value || "").split(/[，,\n]/).map(v => v.trim()).filter(Boolean); }
function saveVisibleAssistantProfile() {
  const centerId = assistantProfileCenter.value;
  if (!centerId) return;
  editingAssistantProfiles[centerId] = { systemPrompt: document.querySelector("#assistant-profile-prompt").value.trim(), skills: listFromInput(document.querySelector("#assistant-profile-skills").value), contextScopes: listFromInput(document.querySelector("#assistant-profile-context").value) };
}
function loadAssistantProfile(centerId) {
  const profile = editingAssistantProfiles[centerId] || {systemPrompt:"",skills:[],contextScopes:[]};
  document.querySelector("#assistant-profile-prompt").value = profile.systemPrompt || "";
  document.querySelector("#assistant-profile-skills").value = (profile.skills || []).join(", ");
  document.querySelector("#assistant-profile-context").value = (profile.contextScopes || []).join(", ");
}
function toggleAssistantRuntimeFields() {
  const online = assistantRuntimeForm.elements.provider.value === "online_openai_compatible";
  assistantOnlineFields.hidden = !online;
  assistantRuntimeForm.elements.endpoint.required = online;
  assistantRuntimeForm.elements.credentialRef.required = online;
}
function openAssistantRuntime() {
  const config = state.model.assistantRuntime || {};
  assistantRuntimeForm.reset(); editingAssistantProfiles = structuredClone(config.profiles || {});
  assistantProfileCenter.innerHTML = Object.entries(assistantCenterNames).map(([id,name]) => html`<option value="${id}">${msg(name)}</option>`).join("");
  assistantRuntimeForm.elements.provider.value = config.provider || "builtin";
  assistantRuntimeForm.elements.runtimeName.value = config.runtimeName || "Built-in assistant";
  assistantRuntimeForm.elements.model.value = config.model || "";
  assistantRuntimeForm.elements.endpoint.value = config.endpoint || "";
  assistantRuntimeForm.elements.credentialRef.value = config.credentialRef || "";
  loadAssistantProfile(assistantProfileCenter.value); toggleAssistantRuntimeFields(); assistantRuntimeDialog.showModal();
}
assistantProfileCenter.addEventListener("change", event => { saveVisibleAssistantProfile(); loadAssistantProfile(event.target.value); });
document.querySelector("#assistant-runtime-provider").addEventListener("change", toggleAssistantRuntimeFields);
assistantRuntimeForm.addEventListener("submit", async event => {
  event.preventDefault(); saveVisibleAssistantProfile(); const button = event.submitter; button.disabled = true;
  try {
    const form = Object.fromEntries(new FormData(assistantRuntimeForm).entries());
    await api("/api/settings/assistant-runtime", {method:"PUT", body:JSON.stringify({...form, profiles:editingAssistantProfiles})});
    assistantRuntimeDialog.close(); await refresh({quiet:true}); toast("Unified assistant running time and field strategy saved");
  } catch (error) { toast(error.message, "error"); } finally { button.disabled = false; }
});
executionRuntimeForm.addEventListener("submit", async event => {
  event.preventDefault();
  const button = event.submitter;
  button.disabled = true;
  try {
    await api("/api/settings/execution-runtime", {method:"PUT", body:JSON.stringify(Object.fromEntries(new FormData(executionRuntimeForm).entries()))});
    executionRuntimeDialog.close();
    await refresh({quiet:true});
    toast("Executing mirror configuration saved without restarting; existing tasks remain current");
  } catch (error) { toast(error.message, "error"); }
  finally { button.disabled = false; }
});
const storageCredentialsForm = document.querySelector("#storage-credentials-form");
let credentialBackendId = null;
function openStorageCredentials(id) {
  const backend = (state.model.storageBackends || []).find(b => b.id === id);
  if (!backend) return toast("Backend does not exist", "error");
  storageCredentialsForm.reset();
  credentialBackendId = id;
  document.querySelector("#storage-credentials-target").textContent = `${backend.name} · ${backend.bucket} · ${backend.region}`;
  storageCredentialsDialog.showModal();
}
storageCredentialsDialog.addEventListener("close", () => {
  storageCredentialsForm.reset();
  credentialBackendId = null;
});
storageCredentialsForm.addEventListener("submit", async event => {
  event.preventDefault();
  const backendId = credentialBackendId;
  if (!backendId) return;
  const button = event.submitter;
  const payload = Object.fromEntries(new FormData(storageCredentialsForm).entries());
  if (!payload.sessionToken) delete payload.sessionToken;
  button.disabled = true;
  try {
    await api(`/api/settings/storage-backends/${backendId}/credentials`, {method: "POST", body: JSON.stringify(payload)});
    if (credentialBackendId === backendId) storageCredentialsDialog.close();
    toast("vouchers saved; please recheck dataset storage access");
    await refresh({quiet: true});
  } catch { toast("Could not close temporary folder: %s", "error"); }
  finally {
    Object.keys(payload).forEach(k => { payload[k] = ""; });
    storageCredentialsForm.reset();
    button.disabled = false;
  }
});

async function datasetStorageAction(action, button) {
  const id = state.previewDatasetId;
  if (!id) return;
  button.disabled = true;
  try {
    if (action === "dataset-storage-check") {
      const result = await api(`/api/datasets/${id}/storage-check`, {method: "POST", body: "{}"});
      if (state.previewDatasetId !== id || !datasetPreviewDialog.open) return;
      document.querySelector("#dataset-storage-evidence").innerHTML = renderStorageEvidence(result, escapeHtml);
      toast(result.message, result.status === "sample_readable" ? "normal" : "error");
    } else if (action === "dataset-locate") {
      const result = await api(`/api/datasets/${id}/locate`);
      if (state.previewDatasetId !== id || !datasetPreviewDialog.open) return;
      document.querySelector("#dataset-location-result").textContent = result.httpStatus === 200
        ? `Read only ${result.searchedPrefix}: ${(result.directories || []).length} subdirectories, ${(result.objects || []).length} objects ${result.isTruncated ? "(Limited list only)" : ""}. ${(result.directories || []).join("、")} does not modify the path of the data set.`
        : `Father directory check not passed (HTTP ${result.httpStatus})`;
    } else {
      const result = await api(`/api/datasets/${id}/sample-preview`, {method: "POST", body: "{}"});
      if (state.previewDatasetId !== id || !datasetPreviewDialog.open) return;
      const video = document.createElement("video");
      video.controls = true;
      video.preload = "metadata";
      video.style.width = "100%";
      video.src = result.url;
      const description = document.createElement("p");
      setText(description, "Loading a real sample; previewing this video only does not represent a full data set or model reasoning validated.");
      video.addEventListener("loadedmetadata", () => {
        description.textContent = `True example: ${video.videoWidth} x ${video.videoHeight}, ${Number.isFinite(video.duration) ? video.duration.toFixed(2) : "Unknown"} seconds. Browser has read media meta-information; no model reasoning or full dataset validation is performed.`;
      }, {once: true});
      video.addEventListener("error", () => toast("Video loading failed or the link expired, please retriev the sample link; no decoding successful", "error"), {once: true});
      document.querySelector("#dataset-real-preview").replaceChildren(video, description);
    }
  } catch (error) { toast(error.message, "error"); }
  finally { button.disabled = false; }
}
datasetPreviewDialog.addEventListener("close", () => {
  ++previewGeneration; previewController?.abort(); previewController = null;
  episodeViewer?.dispose(); episodeViewer = null;
  document.querySelectorAll("#dataset-real-preview video").forEach(video => { video.pause(); video.removeAttribute("src"); video.load(); });
});

function openMetadataDatabaseDialog() {
  metadataDatabaseForm.reset();
  metadataDatabaseForm.elements.provider.value = "sqlite";
  metadataDatabaseForm.elements.name.value = "SQLite Default Metadata";
  metadataDatabaseForm.elements.sqlitePath.value = "var/data/openphysicalai.db";
  toggleMetadataDatabaseFields();
  metadataDatabaseDialog.showModal();
}

function toggleMetadataDatabaseFields() {
  const isSqlite = metadataDatabaseForm.elements.provider.value === "sqlite";
  document.querySelector("#metadata-sqlite-fields").hidden = !isSqlite;
  document.querySelector("#metadata-postgresql-fields").hidden = isSqlite;
  metadataDatabaseForm.elements.sqlitePath.required = isSqlite;
  ["host", "database", "user", "credentialRef"].forEach((name) => { metadataDatabaseForm.elements[name].required = !isSqlite; });
  if (isSqlite && !metadataDatabaseForm.elements.name.value.includes("SQLite")) metadataDatabaseForm.elements.name.value = "SQLite metadata";
  if (!isSqlite && metadataDatabaseForm.elements.name.value.includes("SQLite")) metadataDatabaseForm.elements.name.value = "PostgreSQL Production Metadata";
}

function selectedStorageProvider() {
  return (state.model.storageProviders || []).find((item) => item.id === storageBackendForm.elements.provider.value) || {};
}

function applyStorageProviderPreset({ resetRegion = false, forceEndpoint = false } = {}) {
  const provider = selectedStorageProvider();
  const regions = provider.regions || [];
  const regionInput = document.querySelector("#storage-backend-region");
  document.querySelector("#storage-backend-region-options").innerHTML = regions.map((region) => html`<option value="${escapeHtml(region.id)}">${msg(region.name)}</option>`).join("");
  if (resetRegion || !regionInput.value) regionInput.value = provider.defaultRegion || "us-east-1";
  const presetSelect = document.querySelector("#storage-backend-endpoint-preset");
  const presets = provider.endpointPresets || [{ id: "custom", name: "Custom endpoint", template: "" }];
  const previousPreset = presetSelect.value;
  presetSelect.innerHTML = presets.map((preset) => html`<option value="${escapeHtml(preset.id)}">${msg(preset.name)}</option>`).join("");
  presetSelect.value = presets.some((preset) => preset.id === previousPreset) ? previousPreset : presets[0].id;
  const preset = presets.find((item) => item.id === presetSelect.value) || presets[0];
  if (preset?.template && (forceEndpoint || document.querySelector("#storage-backend-endpoint").value === "")) {
    document.querySelector("#storage-backend-endpoint").value = preset.template.replace("{region}", regionInput.value);
  }
  setText(document.querySelector("#storage-backend-protocol-hint"), "S3 requests use AWS Signature Version 4. Check the bucket region and endpoint.");
  const credential = storageBackendForm.elements.credentialRef;
  if (!credential.value) credential.value = "env://OBJECT_STORAGE";
}

function refreshStorageEndpointFromPreset() {
  const provider = selectedStorageProvider();
  const preset = (provider.endpointPresets || []).find((item) => item.id === storageBackendForm.elements.endpointPreset.value);
  if (preset?.template) storageBackendForm.elements.endpoint.value = preset.template.replace("{region}", storageBackendForm.elements.region.value);
}

function trackCustomStorageEndpoint() {
  const provider = selectedStorageProvider();
  const endpoint = storageBackendForm.elements.endpoint.value.replace(/\/$/, "");
  const matched = (provider.endpointPresets || []).find((item) => item.template && item.template.replace("{region}", storageBackendForm.elements.region.value) === endpoint);
  storageBackendForm.elements.endpointPreset.value = matched?.id || "custom";
}

function updateStoragePrefixPreview() {
  const form = storageBackendForm.elements;
  const config = { prefix: form.prefix.value, prefixes: { datasets: form.datasetPrefix.value, assets: form.assetPrefix.value, scenarios: form.scenarioPrefix.value, simulation: form.simulationPrefix.value, training: form.trainingPrefix.value, evaluation: form.evaluationPrefix.value, previews: form.previewPrefix.value } };
  document.querySelector("#storage-prefix-preview").innerHTML = html`<b>Path Preview</b><span>Datasets <code>${escapeHtml(storageRoute(config, "datasets"))}/</code></span><span>Assets <code>${escapeHtml(storageRoute(config, "assets"))}/</code></span><span>Simulation <code>${escapeHtml(storageRoute(config, "simulation"))}/</code></span>`;
}

async function openOpenDatasetDialog() {
  state.openDatasetSearch = "";
  document.querySelector("#open-dataset-search").value = "";
  openDatasetDialog.showModal();
  document.querySelector("#open-dataset-list").innerHTML = html`<div class="loading-state compact"><span class="spinner"></span><p>Loading Open Data Directory...</p></div>`;
  try {
    state.openDatasetCatalog = await api("/api/open-datasets");
    renderOpenDatasetCatalog();
  } catch (error) {
    document.querySelector("#open-dataset-list").innerHTML = html`<div class="source-empty">${escapeHtml(error.message)}</div>`;
  }
}

function renderOpenDatasetCatalog() {
  if (!state.openDatasetCatalog) return;
  const query = state.openDatasetSearch.trim().toLowerCase();
  const datasets = state.openDatasetCatalog.datasets.filter((dataset) => !query || [dataset.name, dataset.registeredName, dataset.robot, dataset.scene, dataset.task].some((value) => String(value).toLowerCase().includes(query)));
  document.querySelector("#open-dataset-list").innerHTML = datasets.length ? datasets.map((dataset) => html`
    <article class="open-dataset-card">
      <div class="open-dataset-main">
        <div class="open-dataset-title"><div><h3>${escapeHtml(dataset.name)}</h3><code>${escapeHtml(dataset.registeredName)}</code></div><span class="tag green">${dataset.catalogOrigin === "platform_registered" ? msg("Platform entry") : msg("Built-in catalog")} Public</span></div>
        <p>${escapeHtml(dataset.task)}</p>
        <div class="dataset-facts"><span><b>${Number(dataset.episodes).toLocaleString()}</b> Episodes</span><span><b>${Number(dataset.sizeGb).toLocaleString()} GB</b> Remote Data</span><span><b>${escapeHtml(dataset.robot)}</b> ${escapeHtml(dataset.morphology)}</span><span><b>${escapeHtml(dataset.format)}</b> ${escapeHtml(dataset.scene)}</span></div>
      </div>
      <div class="open-dataset-actions"><small>${escapeHtml(dataset.language)}</small><a href="${escapeHtml(dataset.docsUrl)}" target="_blank" rel="noopener noreferrer">Documentation ↗</a><button class="primary-button" data-action="import-open-dataset" data-dataset-id="${dataset.id}">${dataset.imported ? msg("Managed") : msg("Register reference")}</button></div>
    </article>`).join("") : html`<div class="source-empty">No matching public data set</div>`;
}

function openPublicDatasetRegister() {
  publicDatasetForm.reset();
  openDatasetDialog.close();
  publicDatasetDialog.showModal();
}

async function submitPublicDataset(event) {
  event.preventDefault();
  const button = document.querySelector("#public-dataset-submit");
  const payload = Object.fromEntries(new FormData(publicDatasetForm).entries());
  payload.episodes = Number(payload.episodes || 0);
  payload.sizeGb = Number(payload.sizeGb || 0);
  payload.channels = String(payload.channels || "").split(/[,，\n;；]/).map((value) => value.trim()).filter(Boolean);
  payload.usageSteps = String(payload.usageSteps || "").split(/\n/).map((value) => value.trim()).filter(Boolean);
  payload.expectedEffects = String(payload.expectedEffects || "").split(/\n/).map((value) => value.trim()).filter(Boolean);
  payload.authRequired = false;
  button.disabled = true;
  setText(button, "Registering…");
  try {
    const { item } = await api("/api/open-datasets", { method: "POST", body: JSON.stringify(payload) });
    publicDatasetDialog.close();
    toast(`${item.name} Narrator quoted, source file not downloaded or validated`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Register dataset");
  }
}

function datasetChannels(dataset) { return dataset.artifacts?.reader?.modalities || []; }

async function openDatasetPreview(datasetId) {
  const dataset = (state.model.items.data || []).find((item) => datasetMatches(item, datasetId));
  if (!dataset) return toast("Dataset does not exist", "error");
  const token = ++previewGeneration;
  previewController?.abort(); previewController = new AbortController();
  episodeViewer?.dispose(); episodeViewer = null;
  state.previewDatasetId = datasetId;
  document.querySelector("#dataset-preview-title").textContent = dataset.name;
  setText(document.querySelector("#dataset-preview-version"), 'Version {0}', dataset.version);
  document.querySelector('.preview-replay-options').open = false;
  document.querySelector("#dataset-preview-content").innerHTML = html`<div class="loading-state compact"><span class="spinner"></span><p>Generating Dataset Context Pack...</p></div>`;
  if (!datasetPreviewDialog.open) datasetPreviewDialog.showModal();
  let context;
  try {
    context = await api(`/api/datasets/${datasetId}/context`, {signal:previewController.signal});
    if (token !== previewGeneration || state.previewDatasetId !== datasetId || !datasetPreviewDialog.open) return;
  } catch (error) {
    if (token !== previewGeneration || !datasetPreviewDialog.open || error.name === 'AbortError') return;
    document.querySelector("#dataset-preview-content").innerHTML = html`<div class="source-empty">${escapeHtml(error.message)}</div>`;
    return;
  }
  document.querySelector("#dataset-preview-content").innerHTML = html`
    <div id="dataset-reader-root"></div>
    <div id="episode-viewer-root"></div>
    <details class="preview-registration"><summary>Dataset documentation & storage diagnostics</summary>
      <div id="dataset-storage-evidence">${renderStorageEvidence(context.storageEvidence, escapeHtml)}</div>
      <section class="item-detail-section"><h3>Dataset documentation (Markdown)</h3>${renderDatasetMarkdown(dataset.description)}</section>
      <div class="sql-storage-note"><b>ID + Version</b><span>${escapeHtml(dataset.id)} · ${escapeHtml(dataset.version)} · ${msg(lifecycleLabel(dataset))}</span></div>
    </details><div class="preview-capability-note"><b>Capability boundaries</b><p>The original clip preview is currently supported. Rigid timing, hand projection supercharges and inverts are not yet available; metadata declarations do not represent validation results.</p></div>`;
  const files = mountEpisodeViewer(document.querySelector('#episode-viewer-root'), {datasetId, api, escapeHtml});
  const reader = mountDatasetReader(document.querySelector('#dataset-reader-root'), {datasetId, api, escapeHtml});
  episodeViewer = {dispose() {files.dispose(); reader.dispose();}};
  const assets = state.model.items.asset || [];
  const robots = assets.filter((asset) => assetSearchTerms.robot.test(`${asset.name} ${asset.detail}`));
  const scenes = assets.filter((asset) => assetSearchTerms.scene.test(`${asset.name} ${asset.detail}`));
  const renderAssetOptions = (values) => values.map((asset) => html`<option value="${escapeHtml(asset.id)}">${escapeHtml(asset.name)} · ${escapeHtml(asset.version)} · ${escapeHtml(asset.detail)}</option>`).join("");
  const robotSelect = document.querySelector("#dataset-preview-robot");
  const sceneSelect = document.querySelector("#dataset-preview-scene");
  robotSelect.innerHTML = markup('<option value="">No robot (raw video needs no model)</option>') + renderAssetOptions(robots);
  sceneSelect.innerHTML = markup('<option value="">No scene</option>') + renderAssetOptions(scenes);

}

function updatePipelineTemplateSummary() {
  const templateId = document.querySelector("#pipeline-template").value;
  const template = (state.model.dataPipelineTemplates || []).find((item) => item.id === templateId);
  document.querySelector("#pipeline-template-summary").innerHTML = template ? html`<b>${escapeHtml(template.name)}</b><p>${escapeHtml(template.description)}</p><div>${template.steps.map((step, index) => html`<span><i>${index + 1}</i>${escapeHtml(step)}</span>`).join("")}</div>` : "";
  const modelFields = document.querySelector("#pipeline-model-fields");
  const modelInference = templateId === "model-inference";
  modelFields.hidden = !modelInference;
  datasetPipelineForm.elements.modelName.required = modelInference;
}

function openDatasetPipeline(datasetId, pipelineId) {
  const all = state.model.items.data || [];
  if (datasetId && all.find((d) => datasetMatches(d, datasetId))?.lifecycle === "archived") return toast("This derivative data set has not been generated and cannot continue to be converted", "error");
  const datasets = all.filter((d) => d.lifecycle !== "archived");
  if (!datasets.length) return toast("Please create or import a data set first", "error");
  datasetPipelineForm.reset();
  state.reusingPipelineId = pipelineId || null;
  const recipeFields = ["template", "pipelineName", "rules", "modelName", "modelTask", "modelRef", "modelContainerImage", "modelOutputs"];
  for (const key of recipeFields) datasetPipelineForm.elements[key].disabled = false;
  setText(document.querySelector("#pipeline-dialog-title"), pipelineId ? "Reuse pipeline · New run" : "Create processing pipeline");
  document.querySelector("#pipeline-preflight-result").innerHTML = "";
  const sourceSelect = document.querySelector("#pipeline-source-dataset");
  sourceSelect.innerHTML = datasets.map((dataset) => html`<option value="${escapeHtml(datasetRef(dataset))}">${escapeHtml(dataset.name)} · ${escapeHtml(dataset.version)} · ${msg(lifecycleLabel(dataset))}</option>`).join("");
  if (datasetId && datasets.some((dataset) => datasetMatches(dataset, datasetId))) sourceSelect.value = datasetId;
  const templates = state.model.dataPipelineTemplates || [];
  document.querySelector("#pipeline-template").innerHTML = templates.map((template) => html`<option value="${escapeHtml(template.id)}">${escapeHtml(template.name)}</option>`).join("");
  const resources = (state.model.items.resource || []).filter((item) => item.resourceType);
  document.querySelector("#pipeline-resource").innerHTML = html`<option value="">Waiting for resource centre matching</option>${resources.map((resource) => html`<option value="${escapeHtml(resource.id)}">${escapeHtml(resource.name)} · ${msg(resource.status)} · ${Number(resource.capacity?.gpuCount || 0)} GPU</option>`).join("")}`;
  const source = datasets.find((dataset) => datasetMatches(dataset, sourceSelect.value)) || datasets[0];
  datasetPipelineForm.elements.pipelineName.value = `${source.name} Data Processing`;
  datasetPipelineForm.elements.outputName.value = `${source.name} Generation`;
  if (pipelineId) {
    const pipeline = state.model.dataPipelines.find(p => p.id === pipelineId);
    const definition = pipeline.definition || pipeline;
    const form = datasetPipelineForm.elements;
    form.pipelineName.value = pipeline.name;
    form.template.value = definition.template;
    form.rules.value = definition.rules || "";
    form.resourceId.value = pipeline.resourceId || "";
    const model = definition.modelSpec || {};
    form.modelName.value = model.name || "";
    form.modelTask.value = model.task || "";
    form.modelRef.value = model.modelRef || "";
    form.modelContainerImage.value = model.containerImage || "";
    form.modelOutputs.value = (model.outputs || []).join(", ");
    form.maxClips.value = definition.sample?.maxClips || 1;
    form.maxSeconds.value = definition.sample?.maxSeconds || 10;
    if (datasetId && !datasets.some(d => datasetMatches(d, datasetId))) {
      sourceSelect.value = "";
      toast("The original input has been deleted or has not yet been generated. Select a valid version. Historical definition and running is still maintained.", "error");
    }
    for (const key of recipeFields) form[key].disabled = true;
  }
  updatePipelineTemplateSummary();
  datasetPipelineDialog.showModal();
}

function datasetPipelinePayload() {
  const payload = Object.fromEntries(new FormData(datasetPipelineForm).entries());
  payload.sample = { maxClips: Number(payload.maxClips), maxSeconds: Number(payload.maxSeconds) };
  delete payload.maxClips;
  delete payload.maxSeconds;
  if (state.reusingPipelineId) {
    const pipeline = state.model.dataPipelines.find(p => p.id === state.reusingPipelineId);
    const definition = pipeline.definition || pipeline;
    return { ...definition, pipelineName: pipeline.name, ...payload };
  }
  if (payload.template === "model-inference") {
    payload.modelSpec = {
      name: payload.modelName,
      task: payload.modelTask,
      modelRef: payload.modelRef,
      containerImage: payload.modelContainerImage,
      inputs: ["RGB", "camera_intrinsics", "timestamp"],
      outputs: String(payload.modelOutputs || "").split(/[,，]/).map((value) => value.trim()).filter(Boolean),
      verificationStatus: "requires_runtime_validation"
    };
    payload.resourceRequirements = { resourceType: "kubernetes_cluster", requireHealthy: true, gpu: { count: { gte: 1 } } };
  }
  ["modelName", "modelTask", "modelRef", "modelContainerImage", "modelOutputs"].forEach((key) => delete payload[key]);
  return payload;
}

async function checkPipeline(payload, button, host) {
  button.disabled = true;
  if (host) setText(host, "Checking execution conditions and cluster privileges...");
  try {
    const { preview } = await api("/api/data-pipelines/preview", { method: "POST", body: JSON.stringify({ ...payload, probeResource: true }) });
    if (host) host.innerHTML = renderPipelinePreflight(preview.preflight);
  } catch (error) {
    if (host) host.textContent = error.message;
    toast(error.message, "error");
  } finally { button.disabled = false; }
}

async function submitDatasetPipeline(event) {
  event.preventDefault();
  const button = document.querySelector("#pipeline-submit");
  const payload = datasetPipelinePayload();
  button.disabled = true;
  setText(button, "Creating…");
  try {
    const path = state.reusingPipelineId ? `/api/data-pipelines/${state.reusingPipelineId}/runs` : "/api/data-pipelines";
    const request = state.reusingPipelineId ? { sourceDatasetId: payload.sourceDatasetId, outputName: payload.outputName, resourceId: payload.resourceId, sample: payload.sample } : payload;
    const result = await api(path, { method: "POST", body: JSON.stringify(request) });
    datasetPipelineDialog.close();
    toast(msg("Draft saved; no run created or submitted"));
    await workflowUI.openEditor({ savedDraft: result.draft, datasetId: result.draft.binding?.sourceDatasetId });
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Save pending plan");
  }
}

async function startDatasetReplay() {
  const dataset = (state.model.items.data || []).find((item) => datasetMatches(item, state.previewDatasetId));
  const robotId = document.querySelector("#dataset-preview-robot").value;
  const sceneId = document.querySelector("#dataset-preview-scene").value;
  const robot = (state.model.items.asset || []).find((item) => item.id === robotId);
  const scene = (state.model.items.asset || []).find((item) => item.id === sceneId);
  if (!dataset || !robot || !scene) return toast("Select a valid data set, robotics and scene assets.", "error");
  try {
    const result = await api("/api/runs", {
      method: "POST",
      body: JSON.stringify({
        type: "simulation",
        name: `${dataset.name} Episode Digital Twins Replay`,
        resource: "Waiting for the simulation center to match the resource centre",
        config: { mode: "dataset_replay", datasetId: datasetRef(dataset), datasetVersion: dataset.version, robotAssetId: robot.id, robotAssetVersion: robot.version, sceneAssetId: scene.id, sceneAssetVersion: scene.version, channels: datasetChannels(dataset) }
      })
    });
    datasetPreviewDialog.close();
    toast(`${result.run.name} registered as a simulation plan, not implemented for playback`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  }
}

async function importOpenDataset(datasetId, button) {
  const wasImported = state.openDatasetCatalog.datasets.find((entry) => entry.id === datasetId)?.imported;
  button.disabled = true;
  setText(button, wasImported ? "Syncing…" : "Importing…");
  try {
    const { item, alreadyImported } = await api(`/api/open-datasets/${datasetId}/import`, { method: "POST", body: "{}" });
    const dataset = state.openDatasetCatalog.datasets.find((entry) => entry.id === datasetId);
    if (dataset) dataset.imported = true;
    toast(alreadyImported ? `${item.name} is accounted for and the current description and version remain unchanged` : `${item.name} Narrator quoted, original data not yet downloaded`);
    await refresh({ quiet: true });
    renderOpenDatasetCatalog();
  } catch (error) {
    toast(error.message, "error");
    button.disabled = false;
    setText(button, wasImported ? "Managed" : "Register reference");
  }
}

async function submitCreate(event) {
  event.preventDefault();
  const centerId = createForm.dataset.center;
  const button = document.querySelector("#modal-submit");
  const payload = Object.fromEntries(new FormData(createForm).entries());
  const listFields = { data: [], asset: ["compatibility", "dependencies", "tags"], simulation: ["outputModalities"], evaluation: ["metrics"] }[centerId] || [];
  listFields.forEach((key) => {
    payload[key] = String(payload[key] || "").split(/[,，]/).map((value) => value.trim()).filter(Boolean);
  });
  ["episodes", "parallelEnvs", "seeds", "episodeCount", "maxSteps", "checkpointInterval", "seed"].forEach((key) => {
    if (payload[key] !== undefined && payload[key] !== "") payload[key] = Number(payload[key]);
  });
  if (centerId === "simulation") payload.generateDataset = createForm.elements.generateDataset.checked;
  button.disabled = true;
  try {
    const editing = state.editingItem;
    if (editing && centerId!=="data") payload.expectedRevision=editing.revision;
    if(centerId === 'data') {parseCatalogFields(payload);parseResources(payload);}
    const path = editing && centerId==='data' ? `/api/datasets/${encodeURIComponent(editing.id)}/card` : editing ? `/api/centers/${centerId}/items/${editing.id}` : `/api/centers/${centerId}/items`;
    await api(path, { method: editing ? "PATCH" : "POST", body: JSON.stringify(centerId==='data' ? cardPatch(payload,editing?.revision) : payload) });
    dialog.close();
    toast(`${payload.name} already ${editing ? "Update" : "Create"}`);
    state.editingItem = null;
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
  }
}

function renderJsonValue(value) {
  if (value === null || value === undefined || value === "") return "Not configured";
  if (Array.isArray(value)) return value.length ? value.join("、") : "Not configured";
  if (typeof value === "object") return JSON.stringify(value, null, 2);
  return String(value);
}

function renderReferenceList(references = [], historical = false) {
  if (!references.length) return "";
  return html`<div class="reference-list">${references.map((reference) => html`<article class="reference-item ${historical ? "historical" : "blocking"}">
    <div><span>${escapeHtml(reference.kindLabel || reference.kind || "Reference Object")} · ${escapeHtml(reference.role || "Dependency")}</span><b>${escapeHtml(reference.name || reference.id)}</b><small>${escapeHtml(statusLabel(reference.status))} · ${escapeHtml(reference.reason || "")}</small></div>
    ${reference.runId ? html`<button type="button" class="row-link" data-action="reference-run-detail" data-run-id="${escapeHtml(reference.runId)}">View run</button>` : ""}
  </article>`).join("")}</div>`;
}

function renderDatasetDetail(item, relatedRuns, references, reports, unavailableReportIds, reportStorageStatus) {
  const ref=datasetRef(item);
  return html`<div class="item-detail-summary"><div><span>ID</span><code>${escapeHtml(item.id)}</code></div><div><span>Version</span><b>${escapeHtml(item.version)}</b></div><div><span>Lifecycle</span><b>${msg(lifecycleLabel(item))}</b></div><div><span>Tags</span>${renderDatasetTags(item)}</div><div class="wide"><span>Source URI</span><code>${escapeHtml(item.sourceUri || "—")}</code></div></div>
    ${renderCatalogSummary(item.catalog)}
    <section class="item-detail-section"><h3>Dataset documentation (Markdown)</h3><small>${msg('Edit revision')} r${escapeHtml(item.revision || 1)}</small>${renderDatasetMarkdown(item.description || "—")}</section>
    ${item.artifacts?.simulationCapture?.runId ? html`<section class="item-detail-section"><h3>Simulation capture</h3><button class="ghost-button" data-sim="capture-preview" data-id="${escapeHtml(item.artifacts.simulationCapture.runId)}">Preview & publish</button><button class="row-link" data-sim="report" data-id="${escapeHtml(item.artifacts.simulationCapture.runId)}">View run</button></section>` : ''}
    <section class="item-detail-section"><details><summary>Dataset card · Resources</summary><pre class="dataset-artifacts">${escapeHtml(JSON.stringify(item.resources || resourcesFromArtifacts(item.artifacts),null,2))}</pre></details></section>
    <section class="item-detail-section"><h3>Check reports</h3><p>Reports are stored separately. Documentation does not imply successful validation.</p>${reportStorageStatus === "not_configured" ? html`<p class="warning-text" role="status">${msg("Dataset report storage is not configured.")}</p>` : ""}${unavailableReportIds.length ? html`<p class="warning-text" role="status">${msg("Some reports are temporarily unavailable.")} (${unavailableReportIds.length})</p>` : ""}${reports.length ? reports.map(report=>html`<details class="dataset-report"><summary>${escapeHtml(report.kind)} · ${escapeHtml(report.validatedAt || "—")} · ${msg(report.current === true ? "Current documentation" : "Historical report")}</summary><pre class="dataset-artifacts">${escapeHtml(JSON.stringify(report,null,2))}</pre></details>`).join("") : unavailableReportIds.length || reportStorageStatus === "not_configured" ? "" : html`<div class="source-empty">No check has been run yet.</div>`}</section>
    ${(references.blocking || []).length || (references.historical || []).length ? html`<section class="item-detail-section"><h3>References</h3>${renderReferenceList(references.blocking || [])}${renderReferenceList(references.historical || [],true)}</section>` : ""}
    <section class="item-detail-section dataset-related-tasks"><div class="card-head"><h3>Related tasks</h3><button class="ghost-button" data-action="dataset-tasks" data-dataset-id="${escapeHtml(ref)}">View all related tasks →</button></div><div class="run-list">${renderRuns(relatedRuns,{summaryOnly:true,limit:5})}</div></section>`;
}

function renderItemDetailContent(item, relatedRuns = [], references = {}, reports = [], unavailableReportIds = [], reportStorageStatus) {
  if (state.selectedDetailItem?.centerId === "data") return renderDatasetDetail(item,relatedRuns,references,reports,unavailableReportIds,reportStorageStatus);
  const fields = {
    data: ["tags", "datasetClass", "nativeFormat", "sourceUri", "sampleUnit", "channels", "howToRead", "episodeCount"],
    asset: ["assetType", "nativeFormat", "sourceUri", "packageRootUri", "coordinateSystem", "units", "compatibility", "dependencies", "license", "tags"],
    scenario: ["robotAssetId", "environmentAssetId", "datasetId", "simulatorId", "taskType", "rewardSpec", "terminationSpec", "randomizationSpec", "observationSpec", "actionSpec"],
    simulation: ["scenarioId", "simulatorId", "runtimeId", "resourceId", "episodes", "parallelEnvs", "outputModalities", "generateDataset", "outputDatasetId", "outputUri"],
    training: ["trainingMode", "algorithm", "framework", "datasetId", "scenarioId", "resourceId", "codeRef", "containerImage", "baseModelRef", "hyperparameters", "maxSteps", "checkpointInterval", "seed", "outputPolicyName", "outputPolicyId", "checkpointUri", "outputUri"],
    evaluation: ["policyRef", "datasetId", "scenarioId", "resourceId", "seeds", "metrics", "thresholdSpec", "reportUri"]
  }[state.selectedDetailItem?.centerId] || [];
  const labels = { datasetClass: "Data type", nativeFormat: "Native format", sourceUri: "Source URI", sampleUnit: "Min Unit", channels: "Modalities", howToRead: "Reading instructions", episodeCount: "Episode count", assetType: "Asset type", coordinateSystem: "Coordinate system", units: "Unit", compatibility: "Compatible simulators", dependencies: "Reliance Version", license: "License", tags: "Tags", robotAssetId: "Robot asset", environmentAssetId: "Environment asset", datasetId: "Datasets", simulatorId: "Simulator", taskType: "Task type", rewardSpec: "Reward / success criteria", terminationSpec: "Termination conditions", randomizationSpec: "Domain randomization", observationSpec: "Observation space", actionSpec: "Action space", scenarioId: "Scene versions", resourceId: "Compute resources", episodes: "Episode count", parallelEnvs: "Parallel environments", outputModalities: "Output modalities", generateDataset: "Generate data sets", outputDatasetId: "Output dataset", outputUri: "Product URI", trainingMode: "Training method", algorithm: "Altitude", framework: "Training framework", codeRef: "Code version", containerImage: "Container image", baseModelRef: "Basic model", hyperparameters: "Hyperparameters", maxSteps: "Maximum training steps", checkpointInterval: "Checkpoint interval", seed: "Random seed", outputPolicyName: "Output policy name", outputPolicyId: "Output policy version", checkpointUri: "Checkpoint URI", policyRef: "Policy / Checkpoint", seeds: "Random seed", metrics: "Indicators", thresholdSpec: "Acceptance thresholds", reportUri: "Assessment report" };
  labels.runtimeId = "Simulation runtimes";
  labels.packageRootUri = "USD dependency package root";
  const checks = item.validation?.checks || [];
  return html`<div class="item-detail-summary"><div><span>Version</span><b>${escapeHtml(item.version)}</b></div><div><span>Status</span><b>${escapeHtml(item.status)}</b></div><div class="wide"><span>Description</span><p>${escapeHtml(item.detail)}</p></div><div class="wide"><span>Scope</span><p>${escapeHtml(item.scope)}</p></div></div>
    <section class="item-detail-section"><h3>Area definitions</h3><div class="item-property-grid">${fields.map((key) => html`<div class="${["sourceUri", "howToRead", "rewardSpec", "terminationSpec", "randomizationSpec", "policyRef", "thresholdSpec", "outputUri", "reportUri"].includes(key) ? "wide" : ""}"><span>${msg(labels[key] || key)}</span>${String(key).toLowerCase().includes("uri") || key === "policyRef" ? html`<code>${escapeHtml(renderJsonValue(item[key]))}</code>` : html`<b>${escapeHtml(renderJsonValue(item[key]))}</b>`}</div>`).join("")}</div></section>
    <section class="item-detail-section"><h3>Field verification</h3>${checks.length ? html`<div class="validation-list">${checks.map((check) => html`<div class="validation-check ${check.passed ? "passed" : "failed"}"><span>${check.passed ? "✓" : "!"}</span><div><b>${escapeHtml(check.label)}</b><small>${escapeHtml(check.message)}</small></div></div>`).join("")}</div>` : html`<div class="source-empty">No check has been run yet.</div>`}</section>
    ${(references.blocking || []).length || (references.historical || []).length ? html`<section class="item-detail-section"><h3>References</h3>${(references.blocking || []).length ? html`<p class="reference-heading blocking">Activity dependency.</p>${renderReferenceList(references.blocking)}` : ""}${(references.historical || []).length ? html`<p class="reference-heading historical">- History. - Don't block the removal.</p>${renderReferenceList(references.historical, true)}` : ""}</section>` : ""}
    ${state.selectedDetailItem?.centerId === "data" ? html`<section class="item-detail-section dataset-related-tasks"><div class="card-head"><div><h3>Related tasks</h3><p>This version links the ${relatedRuns.length} implementation record (with workflow nodes), and only the most recent 5 summaries are shown here.</p></div><button class="ghost-button" data-action="dataset-tasks" data-dataset-id="${escapeHtml(datasetRef(item))}">View all related tasks →</button></div><div class="run-list">${renderRuns(relatedRuns, { summaryOnly: true, limit: 5 })}</div></section>` : relatedRuns.length ? html`<section class="item-detail-section"><h3>Related runs</h3><div class="run-list">${renderRuns(relatedRuns)}</div></section>` : ""}`;
}

async function openItemDetail(centerId, itemId) {
  state.selectedDetailItem = { centerId, itemId };
  document.querySelector("#item-detail-content").innerHTML = html`<div class="loading-state compact"><span class="spinner"></span><p>Reading version and reference...</p></div>`;
  if (!itemDetailDialog.open) itemDetailDialog.showModal();
  try {
    const { item, relatedRuns, references, reports, unavailableReportIds, reportStorageStatus } = await api(`/api/centers/${centerId}/items/${itemId}`);
    state.selectedDetailItem.item = item;
    document.querySelector("#item-detail-eyebrow").textContent = item.metadataModel || "Version Detail";
    document.querySelector("#item-detail-title").textContent = item.name;
    document.querySelector("#item-detail-content").innerHTML = renderItemDetailContent(item, relatedRuns, references, reports, unavailableReportIds, reportStorageStatus);
    if (["asset", "scenario"].includes(centerId)) document.querySelector("#item-detail-content").insertAdjacentHTML("afterbegin", html`<section class="asset-preview-entry"><div><b>3D preview</b><p>Inspect geometry, joints and dependencies; preview is not simulation validation.</p></div><button type="button" class="primary-button" data-action="asset-preview" data-center="${centerId}" data-item-id="${escapeHtml(itemId)}">Open preview</button></section>`);
    if (centerId === "data") document.querySelector("#item-detail-content").insertAdjacentHTML("afterbegin", html`<section class="ln-entry"><div><b>Version lineage</b><p>Inspect upstream and downstream versions, run evidence and deletion impact.</p></div><button type="button" class="ghost-button" data-action="dataset-lineage" data-dataset-id="${escapeHtml(datasetRef(item))}">View lineage →</button></section>`);
    document.querySelector("#item-detail-revision").hidden = centerId !== "data";
    document.querySelector("#item-detail-validate").hidden = !["data", "asset", "scenario", "simulation", "training", "evaluation"].includes(centerId);
    document.querySelector("#item-detail-launch").hidden = !["simulation", "training", "evaluation"].includes(centerId) || Boolean(item.runId);
  } catch (error) {
    document.querySelector("#item-detail-content").innerHTML = html`<div class="source-empty">${escapeHtml(error.message)}</div>`;
  }
}

async function runCenterItemAction(centerId, itemId, action, button) {
  if (!centerId || !itemId) return;
  const original = button?.textContent;
  if (button) { button.disabled = true; button.textContent = action === "launch" ? "Starting…" : "Validating…"; }
  try {
    const result = await api(`/api/centers/${centerId}/items/${itemId}/actions/${action}`, { method: "POST", body: "{}" });
    const passed = result.report?.valid;
    toast(action === "launch" ? `${result.run.name} saved to be implemented and no computing resources submitted for ${result.outputDataset?.name ? `, and register the data set ${result.outputDataset.name}` : ""} ${result.outputPolicy?.name ? `, and register policy ${result.outputPolicy.name}` : ""}` : passed ? "Field verification passed." : "Validation completed, items need to be corrected", passed === false ? "error" : "normal");
    await refresh({ quiet: true });
    if (itemDetailDialog.open) await openItemDetail(centerId, itemId);
  } catch (error) {
    toast(error.message, "error");
  } finally {
    if (button) { button.disabled = false; button.textContent = original; }
  }
}

function renderRunDetailContent(result) {
  const { run, definition, simulationRuntime, policy, outputDataset } = result;
  const versionIds = [...new Set([(run.config?.sourceSnapshot ? datasetRef(run.config.sourceSnapshot) : run.config?.sourceDatasetId), run.config?.outputDatasetId].filter(Boolean))];
  const related = [
    definition?.id ? html`<div><span>Versioned definition</span><b>${escapeHtml(definition.name)} · ${escapeHtml(definition.version)}${definition.revision ? ` · r${escapeHtml(definition.revision)}` : ""}</b></div>` : "",
    simulationRuntime?.id ? html`<div><span>Runtimes</span><b>${escapeHtml(simulationRuntime.name || simulationRuntime.id)}${simulationRuntime.revision ? ` · r${escapeHtml(simulationRuntime.revision)}` : ""}</b></div>` : "",
    policy?.id ? html`<div><span>Policy Version</span><b>${escapeHtml(policy.name)} · ${escapeHtml(policy.id)}</b></div>` : "",
    run.config?.plannedOutput ? html`<div class="wide"><span>Planned output (not generated)</span><b>${escapeHtml(run.config.plannedOutput.dataset?.name)}</b><code>${escapeHtml(run.config.plannedOutput.dataset?.sourceUri)}</code></div>` : "",
    outputDataset?.id ? html`<div><span>Output dataset</span><b>${escapeHtml(outputDataset.name)} · ${escapeHtml(outputDataset.version)}</b></div>` : ""
  ].filter(Boolean).join("");
  return html`<div class="item-detail-summary"><div><span>Run Identification</span><b>${escapeHtml(run.id)}</b></div><div><span>Status</span><b>${msg(runStatusLabel(run))}</b></div><div><span>Run Type</span><b>${escapeHtml(run.type)}</b></div><div><span>Progress</span><b>${run.execution?.submitted ? `${escapeHtml(run.progress)}%` : msg("Not implemented/not verified")}</b></div><div class="wide"><span>Compute resources</span><p>${escapeHtml(run.resource || "Waiting for resource centre matching")}</p></div><div class="wide"><span>Output location (registration does not represent generation)</span><code>${escapeHtml(run.outputUri || "Undistributed")}</code></div>${run.statusMessage ? html`<div class="wide"><span>Status statement</span><p>${escapeHtml(run.statusMessage)}</p></div>` : ""}</div>
    ${renderCaptureResult(run,escapeHtml)}
    ${run.config?.executor?.task === 'lerobot-prepare' ? html`<section class="item-detail-section"><h3>Training pack ready.</h3><button type="button" class="primary-button" data-action="preparation-result" data-run-id="${escapeHtml(run.id)}">Preparation results & publication</button></section>` : ''}
    ${run.config?.workflowRunId ? html`<div class="wf-validation">This node is managed by the workflow, and submission and cancellation require operation in the running parent.<button class="row-link" data-action="workflow-parent" data-workflow-id="${escapeHtml(run.config.workflowRunId)}">View parent workflow</button></div>` : ""}
    ${run.type === 'data' && run.config?.executor?.task ? html`<button type="button" class="ghost-button" data-action="workflow-revise" data-run-id="${escapeHtml(run.config.workflowRunId || run.id)}">Revise and trial-run</button>` : ''}
    ${run.config?.executor ? html`<section class="item-detail-section"><h3>Real Execution and Log</h3><button class="ghost-button" data-action="run-sync" data-run-id="${escapeHtml(run.id)}">Sync remote status & logs</button><p>Executor: ${escapeHtml(run.execution.driver)} . External mission: ${escapeHtml(run.execution.externalId)} . ${escapeHtml(run.execution.namespace || run.execution.workDir || "")}</p>${run.execution.lastError ? html`<p class="source-empty">${escapeHtml(run.execution.lastError)}</p>` : ""}<pre style="white-space:pre-wrap;overflow-wrap:anywhere;max-height:300px;overflow:auto">${escapeHtml(run.execution.logs || "_Other Organiser")}</pre>${run.execution.result ? html`<h4>Operational report (validation findings are in the performance compact)</h4><pre style="white-space:pre-wrap;overflow-wrap:anywhere">${escapeHtml(JSON.stringify(run.execution.result, null, 2))}</pre>` : ""}</section>` : ""}
    ${run.config?.executor ? html`<section class="item-detail-section"><h3>Implementation compacts</h3><p>Access mode (snipeshot when created): ${escapeHtml(executionRouteLabel(run.execution))}</p><p>Calculator: ${escapeHtml(run.execution?.spec?.operator?.name || run.config.executor.task)} . Version ${escapeHtml(run.execution?.spec?.operator?.version || "Not recorded")} . Timeout ${escapeHtml(run.execution?.deadlineSeconds || "Not recorded")} seconds</p><p>${msg(resultValidationLabel(run.execution))}</p>${run.execution?.resultValidation?.error ? html`<p class="source-empty">${escapeHtml(run.execution.resultValidation.error)}</p>` : ""}<p>Code Summary:<code style="overflow-wrap:anywhere">${escapeHtml(run.execution?.spec?.bundleDigest || "Historical mission not recorded")}</code></p><small>Abstracts are used to bind the Platform Implementation Code version, which is not a credible piece of hardware for remote machines; SSH general diagnostics limit the time and scope of reading only and do not provide hard segregation of CPU/RAM.</small></section>` : ""}
    ${run.execution?.submissionError && run.execution.submissionError !== run.execution.lastError ? html`<section class="item-detail-section"><h3>Last submission diagnostic</h3><p>${escapeHtml(run.execution.submissionError)}</p></section>` : ""}
    ${run.execution?.observation ? html`<section class="item-detail-section"><h3>Remote diagnosis</h3><p>${escapeHtml(run.execution.observation.logError || "")}</p><pre style="white-space:pre-wrap;overflow-wrap:anywhere;max-height:280px;overflow:auto">${escapeHtml(JSON.stringify({ conditions: run.execution.observation.conditions, pods: run.execution.observation.pods, podError: run.execution.observation.podError }, null, 2))}</pre></section>` : ""}
    ${renderPipelinePreflight(run.execution?.preflight)}
    <section class="item-detail-section"><details><summary>Freeze Run Configuration</summary><pre style="white-space:pre-wrap;overflow-wrap:anywhere;max-height:320px;overflow:auto">${escapeHtml(JSON.stringify(run.config || {}, null, 2))}</pre></details><div class="item-property-grid"><div><span>Created</span><b>${escapeHtml(run.createdAt || "-")}</b></div><div><span>Retry Source</span><b>${escapeHtml(run.retryOf || "First run")}</b></div></div></section>
    ${versionIds.length ? html`<section class="ln-entry"><div><b>Linked version of blood</b><p>Version binding is not equivalent to consumption or output</p></div><div>${versionIds.map(id => html`<button type="button" class="row-link" data-action="dataset-lineage" data-dataset-id="${escapeHtml(id)}">${escapeHtml(id)} →</button>`).join(" ")}</div></section>` : ""}
    ${related ? html`<section class="item-detail-section"><h3>Blood and output.</h3><div class="item-property-grid">${related}</div></section>` : ""}`;
}

async function openRunDetail(runId) {
  state.selectedRun = { runId };
  document.querySelector("#run-detail-content").innerHTML = html`<div class="loading-state compact"><span class="spinner"></span><p>Reading running configuration and output blood...</p></div>`;
  if (!runDetailDialog.open) runDetailDialog.showModal();
  try {
    const result = await api(`/api/runs/${runId}`);
    if (!runDetailDialog.open || state.selectedRun?.runId !== runId) return;
    state.selectedRun = { runId, ...result };
    document.querySelector("#run-detail-title").textContent = result.run.name;
    document.querySelector("#run-detail-content").innerHTML = renderRunDetailContent(result);
    document.querySelector("#run-detail-start").hidden = Boolean(result.run.config?.workflowRunId) || !["queued", "submitting"].includes(result.run.status);
    setText(document.querySelector("#run-detail-start"), result.run.config?.executor ? "Submit to compute resource" : "Check readiness");
    document.querySelector("#run-detail-cancel").hidden = Boolean(result.run.config?.workflowRunId) || !["queued", "running", "submitted", "submitting", "unknown", "cancelling"].includes(result.run.status);
    document.querySelector("#run-detail-retry").hidden = Boolean(result.run.config?.workflowRunId) || !["failed", "cancelled"].includes(result.run.status);
  } catch (error) {
    document.querySelector("#run-detail-content").innerHTML = html`<div class="source-empty">${escapeHtml(error.message)}</div>`;
  }
}

async function runTaskAction(runId, action, button) {
  if (!runId) return;
  const original = button?.textContent;
  if (button) { button.disabled = true; setText(button, action === "sync" ? "Syncing…" : action === "retry" ? "Retrying…" : action === "cancel" ? "Cancelling…" : "Starting…"); }
  try {
    const existingRun = (state.model.runs || []).find((run) => run.id === runId);
    if (action === "start" && existingRun?.type === "data" && existingRun?.config?.template && !existingRun?.config?.executor) {
      const result = await api(`/api/runs/${runId}/actions/preflight`, { method: "POST", body: "{}" });
      await openRunDetail(runId);
      document.querySelector("#run-detail-content").innerHTML = renderRunDetailContent({ ...state.selectedRun, run: result.run });
      toast("Conditions of implementation have been re-examined and no reasoned task has been submitted");
      return;
    }
    const result = await api(`/api/runs/${runId}/actions/${action}`, { method: "POST", body: "{}" });
    toast(action === "retry" ? `Created retrying task ${result.run.id}` : `${runStatusLabel(result.run)}：${result.run.statusMessage || "Status synchronized"}`);
    await refresh({ quiet: true });
    if (runDetailDialog.open && state.selectedRun?.runId === runId) await openRunDetail(result.run.id);
  } catch (error) {
    toast(error.message, "error");
  } finally {
    if (button) { button.disabled = false; button.textContent = original; }
  }
}

async function openItemDeleteDialog(centerId, itemId, name, kind = "item") {
  state.pendingItemDelete = { centerId, itemId, name, kind };
  const message = document.querySelector("#item-delete-message");
  const confirm = document.querySelector("#item-delete-confirm");
  const referenceHost = document.querySelector("#item-delete-references");
  confirm.disabled = true;
  setText(message, "Checking object references...");
  referenceHost.innerHTML = "";
  if (!itemDeleteDialog.open) itemDeleteDialog.showModal();

  if (kind === "simulator") {
    message.textContent = `Determines to delete '${name} '? This removes the emulator configuration in the platform and does not affect the operational records that have been generated.`;
    confirm.disabled = false;
    return;
  }

  try {
    const check = await api(`/api/centers/${centerId}/items/${itemId}/deletion-check`);
    const pending = state.pendingItemDelete;
    if (!pending || pending.centerId !== centerId || pending.itemId !== itemId) return;
    if (check.allowed) {
      message.textContent = `Can delete " ${name} " : There is no active dependency at this time. Only the platform metadata records are deleted; the original file and historical running of the object storage will be preserved.`;
      if ((check.historicalReferences || []).length) {
        referenceHost.innerHTML = html`<p class="reference-heading historical">There's no way to block the removal of any of the following historical ties.</p>${renderReferenceList(check.historicalReferences, true)}`;
      }
      confirm.disabled = false;
    } else {
      message.textContent = `It is not possible to delete "${name}" for the time being: there is an incomplete or still enforceable dependency. Please finish, cancel or modify the following dependency.`;
      referenceHost.innerHTML = html`<p class="reference-heading blocking">Obstruct deletion activity dependent</p>${renderReferenceList(check.blockingReferences || [])}${(check.historicalReferences || []).length ? html`<p class="reference-heading historical">It's a history of unblocked blood.</p>${renderReferenceList(check.historicalReferences, true)}` : ""}`;
    }
  } catch (error) {
    message.textContent = `Could not check deletion condition: ${error.message}`;
  }
}

async function confirmItemDelete(button) {
  const pending = state.pendingItemDelete;
  if (!pending) return;
  button.disabled = true;
  try {
    const path = pending.kind === "simulator" ? `/api/simulators/${pending.itemId}` : `/api/centers/${pending.centerId}/items/${pending.itemId}`;
    await api(path, { method: "DELETE" });
    itemDeleteDialog.close();
    toast(`${pending.name} deleted`);
    state.pendingItemDelete = null;
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
  }
}

itemDeleteDialog.addEventListener("close", () => {
  state.pendingItemDelete = null;
  document.querySelector("#item-delete-confirm").disabled = false;
  document.querySelector("#item-delete-references").innerHTML = "";
});

async function submitSimulator(event) {
  event.preventDefault();
  const button = simulatorForm.querySelector('[type="submit"]');
  const payload = Object.fromEntries(new FormData(simulatorForm).entries());
  payload.capabilities = String(payload.capabilities || "").split(/[,，]/).map((value) => value.trim()).filter(Boolean);
  button.disabled = true;
  try {
    const { simulator } = await api("/api/simulators", { method: "POST", body: JSON.stringify(payload) });
    simulatorDialog.close();
    toast(`${simulator.name} has access to Simulation Center.`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
  }
}

async function submitResource(event) {
  event.preventDefault();
  const button = document.querySelector("#resource-submit");
  const formData = new FormData(resourceForm);
  const kubeconfigFile = formData.get("kubeconfigFile");
  formData.delete("kubeconfigFile");
  const payload = Object.fromEntries(formData.entries());
  const editingResource = state.editingResourceId
    ? (state.model.items.resource || []).find((resource) => resource.id === state.editingResourceId)
    : null;
  if (editingResource) { payload.resourceType = editingResource.resourceType; payload.expectedRevision = editingResource.revision; }
  if (payload.port) payload.port = Number(payload.port);
  if (payload.resourceType === "ssh_machine") ["apiServer", "context", "namespace", "sshGatewayResourceId", "imagePullSecrets"].forEach((key) => delete payload[key]);
  else ["host", "port", "username", "workspaceRoot", "jumpHost"].forEach((key) => delete payload[key]);
  button.disabled = true;
  setText(button, "Saving and discovering…");
  try {
    if (payload.resourceType === "kubernetes_cluster" && payload.authMethod === "kubeconfig_upload") {
      const uploaded = await uploadKubeconfig(kubeconfigFile);
      payload.credentialRef = uploaded.credentialRef;
      payload.authMethod = "kubeconfig";
    }
    const endpoint = editingResource ? `/api/resources/${editingResource.id}` : "/api/resources";
    const { resource } = await api(endpoint, { method: editingResource ? "PATCH" : "POST", body: JSON.stringify(payload) });
    const { report } = await api(`/api/resources/${resource.id}/check`, { method: "POST", body: "{}" });
    resourceDialog.close();
    state.editingResourceId = null;
    toast(`${resource.name} already ${editingResource ? "Update" : "Add"}. ${report.message}`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Save & discover");
  }
}

async function checkResource(resourceId) {
  try {
    const { report } = await api(`/api/resources/${resourceId}/check`, { method: "POST", body: "{}" });
    toast(report.message, report.success ? "normal" : "error");
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  }
}

async function prepareResource(resourceId, button) {
  button.disabled = true;
  try {
    const { preparation } = await api(`/api/resources/${resourceId}/prepare-execution`, { method: "POST", body: "{}" });
    toast(`${preparation.namespace} ${preparation.created ? "Created" : "Exists"}; continuing running environment validation`);
  } catch (error) { toast(error.message, "error"); }
  finally { button.disabled = false; }
}

function openResourceDeleteDialog(kind, id, name, isDefault = false) {
  state.pendingResourceDelete = { kind, id, name, isDefault };
  setText(document.querySelector("#resource-delete-title"), kind === "compute" ? "Delete compute resource" : "Delete storage resource");
  document.querySelector("#resource-delete-message").textContent = kind === "compute"
    ? `Confirms that delete the calculated resource'${name} '? The history running SourceBinding snapshot will continue to be maintained.`
    : `Confirms that the ${isDefault ? "Current default" : ""} storage resource "${name}" should be deleted? If data sets, tasks or file references are still available, the system will refuse to delete and signal migration.`;
  const button = document.querySelector("#resource-delete-confirm");
  button.disabled = false;
  setText(button, "Confirm deletion");
  resourceDeleteDialog.showModal();
}

async function confirmResourceDelete(button) {
  const pending = state.pendingResourceDelete;
  if (!pending) return;
  button.disabled = true;
  setText(button, "Deleting…");
  try {
    const endpoint = pending.kind === "compute"
      ? `/api/resources/${pending.id}`
      : `/api/settings/storage-backends/${pending.id}`;
    const result = await api(endpoint, { method: "DELETE" });
    resourceDeleteDialog.close();
    state.pendingResourceDelete = null;
    const notes = [];
    if (pending.kind === "compute" && result.historicalBindingsRetained) notes.push(`${result.historicalBindingsRetained} historical resource binding preserved`);
    if (result.credentialCleanup === "cleanup_failed") notes.push("Could not close temporary folder: %s");
    if (result.wasDefault) notes.push("Platform has returned to environmental variable storage configuration");
    toast(`${pending.name} deleted ${notes.length ? `，${notes.join("；")}` : ""}`, result.credentialCleanup === "cleanup_failed" ? "error" : "normal");
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
    button.disabled = false;
    setText(button, "Confirm deletion");
  }
}

async function submitStorageBackend(event) {
  event.preventDefault();
  const button = document.querySelector("#storage-backend-submit");
  const payload = Object.fromEntries(new FormData(storageBackendForm).entries());
  payload.setDefault = storageBackendForm.elements.setDefault.checked;
  payload.prefixes = { datasets: payload.datasetPrefix, assets: payload.assetPrefix, scenarios: payload.scenarioPrefix, simulation: payload.simulationPrefix, training: payload.trainingPrefix, evaluation: payload.evaluationPrefix, previews: payload.previewPrefix };
  ["datasetPrefix", "assetPrefix", "scenarioPrefix", "simulationPrefix", "trainingPrefix", "evaluationPrefix", "previewPrefix"].forEach((key) => delete payload[key]);
  button.disabled = true;
  setText(button, "Saving…");
  try {
    const { backend } = await api("/api/settings/storage-backends", { method: "POST", body: JSON.stringify(payload) });
    const { report } = await api(`/api/settings/storage-backends/${backend.id}/check`, { method: "POST", body: "{}" });
    storageBackendDialog.close();
    toast(`${backend.name} saved. ${report.message}`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Save configuration");
  }
}

async function submitMetadataDatabase(event) {
  event.preventDefault();
  const button = document.querySelector("#metadata-database-submit");
  const payload = Object.fromEntries(new FormData(metadataDatabaseForm).entries());
  if (payload.provider === "sqlite") ["host", "port", "database", "user", "sslMode", "credentialRef"].forEach((key) => delete payload[key]);
  else delete payload.sqlitePath;
  if (payload.port) payload.port = Number(payload.port);
  button.disabled = true;
  setText(button, "Saving…");
  try {
    const result = await api("/api/settings/metadata-databases", { method: "POST", body: JSON.stringify(payload) });
    metadataDatabaseDialog.close();
    toast(result.message);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  } finally {
    button.disabled = false;
    setText(button, "Save startup configuration");
  }
}

async function runStorageBackendAction(backendId, action) {
  try {
    const result = await api(`/api/settings/storage-backends/${backendId}/${action}`, { method: "POST", body: "{}" });
    toast(action === "activate" ? `${result.backend.name} has been set as default dataset storage` : result.report.message);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  }
}

async function runDemo() {
  try {
    const selectedResource = (state.model.items.resource || []).find((item) => item.resourceType === "kubernetes_cluster" && englishStatus(item.status) === "Healthy");
    const result = await api("/api/runs", {
      method: "POST",
      body: JSON.stringify({
        type: "simulation",
        name: "Indoor Car Video and Multimodular Episode Generation",
        resourceId: selectedResource?.id,
        resource: selectedResource?.name || "Waiting for resource centre matching",
        config: { scenario: "Warehouse-A@v4", robot: "AMR-02@v8", episodes: 1000, outputs: ["RGB", "Depth", "LiDAR", "State", "Action"] }
      })
    });
    toast(`${result.run.name} has entered the queue.`);
    await refresh({ quiet: true });
  } catch (error) {
    toast(error.message, "error");
  }
}

async function openProcessingAssistant(dataset, message) {
  await openAgent("data", dataset.name, datasetRef(dataset));
  if (state.assistantCenter !== "data" || !agentDrawer.classList.contains("open")
    || !state.assistantReferences.some(ref => ref.id === dataset.id && ref.version === dataset.version)) {
    throw new Error("Please reopen the processing entrance if the context is not ready.");
  }
  document.querySelector("#agent-input").value = message;
  await sendAgentMessage({preventDefault() {}});
}

async function openWorkflowAssistant(draft) {
  const dataset = (state.model.items.data || []).find(d => datasetMatches(d, draft.binding?.sourceDatasetId));
  await openAgent("data", dataset?.name, dataset ? datasetRef(dataset) : null);
  // Do not accidentally attach a workflow to an unrelated restored conversation.
  await changeAssistantSession("");
  state.assistantWorkflowDraftId = draft.id;
  if (dataset) state.assistantReferences = [datasetReference(dataset)];
  renderAssistantReferences();
  document.querySelector("#agent-input").value = "";
  document.querySelector("#agent-input").focus();
}

async function openAgent(centerId, selectedItem, selectedItemId) {
  const epoch = ++state.assistantEpoch;
  state.assistantCenter = centerId;
  state.assistantSession = null;
  state.assistantReferences = [];
  state.assistantWorkflowDraftId = null;
  state.assistantPendingRequest = null;
  state.selectedItemId = selectedItemId || null;
  state.centerId = centerId;
  state.selectedItem = selectedItem || null;
  const center = state.model.centers.find((item) => item.id === centerId) || {
    id: "settings",
    name: "Settings",
    assistantName: "Settings Assistant",
    assistantIntro: "Check the Platform ' s storage backend, path planning and voucher references to generate secure and auditable configuration recommendations."
  };
  setText(document.querySelector("#agent-name"), center.assistantName);
  document.querySelector("#agent-context").textContent = selectedItem
    ? `Current context: ${center.name} / ${selectedItem}. The assistant can only make recommendations or drafts through the control tool of this module.`
    : centerId === "data"
      ? `Current context: ${center.name}. Type # an optional data set in the input box; the assistant binds the only dataset ID and version.`
      : `Current context: ${center.name}. No specific objects have been bound and an official version will be required before execution.`;
  document.querySelector("#agent-thread").innerHTML = html`<div class="message agent"><b>${msg(center.assistantName)}</b>${msg(center.assistantIntro)}<br><small>The plan is currently based on built-in rules and has not yet been implemented through external models. The sessions are stored on the platform and can be resumed at any time.</small></div>`;
  document.querySelector("#agent-input").value = "";
  document.querySelector("#agent-mentions").hidden = true;
  agentDrawer.classList.add("open");
  agentDrawer.setAttribute("aria-hidden", "false");
  agentBackdrop.classList.add("open");
  setAssistantBusy(true);
  try {
    const result = await api(`/api/assistants/${centerId}/sessions`);
    if (epoch !== state.assistantEpoch) return;
    renderSessionOptions(result.sessions, result.nextOffset);
    if (result.sessions.length && !selectedItemId) await loadAssistantSession(result.sessions[0].id, epoch);
    if (selectedItemId && centerId === "data") {
      const item = (state.model.items.data || []).find(d => datasetMatches(d, selectedItemId));
      if (item) state.assistantReferences = [datasetReference(item)];
    }
    renderAssistantReferences();
  } catch (error) { if (epoch === state.assistantEpoch) toast(error.message, "error"); }
  finally { if (epoch === state.assistantEpoch) setAssistantBusy(false); }
  setTimeout(() => document.querySelector("#agent-input").focus(), 100);
}

function setAssistantBusy(busy) {
  document.querySelector("#agent-form button[type=submit]").disabled = busy;
  document.querySelector("#agent-new-session").disabled = busy;
  document.querySelector("#agent-session-select").disabled = busy;
}

function renderSessionOptions(sessions, nextOffset = null) {
  const select = document.querySelector("#agent-session-select");
  select.innerHTML = markup('<option value="">New conversation</option>') + sessions.map(s => html`<option value="${escapeHtml(s.id)}">${escapeHtml(s.title)} . ${s.revision} Round</option>`).join("") + (nextOffset == null ? "" : html`<option value="page:${nextOffset}">Earlier conversations…</option>`);
  select.value = state.assistantSession?.id || "";
}

async function loadAssistantSession(id, epoch = state.assistantEpoch) {
  const { session } = await api(`/api/assistants/${state.assistantCenter}/sessions/${encodeURIComponent(id)}`);
  if (epoch !== state.assistantEpoch) return;
  state.assistantSession = { id: session.id, revision: session.revision };
  state.assistantPendingRequest = null;
  state.assistantReferences = session.context?.references || [];
  state.assistantWorkflowDraftId = session.context?.workflowDraftId || null;
  state.selectedItemId = session.context?.selectedItemId || null;
  state.selectedItem = session.context?.selectedItem || state.model.items?.[state.assistantCenter]?.find(item => item.id === state.selectedItemId)?.name || null;
  document.querySelector("#agent-session-select").value = session.id;
  document.querySelector("#agent-thread").replaceChildren();
  for (const turn of session.turns) { appendUserMessage(turn.message); appendAgentAnswer(turn.answer); }
  renderAssistantReferences();
}

function renderAssistantReferences() {
  document.querySelector("#agent-references").innerHTML = state.assistantReferences.map(ref => html`<button type="button" data-action="remove-agent-reference" data-reference-id="${escapeHtml(datasetRef(ref))}" title="${escapeHtml(ref.id)}">#${escapeHtml(ref.name || state.model.items?.data?.find(item => datasetRef(item) === datasetRef(ref))?.name || ref.id)} <b>${escapeHtml(ref.version)}</b><span aria-label="Remove reference">×</span></button>`).join("") + (state.assistantWorkflowDraftId ? html`<button type="button" data-action="remove-workflow-reference" title="${escapeHtml(state.assistantWorkflowDraftId)}">Pipeline · ${escapeHtml(state.assistantWorkflowDraftId)} <span aria-label="Remove reference">×</span></button>` : "");
}

async function changeAssistantSession(id) {
  const epoch = ++state.assistantEpoch;
  state.assistantPendingRequest = null;
  setAssistantBusy(true);
  try {
    if (id.startsWith("page:")) {
      const result = await api(`/api/assistants/${state.assistantCenter}/sessions?offset=${Number(id.slice(5))}`);
      if (epoch === state.assistantEpoch) renderSessionOptions(result.sessions, result.nextOffset);
    } else if (id) await loadAssistantSession(id, epoch);
    else {
      state.assistantSession = null;
      state.assistantReferences = [];
      state.assistantWorkflowDraftId = null;
      state.selectedItemId = null;
      state.selectedItem = null;
      document.querySelector("#agent-session-select").value = "";
      document.querySelector("#agent-thread").innerHTML = markup('<div class="message agent">New session is ready. Enter the task; use # quotes for the version of the data set, the reference continues to follow the message and can be removed by clicking on x. Do not fill the key in the dialogue.</div>');
      renderAssistantReferences();
    }
    document.querySelector("#agent-input").value = "";
  } catch (error) { toast(error.message, "error"); }
  finally { if (epoch === state.assistantEpoch) setAssistantBusy(false); }
}

function updateAgentMentions() {
  const host = document.querySelector("#agent-mentions");
  const input = document.querySelector("#agent-input");
  if (state.assistantCenter !== "data") {
    host.hidden = true;
    return;
  }
  const beforeCursor = input.value.slice(0, input.selectionStart ?? input.value.length);
  const marker = beforeCursor.lastIndexOf("#");
  if (marker < 0 || beforeCursor.slice(marker + 1).includes("\n")) {
    host.hidden = true;
    return;
  }
  const query = beforeCursor.slice(marker + 1).trim().toLowerCase();
  const datasets = (state.model.items.data || [])
    .filter((dataset) => !query || dataset.name.toLowerCase().includes(query) || dataset.id.toLowerCase().includes(query))
    .slice(0, 8);
  host.innerHTML = datasets.length
    ? html`<div class="agent-mention-title">Reference dataset version</div>${datasets.map((dataset) => html`<button type="button" data-action="agent-mention" data-mention-id="${escapeHtml(datasetRef(dataset))}"><b>${escapeHtml(dataset.name)}</b><span>${escapeHtml(dataset.version || "-")} · ${escapeHtml(dataset.id)}</span></button>`).join("")}`
    : html`<div class="agent-mention-empty">No matching data set; multiple versions of same name entered #DDS ID</div>`;
  host.hidden = false;
}

function insertAgentMention(id) {
  const input = document.querySelector("#agent-input");
  const cursor = input.selectionStart ?? input.value.length;
  const dataset = (state.model.items.data || []).find(item => datasetMatches(item, id));
  if (!dataset) return;
  const result = insertDatasetMention(input.value, cursor, dataset);
  if (!result) return;
  if (state.assistantReferences.length >= 8 && !state.assistantReferences.some(ref => datasetRef(ref) === id)) return toast("Maximum 8 versions quoted", "error");
  state.assistantReferences = addReference(state.assistantReferences, result.reference);
  input.value = result.text;
  input.setSelectionRange(result.cursor, result.cursor);
  renderAssistantReferences();
  document.querySelector("#agent-mentions").hidden = true;
  input.focus();
}

function closeAgent() {
  agentDrawer.classList.remove("open");
  agentDrawer.setAttribute("aria-hidden", "true");
  agentBackdrop.classList.remove("open");
}

async function sendAgentMessage(event) {
  event.preventDefault();
  const input = document.querySelector("#agent-input");
  const message = input.value.trim();
  if (!message) return;
  const epoch = state.assistantEpoch;
  const center = state.assistantCenter;
  const context = { references: state.assistantReferences };
  if (state.assistantWorkflowDraftId) context.workflowDraftId = state.assistantWorkflowDraftId;
  if (center !== "data" && state.selectedItemId) context.selectedItemId = state.selectedItemId;
  setAssistantBusy(true);
  const pending = appendPendingMessage();
  try {
    if (!state.assistantSession) {
      const result = await api(`/api/assistants/${center}/sessions`, { method: "POST" });
      if (epoch !== state.assistantEpoch) return;
      state.assistantSession = { id: result.session.id, revision: result.session.revision };
      const option = new Option("Current Session", result.session.id);
      document.querySelector("#agent-session-select").append(option);
    }
    const session = state.assistantSession;
    const previous = state.assistantPendingRequest;
    const request = previous && previous.message === message && JSON.stringify(previous.context) === JSON.stringify(context)
      ? previous : { message, context, requestId: crypto.randomUUID(), expectedRevision: session.revision };
    state.assistantPendingRequest = request;
    const result = await api(`/api/assistants/${center}/sessions/${session.id}/messages`, {
      method: "POST",
      body: JSON.stringify(request)
    });
    if (epoch !== state.assistantEpoch) return;
    state.assistantSession = { id: result.session.id, revision: result.session.revision };
    state.assistantPendingRequest = null;
    if (input.value.trim() === message) input.value = "";
    pending.remove();
    // Render the Agent transcript so a response-lost retry never duplicates a turn.
    document.querySelector("#agent-thread").replaceChildren();
    for (const turn of result.session.turns) { appendUserMessage(turn.message); appendAgentAnswer(turn.answer); }
    state.assistantReferences = result.session.context.references;
    state.assistantWorkflowDraftId = result.session.context.workflowDraftId || null;
    renderAssistantReferences();
    const select = document.querySelector("#agent-session-select");
    const option = [...select.options].find(o => o.value === result.session.id);
    if (option) option.textContent = `${result.session.title} . ${result.session.revision} Round`;
    select.value = result.session.id;
  } catch (error) {
    if (epoch !== state.assistantEpoch) return;
    pending.textContent = error.message;
    pending.classList.add("error");
  } finally { if (epoch === state.assistantEpoch) setAssistantBusy(false); }
}

function appendUserMessage(text) {
  const message = document.createElement("div");
  message.className = "message user";
  message.textContent = text;
  document.querySelector("#agent-thread").append(message);
  message.scrollIntoView({ behavior: "smooth", block: "end" });
}

function appendPendingMessage() {
  const message = document.createElement("div");
  message.className = "message agent";
  setText(message, "Analysing field context...");
  document.querySelector("#agent-thread").append(message);
  message.scrollIntoView({ behavior: "smooth", block: "end" });
  return message;
}

function appendAgentAnswer(answer) {
  const message = document.createElement("div");
  message.className = "message agent";
  const title = document.createElement("b");
  title.textContent = answer.title;
  const summary = document.createElement("div");
  summary.textContent = answer.summary;
  const list = document.createElement("ul");
  answer.suggestions.forEach((suggestion) => {
    const item = document.createElement("li");
    item.textContent = suggestion;
    list.append(item);
  });
  const note = document.createElement("small");
  note.textContent = `${answer.proposedAction} · ${answer.verificationStatus}`;
  message.append(title, summary, list);
  if (answer.assistantRuntime) {
    const runtime = document.createElement("small");
    runtime.textContent = `Internal Planner Assistant Quoting ${answer.references?.length || 0} Official Version Quite untamed.`;
    message.append(runtime);
  }
  if (answer.storageEvidence) {
    const evidence = document.createElement("section");
    evidence.className = "reader-plan";
    evidence.innerHTML = html`<b>Input data: ${escapeHtml(evidenceLabel(answer.storageEvidence))}</b><p>${escapeHtml(answer.storageEvidence.message || "Not verified")}</p><button type="button" data-action="preview-dataset" data-dataset-id="${escapeHtml(answer.sourceDatasetId)}">Check storage / preview sample</button>`;
    message.append(evidence);
  }
  if (answer.lineage) {
    const entry = document.createElement("section");
    entry.className = "reader-plan";
    entry.innerHTML = html`<b>Blood search. Official version.</b><code>${escapeHtml(answer.lineage.datasetId)}</code><button type="button" data-action="dataset-lineage" data-dataset-id="${escapeHtml(answer.lineage.datasetId)}">Open lineage & deletion impact</button>`;
    message.append(entry);
  }
  if (answer.pipelineDraft) {
    const draft = answer.pipelineDraft;
    state.pipelineDrafts.set(draft.id, draft);
    const card = document.createElement("section");
    card.className = "conversation-pipeline";
    card.dataset.pipelineDraft = draft.id;
    card.innerHTML = html`
      <div class="conversation-pipeline-head"><span>Processing intent . Intermediate draft</span><b>${escapeHtml(draft.templateName)}</b></div>
      <div class="lineage-flow"><span>${escapeHtml(draft.sourceDatasetName)}</span><i>→</i><strong>${escapeHtml(draft.outputName)}</strong></div>
      <p>${escapeHtml(draft.description)}</p>
      ${draft.modelSpec?.name ? html`<div class="reader-plan"><b>Model reasoning</b><span>${escapeHtml(draft.modelSpec.name)} . ${escapeHtml(draft.modelSpec.task)} . Output ${(draft.modelSpec.outputs || []).map(escapeHtml).join("、")}</span></div>` : ""}
      ${draft.resourceName ? html`<div class="reader-plan"><b>Recommended computing resources</b><span>${escapeHtml(draft.resourceName)} · Kubernetes · ≥ 1 GPU</span></div>` : draft.modelSpec?.name ? html`<div class="reader-plan"><b>Compute resources</b><span>Current non-compliant health K8s GPU cluster, which requires a selection of resources before saving</span></div>` : ""}
      <div class="reader-plan"><b>Read Scheme</b><span>${escapeHtml((draft.readerPlan?.readers || []).map((item) => item.type).join(" + ") || "To be generated Reder Recipe")} . Context ${Number(draft.datasetEvidence?.score || 0)}/100 ${escapeHtml(draft.datasetEvidence?.validationStatus || "Unverified")}</span></div>
      <div class="pipeline-steps">${draft.steps.map((step, index) => html`<span><i>${index + 1}</i>${escapeHtml(step)}</span>`).join("")}</div>
      <div class="conversation-preview" data-preview-result>Not yet implemented. The treatment plan can be checked; real samples and effects need to be generated after the implementer is running.</div>
      <div class="conversation-pipeline-actions"><button type="button" data-action="preview-agent-pipeline" data-draft-id="${escapeHtml(draft.id)}">Check missing capabilities</button><button type="button" class="persist" data-action="workflow-from-draft" data-draft-id="${escapeHtml(draft.id)}">Generate / review code draft</button></div>`;
    message.append(card);
  }
  if (answer.workflowProposal) {
    const id = crypto.randomUUID();
    state.workflowProposals.set(id, answer.workflowProposal);
    const card = document.createElement("section");
    card.className = "conversation-pipeline";
    card.innerHTML = html`<b>Pipeline change proposal</b><p>${escapeHtml(answer.workflowProposal.notes || "")}</p><small>${answer.workflowProposal.draftId ? escapeHtml(`${answer.workflowProposal.draftId} · r${answer.workflowProposal.expectedRevision}`) : msg("New draft")} · ${answer.workflowProposal.validation?.valid ? msg("Code validation passed") : msg("Needs editing and validation")}</small><details><summary>View Code</summary><pre>${escapeHtml(answer.workflowProposal.codeText || "")}</pre></details><button type="button" data-action="review-workflow-proposal" data-proposal-id="${id}">Review changes</button>`;
    message.append(card);
  }
  if (answer.resourceMatch) {
    const match = answer.resourceMatch;
    state.resourceMatches.set(match.id, match);
    const candidates = match.candidates || [];
    const card = document.createElement("section");
    card.className = "conversation-resource-match";
    card.dataset.resourceMatch = match.id;
    const requirement = match.constraints?.workspaceStorage?.display || "Not specified";
    card.innerHTML = html`
      <div class="conversation-pipeline-head"><span>Resource Matching Results</span><b>${candidates.length} Candidates</b></div>
      <div class="resource-match-rule"><span>Resource type</span><b>${escapeHtml(match.constraints?.resourceType || "any")}</b><span>Work Directory to Schedule Space</span><b>${escapeHtml(requirement)}</b></div>
      <div class="resource-match-candidates">${candidates.length ? candidates.map((candidate, index) => html`<div class="resource-match-candidate ${index === 0 ? "recommended" : ""}"><div><b>${escapeHtml(candidate.name)}${index === 0 ? msg(" :: Recommendations") : ""}</b><small>${escapeHtml(candidate.resourceType)} · ${escapeHtml(candidate.status)}</small></div><strong>${Number(candidate.allocatableGiB || 0).toLocaleString()} GiB</strong></div>`).join("") : html`<div class="conversation-preview">There are no computing resources to meet the conditions.</div>`}</div>
      <div class="conversation-preview" data-resource-binding-result>Candidates come from the latest system detection; automatic re-detection and validation prior to creation.</div>
      ${match.recommended ? html`<div class="conversation-pipeline-actions"><button type="button" class="persist" data-action="bind-agent-resource" data-match-id="${escapeHtml(match.id)}">Create task with recommended resource</button></div>` : ""}`;
    message.append(card);
  }
  if (answer.operationDraft) {
    const draft = answer.operationDraft;
    state.operationDrafts.set(draft.id, draft);
    const card = document.createElement("section");
    card.className = "conversation-operation-draft";
    card.dataset.operationDraft = draft.id;
    const bindings = Object.entries(draft.payload || {}).filter(([key, value]) => /Id$|Ref$/.test(key) && value).map(([key, value]) => html`<span><b>${escapeHtml(key)}</b><code>${escapeHtml(value)}</code></span>`).join("");
    card.innerHTML = html`<div class="conversation-pipeline-head"><span>Draft ${escapeHtml(draft.objectType || "Field Object")}</span><b>${escapeHtml(draft.title)}</b></div><p>${escapeHtml(draft.description || "The assistant has converted the natural language needs into a editable structured definition.")}</p>${bindings ? html`<div class="operation-bindings">${bindings}</div>` : ""}<div class="conversation-preview" data-operation-result>It was currently only a draft; it was still subject to field validation and simulation, training and evaluation would not be automatically activated.</div><div class="conversation-pipeline-actions"><button type="button" class="persist" data-action="persist-operation-draft" data-draft-id="${escapeHtml(draft.id)}">Save domain draft</button></div>`;
    message.append(card);
    if (draft.kind === 'dataset_catalog_enrichment') {
      card.querySelector('[data-operation-result]').insertAdjacentHTML('beforebegin',renderCatalogProposal(draft.proposal));
      setText(card.querySelector('[data-operation-result]'), 'Only update card attributes; preserve documentation and resources. No Pipeline runs.');
      setText(card.querySelector('button'),draft.proposal.changed ? 'Confirm attributes' : 'No fields can be safely completed');
      card.querySelector('button').disabled=!draft.proposal.changed;
    } else if (draft.kind === "dataset_preview") {
      setText(card.querySelector("[data-operation-result]"), "Reads only navigation, does not create jobs or modify data.");
      setText(card.querySelector("button"), "Open episode preview");
    } else if (draft.kind === "dataset_storage_check") {
      setText(card.querySelector("[data-operation-result]"), "Call the same storage check API as the Web page after confirmation, save the system check evidence.");
      setText(card.querySelector("button"), "Confirm storage check");
    } else if (draft.kind === "execution_run") {
      setText(card.querySelector("[data-operation-result]"), "Create a task after confirmation; still to be submitted in operational details and not automatically executed.");
      setText(card.querySelector("button"), "Create validation task");
    }
  }
  message.append(note);
  document.querySelector("#agent-thread").append(message);
  message.scrollIntoView({ behavior: "smooth", block: "end" });
}

async function persistOperationDraft(draftId, button) {
  const draft = state.operationDrafts.get(draftId);
  if (!draft) return toast("Operation draft expired", "error");
  if (draft.kind === "dataset_preview") { await openDatasetPreview(draft.payload.datasetId); return; }
  const resultHost = document.querySelector(`[data-operation-draft="${draftId}"] [data-operation-result]`);
  button.disabled = true;
  setText(button, "Saving…");
  try {
    if(draft.kind === 'dataset_catalog_enrichment') {
      await api(`/api/datasets/${encodeURIComponent(draft.payload.datasetId)}/card/apply`,{method:'POST',body:JSON.stringify({sourceFingerprint:draft.payload.sourceFingerprint,confirmed:true})});
      setText(resultHost,'Card attributes updated with evidence. Documentation, resources and data files are unchanged.');
      setText(button,'Card attributes updated');
      await refresh({quiet:true});
      return;
    }
    if (draft.kind === "dataset_storage_check") {
      const report = await api(`/api/datasets/${draft.payload.datasetId}/storage-check`, {method:"POST", body:"{}"});
      resultHost.textContent = `${evidenceLabel(report)}: ${report.message}. Output written back: ${report.outputWrite?.verified ? "It's through." : "Not passed"}. Checking evidence saved, no reasoning executed.`;
      setText(button, "Recheck storage");
      button.disabled = false;
      return;
    }
    if (draft.kind === "execution_run") {
      const { run } = await api("/api/runs", { method: "POST", body: JSON.stringify(draft.payload) });
      resultHost.textContent = `Created ${run.name}; submission needs to be confirmed in detail.`;
      setText(button, "_Other Organiser");
      await refresh({ quiet: true });
      closeAgent();
      await openRunDetail(run.id);
      return;
    }
    const { item } = await api(`/api/centers/${draft.centerId}/items`, { method: "POST", body: JSON.stringify(draft.payload) });
    resultHost.textContent = `${item.name} (${item.version}) saved. Please enter ${state.model.centers.find((center) => center.id === draft.centerId)?.name || "Open center"} for editing or verification.`;
    setText(button, "Saved");
    await refresh({ quiet: true });
  } catch (error) {
    resultHost.textContent = error.message;
    button.disabled = false;
    setText(button, "Retry save");
  }
}

async function bindAgentResourceMatch(matchId, button) {
  const match = state.resourceMatches.get(matchId);
  const resource = match?.recommended;
  if (!match || !resource) return toast("Resource matching results are invalid", "error");
  const resultHost = document.querySelector(`[data-resource-match="${matchId}"] [data-resource-binding-result]`);
  button.disabled = true;
  setText(button, "Redetecting and binding...");
  try {
    const { report } = await api(`/api/resources/${resource.resourceId}/check`, { method: "POST", body: "{}" });
    if (!report.success) throw new Error(report.message);
    const { run } = await api("/api/runs", {
      method: "POST",
      body: JSON.stringify({
        type: match.taskDraft?.type || "data",
        name: match.taskDraft?.name || "Tasks created by resource assistant",
        resourceId: resource.resourceId,
        resourceRequirements: match.constraints,
        config: { selectedBy: "resource-assistant", resourceMatchId: match.id }
      })
    });
    resultHost.innerHTML = html`<b>ResearchBinding created</b><br>${escapeHtml(run.id)} ${escapeHtml(run.resource)} . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . . .`;
    setText(button, "Job created");
    toast(`${run.name} bound ${run.resource}`);
    await refresh({ quiet: true });
  } catch (error) {
    resultHost.textContent = error.message;
    resultHost.classList.add("error");
    button.disabled = false;
    setText(button, "Revalidate & create task");
    toast(error.message, "error");
  }
}

async function previewAgentPipeline(draftId, button) {
  const draft = state.pipelineDrafts.get(draftId);
  if (!draft) return toast("Pipeline draft expired", "error");
  const card = document.querySelector(`[data-pipeline-draft="${draftId}"]`);
  const resultHost = card?.querySelector("[data-preview-result]");
  button.disabled = true;
  setText(button, "Checking program...");
  try {
    const { preview } = await api("/api/data-pipelines/preview", { method: "POST", body: JSON.stringify({ ...draft, probeResource: true }) });
    draft.preview = preview;
    resultHost.innerHTML = html`<div class="preview-effect-head"><b>Planned check completed. Not implemented.</b><small>No data read, no model prediction or impact indicators generated</small></div><p>${escapeHtml(preview.message)}</p><div class="preview-effect-count"><span>Source size: ${preview.declaredInputEpisodes == null ? msg("Unknown, waiting for actual reading") : `${Number(preview.declaredInputEpisodes).toLocaleString()} (registration value, not verified)`}</span></div>`;
    resultHost.innerHTML += renderPipelinePreflight(preview.preflight);
    setText(button, "Recheck plan");
    toast("Processing plan checked, not implemented");
  } catch (error) {
    toast(error.message, "error");
    setText(button, "Check processing plan");
  } finally {
    button.disabled = false;
  }
}

function previewMedia(file) {
  if (!file) return;
  if (state.mediaUrl) URL.revokeObjectURL(state.mediaUrl);
  state.mediaUrl = URL.createObjectURL(file);
  const preview = document.querySelector("#media-preview");
  if (!preview) return;
  preview.replaceChildren();
  let element;
  if (file.type.startsWith("image/")) {
    element = document.createElement("img");
    element.alt = file.name;
  } else if (file.type.startsWith("video/")) {
    element = document.createElement("video");
    element.controls = true;
  } else {
    setText(preview, "The current file is not a picture or video supported by the browser");
    return;
  }
  element.src = state.mediaUrl;
  preview.append(element);
  toast(`Previewing locally: ${file.name}`);
}

function updateExecutionOperators() {
  const form = document.querySelector("#execution-form");
  const resource = state.model.items.resource.find(r => r.id === form.elements.resourceId.value);
  const dataset = state.model.items.data.find(d => datasetMatches(d, form.elements.datasetId.value));
  const previous = form.elements.task.value;
  const operators = availableOperators(state.model.executionOperators, resource, dataset);
  form.elements.task.innerHTML = operators.map(o => html`<option value="${escapeHtml(o.id)}">${msg(o.name)} · v${escapeHtml(o.version)}</option>`).join("");
  if (operators.some(o => o.id === previous)) form.elements.task.value = previous;
  form.querySelector('[type="submit"]').disabled = operators.length === 0;
  updateExecutionContract();
}

function updateExecutionContract() {
  const form = document.querySelector("#execution-form");
  const operator = state.model.executionOperators?.operators.find(o => o.id === form.elements.task.value);
  const description = document.querySelector("#execution-contract-description");
  if (!operator) { setText(description, "There is no built-in calculator for the current resource and data set path."); return; }
  form.elements.timeoutSeconds.max = String(operator.timeoutSeconds);
  form.elements.timeoutSeconds.value = String(Math.min(Number(form.elements.timeoutSeconds.value) || operator.timeoutSeconds, operator.timeoutSeconds));
  description.textContent = `${operator.description} maximum ${operator.timeoutSeconds} seconds. ${operator.inputAccess === "scoped_object_grant" ? "Storage checks are to be completed in the dataset preview before creation; node is authorized only by short-term objects." : ""} ${operator.requirements?.gpuCount ? `${operator.requirements.gpuCount} GPU and existing fixed summary Docker mirrors are required.` : ""}`;
}

function openExecutionDialog(resourceId) {
  const form = document.querySelector("#execution-form");
  form.reset();
  form.elements.datasetId.innerHTML = (state.model.items.data || []).filter(d => d.lifecycle !== "archived").map(d => html`<option value="${escapeHtml(datasetRef(d))}">${escapeHtml(d.name)} · ${escapeHtml(d.version)}</option>`).join("");
  form.elements.resourceId.innerHTML = (state.model.items.resource || []).filter(r => ["ssh_machine", "kubernetes_cluster"].includes(r.resourceType)).map(r => html`<option value="${escapeHtml(r.id)}">${escapeHtml(r.name)} · ${escapeHtml(r.resourceType)}</option>`).join("");
  if (resourceId) form.elements.resourceId.value = resourceId;
  updateExecutionOperators();
  document.querySelector("#execution-dialog").showModal();
}

document.querySelector("#execution-form").addEventListener("change", event => {
  if (["datasetId", "resourceId"].includes(event.target.name)) updateExecutionOperators();
  if (event.target.name === "task") updateExecutionContract();
});

document.querySelector("#execution-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const values = Object.fromEntries(new FormData(event.target).entries());
  const button = event.submitter;
  button.disabled = true;
  try {
    const { run } = await api("/api/runs", { method: "POST", body: JSON.stringify({ type: "data", name: values.name, resourceId: values.resourceId,
      config: { sourceDatasetId: values.datasetId, executor: { task: values.task, delaySeconds: Number(values.delaySeconds), timeoutSeconds: Number(values.timeoutSeconds) } } }) });
    document.querySelector("#execution-dialog").close();
    await refresh({ quiet: true });
    await openRunDetail(run.id);
  } catch (error) { toast(error.message, "error"); }
  finally { button.disabled = false; }
});

document.addEventListener("click", async (event) => {
  const target = event.target.closest("button");
  if (!target) return;
  if (target.dataset.page) navigate(target.dataset.page, target.dataset.center);
  if (target.dataset.dialogClose) document.querySelector(`#${target.dataset.dialogClose}`)?.close();
  if (target.dataset.datasetMethod) {
    datasetMethodDialog.close();
    if (target.dataset.datasetMethod === "manual") openManualCreate("data");
    if (target.dataset.datasetMethod === "object-uri") openDatasetUriDialog();
    if (target.dataset.datasetMethod === "open-dataset") openOpenDatasetDialog();
  }
  if (target.dataset.action === "refresh") refresh();
  if (target.dataset.action === 'catalog-page') { datasetDirectory.page(Number(target.dataset.offset)); renderCenter(); }
  if (target.dataset.action === 'catalog-clear') { state.datasetCatalogFilter={}; renderCenter(); }
  if (target.dataset.action === "dataset-tags-edit") openDatasetTags(target.dataset.itemId);
  if (target.dataset.action === "dataset-tag-add") addDatasetTagFilter(target.dataset.tag);
  if (target.dataset.action === "dataset-tag-remove") {
    state.datasetTagFilter.tags = state.datasetTagFilter.tags.filter(tag => tagKey(tag) !== tagKey(target.dataset.tag));
    renderCenter();
    document.querySelector('#dataset-tag-select')?.focus();
  }
  if (target.dataset.action === "dataset-tags-untagged") {
    state.datasetTagFilter = { tags: [], mode: 'all', untagged: !state.datasetTagFilter.untagged };
    renderCenter();
    document.querySelector('[data-action="dataset-tags-untagged"]')?.focus();
  }
  if (target.dataset.action === "dataset-tags-clear") {
    state.datasetTagFilter = { tags: [], mode: 'all', untagged: false };
    renderCenter();
    document.querySelector('#dataset-tag-select')?.focus();
  }
  if (target.dataset.action === "dataset-lineage") { itemDetailDialog.close(); runDetailDialog.close(); lineageUI.show(target.dataset.datasetId); }
  if (target.dataset.action === "create") openCreate(target.dataset.center);
  if (target.dataset.action === "resource-check") checkResource(target.dataset.resourceId);
  if (target.dataset.action === "resource-prepare") prepareResource(target.dataset.resourceId, target);
  if (target.dataset.action === "pipeline-check") {
    const pipeline = state.model.dataPipelines.find((p) => p.id === target.dataset.pipelineId);
    if (pipeline) checkPipeline({ ...pipeline, sample: pipeline.preflight?.sample }, target, document.querySelector(`[data-pipeline-check-result="${pipeline.id}"]`));
  }
  if (target.dataset.action === "pipeline-reuse") {
    const pipeline = state.model.dataPipelines.find(p => p.id === target.dataset.pipelineId);
    if (pipeline) workflowUI.openEditor({ datasetId: pipeline.sourceDatasetId, draft: pipeline });
  }
  if (target.dataset.action === "resource-edit") {
    const resource = (state.model.items.resource || []).find((item) => item.id === target.dataset.resourceId);
    if (resource) openResourceDialog(resource);
  }
  if (target.dataset.action === "resource-delete") openResourceDeleteDialog("compute", target.dataset.resourceId, target.dataset.resourceName);
  if (target.dataset.action === "storage-backend-delete") openResourceDeleteDialog("storage", target.dataset.backendId, target.dataset.backendName, target.dataset.backendDefault === "true");
  if (target.dataset.action === "confirm-resource-delete") confirmResourceDelete(target);
  if (target.dataset.action === "open-storage-backend") openStorageBackendDialog();
  if (target.dataset.action === "open-metadata-database") openMetadataDatabaseDialog();
  if (target.dataset.action === "storage-backend-check") runStorageBackendAction(target.dataset.backendId, "check");
  if (target.dataset.action === "open-execution-runtime") openExecutionRuntime();
  if (target.dataset.action === "open-assistant-runtime") openAssistantRuntime();
  if (target.dataset.action === "storage-backend-credentials") openStorageCredentials(target.dataset.backendId);
  if (["dataset-storage-check", "dataset-locate", "dataset-sample-preview"].includes(target.dataset.action)) datasetStorageAction(target.dataset.action, target);
  if (target.dataset.action === "storage-backend-activate") runStorageBackendAction(target.dataset.backendId, "activate");
  if (target.dataset.action === "import-open-dataset") importOpenDataset(target.dataset.datasetId, target);
  if (target.dataset.action === "open-public-dataset-register") openPublicDatasetRegister();
  if (target.dataset.action === "preview-dataset") openDatasetPreview(target.dataset.datasetId);
  if (target.dataset.action === "process-dataset") workflowUI.openForDataset(target.dataset.datasetId);
  if (target.dataset.action === "browse-workflows") workflowUI.openForDataset("");
  if (target.dataset.action === "dataset-tasks") {
    if (itemDetailDialog.open) itemDetailDialog.close();
    workflowUI.openForDataset(target.dataset.datasetId, { tab: "runs" });
  }
  if (target.dataset.action === "open-pipeline") workflowUI.openEditor();
  if (target.dataset.action === "start-dataset-replay") startDatasetReplay();
  if (target.dataset.action === "preview-agent-pipeline") previewAgentPipeline(target.dataset.draftId, target);
  if (target.dataset.action === "workflow-from-draft") {
    const draft = state.pipelineDrafts.get(target.dataset.draftId);
    if (draft) { closeAgent(); workflowUI.openEditor({ datasetId: draft.sourceDatasetId, draft }); }
  }
  if (target.dataset.action === "persist-operation-draft") persistOperationDraft(target.dataset.draftId, target);
  if (target.dataset.action === "bind-agent-resource") bindAgentResourceMatch(target.dataset.matchId, target);
  if (target.dataset.action === "run-detail") openRunDetail(target.dataset.runId);
  if (target.dataset.action === "preparation-result") { runDetailDialog.close(); preparationUI.openForRun(target.dataset.runId); }
  if (target.dataset.action === "workflow-revise") {
    target.disabled = true;
    try { runDetailDialog.close(); await workflowUI.reviseRun(target.dataset.runId); }
    catch (error) { toast(error.message, "error"); }
    finally { target.disabled = false; }
  }
  if (target.dataset.action === "workflow-parent") {
    if (runDetailDialog.open) runDetailDialog.close();
    workflowUI.openDetail(target.dataset.workflowId);
  }
  if (target.dataset.action === "reference-run-detail") {
    if (itemDeleteDialog.open) itemDeleteDialog.close();
    openRunDetail(target.dataset.runId);
  }
  if (target.dataset.action === "open-execution") openExecutionDialog(target.dataset.resourceId);
  if (["run-start", "run-cancel", "run-retry", "run-sync"].includes(target.dataset.action)) {
    const runId = target.dataset.runId || state.selectedRun?.runId;
    runTaskAction(runId, target.dataset.action.replace("run-", ""), target);
  }
  if (target.dataset.action === "item-detail") openItemDetail(target.dataset.center, target.dataset.itemId);
  if (target.dataset.action === "asset-preview") {
    target.disabled = true;
    try { const { openAssetPreview } = await import('./asset-preview.js'); openAssetPreview({center:target.dataset.center,id:target.dataset.itemId,api,apiBase:API_BASE,escapeHtml}); }
    catch(error) { toast(error.message,'error'); }
    finally { target.disabled = false; }
  }
  if (target.dataset.action === "item-revision") {
    const selected = state.selectedDetailItem;
    if (!selected || selected.centerId !== "data") return;
    target.disabled = true;
    try {
      const { item } = await api(`/api/centers/data/items/${selected.itemId}/versions`, { method: "POST", body: "{}" });
      await refresh({ quiet: true });
      itemDetailDialog.close();
      openManualCreate("data", item);
      toast("New editable revisions created, original data not copied");
    } catch (error) { toast(error.message, "error"); }
    finally { target.disabled = false; }
  }
  if (target.dataset.action === "item-validate" || target.dataset.action === "item-launch") {
    const selected = state.selectedDetailItem;
    const centerId = target.dataset.center || selected?.centerId;
    const itemId = target.dataset.itemId || selected?.itemId;
    runCenterItemAction(centerId, itemId, target.dataset.action === "item-launch" ? "launch" : "validate", target);
  }
  if (target.dataset.action === "item-edit") {
    const selected = state.selectedDetailItem;
    const centerId = target.dataset.center || selected?.centerId;
    const itemId = target.dataset.itemId || selected?.itemId;
    try {
      const item = centerId === 'data' ? (await api(`/api/centers/data/items/${encodeURIComponent(itemId)}`)).item : (state.model.items[centerId] || []).find(entry => entry.id === itemId);
      if (item) { if (itemDetailDialog.open) itemDetailDialog.close(); openManualCreate(centerId, item); }
    } catch(error) { toast(error.message,'error'); }
  }
  if (target.dataset.action === "item-delete") openItemDeleteDialog(target.dataset.center, target.dataset.itemId, target.dataset.itemName);
  if (target.dataset.action === "confirm-item-delete") confirmItemDelete(target);
  if (target.dataset.action === "open-simulator") simulationUI.open();
  if (target.dataset.action === "simulator-delete") openItemDeleteDialog("simulation", target.dataset.simulatorId, target.dataset.simulatorName, "simulator");
  if (target.dataset.action === "demo-run") runDemo();
  if (target.dataset.action === "open-agent") openAgent(target.dataset.center);
  if (target.dataset.action === "remove-workflow-reference") { state.assistantWorkflowDraftId = null; renderAssistantReferences(); }
  if (target.dataset.action === "review-workflow-proposal") {
    const proposal = state.workflowProposals.get(target.dataset.proposalId);
    if (proposal) { closeAgent(); void workflowUI.openProposal(proposal).catch(error => toast(error.message, "error")); }
  }
  if (target.dataset.action === "item-agent") openAgent(target.dataset.center, target.dataset.item, target.closest("tr")?.querySelector("[data-item-id]")?.dataset.itemId);
  if (target.dataset.action === "agent-mention") insertAgentMention(target.dataset.mentionId);
  if (target.dataset.action === "remove-agent-reference") {
    const ref = state.assistantReferences.find(ref => datasetRef(ref) === target.dataset.referenceId);
    if (ref) document.querySelector("#agent-input").value = document.querySelector("#agent-input").value.replaceAll(`#${ref.name}@${ref.version}`, "");
    state.assistantReferences = state.assistantReferences.filter(ref => datasetRef(ref) !== target.dataset.referenceId);
    renderAssistantReferences();
  }
  if (target.dataset.action === "pick-media") document.querySelector("#media-file").click();
});

document.querySelector("#refresh-button").addEventListener("click", () => refresh());
document.querySelector("#menu-button").addEventListener("click", () => document.querySelector("#sidebar").classList.toggle("open"));
document.querySelector("#agent-close").addEventListener("click", closeAgent);
document.querySelector("#agent-new-session").addEventListener("click", () => changeAssistantSession(""));
document.querySelector("#agent-session-select").addEventListener("change", event => changeAssistantSession(event.target.value));
document.querySelector("#agent-input").addEventListener("input", updateAgentMentions);
document.querySelector("#agent-input").addEventListener("click", updateAgentMentions);
agentBackdrop.addEventListener("click", closeAgent);
createForm.addEventListener("submit", submitCreate);
datasetUriForm.addEventListener("submit", submitDatasetUri);
document.addEventListener('submit', event => {
  if(event.target.id !== 'dataset-catalog-filter') return;
  event.preventDefault();
  state.datasetCatalogFilter = Object.fromEntries([...new FormData(event.target)].filter(([,value])=>String(value).trim()).map(([key,value])=>[key,String(value).trim()]));
  renderCenter();
});
document.querySelector('#dataset-tags-form').addEventListener('submit', async event => {
  event.preventDefault();
  const form = event.currentTarget;
  const button = event.submitter;
  button.disabled = true;
  try {
    await api(`/api/datasets/${encodeURIComponent(form.dataset.itemId)}/card`, { method: 'PATCH', body: JSON.stringify({ tags: form.elements.tags.value,expectedRevision:Number(form.dataset.revision) }) });
    document.querySelector('#dataset-tags-dialog').close();
    toast(t('Tags saved'));
    await refresh({ quiet: true });
  } catch (error) { setText(document.querySelector('#dataset-tags-error'), error.message); }
  finally { button.disabled = false; }
});
document.addEventListener('change', event => {
  if (event.target.id === 'dataset-tag-select') addDatasetTagFilter(event.target.value);
  if (event.target.id === 'dataset-tag-mode') {
    state.datasetTagFilter.mode = event.target.value;
    renderCenter();
    document.querySelector('#dataset-tag-mode')?.focus();
  }
});
simulatorForm.addEventListener("submit", submitSimulator);
storageBackendForm.addEventListener("submit", submitStorageBackend);
resourceForm.addEventListener("submit", submitResource);
document.querySelector("#resource-type").addEventListener("change", toggleResourceType);
document.querySelector("#resource-auth-method").addEventListener("change", toggleResourceAuth);
document.querySelector("#manual-capacity-override").addEventListener("change", toggleManualCapacityOverride);
metadataDatabaseForm.addEventListener("submit", submitMetadataDatabase);
document.querySelector("#metadata-database-provider").addEventListener("change", toggleMetadataDatabaseFields);
document.querySelector("#storage-backend-provider").addEventListener("change", () => applyStorageProviderPreset({ resetRegion: true, forceEndpoint: true }));
document.querySelector("#storage-backend-endpoint-preset").addEventListener("change", refreshStorageEndpointFromPreset);
document.querySelector("#storage-backend-region").addEventListener("input", refreshStorageEndpointFromPreset);
document.querySelector("#storage-backend-endpoint").addEventListener("input", trackCustomStorageEndpoint);
storageBackendForm.addEventListener("input", (event) => { if (event.target.name?.endsWith("Prefix") || event.target.name === "prefix") updateStoragePrefixPreview(); });
publicDatasetForm.addEventListener("submit", submitPublicDataset);
datasetPipelineForm.addEventListener("submit", submitDatasetPipeline);
document.querySelector("#pipeline-check").addEventListener("click", (event) => {
  if (datasetPipelineForm.reportValidity()) checkPipeline(datasetPipelinePayload(), event.currentTarget, document.querySelector("#pipeline-preflight-result"));
});
document.querySelector("#pipeline-template").addEventListener("change", updatePipelineTemplateSummary);
document.querySelector("#pipeline-source-dataset").addEventListener("change", (event) => {
  const dataset = (state.model.items.data || []).find((item) => datasetMatches(item, event.target.value));
  if (!dataset) return;
  if (!state.reusingPipelineId) datasetPipelineForm.elements.pipelineName.value = `${dataset.name} Data Processing`;
  datasetPipelineForm.elements.outputName.value = `${dataset.name} Generation`;
});
document.querySelector("#agent-form").addEventListener("submit", sendAgentMessage);
document.querySelector("#media-file").addEventListener("change", (event) => previewMedia(event.target.files[0]));
document.querySelector("#global-search").addEventListener("input", (event) => {
  state.search = event.target.value;
  if (state.page !== "overview") render();
});
document.querySelector("#open-dataset-search").addEventListener("input", (event) => {
  state.openDatasetSearch = event.target.value;
  renderOpenDatasetCatalog();
});
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && agentDrawer.classList.contains("open")) closeAgent();
});

document.addEventListener('change', event => {
  if (!event.target.matches('[data-locale-select]')) return;
  const result = setLocale(event.target.value);
  toast(t(result.saved ? 'Language preference saved' : 'Language changed, but browser storage is unavailable. Reopening will use the default language.'), result.saved ? 'normal' : 'error');
});

refresh({ quiet: true });
setInterval(() => {
  if (state.model && document.visibilityState === "visible" && !isInteracting()) {
    refresh({ quiet: true, background: true });
  }
}, 15_000);
