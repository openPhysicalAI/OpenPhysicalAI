import { zhCN } from '../apps/web/locales/zh-CN.js';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { setLocale } from '../apps/web/i18n.js';
import { datasetRef } from '../apps/web/dataset-model.js';
import { renderLineageGraph } from '../apps/web/lineage.js';
import { parseEpisodeSelection, preparationRequest, preparationRuntimeFields, preparationPublicationGate, preparationProgress, renderPreparationResult, mountDatasetPreparation } from '../apps/web/dataset-preparation.js';

setLocale('en', { persist: false });
assert.deepEqual(parseEpisodeSelection('10-13'), [10, 11, 12, 13]);
assert.deepEqual(parseEpisodeSelection('13, 10, 12, 11'), [10, 11, 12, 13]);
assert.deepEqual(parseEpisodeSelection(' 0， 2-3 '), [0, 2, 3]);
assert.deepEqual(parseEpisodeSelection('', { allowEmpty: true }), []);
for (const input of ['', '-1', '0.1', '1e3', '1,', '1-2-3', '3-1', '0-100000000', '9007199254740993', '1,1', '1-2,2-3', '<script>']) assert.throws(() => parseEpisodeSelection(input), input);
assert.throws(() => parseEpisodeSelection('10-12', { min: 4, max: 8 }));

