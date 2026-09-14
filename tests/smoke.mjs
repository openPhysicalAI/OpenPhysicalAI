import assert from "node:assert/strict";
import { setLocale } from '../apps/web/i18n.js';
setLocale('en', {persist:false});
import { renderLineageGraph, renderLineageRuns } from "../apps/web/lineage.js";
const lineageFixture = {rootId:"version-a",includePlanned:true,nodes:[{id:"version-a",name:'<script>source</script>',version:"v1",deleted:true},{id:"version-b",name:"Output",version:"v1"}],edges:[{from:"version-a",to:"version-b",kind:"planned",label:"Declared / planned derivation",runId:'run-<unsafe>'}]};
const lineageHtml = renderLineageGraph(lineageFixture);
assert.match(lineageHtml,/Deleted · Historical record/);
assert.match(lineageHtml,/Declared \/ planned derivation/);
assert.match(lineageHtml,/&lt;script&gt;/);
assert.doesNotMatch(lineageHtml,/<script>|run-<unsafe>/);
assert.match(renderLineageGraph({...lineageFixture,edges:[]}),/No related lineage/);
assert.match(renderLineageRuns({runs:[{id:"run-test",name:"Environment check",status:"completed",role:"binding_only"}]}),/Binding \/ plan only/);
assert.match(renderLineageRuns({runs:[{id:"run-read",name:"Read check",status:"completed",role:"verified_read"}]}),/Verified bounded read/);
import { datasetReference, insertDatasetMention, addReference } from "../apps/web/assistant-context.js";
import { codeFromIntent, workflowStatus, workflowTerminal, processingPrompt } from "../apps/web/workflows.js";
import { renderDatasetName, renderDatasetActions, menuPosition } from "../apps/web/dataset-actions.js";

const actionItem = { id: "version-b", name: '<Demo "sample">', version: "v2" };
const rowActions = renderDatasetActions(actionItem);
assert.equal((rowActions.match(/<button /g) || []).length, 3, "rows keep preview, process and one overflow trigger");
assert.match(rowActions, /preview-dataset/);
assert.match(rowActions, /process-dataset/);
assert.match(rowActions, /aria-haspopup="menu" aria-expanded="false"/);
assert.doesNotMatch(rowActions, /data-action="item-(detail|edit|delete)"/);
assert.match(renderDatasetName(actionItem), /data-action="item-detail"/);
assert.match(renderDatasetName(actionItem), /data-item-id="version-b@7632"/);
assert.match(rowActions, /&lt;Demo &quot;sample&quot;&gt;/);
assert.doesNotMatch(renderDatasetName(actionItem), /<Demo/);
assert.deepEqual(menuPosition({right:600,top:100,bottom:130},{width:208,height:150},{width:640,height:760}),{left:392,top:136});
assert.deepEqual(menuPosition({right:650,top:700,bottom:730},{width:208,height:150},{width:640,height:760}),{left:424,top:544});
assert.deepEqual(menuPosition({right:40,top:80,bottom:110},{width:208,height:150},{width:320,height:240}),{left:8,top:8});

