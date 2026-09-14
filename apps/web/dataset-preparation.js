import { datasetRef } from './dataset-model.js';
import { html, ui as msg, t } from './i18n.js';
import { runStatusLabel } from './run-state.js';

const finiteInteger = value => Number.isSafeInteger(value) && value >= 0;
const terminal = status => ['completed', 'failed', 'cancelled'].includes(status);
const escape = value => String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');
const supportedResourceTypes = ['ssh_machine', 'kubernetes_cluster'];
function pinnedImage(value) {
  const match = /^([^/@:]+(?::[0-9]+)?)\/(.+)@sha256:([a-f0-9]{64})$/.exec(value);
  if (!match || value.length > 512) return false;
  const [host, port] = match[1].split(':');
  if (!/^[a-z0-9](?:[a-z0-9.-]*[a-z0-9])?$/.test(host) || host.includes('..') || port !== undefined && (Number(port) < 1 || Number(port) > 65535)) return false;
  return match[2].split('/').every(part => part.length <= 128 && /^[a-z0-9](?:[a-z0-9._-]*[a-z0-9])?$/.test(part) && !part.includes('..'));
}

// Parse bounded selections before expanding ranges; a large user-supplied range
// must never create an unbounded client-side array.
export function parseEpisodeSelection(value, { min = 1, max = 8, allowEmpty = false } = {}) {
  const text = String(value ?? '').trim();
  if (!text && allowEmpty) return [];
  if (!text || text.length > 256) throw new Error(t('Enter a bounded episode selection, such as 10-13.'));
  const episodes = [];
  for (const part of text.split(/[,，]/)) {
    const match = /^\s*(\d+)\s*(?:-\s*(\d+))?\s*$/.exec(part);
    if (!match) throw new Error(t('Use non-negative episode indices, commas and inclusive ranges only.'));
    const start = Number(match[1]), end = Number(match[2] ?? match[1]);
    if (!finiteInteger(start) || !finiteInteger(end) || end < start || end - start + 1 > max || episodes.length + end - start + 1 > max) throw new Error(t('Select between {0} and {1} episodes for this run.', min, max));
    for (let index = start; index <= end; index++) {
      if (episodes.includes(index)) throw new Error(t('The episode selection contains duplicates.'));
      episodes.push(index);
    }
  }
  if (episodes.length < min) throw new Error(t('Select between {0} and {1} episodes for this run.', min, max));
  return episodes.sort((a, b) => a - b);
}

export function preparationRequest(values, dataset, capability = {}, resource) {
  if (!dataset?.id || !dataset?.version || dataset.lifecycle === 'archived') throw new Error(t('Select an available dataset version.'));
  if (capability.available !== true) throw new Error(t('This dataset does not support the current preparation recipe.'));
  const episodeIndices = parseEpisodeSelection(values.episodes, { min: capability.minEpisodes || 4, max: Math.min(capability.maxEpisodes || 8, 8) });
  const excludedEpisodeIndices = parseEpisodeSelection(values.excluded, { min: 0, max: 8, allowEmpty: true });
  if (excludedEpisodeIndices.some(index => !episodeIndices.includes(index))) throw new Error(t('Excluded episodes must belong to the input selection.'));
  if (episodeIndices.length - excludedEpisodeIndices.length < 3) throw new Error(t('Keep at least 3 episodes after exclusions for train, validation and test splits.'));
  const seed = Number(values.seed);
  if (!String(values.seed ?? '').trim() || !finiteInteger(seed) || seed > 4294967295) throw new Error(t('The seed must be an integer between 0 and 4294967295.'));
  const name = String(values.name ?? '').trim();
  if (!name || name.length > 120) throw new Error(t('Enter a training dataset name of up to 120 characters.'));
  if (!values.resourceId) throw new Error(t('Select a compute resource.'));
  if (!resource || resource.id !== values.resourceId || !supportedResourceTypes.includes(resource.resourceType) || !(capability.resourceTypes || []).includes(resource.resourceType)) throw new Error(t('The selected compute resource does not support this preparation recipe. Please choose again.'));
  const pythonExecutable = String(values.pythonExecutable ?? '').trim();
  if (!/^\/[A-Za-z0-9_./-]+$/.test(pythonExecutable) || pythonExecutable.includes('/../') || pythonExecutable.length > 512) throw new Error(t('The Python executable must be an absolute path in a trusted environment, without commands or arguments.'));
  const request = { name, sourceDatasetRef: datasetRef(dataset), episodeIndices, excludedEpisodeIndices, resourceId: resource.id, seed, pythonExecutable };
  if (resource.resourceType === 'kubernetes_cluster') {
    const containerImage = String(values.containerImage ?? '').trim();
    if (!pinnedImage(containerImage)) throw new Error(t('The K8s image must use registry/image@sha256: followed by 64 lowercase hexadecimal characters. Mutable tags are not accepted.'));
    const cpu = Number(values.cpu), memoryGiB = Number(values.memoryGiB);
    if (!String(values.cpu ?? '').trim() || !Number.isSafeInteger(cpu) || cpu < 1 || cpu > 8) throw new Error(t('CPU must be an integer from 1 to 8.'));
    if (!String(values.memoryGiB ?? '').trim() || !Number.isSafeInteger(memoryGiB) || memoryGiB < 4 || memoryGiB > 32) throw new Error(t('Memory must be an integer from 4 to 32 GiB.'));
    Object.assign(request, { containerImage, cpu, memoryGiB });
  }
  return request;
}