const dataset = { id: 'data-source', name: 'ROCO', version: 'v1', lifecycle: 'registered' };
const capability = { available: true, minEpisodes: 4, maxEpisodes: 8, resourceTypes: ['ssh_machine', 'kubernetes_cluster'] };
const sshResource = { id: 'machine', name: 'SSH machine', resourceType: 'ssh_machine' };
const k8sResource = { id: 'cluster', name: 'K8s cluster', resourceType: 'kubernetes_cluster' };
const form = { name: 'ROCO test', episodes: '10-13', excluded: '13', seed: '42', resourceId: 'machine', pythonExecutable: '/opt/opa/venv/bin/python' };
const request = preparationRequest(form, dataset, capability, sshResource);
assert.equal(request.sourceDatasetRef, datasetRef(dataset));
assert.deepEqual(request.episodeIndices, [10, 11, 12, 13]);
assert.deepEqual(request.excludedEpisodeIndices, [13]);
assert.equal(request.seed, 42);
assert.equal(request.pythonExecutable, '/opt/opa/venv/bin/python');
assert.throws(() => preparationRequest(form, dataset, { ...capability, available: false }, sshResource));
assert.throws(() => preparationRequest(form, { ...dataset, lifecycle: 'archived' }, capability, sshResource));
for (const change of [{ excluded: '14' }, { excluded: '12-13' }, { name: '' }, { name: 'x'.repeat(121) }, { resourceId: '' }, { seed: '-1' }, { seed: '1.5' }, { seed: '' }, { seed: '4294967296' }, { pythonExecutable: '/opt/python -c x' }, { pythonExecutable: 'python3' }, { pythonExecutable: '/tmp/../python' }, { pythonExecutable: '/tmp/python;id' }]) assert.throws(() => preparationRequest({ ...form, ...change }, dataset, capability, sshResource));
for (const resource of [undefined, k8sResource, { ...sshResource, resourceType: 'unknown' }]) assert.throws(() => preparationRequest(form, dataset, capability, resource), 'resource type must be resolved from the managed resource');
const image = `registry.example.com/opa/lerobot@sha256:${'a'.repeat(64)}`;
const k8sForm = { ...form, resourceId: k8sResource.id, pythonExecutable: '/usr/local/bin/python3', containerImage: image, cpu: '2', memoryGiB: '8' };
const k8sRequest = preparationRequest(k8sForm, dataset, capability, k8sResource);
assert.equal(k8sRequest.containerImage, image);
assert.equal(k8sRequest.cpu, 2);
assert.equal(k8sRequest.memoryGiB, 8);
assert.equal(k8sRequest.pythonExecutable, '/usr/local/bin/python3');
assert.equal('resourceType' in k8sRequest, false, 'the backend resolves resource type independently');
assert.throws(() => preparationRequest(k8sForm, dataset, { ...capability, resourceTypes: ['ssh_machine'] }, k8sResource));
for (const containerImage of ['', 'python:3.11', 'registry/image:latest', `registry/image@sha256:${'a'.repeat(63)}`, `registry/image@sha256:${'A'.repeat(64)}`, `https://registry/image@sha256:${'a'.repeat(64)}`, `registry/image@sha256:${'a'.repeat(64)};id`, `<img src=x>@sha256:${'a'.repeat(64)}`]) assert.throws(() => preparationRequest({ ...k8sForm, containerImage }, dataset, capability, k8sResource));
for (const repository of ['registry.example:0/roco', 'registry.example:65536/roco', 'registry.example:+80/roco', 'registry.example/roco:latest', 'registry.example//roco', 'registry.example/../roco', 'registry.example/path..part/roco', '-registry.example/roco', 'registry.example/roco-', 'registry.example/UPPERCASE', `registry.example/${'a'.repeat(129)}`]) assert.throws(() => preparationRequest({ ...k8sForm, containerImage: `${repository}@sha256:${'a'.repeat(64)}` }, dataset, capability, k8sResource), repository);
for (const repository of ['registry.example/lerobot', 'registry:5000/team/lerobot-0.4.4', 'localhost/roco']) assert.equal(preparationRequest({ ...k8sForm, containerImage: `${repository}@sha256:${'a'.repeat(64)}` }, dataset, capability, k8sResource).cpu, 2);
for (const cpu of ['', '0', '9', '2.5', 'Infinity']) assert.throws(() => preparationRequest({ ...k8sForm, cpu }, dataset, capability, k8sResource));
for (const memoryGiB of ['', '3', '33', '4.5', 'NaN']) assert.throws(() => preparationRequest({ ...k8sForm, memoryGiB }, dataset, capability, k8sResource));
for (const [cpu, memoryGiB] of [[1, 4], [8, 32]]) assert.equal(preparationRequest({ ...k8sForm, cpu, memoryGiB }, dataset, capability, k8sResource).cpu, cpu);
assert.deepEqual(preparationRequest({ ...form, containerImage: image, cpu: '8', memoryGiB: '32' }, dataset, capability, sshResource), request, 'SSH requests never leak stale K8s fields');
let runtimeFields = preparationRuntimeFields('kubernetes_cluster');
assert.match(runtimeFields, /name="containerImage"/);
assert.match(runtimeFields, /name="cpu"[^>]*value="2"/);
assert.match(runtimeFields, /name="memoryGiB"[^>]*value="8"/);
assert.match(runtimeFields, /name="pythonExecutable"[^>]*value="\/usr\/local\/bin\/python3"/);
assert.match(runtimeFields, /No GPU is requested/);
assert.match(runtimeFields, /dependencies are not installed implicitly/);
assert.doesNotMatch(runtimeFields.replace(/<!--.*?-->/g, ''), /[\u4e00-\u9fff]/);
runtimeFields = preparationRuntimeFields('ssh_machine');
assert.match(runtimeFields, /\/opt\/workspace\/\.openphysicalai\/runtimes\/lerobot-0.4.4\/bin\/python/);
assert.doesNotMatch(runtimeFields, /name="(?:containerImage|cpu|memoryGiB)"/);
assert.doesNotMatch(preparationRuntimeFields(null), /<input/);
assert.match(preparationRuntimeFields('kubernetes_cluster', { defaultContainerImage: image, defaultK8sCpu: 4 }, { cpu: '3', containerImage: '<script>bad</script>' }), /name="cpu"[^>]*value="3"/);
assert.doesNotMatch(preparationRuntimeFields('kubernetes_cluster', {}, { containerImage: '<script>bad</script>' }), /<script>/);

