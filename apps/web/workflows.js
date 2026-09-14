import { datasetRef } from "./dataset-model.js";
import { html, markup, ui as msg, t, setText } from './i18n.js';
import { runStatusLabel, taskUsesDataset } from "./run-state.js";
import { preparationRuntimeFields } from "./dataset-preparation.js";

export const workflowStatus = status => ({ queued: "Pending submission", running: "Running", cancelling: "Stopping", completed: "Completed", failed: "Failed", cancelled: "Cancelled" }[status] || status);
export const workflowTerminal = status => ["completed", "failed", "cancelled"].includes(status);

export function processingPrompt(dataset, requirement) {
  if (!dataset?.id || !dataset?.version) throw new Error("Select a dataset version first.");
  const text = requirement.trim();
  if (!text) throw new Error("Describe your processing request.");
  const message = `Processing request for #${dataset.name}@${dataset.version}: ${text} Review the Dataset Card and list any missing capabilities. Do not submit a run.`;
  if ([...message].length > 8000) throw new Error("Processing request exceeds the 8,000-character limit");
  return message;
}

// An unsupported intent stays unsupported. Never replace a requested transformation with a diagnostic.
export function codeFromIntent(draft) {
  const operator = draft.modelSpec?.name?.toLowerCase().includes("hawor") ? "hawor-inference@1" : `${String(draft.template || "unimplemented-transform").replace(/[^a-z0-9-]/gi, "-")}@1`;
  return { apiVersion: "openphysicalai.pipeline/v1", name: draft.outputName || draft.templateName || "Data conversion to be achieved", input: { dataset: "DatasetVersion" }, maxParallelism: 1,
    nodes: [{ id: "transform", operator, needs: [], parameters: { rules: draft.rules || draft.description || "To be supplemented with precise processing parameters" } }], outputs: { result: "transform.dataset" } };
}

export const isPreparationPipeline = code => code?.nodes?.some(node => node.operator === 'lerobot-prepare@1') === true;
export function canReviseSingleRun(run, catalog) {
  if (run?.type !== 'data') return false;
  const task = run?.config?.executor?.task;
  return task === 'lerobot-prepare' || Boolean(task && catalog?.operators?.some(operator => operator.id === task && operator.domain !== 'simulation'));
}

// Drafts are editable work, not executable definitions. Invalid JSON is useful
// during an iteration and must remain saveable without weakening run validation.
export function workflowDraftPayload(values, previous = null) {
  const codeText = String(values.codeText ?? '');
  if (new TextEncoder().encode(codeText).length > 65536) throw new Error(t('JSON code maximum 64 KiB'));
  const name = String(values.name ?? '').trim();
  if (!name || name.length > 120) throw new Error(t('Enter a Pipeline name of up to 120 characters.'));
  return { name, codeText, originCenter: values.originCenter || 'data', binding: values.binding || {}, notes: String(values.notes || ''),
    ...(previous?.id ? { expectedRevision: previous.revision } : {}),
    ...(previous?.baseDefinitionId ? { baseDefinitionId: previous.baseDefinitionId } : {}),
    ...(previous?.baseRunId ? { baseRunId: previous.baseRunId } : {}) };
}

export function workflowRuntime(resourceType, values = {}) {
  const runtime = { pythonExecutable: String(values.pythonExecutable || '').trim() };
  if (resourceType === 'kubernetes_cluster') Object.assign(runtime, { containerImage: String(values.containerImage || '').trim(), cpu: Number(values.cpu), memoryGiB: Number(values.memoryGiB) });
  return runtime;
}