export function preparationRuntimeFields(resourceType, capability = {}, draft = {}, h = escape) {
  if (!supportedResourceTypes.includes(resourceType)) return html`<p class="prep-note">Choose a development machine or K8s cluster to configure its execution environment.</p>`;
  const k8s = resourceType === 'kubernetes_cluster';
  const python = draft.pythonExecutable ?? (k8s ? capability.defaultK8sPythonExecutable || '/usr/local/bin/python3' : capability.defaultPythonExecutable || '/opt/workspace/.openphysicalai/runtimes/lerobot-0.4.4/bin/python');
  return html`<div class="prep-runtime-head"><span class="tag blue">${k8s ? 'K8s' : 'SSH'}</span><div><b>${msg(k8s ? 'K8s container environment' : 'SSH machine environment')}</b><p>${msg(k8s ? 'Run a CPU-only task using a prebuilt pinned image. No GPU is requested and dependencies are not installed implicitly.' : 'Use a configured trusted environment on the selected machine. Dependencies are not installed implicitly.')}</p></div></div><div class="form-grid">
    ${k8s ? html`<label class="field field-wide"><span>Pinned container image</span><input name="containerImage" aria-label="Preparation pinned container image" value="${h(draft.containerImage ?? capability.defaultContainerImage ?? '')}" placeholder="registry.example.com/opa/lerobot@sha256:…" maxlength="512" spellcheck="false" required><small>The image must include LeRobot 0.4.4 and video codec dependencies. The cluster needs image pull permission and object storage access.</small></label><label class="field"><span>CPU cores</span><input name="cpu" aria-label="Preparation CPU cores" type="number" min="1" max="8" step="1" value="${h(draft.cpu ?? capability.defaultK8sCpu ?? 2)}" required></label><label class="field"><span>Memory GiB</span><input name="memoryGiB" aria-label="Preparation memory GiB" type="number" min="4" max="32" step="1" value="${h(draft.memoryGiB ?? capability.defaultK8sMemoryGiB ?? 8)}" required></label>` : ''}
    <label class="field field-wide"><span>${msg(k8s ? 'Python path inside the container' : 'Python runtime')}</span><input name="pythonExecutable" aria-label="Preparation Python path" value="${h(python)}" maxlength="512" required><small>${msg(k8s ? 'This path is inside the container, not on your local or development machine. The image and resource allocation are frozen when the run is created.' : 'Use an absolute Python path with LeRobot 0.4.4 already installed.')}</small></label></div>`;
}