const report = {
  passed: true, uploaded: true,
  manifest: { schema: 'openphysicalai.lerobot-training-set/v1', runId: 'run-test', format: 'lerobot', formatVersion: 'v3.0', episodeCount: 3, selectedEpisodeIndices: [10, 11, 12, 13], retainedEpisodeIndices: [10, 11, 12], excludedEpisodeIndices: [13], files: [{ path: 'meta/info.json', sizeBytes: 512, sha256: 'a'.repeat(64) }] },
  quality: { passed: true, checkedFrameCount: 4096, coverage: 'selected_episodes_all_frames', episodes: [{ episodeIndex: 13, decision: 'excluded_by_user', issues: [{ code: 'explicit_exclusion', message: 'User excluded <script>unsafe</script>' }] }] },
  split: { sourceEpisodeIndices: { train: [10], validation: [11], test: [12] }, episodeIndices: { train: [0], validation: [1], test: [2] }, splitIsolationVerified: true, normalizationTrainOnly: true },
  loader: { passed: true, package: 'lerobot', class: 'LeRobotDataset', batchValidated: true, version: '0.4.4', boundarySamples: [{ episodeIndex: 0 }, { episodeIndex: 1 }, { episodeIndex: 2 }], batchSize: 2 },
};
const run = { id: 'run-test', name: '<script>unsafe</script>', outputUri: 's3://bucket/prepared/test', status: 'completed', execution: { mode: 'remote', resultValidation: { passed: true }, result: { preparation: report } } };
const k8sRun = { ...run, resourceBinding: { resourceType: 'kubernetes_cluster', resourceName: 'Cluster <script>unsafe</script>' }, config: { preparationSnapshot: { runtime: { resourceType: 'kubernetes_cluster', resourceId: k8sResource.id, configuration: { pythonExecutable: k8sForm.pythonExecutable, containerImage: image, cpu: 2, memoryGiB: 8 } } } } };
assert.match(renderPreparationResult(k8sRun), /Execution environment/);
assert.match(renderPreparationResult(k8sRun), /Pinned container image/);
assert.match(renderPreparationResult(k8sRun), /2 CPU · 8 GiB/);
assert.match(renderPreparationResult(k8sRun), /sha256:aaaaaaaa/);
assert.doesNotMatch(renderPreparationResult(k8sRun), /<script>/);
assert.doesNotMatch(renderPreparationResult(k8sRun).replace(/<!--.*?-->/g, ''), /[\u4e00-\u9fff]/);
assert.equal(preparationPublicationGate(run).allowed, true);
for (const update of [{ status: 'running' }, { execution: { ...run.execution, resultValidation: {} } }, { execution: { ...run.execution, result: null } }]) assert.equal(preparationPublicationGate({ ...run, ...update }).allowed, false);
for (const update of [{ passed: false }, { uploaded: false }, { quality: {} }, { quality: { passed: false } }, { split: {} }, { split: { ...report.split, normalizationTrainOnly: false } }, { loader: { ...report.loader, package: 'custom.MockLoader' } }, { loader: { ...report.loader, batchValidated: false } }, { loader: { passed: false } }, { manifest: {} }, { manifest: { ...report.manifest, files: [] } }, { manifest: { ...report.manifest, runId: 'another-run' } }, { manifest: { ...report.manifest, files: [{ path: 'info.json', sizeBytes: 512, sha256: 'invalid' }] } }]) assert.equal(preparationPublicationGate({ ...run, execution: { ...run.execution, result: { preparation: { ...report, ...update } } } }).allowed, false);
let rendered = renderPreparationResult(run);
assert.match(rendered, /Official Loader verified/);
assert.match(rendered, /Frames checked/);
assert.match(rendered, /Manifest-listed objects/);
assert.match(rendered, /Excludes manifest\.json itself/);
assert.doesNotMatch(rendered, /Exported objects/);
assert.match(rendered, /4096/);
assert.match(rendered, /No episode overlap/);
assert.match(rendered, /not proof of policy training effectiveness/);
assert.match(rendered, /Coverage is limited to the selected episodes/);
assert.match(rendered.replace(/<!--.*?-->/g, ''), /data-prep="publish" >Publish/);
assert.doesNotMatch(rendered, /<script>/);
assert.match(rendered, /&lt;script&gt;/);
assert.doesNotMatch(rendered.replace(/<!--.*?-->/g, ''), /[\u4e00-\u9fff]/);
const queued = { ...run, status: 'queued', execution: { mode: 'ready' } };
rendered = renderPreparationResult(queued);
assert.match(rendered, /data-prep="publish" disabled/);
assert.match(rendered, /data-prep="start"/);
assert.match(rendered, /Creating a run does not process data/);
assert.match(rendered, /Awaiting submission confirmation/);
assert.doesNotMatch(rendered, /Official Loader verified/);
for (const [status, expected] of [['submitting', 'Confirming task submission'], ['submitted', 'Task submitted; awaiting execution results'], ['running', 'Task running; awaiting result validation'], ['cancelling', 'Cancelling task'], ['failed', 'This run has no publishable report'], ['cancelled', 'This run has no publishable report'], ['completed', 'No validated preparation report'], ['unknown', 'Execution status is unconfirmed']]) {
  const noReport = renderPreparationResult({ ...queued, status, execution: { mode: 'remote', submitted: true } }).replace(/<!--.*?-->/g, '');
  assert.ok(noReport.includes(expected), `${status} has an accurate no-report explanation`);
  assert.doesNotMatch(noReport, /Creating a run does not process data|Once submitted|[\u4e00-\u9fff]/);
  assert.match(noReport, /source data remains unchanged/);
  assert.match(noReport, /data-prep="publish" disabled/);
  assert.match(noReport, /<details class="prep-details"><summary>View publication prerequisites<\/summary><ul>/);
  assert.doesNotMatch(noReport, /<details[^>]*\bopen\b/);
}
const progressing = { ...queued, status: 'running', execution: { mode: 'remote', logs: 'OPA_PHASE=quality_scan: selected_episode_all_frames\nOPA_PHASE=video_export: episode=10 camera=observation.images.front\n' } };
assert.deepEqual(preparationProgress(progressing), { phase: 'Exporting and verifying videos', detail: 'Episode 10 · observation.images.front', errorCode: '', active: true, waiting: null });
assert.match(renderPreparationResult(progressing), /Exporting and verifying videos/);
assert.match(renderPreparationResult(progressing), /Refreshes every 5 seconds/);
const imageWaiting = reason => ({ ...queued, status: 'submitted', execution: { mode: 'remote', driver: 'kubernetes', observation: { pods: [{ name: 'pod-secret-name', containers: [{ name: 'untrusted-container', state: { waiting: { reason, message: 'invalid_token https://secret.example/image?token=private <script>unsafe</script>' } } }] }] } } });
for (const reason of ['ErrImagePull', 'ImagePullBackOff', 'InvalidImageName', 'ErrImageNeverPull']) {
  const waitingRun = imageWaiting(reason), progress = preparationProgress(waitingRun), result = renderPreparationResult(waitingRun).replace(/<!--.*?-->/g, '');
  assert.equal(progress.waiting.reason, reason);
  assert.equal(progress.active, true, 'container waiting keeps status polling active');
  assert.equal(progress.errorCode, '', 'waiting is not reported as execution failure');
  assert.equal(waitingRun.status, 'submitted', 'observations never mutate durable run status');
  assert.match(result, /Container waiting reason/);
  assert.match(result, /imagePullSecrets/);
  assert.match(result, /will not replace the image automatically/);
  assert.match(result, /class="status-pill submitted"/);
  assert.match(result, /data-prep="publish" disabled/);
  assert.doesNotMatch(result, /secret\.example|token=private|invalid_token|pod-secret-name|untrusted-container|<script>|has-error|Execution failure code|[\u4e00-\u9fff]/);
}
for (const reason of ['CreateContainerConfigError', 'CreateContainerError', 'RunContainerError', 'CrashLoopBackOff', 'ContainerCreating', 'PodInitializing']) assert.equal(preparationProgress(imageWaiting(reason)).waiting.reason, reason);
for (const reason of ['UnknownReason', '<script>unsafe</script>', 'constructor', null, { reason: 'ErrImagePull' }]) assert.equal(preparationProgress(imageWaiting(reason)).waiting, null, 'unrecognized waiting values never render raw data');
for (const status of ['queued', 'failed', 'cancelled', 'completed', 'cancelling']) assert.equal(preparationProgress({ ...imageWaiting('ErrImagePull'), status }).waiting, null, 'stale waiting observations are suppressed outside active execution');
assert.equal(preparationProgress({ ...imageWaiting('ErrImagePull'), execution: { ...imageWaiting('ErrImagePull').execution, driver: 'ssh' } }).waiting, null);
for (const pods of [null, {}, 'invalid', [{ containers: {} }], [null]]) assert.equal(preparationProgress({ ...imageWaiting('ErrImagePull'), execution: { driver: 'kubernetes', observation: { pods } } }).waiting, null, 'malformed observations fail closed');
const multipleWaiting = imageWaiting('ContainerCreating');
multipleWaiting.execution.observation.pods.push(imageWaiting('ImagePullBackOff').execution.observation.pods[0]);
assert.equal(preparationProgress(multipleWaiting).waiting.reason, 'ImagePullBackOff', 'actionable waiting takes priority over generic preparation');
assert.equal(preparationProgress({ ...imageWaiting('ErrImagePull'), execution: { driver: 'kubernetes', observation: { pods: [{ containers: [{ state: { running: {} } }] }] } } }).waiting, null, 'waiting clears when the next observation reports a running container');
const failed = { ...progressing, status: 'failed', execution: { ...progressing.execution, logs: `${progressing.execution.logs}Worker failed: unsafe https://secret.example/?token=private\nWorker failed: frozen_source_mismatch\n` } };
assert.equal(preparationProgress(failed).errorCode, 'frozen_source_mismatch');
assert.match(renderPreparationResult(failed), /Execution failure code/);
assert.match(renderPreparationResult(failed), /frozen_source_mismatch/);
assert.doesNotMatch(renderPreparationResult(failed), /secret\.example|token=private|Refreshes every 5 seconds/);
assert.equal(preparationProgress({ ...progressing, execution: { logs: 'OPA_PHASE=unknown: https://secret.example/?token=private\nWorker failed: <script>evil</script>' } }).phase, '');
rendered = renderPreparationResult({ ...run, publication: { datasetRef: 'data-output@7631' } });
assert.match(rendered, /Training dataset published/);
assert.match(rendered, /data-prep="lineage"/);
assert.match(rendered, /data-prep="preview"/);
assert.doesNotMatch(rendered, /data-prep="publish"/);
assert.equal(preparationPublicationGate({ ...run, publication: { datasetRef: 'data-output@7631' } }).allowed, false);
const lineage = { rootId: 'out', includePlanned: true, nodes: [{ id: 'source', name: 'Source', version: 'v1' }, { id: 'out', name: 'Output', version: 'v1' }], runs: [], edges: [{ from: 'source', to: 'out', kind: 'verified_publication', runId: run.id, label: 'Verified transformation & publication' }] };
const verifiedEdge = renderLineageGraph(lineage).replace(/<!--.*?-->/g, '');
assert.match(verifiedEdge, /class="ln-edge"><span class="tag green">Verified transformation &amp; publication/);
assert.match(verifiedEdge, /data-ln-run="run-test"/);
const plannedEdge = renderLineageGraph({ ...lineage, edges: [{ ...lineage.edges[0], kind: 'planned', label: 'Declared transformation' }] }).replace(/<!--.*?-->/g, '');
assert.match(plannedEdge, /class="ln-relationship planned"/);
assert.doesNotMatch(plannedEdge, /class="ln-edge"><span class="tag green"/);
setLocale('zh-CN', { persist: false });
assert.ok(renderPreparationResult(run).includes(zhCN['Quality & cleaning']));
assert.ok(renderPreparationResult(queued).includes(zhCN['Training dataset cannot be published yet']));
assert.ok(renderPreparationResult(imageWaiting('ImagePullBackOff')).includes(zhCN['Image pull is backing off and retrying']));
assert.ok(renderPreparationResult(imageWaiting('ImagePullBackOff')).includes(zhCN['Check that the pinned image digest exists, the registry is reachable from the cluster, and imagePullSecrets are configured on the resource. The platform will not replace the image automatically.']));

