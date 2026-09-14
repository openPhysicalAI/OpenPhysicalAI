import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { setLocale } from '../apps/web/i18n.js';
import { workflowDraftPayload, workflowRuntime, isPreparationPipeline, canReviseSingleRun, mountWorkflows } from '../apps/web/workflows.js';

setLocale('en', { persist: false });
const values = { name: 'ROCO iteration', codeText: '{ unfinished', notes: 'Debug missing parameter', binding: { sourceDatasetId: 'data-roco@7631', resourceId: 'cluster', runtime: { containerImage: '' } } };
const first = workflowDraftPayload(values);
assert.equal(first.codeText, '{ unfinished', 'unfinished code is saveable');
assert.equal(first.originCenter, 'data');
assert.equal(first.expectedRevision, undefined);
assert.equal(first.binding.runtime.containerImage, '', 'incomplete runtime is a valid editable draft');
const revised = workflowDraftPayload(values, { id: 'draft-a', revision: 4, baseDefinitionId: 'def-a', baseRunId: 'run-a' });
assert.equal(revised.expectedRevision, 4, 'edits use optimistic concurrency');
assert.equal(revised.baseRunId, 'run-a');
assert.equal(revised.baseDefinitionId, 'def-a');
assert.throws(() => workflowDraftPayload({ ...values, name: ' ' }), /Pipeline name/);
assert.throws(() => workflowDraftPayload({ ...values, codeText: '\u4e2d'.repeat(22000) }), /64 KiB/);
assert.equal(workflowDraftPayload({ ...values, codeText: 'a'.repeat(65536) }).codeText.length, 65536);
assert.deepEqual(workflowRuntime('ssh_machine', { pythonExecutable: ' /opt/python ', containerImage: 'stale', cpu: 8, memoryGiB: 32 }), { pythonExecutable: '/opt/python' });
assert.deepEqual(workflowRuntime('kubernetes_cluster', { pythonExecutable: '/usr/local/bin/python3', containerImage: 'registry/image@sha256:abc', cpu: '2', memoryGiB: '8' }), { pythonExecutable: '/usr/local/bin/python3', containerImage: 'registry/image@sha256:abc', cpu: 2, memoryGiB: 8 });
assert.equal(isPreparationPipeline({ nodes: [{ operator: 'lerobot-prepare@1' }] }), true);
assert.equal(isPreparationPipeline({ nodes: [{ operator: 'runtime-check@1' }] }), false);
assert.equal(isPreparationPipeline(null), false);
const operatorCatalog = { operators: [{ id: 'runtime-check', domain: 'diagnostics' }, { id: 'isaac-humanoid', domain: 'simulation' }, { id: 'mujoco-indoor', domain: 'simulation' }] };
const singleRun = (type, task) => ({ type, config: { executor: { task } } });
assert.equal(canReviseSingleRun(singleRun('data', 'runtime-check'), operatorCatalog), true);
assert.equal(canReviseSingleRun(singleRun('data', 'lerobot-prepare'), { operators: [] }), true);
for (const run of [singleRun('simulation', 'isaac-humanoid'), singleRun('simulation', 'runtime-check'), singleRun('simulation', 'lerobot-prepare'), singleRun('data', 'mujoco-indoor'), singleRun('data', 'unknown-task'), singleRun('training', 'runtime-check'), { type: 'data' }, null]) assert.equal(canReviseSingleRun(run, operatorCatalog), false);
assert.equal(canReviseSingleRun(singleRun('data', 'runtime-check'), null), false, 'unknown catalog capabilities fail closed');
const source = await readFile('apps/web/workflows.js', 'utf8');
assert.doesNotMatch(source, /Configure training set preparation|onPrepareDataset|prepare-dataset/);
assert.match(source, /templates\.map/);
assert.match(source, /api\(previous.id \?[^\n]+method: previous.id \? 'PUT' : 'POST'/);
assert.match(source, /draftRevision: savedDraft.revision/);
assert.match(source, /revision !== proposal.expectedRevision/);
assert.match(source, /current.validation !== validation/);
assert.match(source, /editorState\.busy|currentEditor\.busy/);
assert.match(source, /runKinds.get\(id\)/, 'workflow children route to their domain result view without stale model assumptions');
assert.match(source, /baseRunId: launchState.baseRunId/);
assert.match(source, /runtimeDrafts\[state.runtimeType\]/);
assert.match(source, /async function reviseRun\(id\)/);
assert.match(source, /canReviseSingleRun\(run, ui.catalog\) \? button\("revise"/);
assert.doesNotMatch(source, /run.config\?\.executor \? button\("revise"/, 'arbitrary executable tasks do not imply code-revision capability');
const preparation = await readFile('apps/web/dataset-preparation.js', 'utf8');
assert.doesNotMatch(preparation, /function openForDataset|data-prep-form/);
assert.match(preparation, /!run\?\.config\?\.workflowRunId/, 'child runs cannot be submitted outside parent scheduling');

// Exercise the editor lifecycle with a tiny DOM host. No backend, dataset,
// remote resource or execution is mutated by these interaction tests.
class Element {
  constructor() { this.value = ''; this.disabled = false; this.dataset = {}; this.className = ''; this.textContent = ''; this.innerHTML = ''; }
}
class Host extends Element {
  constructor() { super(); this.fields = new Map(); this.events = new Map(); this.open = false; }
  querySelector(selector) {
    if (!this.fields.has(selector)) this.fields.set(selector, new Element());
    return this.fields.get(selector);
  }
  querySelectorAll() { return []; }
  addEventListener(name, listener) { this.events.set(name, listener); }
  showModal() { this.open = true; }
  close() { this.open = false; }
  contains(target) { return target?.owner === this; }
}
const previousDocument = globalThis.document, previousInterval = globalThis.setInterval;
const root = new Host(), breadcrumb = new Host(), hosts = [], listeners = new Map(), calls = [], notifications = [];
globalThis.document = { createElement: () => { const host = new Host(); hosts.push(host); return host; }, body: { append() {} }, querySelector: selector => selector === '#page' ? root : breadcrumb, addEventListener: (event, listener) => listeners.set(event, listener), activeElement: null };
globalThis.setInterval = () => 0;
const code = { apiVersion: 'openphysicalai.pipeline/v1', name: 'Trial pipeline', input: { dataset: 'DatasetVersion' }, maxParallelism: 1, nodes: [{ id: 'check', operator: 'runtime-check@1', needs: [], parameters: {} }], outputs: { report: 'check.report' } };
let stored = null, conflict = false;
const api = async (path, options = {}) => {
  const body = options.body ? JSON.parse(options.body) : null;
  calls.push({ path, method: options.method || 'GET', body });
  if (path === '/api/workflows/catalog') return { template: code, templates: [{ id: 'runtime-check', name: 'Runtime diagnostics', code }], operators: [] };
  if (path.includes('?offset=')) return { items: [], nextOffset: null };
  if (path === '/api/workflows/drafts' && options.method === 'POST') { stored = { ...body, id: 'draft-test', revision: 1, validation: { valid: false } }; return { draft: stored }; }
  if (path === '/api/workflows/drafts/draft-test' && options.method === 'PUT') {
    if (conflict) throw new Error('Concurrent draft edit');
    assert.equal(body.expectedRevision, stored.revision);
    stored = { ...body, id: stored.id, revision: stored.revision + 1, validation: { valid: true } }; return { draft: stored };
  }
  if (path === '/api/workflows/drafts/draft-test') return { draft: stored, definitions: [], runs: [] };
  if (path === '/api/workflows/validate') return { code: body.code, nodeCount: 1, codeSha256: 'a'.repeat(64), order: ['check'], notice: 'Validated' };
  if (path === '/api/workflows/definitions' && options.method === 'POST') return { definition: { id: 'definition-test', revision: 1, code: body.code, codeSha256: body.validatedSha256 } };
  if (path === '/api/workflows/runs/workflow-run-child') return { run: { id: 'workflow-run-child', name: 'Follow-up trial', status: 'completed', definitionSnapshot: { code, revision: 1 }, binding: {}, baseRunId: 'workflow-run-previous' }, children: {} };
  throw new Error(`Unexpected test request: ${path}`);
};
try {
  const ui = mountWorkflows({ api, escapeHtml: value => String(value ?? '').replaceAll('<', '&lt;'), toast: (...message) => notifications.push(message), getModel: () => ({ items: { data: [], resource: [{ id: 'cluster', name: 'Test cluster', resourceType: 'kubernetes_cluster' }] }, runs: [] }), isActive: () => false, getSearch: () => '', navigate() {}, renderLegacyPlans: () => '', onOptimizeDraft: async () => {} });
  await ui.openEditor();
  const editor = hosts[0];
  assert.match(editor.innerHTML, /Save draft/);
  assert.match(editor.innerHTML, /Save version and configure trial/);
  assert.doesNotMatch(editor.innerHTML.replace(/<!--.*?-->/g, ''), /\p{Script=Han}/u, 'all static editor copy is translated');
  editor.querySelector('[data-wf-name]').value = 'Trial pipeline';
  editor.querySelector('[data-wf-origin]').value = 'data';
  editor.querySelector('textarea').value = '{unfinished';
  const click = action => {
    const target = { owner: editor, dataset: { wf: action }, disabled: false, isConnected: true, closest() { return this; } };
    return listeners.get('click')({ target });
  };
  await click('save-draft');
  assert.equal(stored.codeText, '{unfinished');
  assert.equal(stored.revision, 1);
  assert.equal(calls.some(call => call.path === '/api/workflows/definitions' && call.method === 'POST'), false);
  editor.querySelector('textarea').value = JSON.stringify(code);
  editor.querySelector('[data-wf-name]').value = 'Renamed pipeline';
  await click('validate');
  assert.equal(calls.find(call => call.path === '/api/workflows/validate').body.code.name, 'Renamed pipeline', 'validation synchronizes name before freezing code');
  assert.equal(editor.querySelector('[data-wf="save"]').disabled, false);
  await click('save');
  const version = calls.find(call => call.path === '/api/workflows/definitions' && call.method === 'POST');
  assert.equal(version.body.draftId, 'draft-test');
  assert.equal(version.body.draftRevision, 2);
  assert.equal(calls.some(call => /\/runs$|actions\/start$/.test(call.path)), false, 'saving does not execute');
  conflict = true;
  editor.querySelector('textarea').value = '{next unfinished';
  await click('save-draft');
  assert.equal(stored.revision, 2, 'conflicting edits cannot overwrite the durable draft');
  assert.equal(editor.querySelector('textarea').value, '{next unfinished', 'failed saves preserve local edits');
  assert.equal(notifications.at(-1)[0], 'Concurrent draft edit');
  await assert.rejects(ui.openProposal({ draftId: 'draft-test', expectedRevision: 1, codeText: '{}' }), /older draft/);
  stored = { ...stored, codeText: '{ unfinished preparation', binding: { resourceId: 'cluster', runtime: { pythonExecutable: '/usr/local/bin/python3', containerImage: 'registry/test@sha256:abc', cpu: 2, memoryGiB: 8 } } };
  await ui.openSavedDraft(stored.id);
  assert.match(editor.innerHTML, /name="containerImage"/, 'reopening unfinished JSON preserves execution-environment fields');
  assert.match(editor.innerHTML, /registry\/test@sha256:abc/);
  stored.baseRunId = 'workflow-run-previous';
  await ui.openSavedDraft(stored.id);
  assert.match(editor.innerHTML, /Previous iteration/);
  assert.match(editor.innerHTML, /data-wf="detail" data-id="workflow-run-previous"/, 'workflow parents open their workflow evidence');
  assert.match(editor.innerHTML, /original run remains unchanged/);
  stored.baseRunId = 'run-previous';
  await ui.openSavedDraft(stored.id);
  assert.match(editor.innerHTML, /data-wf="single" data-id="run-previous"/, 'standalone historical runs use the existing single-run viewer');
  const mutationsBeforeView = calls.filter(call => call.method !== 'GET').length;
  await ui.openDetail('workflow-run-child');
  assert.match(hosts[2].innerHTML, /data-wf="detail" data-id="workflow-run-previous"/);
  assert.equal(calls.filter(call => call.method !== 'GET').length, mutationsBeforeView, 'viewing iteration links never changes the prior run');
} finally { globalThis.document = previousDocument; globalThis.setInterval = previousInterval; }
console.log('✓ Unified Pipeline drafts: invalid-code persistence, concurrency, immutable trials, runtime isolation and preparation template routing');