// Publication is gated by durable server evidence. A completed process, a
// report's presence, or a missing check is never treated as a successful check.
export function preparationPublicationGate(run) {
  const preparation = run?.execution?.result?.preparation;
  const manifest = preparation?.manifest;
  const loader = preparation?.loader;
  const selected = manifest?.selectedEpisodeIndices || [], retained = manifest?.retainedEpisodeIndices || [], excluded = manifest?.excludedEpisodeIndices || [];
  const uniqueIndices = values => Array.isArray(values) && values.every(finiteInteger) && new Set(values).size === values.length;
  const partition = preparation?.split;
  const groups = ['train', 'validation', 'test'];
  const sourceGroups = groups.map(key => partition?.sourceEpisodeIndices?.[key]);
  const outputGroups = groups.map(key => partition?.episodeIndices?.[key]);
  const validPartition = uniqueIndices(retained) && retained.length >= 3 && groups.every((_, index) => uniqueIndices(sourceGroups[index]) && uniqueIndices(outputGroups[index]) && sourceGroups[index].length > 0 && sourceGroups[index].length === outputGroups[index].length)
    && uniqueIndices(sourceGroups.flat()) && uniqueIndices(outputGroups.flat()) && sourceGroups.flat().length === retained.length && sourceGroups.flat().every(index => retained.includes(index))
    && outputGroups.flat().every(index => index < retained.length);
  const reasons = [];
  if (run?.status !== 'completed') reasons.push('The run has not completed.');
  if (run?.execution?.resultValidation?.passed !== true) reasons.push('The execution result contract has not passed validation.');
  if (preparation?.passed !== true || preparation?.quality?.passed !== true || !finiteInteger(preparation?.quality?.checkedFrameCount) || preparation.quality.checkedFrameCount < 1) reasons.push('Output quality checks have not passed.');
  if (partition?.splitIsolationVerified !== true || partition?.normalizationTrainOnly !== true || !validPartition) reasons.push('Split isolation checks have not passed.');
  if (loader?.passed !== true || loader?.batchValidated !== true || loader?.package !== 'lerobot' || loader?.class !== 'LeRobotDataset' || loader?.version !== '0.4.4' || !Array.isArray(loader?.boundarySamples) || !loader.boundarySamples.length || !finiteInteger(loader?.batchSize) || loader.batchSize < 1) reasons.push('The official LeRobot Loader has not passed validation.');
  const files = manifest?.files;
  if (preparation?.uploaded !== true || manifest?.schema !== 'openphysicalai.lerobot-training-set/v1' || manifest?.runId !== run?.id || manifest?.format !== 'lerobot' || manifest?.formatVersion !== 'v3.0' || !run?.outputUri || !Array.isArray(files) || !files.length || files.some(file => !file.path || !finiteInteger(file.sizeBytes) || !/^[a-f0-9]{64}$/.test(file.sha256 || ''))) reasons.push('A complete export artifact manifest is not available.');
  if (!uniqueIndices(selected) || !uniqueIndices(excluded) || !uniqueIndices(retained) || manifest?.episodeCount !== retained.length || retained.length + excluded.length !== selected.length || [...retained, ...excluded].some(index => !selected.includes(index)) || retained.some(index => excluded.includes(index))) reasons.push('Input and cleaning scope evidence is incomplete.');
  const episodeChecks = preparation?.quality?.episodes || [];
  const report = preparation ? {
    quality: { ...preparation.quality, checkedFrames: preparation.quality?.checkedFrameCount, issues: episodeChecks.flatMap(check => (check.issues || []).map(issue => ({ ...issue, episodeIndex: check.episodeIndex, message: issue.message || [issue.feature, issue.frameIndex == null ? '' : `frame ${issue.frameIndex}`, issue.expected == null ? '' : `expected ${issue.expected}`, issue.actual == null ? '' : `actual ${issue.actual}`].filter(Boolean).join(' · ') }))) },
    cleaning: { inputEpisodeCount: selected.length, retainedEpisodeCount: retained.length, excludedEpisodeCount: excluded.length, excludedEpisodes: episodeChecks.filter(check => excluded.includes(check.episodeIndex)).map(check => ({ episodeIndex: check.episodeIndex, reason: check.decision })) },
    split: { ...Object.fromEntries([['train', 'train'], ['val', 'validation'], ['test', 'test']].map(([label, key]) => [label, { episodeIndices: preparation.split?.sourceEpisodeIndices?.[key] || [], outputIndices: preparation.split?.episodeIndices?.[key] || [] }])), leakageCheck: { passed: preparation.split?.splitIsolationVerified === true } },
    loaderValidation: { ...loader, implementation: loader?.package && loader?.class ? `${loader.package}.${loader.class}` : '', sampleCount: loader?.boundarySamples?.length },
    output: { uri: run.outputUri, objects: files || [] },
  } : null;
  return { allowed: reasons.length === 0 && !run?.publication?.datasetRef, reasons, report };
}