// Async lifecycle checks use a minimal dialog host: closing or replacing the
// view must prevent delayed responses from reopening or overwriting it.
class DialogHost {
  constructor() { this.open = false; this.innerHTML = ''; this.events = new Map(); this.removed = false; this.buttons = []; }
  addEventListener(name, fn) { this.events.set(name, fn); }
  removeEventListener(name) { this.events.delete(name); }
  showModal() { this.open = true; }
  close() { this.open = false; this.events.get('close')?.(); }
  remove() { this.removed = true; }
  querySelectorAll() { return this.buttons; }
  querySelector() { return { className: '', textContent: '' }; }
}
const pending = [];
const previousDocument = globalThis.document;
const host = new DialogHost();
globalThis.document = { createElement: () => host, body: { append() {} } };
const controller = mountDatasetPreparation({ api: path => new Promise((resolve, reject) => pending.push({ path, resolve, reject })), getModel: () => ({ items: { data: [dataset], resource: [] } }) });
assert.equal(controller.openForDataset, undefined, 'creation belongs only to the unified Pipeline workspace');
const stale = controller.openForRun('closing');
assert.equal(host.open, true);
host.close();
pending[0].resolve({ run });
await stale;
assert.equal(host.open, false, 'a response after close must not reopen the modal');
const oldRun = controller.openForRun('old');
const newRun = controller.openForRun('new');
pending[2].resolve({ run: { ...run, id: 'new', name: 'New result' } });
await newRun;
pending[1].resolve({ run: { ...run, id: 'old', name: 'Stale result' } });
await oldRun;
assert.match(host.innerHTML, /New result/);
assert.doesNotMatch(host.innerHTML, /Stale result/);
controller.dispose();
assert.equal(host.removed, true);
assert.equal(host.events.size, 0);