assert.equal(workflowStatus("queued"), "Pending submission");
assert.equal(workflowTerminal("cancelling"), false);
assert.equal(workflowTerminal("completed"), true);
const intentCode = codeFromIntent({modelSpec:{name:"HaWoR"},rules:"\u62bd\u53d6\u624b\u90e8\u59ff\u6001",outputName:"poses"});
assert.equal(intentCode.nodes[0].operator, "hawor-inference@1");
assert.equal(intentCode.nodes[0].parameters.rules, "\u62bd\u53d6\u624b\u90e8\u59ff\u6001");
assert.ok(!JSON.stringify(intentCode).includes("runtime-check"), "unsupported inference cannot become a diagnostic");
const requirement = processingPrompt({id:'data-a',name:'EgoDemo',version:'v1'},'  \u6bcf\u4e2a\u89c6\u9891\u72ec\u7acb\u62bd\u53d6\u624b\u90e8\u59ff\u6001  ');
assert.match(requirement, /#EgoDemo@v1/);
assert.match(requirement, /Processing request for #EgoDemo@v1: .+/);
assert.match(requirement, /Do not submit/i);
assert.throws(()=>processingPrompt({id:'a',version:'v1'},'   '),/Describe your processing request/);
assert.throws(()=>processingPrompt({name:'missing'},'test'),/Select a dataset version first/);
assert.throws(()=>processingPrompt({id:'a',name:'test',version:'v1'},'a'.repeat(8000)),/8,000-character limit/);

const mention = insertDatasetMention("\u9884\u89c8 #\u540c\u540d \u540e\u7eed", 6, {id:"version-b",name:"\u540c\u540d",version:"v2"});
assert.equal(mention.reference.id,"version-b");
assert.equal(mention.text,"\u9884\u89c8 #\u540c\u540d@v2  \u540e\u7eed");
assert.equal(mention.cursor,"\u9884\u89c8 #\u540c\u540d@v2 ".length);
assert.equal(addReference([mention.reference],mention.reference).length,1);
assert.equal(addReference([mention.reference],datasetReference({id:"version-a",name:"\u540c\u540d",version:"v2"})).length,2);
assert.throws(() => datasetReference({id:"no-version"}));
import { readFile } from "node:fs/promises";
import { centers } from "../packages/shared/src/catalog.mjs";
assert.equal(centers.find((center) => center.id === "scenario").name, "Scene Center");
import { runStatusLabel, executionRouteLabel, resultValidationLabel, availableOperators, pipelineRuns, taskUsesDataset } from "../apps/web/run-state.js";
for (const run of [
  {binding:{sourceDatasetId:"version-a"}}, {config:{sourceDatasetId:"version-a"}},
  {config:{datasetId:"version-a"}}, {config:{outputDatasetId:"version-a"}},
  {config:{sourceSnapshot:{id:"version-a",version:"v1"},sourceDatasetId:"version-a"}}, {config:{definitionSnapshot:{datasetId:"version-a"}}}
]) {
  assert.equal(taskUsesDataset(run,"version-a"),true);
  assert.equal(taskUsesDataset(run,"version-b"),false);
}
assert.equal(taskUsesDataset({name:"EgoDemo",config:{sourceDatasetId:"version-b",sourceSnapshot:{name:"EgoDemo"}}},"version-a"),false);
assert.equal(taskUsesDataset({},""),true);
const reusableSummary = pipelineRuns({id:"pipeline-test",status:"cancelled"}, [
  {id:"run-old",config:{pipelineId:"pipeline-test"},createdAt:"2026-09-01",status:"queued",execution:{mode:"plan"}},
  {id:"run-new",config:{pipelineId:"pipeline-test"},createdAt:"2026-09-02",status:"cancelled"}
]);
assert.equal(reusableSummary.latest.id,"run-new");
assert.equal(reusableSummary.activeCount,1);
assert.equal(reusableSummary.label,"To be implemented");
import { evidenceLabel, renderStorageEvidence } from "../apps/web/storage-evidence.js";
import { metadataSummary, commonDuration, previewFileSize, previewSelection } from "../apps/web/episode-viewer.js";

const independentVideos = [{key:'one.mp4'},{key:'two.mp4'},{key:'three.mp4'}];
assert.deepEqual(previewSelection(independentVideos),[0], 'directory videos default to independent playback');
assert.deepEqual(previewSelection(independentVideos,'three.mp4'),[2], 'play the selected file, not the first pair');
assert.deepEqual(previewSelection(independentVideos,'three.mp4',true),[2,0], 'comparison must be explicitly enabled');
assert.deepEqual(previewSelection(independentVideos,'missing.mp4'),[0]);
assert.deepEqual(previewSelection([{key:'one.mp4'}],'',true),[0]);
assert.deepEqual(previewSelection([]),[]);

assert.equal(previewFileSize(0), '0 B');
assert.equal(previewFileSize(1024), '1.0 KiB');
assert.equal(previewFileSize(28184973), '26.9 MiB');
assert.equal(previewFileSize(NaN), '0 B');

const syntheticEpisodeId = '00000000-0000-4000-8000-000000000001';
const metaSummary = metadataSummary({
  task_info: {task_name:'\u793a\u4f8b', episode_uuid:'other'},
  frames: [{R_w2c:[], t_w2c:[]}],
  undistorted_intrinsics: {fx:100},
}, `task/${syntheticEpisodeId}/`);
assert.equal(metaSummary.warnings.length, 2);
assert.ok(metaSummary.rows.some(([title])=>title.includes('Undistorted')));
assert.equal(commonDuration([{duration:25},{duration:24.9}]),24.9);
assert.equal(commonDuration([{duration:NaN}]),0);
assert.deepEqual(metadataSummary({unknown:'value'}).rows, [['Top-level JSON fields','unknown']]);

assert.equal(evidenceLabel(null), "Registered only. Not certified.");
assert.equal(resultValidationLabel({result:{}}), "Historical report · Not validated against the current contract");
assert.equal(resultValidationLabel({resultValidation:{passed:false}}), "Result contract validation failed");
assert.equal(resultValidationLabel({resultValidation:{passed:true}}), "Diagnostic result contract verified");
const operators = JSON.parse(await readFile(new URL('../apps/api/src/operators.json', import.meta.url), 'utf8'));
const objectDataset = {sourceUri:'s3://bucket/dataset/'};
assert.deepEqual(availableOperators(operators, {resourceType:'kubernetes_cluster'}, objectDataset).map(o => o.id), ['runtime-check','dataset-access-check']);
assert.deepEqual(availableOperators(operators, {resourceType:'ssh_machine'}, objectDataset).map(o => o.id), ['runtime-check','dataset-access-check','hawor-runtime-check']);
const preparationOperator = operators.operators.find(operator => operator.id === 'lerobot-prepare');
assert.equal(preparationOperator.domain, 'data_preparation');
for (const resourceType of ['ssh_machine','kubernetes_cluster']) {
  assert.equal(preparationOperator.resourceTypes.includes(resourceType), true, 'dedicated preparation remains supported by both drivers');
  assert.equal(availableOperators(operators, {resourceType}, objectDataset).some(operator => operator.domain === 'data_preparation' || operator.id === 'lerobot-prepare'), false, 'generic diagnostic dialog must not bypass frozen preparation inputs');
  assert.deepEqual(availableOperators({operators:[{...preparationOperator,id:'future-preparation',inputAccess:'none'}]}, {resourceType}, objectDataset), [], 'the domain is excluded, not just one hardcoded operator ID');
}
assert.equal(availableOperators(operators, {resourceType:'ssh_machine'}, objectDataset).some(o => o.id === 'hawor-runtime-check'), true);
assert.equal(availableOperators(operators, {resourceType:'ssh_machine'}, {sourceUri:'/data/videos'}).some(o => o.id === 'dataset-access-check'), false);
assert.deepEqual(availableOperators(operators, {resourceType:'ssh_machine'}, {...objectDataset, lifecycle:'archived'}), []);
assert.equal(evidenceLabel({status:"sample_readable",sourceFresh:false}), "Check the evidence out. Please recheck.");
assert.equal(evidenceLabel({status:"empty",sourceFresh:true}), "Enter path is empty");
const escapeEvidence = s => String(s).replaceAll("<", "&lt;").replaceAll(">", "&gt;");
const emptyEvidence = renderStorageEvidence({status:"empty",sourceFresh:true,objects:[]}, escapeEvidence);
assert.doesNotMatch(emptyEvidence, /dataset-sample-preview/);
const readableEvidence = renderStorageEvidence({status:"sample_readable",sourceFresh:true,sampleRead:{verified:true,formatHint:"iso_bmff_header",objectKey:"sample.mp4"},objects:[{key:"<untrusted>",sizeBytes:32}]}, escapeEvidence);
assert.match(readableEvidence, /dataset-sample-preview/);
assert.doesNotMatch(readableEvidence, /<untrusted>/);
assert.match(readableEvidence, /&lt;untrusted&gt;/);

assert.equal(runStatusLabel({status:"cancelled",execution:{mode:"ready",submitted:false}}), "Cancelled");
assert.equal(runStatusLabel({status:"queued",execution:{mode:"ready"}}), "Pending submission");
assert.equal(runStatusLabel({status:"submitting",execution:{mode:"remote"}}), "Submission unconfirmed");
assert.equal(runStatusLabel({status:"completed"}), "State of history Non-approval");
assert.equal(executionRouteLabel({driver:"kubernetes"}), "Direct Kubernetes API access");
assert.equal(executionRouteLabel({driver:"kubernetes",gatewaySnapshot:{id:"r-test",name:"test gateway"}}), "SSH gateway: test gateway");

assert.equal(centers.length, 7, "The platform exposes seven domain centers");
assert.deepEqual(centers.map((center) => center.id), ["data", "asset", "scenario", "simulation", "training", "evaluation", "resource"]);
assert.ok(centers.every((center) => center.assistantName.endsWith("Assistant")), "Every center has an assistant");
console.log("Domain centers and assistants verified");

const [html, appJs, packageJson, cargoManifest] = await Promise.all([
  readFile("apps/web/index.html", "utf8"),
  readFile("apps/web/app.js", "utf8"),
  readFile("package.json", "utf8"),
  readFile("apps/api/Cargo.toml", "utf8")
]);

const centerView = appJs.slice(appJs.indexOf("function renderCenter()"), appJs.indexOf("function renderPipelinePreflight("));
assert.match(centerView, /center\.id === "data" \? msg\("Datasets"\)/);
assert.doesNotMatch(centerView, /renderLegacyProcessingPlans|renderDataPipelines/);
assert.match(centerView, /center\.id === "resource" \? html`<section[^\n]+Execution tasks/);
assert.doesNotMatch(centerView, /Create processing pipeline/);
assert.match(appJs, /summaryOnly: true, limit: 5/);
assert.match(appJs, /workflowUI\.openForDataset\(target\.dataset\.datasetId\)/);
assert.match(centerView, /renderDatasetName\(item\)/);
assert.match(appJs, /return renderDatasetActions\(item\)/);
const renderBody = appJs.match(/function render\(\) \{([\s\S]*?)\n\}/)?.[1];
assert.ok(renderBody, 'Page render entry must exist');
assert.match(renderBody, /datasetMenu\.close\(\);[\s\S]*syncNavigation\(\)/,
  'Close dataset menus before navigating, allowing other view cleanup first');
assert.match(appJs, /function isInteracting\(\)[\s\S]*?datasetMenu.isOpen\(\)/);
assert.match(appJs, /!isInteracting\(\)/);
const datasetActionsJs = await readFile("apps/web/dataset-actions.js", "utf8");
assert.match(datasetActionsJs, /document.body.append\(menu\)/);
assert.match(datasetActionsJs, /data-action="item-edit"/);
assert.match(datasetActionsJs, /data-action="item-delete"/);
assert.match(datasetActionsJs, /event.key === "Escape"/);
assert.match(datasetActionsJs, /event.key === "Tab"/);
assert.match(datasetActionsJs, /window.addEventListener\("resize"/);
const workflowJs = await readFile("apps/web/workflows.js","utf8");
assert.match(workflowJs, /renderLegacyPlans\(ui\.datasetId\)/);
assert.match(workflowJs, /datasetId = ui\.datasetId/);
assert.match(workflowJs, /datasetId=\$\{encodeURIComponent\(datasetId\)\}/);
assert.match(workflowJs, /binding\.sourceDatasetId \|\| ui\.datasetId/);
assert.doesNotMatch(workflowJs, /Configure training set preparation|onPrepareDataset|prepare-dataset/);
assert.match(workflowJs, /\/api\/workflows\/drafts/);
assert.match(workflowJs, /Revise and trial\-run/);
assert.doesNotMatch(workflowJs, /A pipeline is executable code|JSON DAG declares versioned operators|Text-only plans require validation before execution/);
assert.match(workflowJs, /data-wf-intent/);
assert.match(workflowJs, /data-wf-existing/);
assert.match(workflowJs, /onProcessingIntent\(dataset, processingPrompt/);
assert.match(workflowJs, /intents\.set\(ui\.datasetId, event\.target\.value\)/);
assert.match(appJs, /onProcessingIntent: openProcessingAssistant/);
assert.match(appJs, /await openAgent\("data", dataset\.name, datasetRef\(dataset\)\)/);
const viewerJs = await readFile('apps/web/episode-viewer.js','utf8');
assert.doesNotMatch(viewerJs, /View \$\{|data-command="episode">\$\{previewIcon\('play'\)\}Play current clip/);
assert.match(viewerJs, /data-media=/);
assert.match(viewerJs, /linked = false, comparing = false/);

assert.match(html, /id="dataset-method-dialog"/);
assert.match(html, /id="storage-credentials-dialog"/);
assert.match(html, /name="secretAccessKey" type="password"/);
assert.match(appJs, /storageCredentialsForm.reset\(\)/);
assert.match(appJs, /datasetStorageAction/);
assert.match(html, /id="dataset-uri-dialog"/);
assert.match(html, /id="dataset-uri-form"/);
assert.match(html, /id="dataset-preview-dialog"/);
assert.match(html, /id="dataset-pipeline-dialog"/);
assert.match(html, /id="public-dataset-dialog"/);
assert.match(html, /id="public-dataset-form"/);
assert.match(html, /id="storage-backend-dialog"/);
assert.match(html, /id="storage-backend-form"/);
assert.match(html, /id="metadata-database-dialog"/);
assert.match(html, /id="metadata-database-form"/);
assert.match(html, /id="resource-dialog"/);
assert.match(html, /id="resource-form"/);
assert.match(html, /name="kubeconfigFile"/);
assert.match(html, /name="sshGatewayResourceId"/);
assert.match(appJs, /connection.sshGatewayResourceId/);
assert.match(html, /name="manualCapacityOverride"/);
assert.match(html, /name="gpuModels"/);
assert.match(html, /value="ssh_machine"/);
assert.match(html, /value="kubernetes_cluster"/);
assert.match(html, /ssh-config:\/\/default/);
assert.match(html, /name="datasetPrefix"/);
assert.match(html, /name="assetPrefix"/);
assert.match(html, /data-page="settings"/);
assert.match(html, /data-action="open-public-dataset-register"/);
assert.match(html, /data-dataset-method="open-dataset"/);
assert.match(html, /data-dataset-method="object-uri"/);
assert.match(html, /id="data-create-fields"/);
assert.match(html, /id="asset-create-fields"/);
assert.match(html, /id="scenario-create-fields"/);
assert.match(html, /id="simulation-create-fields"/);
assert.match(html, /id="training-create-fields"/);
assert.match(html, /id="evaluation-create-fields"/);
assert.match(html, /id="item-detail-dialog"/);
assert.match(html, /id="run-detail-dialog"/);
assert.match(html, /id="item-delete-dialog"/);
assert.match(html, /id="simulator-dialog"/);
assert.match(html, /name="howToRead"/);
assert.match(html, /name="api-base" content="http:\/\/127\.0\.0\.1:8080"/);
assert.match(appJs, /API_BASE/);
assert.match(appJs, /\/api\/assistants/);
assert.doesNotMatch(appJs, /\/api\/agents/);
assert.match(html, /id="assistant-runtime-dialog"/);
assert.match(html, /id="agent-mentions"/);
assert.match(appJs, /\/api\/settings\/assistant-runtime/);
assert.match(appJs, /agent-mention/);
assert.doesNotMatch(appJs, /data-action="item-agent" data-center="data"/);
assert.match(appJs, /open-assistant-runtime/);
assert.match(appJs, /\/api\/open-datasets/);
assert.match(appJs, /submitPublicDataset/);
assert.match(appJs, /\/api\/settings\/storage-backends/);
assert.match(appJs, /\/api\/settings\/metadata-databases/);
assert.match(appJs, /\/api\/resources/);
assert.match(appJs, /bind-agent-resource/);
assert.match(appJs, /workspaceStorage/);
assert.match(appJs, /\/api\/resource-credentials\/kubeconfig/);
assert.match(appJs, /Compute resources/);
assert.match(appJs, /Storage resources/);
assert.match(appJs, /resource-edit/);
assert.match(appJs, /resource-delete/);
assert.match(appJs, /storage-backend-delete/);
assert.match(appJs, /method: "DELETE"/);
assert.match(html, /id="resource-delete-dialog"/);
assert.match(appJs, /manual_override/);
assert.match(appJs, /Local SSH defaults/);
assert.match(appJs, /renderResourceInventory/);
assert.match(appJs, /renderSettings/);
assert.match(appJs, /\/api\/data-pipelines/);
assert.match(appJs, /\/api\/data-pipelines\/preview/);
assert.match(appJs, /\/api\/datasets\/adopt-uri/);
assert.match(appJs, /model-inference/);
assert.match(appJs, /\/api\/datasets\/\$\{datasetId\}\/context/);
assert.match(appJs, /renderDatasetMarkdown\(dataset.description\)/);
assert.match(appJs, /mode: "dataset_replay"/);
assert.match(appJs, /preview-agent-pipeline/);
assert.match(appJs, /workflow-from-draft/);
assert.doesNotMatch(html, /data-page="workflows"/);
assert.match(appJs, /<\/button>\$\{center\.id === "data" \? html`[\s\S]*?data-page="workflows"/);
assert.doesNotMatch(appJs, /persist-agent-pipeline/);
assert.match(appJs, /persist-operation-draft/);
assert.match(appJs, /renderSimulatorRegistry/);
assert.match(appJs, /runCenterItemAction/);
assert.match(appJs, /renderPolicyRegistry/);
assert.match(appJs, /runTaskAction/);
assert.match(appJs, /\/api\/runs\/\$\{runId\}\/actions/);
assert.match(appJs, /confirmItemDelete/);
assert.match(appJs, /blockingReferences/);
assert.match(appJs, /historicalReferences/);
assert.equal(JSON.parse(packageJson).scripts.api, "cargo run --locked -p openphysicalai-api");
assert.match(cargoManifest, /sqlx/);
assert.match(cargoManifest, /postgres/);
assert.match(cargoManifest, /sqlite/);
console.log("Rust API and SQL configuration verified");

const closeButtons = html.match(/data-dialog-close=/g) || [];
assert.ok(closeButtons.length >= 34);
assert.equal((html.match(/type="button"[^>]+data-dialog-close=/g) || []).length, closeButtons.length);
for (const [, target] of html.matchAll(/data-dialog-close="([^"]+)"/g)) assert.ok(html.includes(`id="${target}"`), `Missing dialog for close button: ${target}`);
assert.match(html, /id="execution-form"/);
assert.match(appJs, /Sync remote status \& logs/);
console.log("Web entry point and dialog contracts verified");

console.log("\nOpenPhysicalAI smoke tests passed.");