function metrics(items, h) {
  return html`<div class="prep-metrics">${items.map(([label, value]) => html`<div><span>${msg(label)}</span><b>${h(value ?? '—')}</b></div>`).join('')}</div>`;
}

// Only known worker markers are shown here. Full sanitized logs remain in the
// run details; arbitrary remote log text, signed URLs and exception bodies must
// not become a status banner.
export function preparationProgress(run) {
  const labels = {
    verify_frozen_source_metadata: 'Verifying frozen source metadata',
    quality_scan: 'Checking every frame in the selected episodes',
    video_export: 'Exporting and verifying videos',
    write_lerobot_v3_and_train_only_stats: 'Writing LeRobot data and train-only statistics',
    official_lerobot_loader_validation: 'Validating training data with the official Loader',
    upload_and_readback: 'Uploading and reading back exported objects',
  };
  const logs = typeof run?.execution?.logs === 'string' ? run.execution.logs.slice(-65536) : '';
  const markers = [...logs.matchAll(/^OPA_PHASE=([a-z_]+)(?::[^\r\n]*)?\s*$/gm)];
  const marker = markers.at(-1), phase = labels[marker?.[1]] || '';
  const video = marker?.[1] === 'video_export' ? /^OPA_PHASE=video_export: episode=(\d{1,12}) camera=([A-Za-z0-9_.-]{1,120})\s*$/.exec(marker[0]) : null;
  const errorCode = run?.status === 'failed' ? [...logs.matchAll(/^Worker failed: ([a-z][a-z0-9_]{2,127})\s*$/gm)].at(-1)?.[1] || '' : '';
  const active = !!run?.status && !terminal(run.status) && run.status !== 'queued';
  // Container messages can contain registry URLs, tokens or arbitrary remote
  // text. Expose only allowlisted reason codes and static local guidance.
  const imageAdvice = 'Check that the pinned image digest exists, the registry is reachable from the cluster, and imagePullSecrets are configured on the resource. The platform will not replace the image automatically.';
  const waitingReasons = new Map([
    ['ImagePullBackOff', ['Image pull is backing off and retrying', imageAdvice]],
    ['ErrImagePull', ['Image pull is blocked', imageAdvice]],
    ['InvalidImageName', ['Invalid container image name', imageAdvice]],
    ['ErrImageNeverPull', ['The required image is not present on the node', imageAdvice]],
    ['CreateContainerConfigError', ['Container configuration is not ready', 'Check the selected resource\'s namespace, image pull credentials and cluster configuration. See run logs for details.']],
    ['CreateContainerError', ['Container creation is blocked', 'Check the pinned image, the Python path inside the container and cluster runtime conditions. See run logs for details.']],
    ['RunContainerError', ['Container has not started', 'Check the pinned image, the Python path inside the container and cluster runtime conditions. See run logs for details.']],
    ['CrashLoopBackOff', ['Container is waiting to restart', 'Check the pinned image, the Python path inside the container and cluster runtime conditions. See run logs for details.']],
    ['ContainerCreating', ['The cluster is preparing the container', 'The cluster is preparing the image or temporary storage. If the wait continues, inspect run details.']],
    ['PodInitializing', ['Pod is initializing', 'The cluster is preparing the image or temporary storage. If the wait continues, inspect run details.']],
  ]);
  let waiting = null;
  if (active && run.status !== 'cancelling' && run?.execution?.driver === 'kubernetes') {
    const pods = run.execution?.observation?.pods;
    const codes = new Set((Array.isArray(pods) ? pods.slice(0, 32) : []).flatMap(pod => (Array.isArray(pod?.containers) ? pod.containers.slice(0, 16) : []).map(container => container?.state?.waiting?.reason)));
    for (const [reason, [label, advice]] of waitingReasons) {
      if (codes.has(reason)) { waiting = { reason, label, advice }; break; }
    }
  }
  return { phase, detail: video ? `Episode ${video[1]} · ${video[2]}` : '', errorCode, active, waiting };
}