const publishHost = new DialogHost(), requests = [];
globalThis.document = { createElement: () => publishHost, body: { append() {} } };
const publishing = mountDatasetPreparation({ api: (path, options) => new Promise(resolve => requests.push({ path, options, resolve })), getModel: () => ({}) });
const read = publishing.openForRun(run.id);
requests[0].resolve({ run }); await read;
const publishButton = { dataset: { prep: 'publish' }, disabled: false };
publishHost.buttons = [publishButton];
const click = () => publishHost.events.get('click')({ target: { closest: () => publishButton } });
click(); click();
assert.equal(requests.filter(request => request.path.endsWith('/publish')).length, 1, 'double clicking cannot submit two publications');
assert.equal(publishButton.disabled, true);
publishHost.close();
requests[1].resolve({ publication: { datasetRef: 'output@7631' } });
await new Promise(resolve => setTimeout(resolve, 0));
assert.equal(publishHost.open, false, 'a publication response after close cannot reopen the modal');
assert.equal(requests.length, 2, 'closed views do not make an extra result request after publication');
publishing.dispose();

// Polling is read-only, bounded to open active runs and aborts stale requests.
// A fake timer prevents real waits and checks that no background timer survives
// closing, replacing the view, entering a form or reaching a terminal result.
const timers = new Map(); let timerId = 0;
const timerOptions = {
  schedule: (callback, delay) => { assert.equal(delay, 5000); timers.set(++timerId, callback); return timerId; },
  cancelScheduled: id => timers.delete(id),
};
const fire = () => { const [id, callback] = timers.entries().next().value; timers.delete(id); return callback(); };
const pollHost = new DialogHost(), polls = [];
globalThis.document = { createElement: () => pollHost, body: { append() {} } };
const poller = mountDatasetPreparation({ ...timerOptions, api: (path, options) => new Promise((resolve, reject) => polls.push({ path, options, resolve, reject })), getModel: () => ({ items: { data: [dataset], resource: [] } }) });
let reading = poller.openForRun(queued.id);
polls.at(-1).resolve({ run: queued }); await reading;
assert.equal(timers.size, 0, 'queued runs do not poll');
reading = poller.openForRun(progressing.id);
polls.at(-1).resolve({ run: progressing }); await reading;
assert.equal(timers.size, 1);
const tick = fire();
assert.equal(timers.size, 0, 'no overlapping timer while a read is pending');
assert.equal(polls.at(-1).path, `/api/runs/${progressing.id}`);
assert.equal(polls.at(-1).options.method, undefined, 'automatic polling only uses GET');
const stalePoll = polls.at(-1);
const refreshButton = { dataset: { prep: 'refresh' }, disabled: false };
pollHost.buttons = [refreshButton];
pollHost.events.get('click')({ target: { closest: () => refreshButton } });
assert.equal(stalePoll.options.signal.aborted, true, 'manual actions invalidate the in-flight polling request');
assert.match(polls.at(-1).path, /actions\/sync$/);
polls.at(-1).resolve({}); await new Promise(resolve => setTimeout(resolve, 0));
polls.at(-1).resolve({ run: failed }); await new Promise(resolve => setTimeout(resolve, 0));
stalePoll.resolve({ run: progressing }); await tick;
assert.match(pollHost.innerHTML, /frozen_source_mismatch/);
assert.equal(timers.size, 0, 'terminal results stop polling and stale responses cannot restart it');
reading = poller.openForRun(progressing.id);
polls.at(-1).resolve({ run: progressing }); await reading;
const retryTick = fire();
polls.at(-1).reject(new Error('network transient'));
await retryTick;
assert.equal(timers.size, 1, 'temporary errors retain a bounded retry timer');
const closeTick = fire(), closingRead = polls.at(-1);
pollHost.close();
assert.equal(closingRead.options.signal.aborted, true);
closingRead.resolve({ run: progressing }); await closeTick;
assert.equal(pollHost.open, false);
assert.equal(timers.size, 0);
reading = poller.openForRun(progressing.id);
polls.at(-1).resolve({ run: progressing }); await reading;
assert.equal(timers.size, 1);
poller.dispose();
assert.equal(pollHost.open, false, 'disposing an active report closes it and cancels polling');
assert.equal(timers.size, 0);
globalThis.document = previousDocument;

const source = await readFile('apps/web/dataset-preparation.js', 'utf8');
assert.match(source, /epoch === generation && dialog.open/);
assert.match(source, /if \(!preparationPublicationGate\(state.run\).allowed\) return/);
assert.doesNotMatch(source, /openForDataset|data-prep-form|api\('\/api\/dataset-preparations',/);
assert.match(source, /removeEventListener\('close', closed\)/);
assert.match(source, /AbortController/);
assert.doesNotMatch(source, /setInterval|\.innerHTML\s*=\s*error\.message/);
console.log('✓ Training dataset preparation: bounded selections, safe requests, publication evidence, localization and rendering');