export function mountWorkflows({ api, escapeHtml: h, toast, getModel, isActive, getSearch, openRunDetail, navigate, renderLegacyPlans, onProcessingIntent, onOptimizeDraft, onPreparationResult }) {
  const root = document.querySelector("#page");
  const ui = { definitions: [], drafts: [], runs: [], catalog: null, loaded: false, tab: "definitions", origin: "", status: "", loading: false, error: "", definitionOffset: null, draftOffset: null, runOffset: null, datasetId: "" };
  const intents = new Map();
  const runKinds = new Map();
  let selectedDefinitionId = "";
  const origins = { data: "Data Center", asset: "Asset Center", scenario: "Scene Center", simulation: "Simulation Center", training: "Training Center", evaluation: "Evaluation Center", resource: "Resource Center" };
  const makeDialog = (id) => {
    const dialog = document.createElement("dialog"); dialog.id = id; dialog.className = "modal wf-dialog"; document.body.append(dialog);
    dialog.addEventListener("click", event => { if (event.target.closest("[data-wf-close]")) dialog.close(); });
    return dialog;
  };
  const editor = makeDialog("workflow-editor");
  const launch = makeDialog("workflow-launch");
  const detail = makeDialog("workflow-detail");
  let editorState = null, launchState = null, detailId = null, detailBusy = false;
  const button = (action, label, id = "", cls = "ghost-button") => html`<button type="button" class="${cls}" data-wf="${action}" data-id="${h(id)}">${msg(label)}</button>`;
  const empty = text => html`<div class="wf-empty"><span aria-hidden="true">⧉</span><b>${msg(text)}</b><p>Code definitions, runs and verified artifacts are managed separately.</p></div>`;
  const options = (values, selected) => Object.entries(values).map(([id, name]) => html`<option value="${h(id)}" ${selected === id ? "selected" : ""}>${msg(name)}</option>`).join("");
  const pill = (status, label) => html`<span class="status-pill ${h(status)}">${msg(label)}</span>`;
  const hash = value => String(value || "").slice(0, 12);

  async function load({ more = false } = {}) {
    if (ui.loading) { ui.reloadPending = true; return; }
    const datasetId = ui.datasetId;
    ui.loading = true; ui.error = "";
    try {
      const [definitions, runs, catalog, drafts] = await Promise.all([
        more && ui.definitionOffset === null ? null : api(`/api/workflows/definitions?offset=${more ? ui.definitionOffset : 0}`),
        more && ui.runOffset === null ? null : api(`/api/workflows/runs?offset=${more ? ui.runOffset : 0}${datasetId ? `&datasetId=${encodeURIComponent(datasetId)}` : ""}`),
        ui.catalog || api("/api/workflows/catalog"),
        more && ui.draftOffset === null ? null : api(`/api/workflows/drafts?offset=${more ? ui.draftOffset : 0}`)
      ]);
      if (datasetId !== ui.datasetId) return;
      if (definitions) { ui.definitions = more ? [...new Map([...ui.definitions, ...definitions.items].map(x => [x.id, x])).values()] : definitions.items; ui.definitionOffset = definitions.nextOffset; }
      if (runs) { ui.runs = more ? [...new Map([...ui.runs, ...runs.items].map(x => [x.id, x])).values()] : runs.items; ui.runOffset = runs.nextOffset; }
      if (drafts) { ui.drafts = more ? [...new Map([...ui.drafts, ...drafts.items].map(x => [x.id, x])).values()] : drafts.items; ui.draftOffset = drafts.nextOffset ?? null; }
      ui.catalog = catalog; ui.loaded = true;
    } catch (error) { ui.error = error.message; }
    finally {
      ui.loading = false;
      const pending = ui.reloadPending || datasetId !== ui.datasetId;
      ui.reloadPending = false;
      if (pending) void load();
      else if (isActive()) render();
    }
  }

  function matches(item) {
    const text = `${item.name} ${item.id} ${item.codeSha256 || ""}`.toLowerCase();
    return (!ui.origin || (item.originCenter || item.type) === ui.origin) && (!ui.status || item.status === ui.status) && text.includes(getSearch().toLowerCase());
  }

  function render() {
    const input = root.querySelector('[data-wf-intent]');
    const selection = input && document.activeElement === input ? [input.selectionStart, input.selectionEnd] : null;
    setText(document.querySelector("#breadcrumb-current"), "Tasks & Workflows");
    const definitions = ui.definitions.filter(matches);
    const drafts = ui.drafts.filter(matches).filter(draft => !ui.datasetId || draft.binding?.sourceDatasetId === ui.datasetId);
    const parents = ui.runs.filter(r => taskUsesDataset(r, ui.datasetId)).filter(matches);
    const tasks = (getModel()?.runs || []).filter(r => !r.config?.workflowRunId && taskUsesDataset(r, ui.datasetId)).filter(matches);
    const dataset = (getModel()?.items?.data || []).find(d => datasetRef(d) === ui.datasetId);
    root.innerHTML = html`<div class="page-head"><div><span class="eyebrow">Tasks & Workflows</span><h1>Tasks & Workflows</h1><p>Manage pipelines, start processing tasks and inspect results.</p></div><div class="head-actions">${button("refresh", "Refresh list")}${button("new", "＋ New pipeline", "", "primary-button")}</div></div>
      ${dataset ? html`<section class="wf-dataset-context" aria-label="Current dataset version"><div><span class="eyebrow">Dataset Context</span><b>${h(dataset.name)} <span class="tag blue">${h(dataset.version)}</span></b><small>${h(dataset.id)}</small><p>${ui.tab === "definitions" ? msg("Describe a transformation or choose a pipeline. The input is bound to this dataset version.") : msg("Showing tasks referencing this version, not other datasets with the same name.")}</p></div>${button("clear-dataset", "Clear dataset filter")}</section>` : ""}
      ${dataset && ui.tab === "definitions" ? html`<section class="wf-processing" aria-label="Dataset processing"><article><div class="wf-processing-heading"><span class="wf-small-icon">AI</span><h2>Describe processing needs</h2></div><p>Tell the Data Assistant how to filter, transform or extract data.</p><label class="field"><span>Processing requirements</span><textarea data-wf-intent aria-label="Processing requirements" maxlength="8000" rows="4" placeholder="For example: extract hand poses from each video, starting with one clip for review.">${h(intents.get(datasetRef(dataset)) || "")}</textarea></label><div class="wf-processing-actions"><small>Review first; nothing runs automatically</small>${button("intent", "Generate processing proposal", datasetRef(dataset), "primary-button")}</div></article><article><div class="wf-processing-heading"><span class="wf-small-icon">DAG</span><h2>Use an existing pipeline</h2></div><p>Reuse a saved version and select compute resources for a new run.</p><label class="field"><span>Pipeline version</span><select data-wf-existing aria-label="Existing pipeline"><option value="">${ui.loaded ? msg("Select a pipeline") : msg("Loading…")}</option>${ui.definitions.map(def=>html`<option value="${h(def.id)}" ${selectedDefinitionId === def.id ? "selected" : ""}>${h(def.name)} · v${h(def.revision)}</option>`).join("")}</select></label>${ui.loaded && !ui.definitions.length ? markup('<p class="wf-processing-empty">No saved pipelines. Describe your requirements or create one.</p>') : ''}<div class="wf-processing-actions"><small>Review inputs and resources before submission</small>${button("use-existing", "Configure run", "", "primary-button")}</div></article></section>` : ""}
      ${ui.tab === 'definitions' && ui.catalog?.templates?.length ? html`<section class="wf-templates" aria-label="Ready Pipeline templates"><div><span class="eyebrow">READY TEMPLATES</span><h2>Start from a template</h2><p>Copy a template into an editable draft, iterate and trial-run, then keep reusable versions.</p></div><div>${ui.catalog.templates.map(template => html`<button type="button" class="wf-template" data-wf="template" data-id="${h(template.id)}"><span class="wf-small-icon">DAG</span><span><b>${h(t(template.name))}</b><small>${h(t(template.description || 'Copy and edit template'))}</small></span><span aria-hidden="true">↗</span></button>`).join('')}</div></section>` : ''}
      <div class="wf-toolbar"><div class="wf-tabs" role="tablist" aria-label="Workflow view"><button role="tab" aria-selected="${ui.tab === "definitions"}" data-wf="tab" data-id="definitions">Pipeline code <small>${ui.definitions.length}</small></button><button role="tab" aria-selected="${ui.tab === "drafts"}" data-wf="tab" data-id="drafts">Working drafts <small>${drafts.length}</small></button><button role="tab" aria-selected="${ui.tab === "runs"}" data-wf="tab" data-id="runs">Runs <small>${parents.length + tasks.length}</small></button><button role="tab" aria-selected="${ui.tab === "legacy"}" data-wf="tab" data-id="legacy">Legacy processing drafts</button></div><div class="wf-filters">${ui.tab !== "legacy" ? html`<label><span class="sr-only">Owning domain</span><select data-wf-filter="origin" aria-label="Owning domain">${options({ "": "All domains", ...origins }, ui.origin)}</select></label>` : ""}${ui.tab === "runs" ? html`<select data-wf-filter="status" aria-label="Run status">${options({ "": "All statuses", queued: "Pending / planned", running: "Running", submitting: "Submitting", submitted: "Submitted", unknown: "Unknown status", cancelling: "Stopping", completed: "Completed", failed: "Failed", cancelled: "Cancelled" }, ui.status)}</select>` : ""}</div></div>
      ${ui.error ? html`<div class="wf-validation error" role="alert">${h(ui.error)} ${button("refresh", "Retry")}</div>` : ""}
      ${ui.tab === "legacy" ? renderLegacyPlans(ui.datasetId) : !ui.loaded ? html`<div class="loading-state compact">Reading workflow...</div>` : ui.tab === "drafts" ? renderDraftCards(drafts) : ui.tab === "definitions" ? html`<div class="wf-definition-grid">${definitions.map(def => html`<article class="card wf-definition"><div class="wf-card-top"><span class="wf-small-icon">DAG</span><span class="tag blue">${msg(origins[def.originCenter] || def.originCenter)}</span><span class="tag">v${h(def.revision)}</span></div><h2>${h(def.name)}</h2><p>${msg("Code version")} · ${def.code.nodes.length} ${msg("nodes")} · ${msg(isPreparationPipeline(def.code) ? "Training dataset and validation report" : "Diagnostic report")}</p><div class="wf-node-preview">${def.code.nodes.map(n => html`<span title="${h(n.operator)}">${h(n.id)}<small>${h(n.operator)}</small></span>`).join("")}</div><div class="wf-code-meta"><span>SHA256 <code>${h(hash(def.codeSha256))}</code></span><span>Validated · Not proof of execution</span></div><div class="wf-card-actions">${button("view", "View code / new version", def.id)}${button("launch", "Create run", def.id, "primary-button")}</div></article>`).join("") || empty("No executable pipelines")}</div>` : html`<section class="card"><div class="card-head"><div><h2>Workflow runs</h2><p>A code version creates multiple independent operations; nodes are moved by parent workflows and cannot be bypassed alone.</p></div></div><div class="wf-run-list">${parents.map(run => html`<article class="wf-run-row"><div class="wf-run-main"><b>${h(run.name)}</b><small>${msg(origins[run.originCenter] || run.originCenter)} · ${h(run.id)}</small><small>${h(run.statusMessage || "")}</small></div><div class="wf-run-meta">${pill(run.status, workflowStatus(run.status))}<small>${run.progress || 0} %. ${Object.keys(run.nodeRuns || {}).length} Node</small></div>${button("detail", "View run", run.id)}</article>`).join("") || empty("No workflow runs")}</div></section><section class="card wf-independent"><div class="card-head"><div><h2>${ui.datasetId ? msg("Related standalone tasks") : msg("Other domain tasks")}</h2><p>Existing single task is visible; the description scheme is clearly marked as unconnected. The workstream node is viewed in the parent running.</p></div></div><div class="wf-run-list">${tasks.map(run => html`<article class="wf-run-row"><div class="wf-run-main"><b>${h(run.name)}</b><small>${msg(origins[run.type] || run.type)} · ${h(run.resource || "Unselected Resources")}</small></div><div class="wf-run-meta">${pill(run.status, runStatusLabel(run))}<small>${run.config?.executor ? h(run.config.executor.task) : msg("Description of the plan - not enforceable")}</small></div>${button("single", "Details & logs", run.id)}${canReviseSingleRun(run, ui.catalog) ? button("revise", "Revise and trial-run", run.id) : ""}</article>`).join("") || empty("No other tasks")}</div></section>`}
      ${ui.definitionOffset !== null || ui.runOffset !== null || ui.draftOffset !== null ? html`<div class="wf-more">${button("more", "Load more")}</div>` : ""}`;
    if (selection) {
      const next = root.querySelector('[data-wf-intent]');
      next?.focus({preventScroll:true}); next?.setSelectionRange(...selection);
    }
    if (!ui.loaded && !ui.loading && !ui.error) void load();
  }

  function renderDraftCards(drafts) {
    return html`<div class="wf-definition-grid">${drafts.map(draft => html`<article class="card wf-definition"><div class="wf-card-top"><span class="wf-small-icon">{ }</span><span class="tag">${msg('Draft revision')} ${h(draft.revision)}</span><span class="tag ${draft.validation?.valid ? 'blue' : ''}">${msg(draft.validation?.valid ? 'Code valid' : 'Needs editing')}</span></div><h2>${h(draft.name)}</h2><p>${h(draft.notes || t('Save, edit and trial-run repeatedly. Each run retains independent evidence.'))}</p><div class="wf-code-meta"><code>${h(draft.id)}</code><span>${h(draft.updatedAt || '')}</span></div><div class="wf-card-actions">${button('edit-draft', 'Continue editing', draft.id, 'primary-button')}</div></article>`).join('') || empty('No working drafts')}</div>`;
  }

  function openForDataset(datasetId = "", { tab = "definitions" } = {}) {
    const dataset = (getModel()?.items?.data || []).find(d => datasetRef(d) === datasetId);
    if (datasetId && !dataset) return toast("The data set version does not exist, please update the data centre", "error");
    if (tab === "definitions" && dataset?.lifecycle === "archived") return toast("This derivative version has not been generated. Please see the associated tasks first and not as a process input", "error");
    if (ui.datasetId !== datasetId) selectedDefinitionId = "";
    ui.datasetId = datasetId; ui.tab = tab; ui.origin = ""; ui.status = "";
    ui.loaded = false; ui.error = "";
    if (ui.loading) ui.reloadPending = true;
    navigate("workflows");
  }

  function bindingForm(binding = {}, code = {}) {
    const resources = getModel()?.items?.resource || [], datasets = (getModel()?.items?.data || []).filter(d => d.lifecycle !== 'archived');
    const resource = resources.find(item => item.id === binding.resourceId);
    return html`<details class="wf-binding-editor" open><summary>Inputs and execution environment</summary><div class="form-grid"><label class="field"><span>Input dataset version</span><select data-wf-dataset aria-label="Input dataset version"><option value="">Select an option</option>${datasets.map(d => html`<option value="${h(datasetRef(d))}" ${(binding.sourceDatasetId || ui.datasetId) === datasetRef(d) ? 'selected' : ''}>${h(d.name)} · ${h(d.version)}</option>`).join('')}</select></label><label class="field"><span>Compute resources</span><select data-wf-resource aria-label="Workflow compute resource"><option value="">Select an option</option>${resources.filter(item => ['ssh_machine', 'kubernetes_cluster'].includes(item.resourceType)).map(item => html`<option value="${h(item.id)}" ${binding.resourceId === item.id ? 'selected' : ''}>${h(item.name)} · ${item.resourceType === 'ssh_machine' ? 'SSH' : 'K8s'}</option>`).join('')}</select></label></div><div data-wf-runtime class="prep-runtime">${(isPreparationPipeline(code) || code === null && binding.runtime) ? preparationRuntimeFields(resource?.resourceType, {}, binding.runtime || {}, h) : ''}</div></details>`;
  }

  function readBinding(host, code) {
    const sourceDatasetId = host.querySelector('[data-wf-dataset]')?.value || '', resourceId = host.querySelector('[data-wf-resource]')?.value || '';
    const resource = getModel()?.items?.resource?.find(item => item.id === resourceId);
    const values = Object.fromEntries([...host.querySelectorAll('[data-wf-runtime] input[name]')].map(input => [input.name, input.value]));
    return { sourceDatasetId, resourceId, ...((isPreparationPipeline(code) || Object.keys(values).length > 0) && resource ? { runtime: workflowRuntime(resource.resourceType, values) } : {}) };
  }

  function editorCode() {
    try { return JSON.parse(editor.querySelector('textarea').value); } catch { return null; }
  }

  function renderHistory(history) {
    if (!history) return html`<p class="prep-note">Save a draft to track immutable code versions and independent trial runs.</p>`;
    return html`<div class="wf-history-columns"><section><h3>Saved versions</h3>${(history.definitions || []).map(item => html`<div><b>v${h(item.revision)} · ${h(item.name)}</b><code>${h(hash(item.codeSha256))}</code>${button('view-history-version', 'View Code', item.id, 'row-link')}</div>`).join('') || msg('No saved versions')}</section><section><h3>Trial runs</h3>${(history.runs || []).map(run => html`<div><b>${h(run.name)}</b><small>${h(run.id)} · ${msg(workflowStatus(run.status))}</small>${button('detail', 'View run', run.id, 'row-link')}</div>`).join('') || msg('No trial runs')}</section></div><p class="prep-note">Draft revisions protect concurrent edits. Saved versions and runs provide immutable, traceable snapshots.</p>`;
  }

  function renderBaseRun(id) {
    if (!id) return '';
    // Both namespaces use immutable run identities. Viewing the parent only
    // reads its existing evidence; no re-run, revision or mutation is implied.
    const action = String(id).startsWith('workflow-run-') ? 'detail' : 'single';
    return html`<div class="wf-base-run"><div><span>Previous iteration</span><code>${h(id)}</code><small>This iteration builds on the linked run. The original run remains unchanged.</small></div>${button(action, 'View previous run', id, 'row-link')}</div>`;
  }

  async function openSavedDraft(id) {
    const result = await api(`/api/workflows/drafts/${encodeURIComponent(id)}`);
    await openEditor({ savedDraft: result.draft, datasetId: result.draft.binding?.sourceDatasetId || ui.datasetId, history: result });
  }

  async function openProposal(proposal) {
    if (!proposal.draftId) return openEditor({ proposal });
    const result = await api(`/api/workflows/drafts/${encodeURIComponent(proposal.draftId)}`);
    if (result.draft.revision !== proposal.expectedRevision) throw new Error(t('This proposal is based on an older draft. Ask for a new proposal; current edits have not been overwritten.'));
    await openEditor({ savedDraft: result.draft, proposal, datasetId: result.draft.binding?.sourceDatasetId || ui.datasetId, history: result });
  }

  async function reviseRun(id) {
    const result = await api(`/api/workflows/runs/${encodeURIComponent(id)}/revise`, { method: 'POST', body: '{}' });
    detail.close();
    await openSavedDraft(result.draft.id);
  }

  async function openEditor({ definition = null, datasetId = ui.datasetId, draft = null, savedDraft = null, template = null, proposal = null, history = null } = {}) {
    if (!ui.catalog) await load();
    if (!ui.catalog) return toast(ui.error || "Failed to load the algorithm directory", "error");
    ui.datasetId = datasetId;
    const code = draft ? codeFromIntent(draft) : template?.code || definition?.code || ui.catalog.template;
    const text = proposal?.codeText ?? savedDraft?.codeText ?? JSON.stringify(code, null, 2);
    const binding = proposal?.binding || savedDraft?.binding || { sourceDatasetId: datasetId };
    editorState = { definition, savedDraft, validation: null, text: "", draft, proposal, lastCode: code, epoch: Symbol(), runtimeDrafts: {}, history };
    try { editorState.lastCode = JSON.parse(text); } catch { editorState.lastCode = null; }
    editor.innerHTML = html`<section class="modal-panel"><div class="modal-head"><div><span class="eyebrow">PIPELINE WORKSPACE</span><h2>${savedDraft ? msg('Edit Pipeline draft') : msg('New pipeline')}</h2></div><button class="icon-button" data-wf-close aria-label="Close code editor">×</button></div>
      <div class="wf-iteration-strip"><span>1 · Edit draft</span><i>→</i><span>2 · Validate and save version</span><i>→</i><span>3 · Bind and trial-run</span><i>↺</i><span>Review results and iterate</span></div>
      <p class="modal-intro">Drafts can be saved repeatedly, even with unfinished code. Each trial freezes its own version; edits never overwrite submitted runs.</p>
      ${renderBaseRun(savedDraft?.baseRunId || proposal?.baseRunId)}
      ${proposal ? html`<div class="wf-validation warning" data-wf-proposal><b>Review assistant proposal</b><p>${h(proposal.notes || '')}</p><p>This proposal has not changed the draft or executed anything. Saving checks the base revision; stale proposals cannot overwrite newer edits.</p></div>` : ''}
      <div class="form-grid wf-draft-fields"><label class="field"><span>Pipeline name</span><input data-wf-name aria-label="Pipeline name" maxlength="120" value="${h(savedDraft?.name || editorState.lastCode?.name || 'Untitled pipeline')}"></label><label class="field"><span>Owning domain</span><select aria-label="Pipeline domain" data-wf-origin>${options(origins, savedDraft?.originCenter || proposal?.originCenter || definition?.originCenter || 'data')}</select></label><label class="field field-wide"><span>Iteration notes</span><input data-wf-notes aria-label="Iteration notes" maxlength="4000" value="${h(proposal?.notes || savedDraft?.notes || '')}" placeholder="Record the change, expected outcome or findings from the previous trial."></label></div>
      ${draft ? html`<div class="wf-validation warning"><b>The middle draft produced by the assistant is not yet enforceable.</b><p>${h(draft.rules || draft.description || "")}</p><p>The current conversion algorithm has not yet been achieved. The following placeholder codes are rejected; they will not be replaced by diagnostic tasks and will not be assumed to generate data sets.</p></div>` : ""}
      <div class="wf-editor-layout"><div class="wf-code-pane"><div class="wf-code-bar"><span>pipeline.json</span><div><label class="row-link wf-import">Import JSON<input type="file" accept=".json,application/json" data-wf-import hidden></label>${button("export", "Export code", "", "row-link")}</div></div><textarea class="wf-code-editor" aria-label="Pipeline JSON code" spellcheck="false"></textarea><div class="wf-code-bar"><span>JSON DAG · v1</span><span>Up to 16 nodes / 4 parallel tasks</span></div></div><aside class="wf-editor-help"><h3>Executable operators</h3>${ui.catalog.operators.map(op => html`<article><code>${h(op.id)}@${h(op.version)}</code><p>${h(op.description)}</p><small>${op.resourceTypes.map(t => t === "ssh_machine" ? "SSH" : "K8s").join(" / ")} . Maximum ${op.timeoutSeconds} s</small></article>`).join("")}<p>Only registered operators and validated code versions can run. Training dataset preparation shares the same Pipeline lifecycle as other transformations.</p></aside></div>
      ${bindingForm(binding, editorState.lastCode)}
      <div data-wf-validation class="wf-validation" role="status">Not validated. Validation checks syntax, dependencies, operator versions, parameters and output contracts.</div>
      <div data-wf-draft-status class="wf-draft-status">${savedDraft ? html`<code>${h(savedDraft.id)}</code> · ${msg('Draft revision')} ${h(savedDraft.revision)}` : msg('Draft not saved yet')}</div>
      <details class="wf-iteration-history" ${history ? 'open' : ''}><summary>Versions and trial history</summary><div data-wf-history>${renderHistory(history)}</div></details>
      <div class="modal-actions wf-editor-actions"><button class="ghost-button" data-wf-close>Close</button>${button('save-draft', 'Save draft')}${onOptimizeDraft ? button('optimize-draft', 'Ask assistant to refine') : ''}${button('validate', 'Validate code')}${button('save', 'Save code version')}${button('trial', 'Save version and configure trial', '', 'primary-button')}</div></section>`;
    editor.querySelector("textarea").value = text;
    editor.querySelector('[data-wf="save"]').disabled = true;
    editor.querySelector('[data-wf="trial"]').disabled = true;
    editorState.runtimeType = getModel()?.items?.resource?.find(item => item.id === binding.resourceId)?.resourceType;
    if (!editor.open) editor.showModal();
  }

  function invalidate() {
    if (!editorState) return;
    editorState.validation = null;
    editor.querySelector('[data-wf="save"]').disabled = true;
    editor.querySelector('[data-wf="trial"]').disabled = true;
    const message = editor.querySelector("[data-wf-validation]"); message.className = "wf-validation"; setText(message, "The code has been changed, please recheck.");
  }

  async function validateCode() {
    const current = editorState;
    let text = editor.querySelector('textarea').value;
    invalidate();
    let code;
    try { code = JSON.parse(text); } catch { throw new Error("The code is not valid. Natural language is used to generate drafts only. Please provide complete JSON DAG and recheck."); }
    const name = editor.querySelector('[data-wf-name]').value.trim();
    if (code.name !== name) { code.name = name; text = JSON.stringify(code, null, 2); editor.querySelector('textarea').value = text; }
    const validation = await api("/api/workflows/validate", { method: "POST", body: JSON.stringify({ code }) });
    if (current !== editorState || text !== editor.querySelector("textarea").value) return;
    current.validation = validation; current.text = text; current.lastCode = code;
    const message = editor.querySelector("[data-wf-validation]"); message.className = "wf-validation success";
    message.innerHTML = html`<b>Code check passed. ${validation.nodeCount} Node. SHA256 ${h(hash(validation.codeSha256))}</b><p>Top Order: ${validation.order.map(h).join(" → ")}</p><p>${h(validation.notice)}</p>`;
    editor.querySelector('[data-wf="save"]').disabled = false;
    editor.querySelector('[data-wf="trial"]').disabled = false;
  }

  async function saveDraft({ quiet = false } = {}) {
    const current = editorState;
    const previous = current.savedDraft || { baseDefinitionId: current.definition?.id || current.proposal?.baseDefinitionId, baseRunId: current.proposal?.baseRunId };
    const payload = workflowDraftPayload({ name: editor.querySelector('[data-wf-name]').value, codeText: editor.querySelector('textarea').value, originCenter: editor.querySelector('[data-wf-origin]').value, notes: editor.querySelector('[data-wf-notes]').value, binding: readBinding(editor, editorCode()) }, previous);
    const result = await api(previous.id ? `/api/workflows/drafts/${encodeURIComponent(previous.id)}` : '/api/workflows/drafts', { method: previous.id ? 'PUT' : 'POST', body: JSON.stringify(payload) });
    if (current !== editorState) return result.draft;
    current.savedDraft = result.draft; current.proposal = null;
    editor.querySelector('[data-wf-proposal]')?.remove?.();
    editor.querySelector('[data-wf-draft-status]').innerHTML = html`<code>${h(result.draft.id)}</code> · ${msg('Draft revision')} ${h(result.draft.revision)} · ${msg(result.draft.validation?.valid ? 'Code valid' : 'Saved; code can be refined further')}`;
    void load();
    if (!quiet) toast('Draft saved; no run created or submitted');
    return result.draft;
  }

  async function saveCode({ trial = false } = {}) {
    const current = editorState;
    if (!current.validation || current.text !== editor.querySelector("textarea").value) return invalidate();
    const validation = current.validation, validatedText = current.text;
    const savedDraft = await saveDraft({ quiet: true });
    if (current !== editorState || current.validation !== validation || editor.querySelector('textarea').value !== validatedText) return invalidate();
    const result = await api("/api/workflows/definitions", { method: "POST", body: JSON.stringify({ code: validation.code, validatedSha256: validation.codeSha256, draftId: savedDraft.id, draftRevision: savedDraft.revision, previousVersionId: current.definition?.id, originCenter: savedDraft.originCenter }) });
    const definition = result.definition || result;
    current.definition = definition;
    current.history = await api(`/api/workflows/drafts/${encodeURIComponent(savedDraft.id)}`);
    editor.querySelector('[data-wf-history]').innerHTML = renderHistory(current.history);
    await load();
    if (trial) { editor.close(); openLaunch(definition, { draft: savedDraft }); }
    else toast("Code version saved, no running or data set created");
  }

  function openLaunch(definition, { draft = null, binding = null, baseRunId = null } = {}) {
    if (!definition) return;
    const operators = definition.code.nodes.map(n => ui.catalog?.operators.find(o => `${o.id}@${o.version}` === n.operator));
    const resources = (getModel()?.items?.resource || []).filter(r => operators.every(op => op?.resourceTypes.includes(r.resourceType)));
    const datasets = (getModel()?.items?.data || []).filter(d => d.lifecycle !== "archived");
    binding ||= draft?.binding || { sourceDatasetId: ui.datasetId };
    launchState = { definition, draft, baseRunId: baseRunId || draft?.baseRunId, requestId: crypto.randomUUID(), signature: "", runtimeDrafts: {}, runtimeType: getModel()?.items?.resource?.find(item => item.id === binding.resourceId)?.resourceType };
    launch.innerHTML = html`<section class="modal-panel"><div class="modal-head"><div><span class="eyebrow">Create Run</span><h2>Create workflow run</h2></div><button class="icon-button" data-wf-close aria-label="Close run configuration">×</button></div><div class="wf-binding-summary"><b>${h(definition.name)} · v${definition.revision}</b><code>SHA256 ${h(hash(definition.codeSha256))}</code><p>The run will freeze code, dataset version and resources. This step does not submit remote tasks.</p></div>${bindingForm(binding, definition.code)}<div class="wf-validation">${isPreparationPipeline(definition.code) ? html`<b>Output: training dataset and validation report</b><p>Run quality checks, cleaning, splits and LeRobot export on the selected resource. Explicit publication requires verified artifacts and the official Loader. Source data stays unchanged.</p>` : html`<b>Output: diagnostic report</b><p>No derived dataset will be created. Object storage access checks will be conducted for read and temporary probe writing/ cleanup; stored access evidence is required. The same resource is used for each node.</p>`}</div><div data-wf-launch-error role="alert"></div><div class="modal-actions"><button class="ghost-button" data-wf-close>Cancel</button>${button("create-run", "Create pending run", "", "primary-button")}</div></section>`;
    launch.showModal();
  }

  async function createRun() {
    const { definition } = launchState;
    const binding = readBinding(launch, definition.code);
    const { sourceDatasetId, resourceId } = binding;
    if (!sourceDatasetId || !resourceId) throw new Error("Select the input data set version and the calculation resource");
    const signature = JSON.stringify(binding);
    if (launchState.signature && launchState.signature !== signature) launchState.requestId = crypto.randomUUID();
    launchState.signature = signature;
    const result = await api(`/api/workflows/definitions/${encodeURIComponent(definition.id)}/runs`, { method: "POST", body: JSON.stringify({ ...binding, requestId: launchState.requestId, baseRunId: launchState.baseRunId, draftId: launchState.draft?.id, draftRevision: launchState.draft?.revision }) });
    if (ui.datasetId) ui.datasetId = sourceDatasetId;
    launch.close(); ui.tab = "runs"; ui.status = ""; navigate("workflows"); await load(); await openDetail(result.run.id); toast("Operation frozen, confirmed submission before execution");
  }

  async function openDetail(id, { quiet = false } = {}) {
    if (detailBusy) return;
    detailBusy = true; detailId = id;
    try {
      const result = await api(`/api/workflows/runs/${encodeURIComponent(id)}`);
      if (detailId !== id) return;
      const { run, children } = result;
      Object.values(children).forEach(child => { if (child?.id) runKinds.set(child.id, child.config?.executor?.task); });
      const code = run.definitionSnapshot.code;
      const scroll = detail.scrollTop, expanded = detail.querySelector("details")?.open;
      const focused = detail.contains(document.activeElement) ? { action: document.activeElement.dataset.wf, id: document.activeElement.dataset.id } : null;
      detail.innerHTML = html`<section class="modal-panel"><div class="modal-head"><div><span class="eyebrow">Workflow Run</span><h2>${h(run.name)}</h2></div><button class="icon-button" data-wf-close aria-label="Close workflow details">×</button></div><div class="wf-binding-summary"><div>${pill(run.status, workflowStatus(run.status))} <code>${h(run.id)}</code></div><p>${h(run.statusMessage || "")}</p><small>Definition v ${run.definitionSnapshot.revision} SHA256 ${h(hash(run.codeSha256))} Data set ${h(Object.values(children)[0]?.config?.sourceSnapshot?.name || run.binding.sourceDatasetId)} ${h(Object.values(children)[0]?.resource || run.binding.resourceId)}</small></div>
        ${renderBaseRun(run.baseRunId)}
        ${run.lastError ? html`<div class="wf-validation error" role="alert">${h(run.lastError)}</div>` : ""}<div class="wf-step-list">${code.nodes.map((node, index) => { const child = children[node.id]; return html`<article class="wf-step"><span class="wf-step-number">${index + 1}</span><div><b>${h(node.id)}</b><code>${h(node.operator)}</code><small>Dependence: ${node.needs.map(h).join("、") || "No. Entry Node"}</small><small>${h(child?.statusMessage || "")}</small></div><div class="wf-step-right">${pill(child?.status || "queued", child ? runStatusLabel(child) : "Missing records")}${button("single", "Logs & reports", child?.id)}${child?.execution?.resultValidation?.passed ? html`<small class="healthy-text">Report validated.</small>` : ""}</div></article>`; }).join("")}</div>
        <details class="wf-code-details"><summary>View frozen pipeline code</summary><pre>${h(JSON.stringify(code, null, 2))}</pre></details>${Object.keys(run.outputs || {}).length ? html`<div class="wf-validation success"><b>Verified output report</b>${Object.entries(run.outputs).map(([name, output]) => html`<p>${h(name)} · ${button("single", "View report", output.runId, "row-link")}</p>`).join("")}</div>` : ""}<div class="modal-actions"><button class="ghost-button" data-wf-close>Close</button>${button("detail-refresh", "Refresh status", id)}${button("revise", "Revise and trial-run", id)}${run.status === "queued" ? button("start", "Confirm submission", id, "primary-button") : ""}${!workflowTerminal(run.status) && run.status !== "cancelling" ? button("cancel", "Cancel workflow", id, "danger-button") : ""}${workflowTerminal(run.status) ? button("rerun", "New run from this version", id, "primary-button") : ""}</div></section>`;
      detail.dataset.definition = JSON.stringify(run.definitionSnapshot);
      detail.dataset.binding = JSON.stringify(run.binding || {});
      if (quiet) {
        detail.scrollTop = scroll;
        if (detail.querySelector("details")) detail.querySelector("details").open = Boolean(expanded);
        if (focused?.action) [...detail.querySelectorAll("[data-wf]")].find(b => b.dataset.wf === focused.action && b.dataset.id === focused.id)?.focus({ preventScroll: true });
      }
      if (!quiet && !detail.open) detail.showModal();
    } finally { detailBusy = false; }
  }

  function changeRuntime(host, state, code) {
    const container = host.querySelector('[data-wf-runtime]');
    if (!container || !state) return;
    if (state.runtimeType) state.runtimeDrafts[state.runtimeType] = Object.fromEntries([...container.querySelectorAll('input[name]')].map(input => [input.name, input.value]));
    const resource = getModel()?.items?.resource?.find(item => item.id === host.querySelector('[data-wf-resource]').value);
    state.runtimeType = resource?.resourceType;
    // Unfinished JSON must not erase already configured runtime fields. Once
    // valid diagnostic code is selected, the preparation-only fields disappear.
    const keepRuntime = isPreparationPipeline(code) || code === null && Object.keys(state.runtimeDrafts).length > 0;
    container.innerHTML = keepRuntime ? preparationRuntimeFields(state.runtimeType, {}, state.runtimeDrafts[state.runtimeType] || {}, h) : '';
  }
  function syncCodeName() {
    try { const code = JSON.parse(editor.querySelector('textarea').value); code.name = editor.querySelector('[data-wf-name]').value.trim(); editor.querySelector('textarea').value = JSON.stringify(code, null, 2); invalidate(); } catch {}
  }
  editor.addEventListener('input', event => {
    if (event.target.matches('[data-wf-name]')) syncCodeName();
    if (event.target.matches('textarea')) {
      try { const code = JSON.parse(event.target.value); if (typeof code.name === 'string') editor.querySelector('[data-wf-name]').value = code.name; } catch {}
      invalidate();
    }
  });
  editor.addEventListener("change", async event => {
    if (event.target.matches('[data-wf-name]')) {
      syncCodeName();
      return;
    }
    if (event.target.matches('[data-wf-resource]')) { changeRuntime(editor, editorState, editorCode()); return; }
    if (event.target.matches('textarea')) { changeRuntime(editor, editorState, editorCode()); return; }
    if (!event.target.matches("[data-wf-import]")) return;
    try { const file = event.target.files[0]; if (!file) return; if (file.size > 65536) throw new Error("JSON code maximum 64 KiB"); const text = await file.text(); editor.querySelector("textarea").value = text; invalidate(); changeRuntime(editor, editorState, editorCode()); }
    catch (error) { toast(error.message, "error"); }
    finally { event.target.value = ""; }
  });
  launch.addEventListener('change', event => { if (event.target.matches('[data-wf-resource]')) changeRuntime(launch, launchState, launchState.definition.code); });
  root.addEventListener("input", event => { if (event.target.matches('[data-wf-intent]')) intents.set(ui.datasetId, event.target.value); });
  root.addEventListener("change", event => {
    if (event.target.matches('[data-wf-existing]')) selectedDefinitionId = event.target.value;
    if (event.target.dataset.wfFilter) { ui[event.target.dataset.wfFilter] = event.target.value; render(); }
  });
  document.addEventListener("click", async event => {
    const target = event.target.closest("[data-wf]"); if (!target || target.disabled) return;
    const action = target.dataset.wf, id = target.dataset.id;
    const editing = editor.contains(target), currentEditor = editorState;
    if (editing && currentEditor?.busy) return;
    if (editing && currentEditor) currentEditor.busy = true;
    target.disabled = true;
    try {
      if (action === "refresh") await load();
      else if (action === "more") await load({ more: true });
      else if (action === "tab") { ui.tab = id; ui.status = ""; render(); }
      else if (action === "new") await openEditor();
      else if (action === 'template') await openEditor({ template: ui.catalog.templates.find(template => template.id === id) });
      else if (action === 'edit-draft') await openSavedDraft(id);
      else if (action === 'save-draft') await saveDraft();
      else if (action === 'trial') await saveCode({ trial: true });
      else if (action === 'optimize-draft') { const draft = await saveDraft({ quiet: true }); editor.close(); await onOptimizeDraft?.(draft); }
      else if (action === 'view-history-version') {
        const definition = editorState?.history?.definitions?.find(item => item.id === id) || ui.definitions.find(item => item.id === id);
        if (definition?.code) await openEditor({ definition });
      }
      else if (action === 'revise') await reviseRun(id);
      else if (action === "intent") {
        const dataset = getModel()?.items?.data?.find(d => datasetRef(d) === id);
        if (!dataset || dataset.lifecycle === "archived") throw new Error("Dataset is not available as input. Please refresh and re-select");
        await onProcessingIntent(dataset, processingPrompt(dataset, intents.get(id) || ""));
      }
      else if (action === "use-existing") {
        const definition = ui.definitions.find(d => d.id === selectedDefinitionId);
        if (!definition) throw new Error("Please select an existing Pipeline");
        openLaunch(definition);
      }
      else if (action === "clear-dataset") openForDataset("", { tab: ui.tab });
      else if (action === "view") await openEditor({ definition: ui.definitions.find(d => d.id === id) });
      else if (action === "launch") openLaunch(ui.definitions.find(d => d.id === id));
      else if (action === "validate") await validateCode();
      else if (action === "save") await saveCode();
      else if (action === "create-run") await createRun();
      else if (["detail", "detail-refresh"].includes(action)) await openDetail(id);
      else if (action === "single") {
        const run = (getModel()?.runs || []).find(item=>item.id===id);
        if ((runKinds.get(id) || run?.config?.executor?.task) === 'lerobot-prepare') await onPreparationResult?.(id);
        else await openRunDetail(id);
      }
      else if (action === "export") {
        const blob = new Blob([editor.querySelector("textarea").value], { type: "application/json" }); const url = URL.createObjectURL(blob); const anchor = document.createElement("a"); anchor.href = url; anchor.download = "pipeline.json"; anchor.click(); URL.revokeObjectURL(url);
      } else if (["start", "cancel"].includes(action)) {
        await api(`/api/workflows/runs/${encodeURIComponent(id)}/actions/${action}`, { method: "POST", body: "{}" }); await openDetail(id); await load();
      } else if (action === "rerun") { const definition = JSON.parse(detail.dataset.definition), binding = JSON.parse(detail.dataset.binding); detail.close(); openLaunch(definition, { binding, baseRunId: id }); }
    } catch (error) {
      toast(error.message, "error");
      const host = editor.open ? editor.querySelector("[data-wf-validation]") : launch.open ? launch.querySelector("[data-wf-launch-error]") : null;
      if (host) { host.className = "wf-validation error"; host.textContent = error.message; }
    } finally { if (editing && currentEditor) currentEditor.busy = false; if (target.isConnected) target.disabled = ['save', 'trial'].includes(action) && !editorState?.validation; }
  });
  setInterval(() => { if (detail.open && !detailBusy && !document.querySelector("#run-detail-dialog")?.open) void openDetail(detailId, { quiet: true }).catch(() => {}); }, 5000);
  return { render, load, openEditor, openDetail, openForDataset, openProposal, openSavedDraft, reviseRun };
}