export function renderPreparationResult(run, h = escape) {
  const { report, allowed, reasons } = preparationPublicationGate(run);
  const published = run?.publication?.datasetRef;
  const quality = report?.quality || {}, cleaning = report?.cleaning || {}, split = report?.split || {}, loader = report?.loaderValidation || {}, output = report?.output || {};
  const issues = Array.isArray(quality.issues) ? quality.issues : [];
  const progress = preparationProgress(run);
  const frozenRuntime = run?.config?.preparationSnapshot?.runtime;
  const runtime = frozenRuntime?.configuration || run?.config?.preparationRuntime || {};
  const resourceType = frozenRuntime?.resourceType || run?.resourceBinding?.resourceType;
  const resourceName = run?.resourceBinding?.resourceName || frozenRuntime?.resourceId || run?.resourceBinding?.resourceId || run?.resourceId;
  const unreported = ({
    queued: ['Awaiting submission confirmation', 'Creating a run does not process data. After you confirm execution, the selected resource reads, checks and exports the chosen scope without overwriting source data.'],
    submitting: ['Confirming task submission', 'Submission is not yet confirmed. Check run status. Publication requires a validated preparation report; source data remains unchanged.'],
    submitted: ['Task submitted; awaiting execution results', 'The compute resource is scheduling the task. Publication requires a validated preparation report. Do not submit again; source data remains unchanged.'],
    running: ['Task running; awaiting result validation', 'Data is being processed on the selected resource and a preparation report is being generated. Publication is unavailable until validation completes; source data remains unchanged.'],
    cancelling: ['Cancelling task', 'Waiting for the compute resource to confirm cancellation. No publishable preparation report is available; source data remains unchanged.'],
    failed: ['This run has no publishable report', 'The run failed and cannot publish a training dataset. Inspect the execution reason or run logs; source data remains unchanged.'],
    cancelled: ['This run has no publishable report', 'The run was cancelled and has no publishable preparation report; source data remains unchanged.'],
    completed: ['No validated preparation report', 'The run ended without a validated preparation report. Inspect run details. Publication is unavailable; source data remains unchanged.'],
  })[run?.status] || ['Execution status is unconfirmed', 'Execution status has not been confirmed. Inspect run details. Publication requires a validated preparation report; source data remains unchanged.'];
  return html`<section class="prep-run-context"><div><span class="eyebrow">${h(run?.id)}</span><h3>${h(run?.name || '')}</h3><p>${h(run?.statusMessage || '')}</p></div><span class="status-pill ${h(run?.status || 'unknown')}">${msg(runStatusLabel(run || {}))}</span></section>
    ${supportedResourceTypes.includes(resourceType) ? html`<details class="prep-details prep-runtime-evidence"><summary>${msg('Execution environment')} · ${resourceType === 'kubernetes_cluster' ? 'K8s' : 'SSH'} · ${h(resourceName || '—')}</summary><dl><dt>Python path</dt><dd><code>${h(runtime.pythonExecutable || '—')}</code></dd>${resourceType === 'kubernetes_cluster' ? html`<dt>Pinned container image</dt><dd><code>${h(runtime.containerImage || '—')}</code></dd><dt>Resource allocation</dt><dd>${h(runtime.cpu ?? '—')} CPU · ${h(runtime.memoryGiB ?? '—')} GiB</dd>` : ''}</dl></details>` : ''}
    ${progress.active || progress.phase || progress.errorCode ? html`<div class="prep-progress ${progress.errorCode ? 'has-error' : ''}" role="status"><div><span>${msg(progress.waiting ? 'Container waiting reason' : progress.active ? 'Current execution stage' : 'Last execution stage')}</span><b>${msg(progress.waiting?.label || progress.phase || 'Waiting for progress from the execution resource')}</b>${progress.waiting ? html`<code>${h(progress.waiting.reason)}</code><p>${msg(progress.waiting.advice)}</p>` : progress.detail ? html`<code>${h(progress.detail)}</code>` : ''}${progress.errorCode ? html`<p>${msg('Execution failure code')} <code>${h(progress.errorCode)}</code></p>` : ''}</div>${progress.active ? html`<small>Refreshes every 5 seconds. Closing this window does not cancel the run.</small>` : ''}</div>` : ''}
    <div class="prep-stages" aria-label="Training dataset preparation steps">${['Quality & cleaning', 'Dataset splits', 'LeRobot export', 'Loader validation', 'Dataset publication'].map((label, index) => html`<span class="${published || report && index < 4 ? 'has-evidence' : ''}"><small>${index + 1}</small>${msg(label)}</span>`).join('')}</div>
    ${!report ? html`<div class="prep-empty"><b>${msg(unreported[0])}</b><p>${msg(unreported[1])}</p></div>` : html`
      <section class="prep-section"><div class="prep-section-head"><h3>Quality & cleaning</h3><span class="tag ${quality.passed === true ? 'green' : ''}">${msg(quality.passed === true ? 'Output checks passed' : 'Checks not passed')}</span></div>
        ${metrics([['Input episodes', cleaning.inputEpisodeCount], ['Retained episodes', cleaning.retainedEpisodeCount], ['Excluded episodes', cleaning.excludedEpisodeCount], ['Frames checked', quality.checkedFrames]], h)}
        <p class="prep-note">Coverage is limited to the selected episodes, not the entire source dataset. Exclusions retain their reasons and do not modify source objects.</p>
        ${quality.coverage ? html`<p class="prep-evidence">${quality.coverage === 'selected_episodes_all_frames' ? msg('Checks cover all numeric rows and exported videos in the selected episodes, not unselected data.') : h(quality.coverage)}</p>` : ''}
        ${issues.length ? html`<div class="prep-table-scroll"><table class="prep-table"><thead><tr><th>Episode</th><th>Check</th><th>Description</th></tr></thead><tbody>${issues.slice(0, 20).map(issue => html`<tr><td>${h(issue.episodeIndex ?? '—')}</td><td><code>${h(issue.code || issue.rule || '—')}</code></td><td>${h(issue.message || issue.reason || '')}</td></tr>`).join('')}</tbody></table></div>${issues.length > 20 ? html`<p class="prep-note">Showing the first 20 issues. The complete list is included in the exported artifacts.</p>` : ''}` : html`<p class="prep-note">No issue instances are listed in the report.</p>`}
        ${Array.isArray(cleaning.excludedEpisodes) && cleaning.excludedEpisodes.length ? html`<details class="prep-details"><summary>View exclusion reasons</summary>${cleaning.excludedEpisodes.map(item => html`<p>Episode ${h(item.episodeIndex)} · ${msg(({ excluded_by_user: 'Explicit user exclusion', quarantined: 'Quarantined by quality rules' })[item.reason] || item.reason)}</p>`).join('')}</details>` : ''}
      </section>
      <section class="prep-section"><div class="prep-section-head"><h3>Dataset splits</h3><span class="tag ${split.leakageCheck?.passed === true ? 'green' : ''}">${msg(split.leakageCheck?.passed === true ? 'No episode overlap' : 'Isolation not verified')}</span></div>
        <div class="prep-split-grid">${['train', 'val', 'test'].map(name => html`<div><span>${h(name)}</span><b>${h((split[name]?.episodeIndices || []).length)} <small>Episode</small></b><small>Source indices</small><code>${h((split[name]?.episodeIndices || []).join(', ') || '—')}</code><small>Export indices</small><code>${h((split[name]?.outputIndices || []).join(', ') || '—')}</code></div>`).join('')}</div>
        <p class="prep-note">Episode-level splits do not establish isolation of capture sessions, subjects or near-duplicates. Undeclared grouping is not inferred. Normalization statistics use training data only.</p>
      </section>
      <section class="prep-section"><div class="prep-section-head"><h3>LeRobot export & Loader</h3><span class="tag ${loader.passed === true ? 'green' : ''}">${msg(loader.passed === true ? 'Official Loader verified' : 'Loader not verified')}</span></div>
        ${metrics([['Manifest-listed objects', output.objects?.length], ['Verified samples', loader.sampleCount], ['Training batch size', loader.batchSize]], h)}
        <p class="prep-note">Excludes manifest.json itself. See the run artifact report for the full upload count.</p>
        <code class="prep-output-uri">${h(output.uri || '—')}</code>
        <p class="prep-evidence">${h(loader.implementation || '')}${loader.version ? ` · ${h(loader.version)}` : ''}</p>
        <p class="prep-note">Loader compatibility does not confirm action units, coordinate frames or target policy semantics. Publication provides a traceable data subset, not proof of policy training effectiveness.</p>
        ${Array.isArray(output.objects) ? html`<details class="prep-details"><summary>Export objects & integrity evidence</summary><ul>${output.objects.slice(0, 100).map(object => html`<li><code>${h(object.key || object.path || '')}</code><small>${h(object.sizeBytes ?? object.bytes ?? '—')} B · SHA-256 ${h(object.sha256 || '—')}</small></li>`).join('')}</ul></details>` : ''}
      </section>`}
    ${published ? html`<div class="wf-validation success"><b>Training dataset published</b><p><code>${h(published)}</code></p><p>Preview the output in Data Center and inspect lineage between the source version, processing run and output version.</p></div>` : html`<div class="wf-validation ${allowed ? 'success' : ''}"><b>${msg(allowed ? 'Pre-publication evidence available' : 'Training dataset cannot be published yet')}</b><p>${allowed ? msg('On publication, the server revalidates objects and reports before registering a new dataset. The input version is not overwritten.') : msg(report ? 'Some publication checks have not passed. Review the report and run details.' : 'The preparation report has not been validated yet. Publication is unavailable.')}</p>${allowed ? '' : html`<details class="prep-details"><summary>View publication prerequisites</summary><ul>${reasons.map(reason => html`<li>${msg(reason)}</li>`).join('')}</ul></details>`}</div>`}
    <div class="modal-actions prep-result-actions"><button type="button" class="ghost-button" data-prep="close">Close</button><button type="button" class="ghost-button" data-prep="logs">Run details & logs</button><button type="button" class="ghost-button" data-prep="refresh">Refresh results</button><button type="button" class="ghost-button" data-prep="revise">Revise and trial-run</button>${run?.status === 'queued' && !run?.config?.workflowRunId ? html`<button type="button" class="primary-button" data-prep="start">Confirm submission</button>` : ''}${published ? html`<button type="button" class="ghost-button" data-prep="lineage">Check the blood.</button><button type="button" class="primary-button" data-prep="preview">Preview training dataset</button>` : html`<button type="button" class="primary-button" data-prep="publish" ${allowed ? '' : 'disabled'}>Publish training dataset</button>`}</div>`;
}

export function mountDatasetPreparation({ api, escapeHtml = escape, toast, openRunDetail, refresh, onPublished, onPreview, onLineage, onRevise, schedule = setTimeout, cancelScheduled = clearTimeout }) {
  const h = escapeHtml;
  const dialog = document.createElement('dialog');
  dialog.id = 'dataset-preparation-dialog'; dialog.className = 'modal prep-dialog'; document.body.append(dialog);
  let state = null, generation = 0, busy = false, disposed = false;
  let pollTimer = null, pendingRead = null, readVersion = 0;
  function clearPoll() { if (pollTimer !== null) cancelScheduled(pollTimer); pollTimer = null; }
  function cancelRead() { readVersion++; pendingRead?.abort(); pendingRead = null; }
  function beginRead() { cancelRead(); pendingRead = new AbortController(); return { controller: pendingRead, version: readVersion }; }
  function currentRead(read, epoch) { return !disposed && epoch === generation && dialog.open && read.version === readVersion; }
  function scheduleRefresh() {
    clearPoll();
    if (disposed || busy || !dialog.open || !preparationProgress(state?.run).active) return;
    const epoch = generation, runId = state.runId;
    pollTimer = schedule(async () => {
      pollTimer = null;
      if (disposed || busy || !dialog.open || epoch !== generation || state?.runId !== runId) return;
      try { await loadRun(epoch); }
      catch (error) {
        if (disposed || busy || !dialog.open || epoch !== generation || state?.runId !== runId || error.name === 'AbortError') return;
        const host = dialog.querySelector('[data-prep-error]');
        host.className = 'wf-validation warning'; host.textContent = t('Unable to refresh run status temporarily. Retrying automatically; run details are still available.');
        scheduleRefresh();
      }
    }, 5000);
  }
  const header = () => html`<div class="modal-head"><div><span class="eyebrow">PIPELINE RESULT</span><h2>Training artifacts and publication</h2></div><button type="button" class="icon-button" data-prep="close" aria-label="Close dataset preparation">×</button></div>`;
  function show(content) { dialog.innerHTML = html`<section class="modal-panel">${header()}<div data-prep-error role="alert"></div>${content}</section>`; if (!dialog.open) dialog.showModal(); }
  function renderRun() {
    const content = renderPreparationResult(state.run, h);
    // Preserve expanded evidence and scroll position when a poll returns the
    // same visible state (server reconciliation timestamps may still differ).
    if (state.renderedContent !== content) { show(content); state.renderedContent = content; }
    scheduleRefresh();
  }
  async function openForRun(id) {
    clearPoll(); cancelRead();
    const epoch = ++generation; busy = false; state = { runId: id };
    show(html`<div class="loading-state compact">Loading preparation results…</div>`);
    try {
      await loadRun(epoch);
    } catch (error) {
      if (epoch === generation && dialog.open) show(html`<div class="wf-validation error">${h(error.message)}</div><div class="modal-actions"><button type="button" class="ghost-button" data-prep="close">Close</button><button type="button" class="ghost-button" data-prep="refresh">Refresh results</button></div>`);
    }
  }
  async function loadRun(epoch) {
    const runId = state.runId, read = beginRead();
    try {
      const result = await api(`/api/runs/${encodeURIComponent(runId)}`, { signal: read.controller.signal });
      if (!currentRead(read, epoch) || state.runId !== runId) return;
      const host = dialog.querySelector('[data-prep-error]'); host.className = ''; host.textContent = '';
      state.run = result.run; renderRun();
    } finally { if (read.version === readVersion) pendingRead = null; }
  }
  async function action(kind) {
    if (kind === 'close') { dialog.close(); return; }
    if (busy || !state || disposed) return;
    clearPoll(); cancelRead();
    const epoch = generation; busy = true;
    dialog.querySelectorAll('[data-prep]:not([data-prep="close"])').forEach(button => { button.disabled = true; });
    try {
      if (kind === 'start') {
        if (state.run?.status !== 'queued') return;
        await api(`/api/runs/${encodeURIComponent(state.runId)}/actions/start`, { method: 'POST', body: '{}' });
        if (epoch === generation && dialog.open) await loadRun(epoch);
        await refresh?.({ quiet: true });
      } else if (kind === 'refresh') {
        if (state.run && !terminal(state.run.status) && state.run.status !== 'queued') await api(`/api/runs/${encodeURIComponent(state.runId)}/actions/sync`, { method: 'POST', body: '{}' });
        if (epoch === generation && dialog.open) await loadRun(epoch);
      } else if (kind === 'logs') {
        await openRunDetail(state.runId);
      } else if (kind === 'revise') {
        const runId = state.runId;
        dialog.close();
        await onRevise?.(runId);
      } else if (kind === 'publish') {
        if (!preparationPublicationGate(state.run).allowed) return;
        const result = await api(`/api/dataset-preparations/${encodeURIComponent(state.runId)}/publish`, { method: 'POST', body: '{}' });
        await refresh?.({ quiet: true }); await onPublished?.(result);
        if (epoch === generation && dialog.open) await loadRun(epoch);
      } else if (kind === 'preview' || kind === 'lineage') {
        const reference = state.run?.publication?.datasetRef;
        if (!reference) return;
        dialog.close();
        await (kind === 'preview' ? onPreview?.(reference) : onLineage?.(reference));
      }
    } catch (error) {
      toast?.(error.message, 'error');
      if (epoch === generation && dialog.open) { const host = dialog.querySelector('[data-prep-error]'); host.className = 'wf-validation error'; host.textContent = error.message; }
    } finally {
      if (epoch === generation && !disposed) {
        busy = false;
        dialog.querySelectorAll('[data-prep]:not([data-prep="close"])').forEach(button => { button.disabled = button.dataset.prep === 'publish' ? !preparationPublicationGate(state.run).allowed : false; });
        scheduleRefresh();
      }
    }
  }
  const clicked = event => { const button = event.target.closest('[data-prep]'); if (button && !button.disabled) void action(button.dataset.prep); };
  const closed = () => { generation++; busy = false; clearPoll(); cancelRead(); };
  dialog.addEventListener('click', clicked); dialog.addEventListener('close', closed);
  return { openForRun, dispose() { disposed = true; generation++; clearPoll(); cancelRead(); dialog.removeEventListener('click', clicked); dialog.removeEventListener('close', closed); dialog.close(); dialog.remove(); } };
}
