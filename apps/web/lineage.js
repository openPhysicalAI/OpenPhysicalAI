import { html, markup, ui as msg, t, setText } from './i18n.js';
const esc = (value = "") => String(value ?? "").replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;").replaceAll('"', "&quot;").replaceAll("'", "&#039;");
const statusLabel = value => ({queued:"Pending submission",submitting:"Submitting",submitted:"Submitted",running:"Running",completed:"Completed",failed:"Failed",cancelled:"Cancelled",unknown:"Unknown status",cancelling:"Cancelling"}[value] || value || "Unknown");

export function renderLineageGraph(graph) {
  const nodes = new Map(graph.nodes.map(node => [node.id,node]));
  const root = nodes.get(graph.rootId);
  const producers = (graph.runs || []).filter(run => run.role === "verified_publication" && run.outputPublished && run.outputVersionId === graph.rootId);
  const card = (node, link = true) => html`<div class="ln-node ${node?.deleted ? "deleted" : ""}"><span class="ln-node-icon">DS</span><div>${link && !node?.missing ? html`<button type="button" class="row-link" data-ln-version="${esc(node?.id)}">${esc(node?.name || node?.id)}</button>` : html`<b>${esc(node?.name || node?.id)}</b>`}<small>${esc(node?.version || "Version unknown")} · ${node?.deleted ? msg("Deleted · Historical record") : node?.missing ? msg("Missing records. Unable to verify") : node?.availability === "reserved" ? msg("Pending generation") : msg("Dataset versions")}</small><code>${esc(node?.id)}</code></div></div>`;
  return html`<div class="ln-focus"><div><span class="eyebrow">Version Lineage</span><h3>Dataset version lineage</h3><p>SQL is the source of truth · A path is not a content snapshot</p></div>${card(root,false)}</div>
    <div class="ln-legend"><span><i class="ln-dot revision"></i>Metadata revision</span><span><i class="ln-dot planned"></i>Declared / planned derivation</span><span><i class="ln-dot observed"></i>Verified transformation & publication</span><span><i class="ln-dot observed"></i>See run evidence for actual reads</span></div>
    ${producers.length ? html`<section class="ln-publication"><h3>Verified production source</h3><div class="ln-relationships">${producers.map(run=>html`<article class="ln-relationship"><div class="ln-node"><span class="ln-node-icon">RUN</span><div><button type="button" class="row-link" data-ln-run="${esc(run.id)}">${esc(run.name || run.id)} ↗</button><small>${esc(run.operator)}</small><code>${esc(run.id)}</code></div></div><div class="ln-edge"><span class="tag green">Verified publication</span><i aria-hidden="true">→</i></div>${card(root,false)}</article>`).join('')}</div><p class="ln-help">The publication relationship between the run and dataset version is verified. Simulation without an input dataset does not invent upstream datasets. Processing configuration, quality reports or scene configuration are available in run details.</p></section>` : ''}
    ${graph.edges.length ? html`<div class="ln-relationships">${graph.edges.map(edge => html`<article class="ln-relationship ${edge.kind === "planned" ? "planned" : ""}">${card(nodes.get(edge.from))}<div class="ln-edge"><span class="${edge.kind === 'verified_publication' ? 'tag green' : ''}">${edge.kind === 'verified_publication' ? msg('Verified transformation & publication') : esc(edge.label)}</span><i aria-hidden="true">→</i>${edge.runId ? html`<button type="button" class="row-link" data-ln-run="${esc(edge.runId)}">Run evidence ↗</button>` : ""}</div>${card(nodes.get(edge.to))}</article>`).join("")}</div>` : producers.length ? '' : html`<div class="ln-empty"><span>◇</span><h3>${msg(graph.includePlanned ? "No related lineage" : "There's no scheduled blood.")}</h3><p>A registered dataset may have no upstream dataset. Registration does not invent a transformation or successful run.</p></div>`}
    ${graph.truncated ? html`<p class="wf-validation warning">Click on a specific version to continue looking at the local bloodline.</p>` : ""}`;
}

export function renderLineageRuns(graph) {
  if (!graph.runs.length) return html`<div class="ln-empty"><h3>Run without association</h3><p>The revisions of the Nanels and Metadata did not amount to the implementation of data processing.</p></div>`;
  return html`<p class="ln-help">Runtime checks, bounded reads and verified publication are different evidence. Publication proves integrity at that time, not future object immutability.</p><div class="ln-runs">${graph.runs.map(run => html`<article><div><button type="button" class="row-link" data-ln-run="${esc(run.id)}">${esc(run.name || run.id)} ↗</button><small>${esc(run.id)} · ${esc(run.operator || "Declaration of a plan for processing")}</small></div><span class="tag ${['verified_read','verified_publication'].includes(run.role) ? "green" : ""}">${run.role === "verified_publication" ? msg("Verified publication") : run.role === "verified_read" ? msg("Verified bounded read") : msg("Binding / plan only")}</span><span class="tag">${msg(statusLabel(run.status))}</span><details><summary>Version & code evidence</summary><dl><dt>Input version</dt><dd>${run.sourceVersionId ? esc(run.sourceVersionId) : msg(['indoor-driving-capture','isaac-humanoid-capture'].includes(run.operator) ? 'No input dataset (simulation-generated)' : 'Not recorded')}</dd><dt>${msg(run.outputPublished ? "Published output version" : "Declared output (unpublished)")}</dt><dd>${run.outputVersionId ? esc(run.outputVersionId) : msg("No dataset output")}</dd><dt>Code SHA-256</dt><dd>${run.codeSha256 ? esc(run.codeSha256) : msg("Not recorded")}</dd><dt>Bundle digest</dt><dd>${run.bundleDigest ? esc(run.bundleDigest) : msg("Not recorded")}</dd><dt>Parent workflow</dt><dd>${run.workflowRunId ? esc(run.workflowRunId) : msg("Standalone run")}</dd>${run.publicationVerifiedAt ? html`<dt>Publication verified at</dt><dd>${esc(run.publicationVerifiedAt)}</dd>`:''}</dl></details></article>`).join("")}</div>`;
}

export function mountLineage({api,toast,openRunDetail}) {
  const dialog = document.createElement("dialog");
  dialog.className = "modal ln-dialog";
  dialog.setAttribute("aria-label","Dataset lineage");
  document.body.append(dialog);
  let currentId, currentTab = "graph", depth = 2, planned = true, offset = 0, epoch = 0;
  let currentGraph;
  dialog.addEventListener("close",()=>{ epoch++; });
  const errorView = error => html`<div class="wf-validation error" role="alert">${esc(error.message)}<p>The failure of the inquiry does not mean that there is no blood or dependence.</p></div>`;

  async function show(id, reset = true) {
    if (reset) { currentId=id;currentTab="graph";offset=0; }
    const ticket = ++epoch;
    if (!dialog.open) dialog.showModal();
    dialog.innerHTML = html`<div class="modal-form"><div class="modal-head"><div><span class="eyebrow">Dataset Lineage</span><h2>Dataset lineage</h2></div><button type="button" class="icon-button" data-ln-close aria-label="Close lineage">×</button></div>
      <div class="ln-toolbar"><div class="ln-tabs" role="tablist" aria-label="Lineage view">${[["graph","Version relationships"],["runs","Run evidence"],["impact","Deletion impact"]].map(([key,label])=>html`<button type="button" role="tab" aria-selected="${key===currentTab}" data-ln-tab="${key}">${msg(label)}</button>`).join("")}</div><label>Depth <select data-ln-depth aria-label="Lineage depth">${[1,2,3,4,5].map(n=>html`<option ${n===depth?"selected":""}>${n}</option>`).join("")}</select></label><label><input type="checkbox" data-ln-planned ${planned?"checked":""}>Show declared relationships</label></div>
      <div data-ln-body class="ln-body" role="tabpanel"><div class="loading-state compact"><span class="spinner"></span><p>Querying version of blood...</p></div></div><div class="modal-actions"><span class="ln-help" data-ln-sync></span><button type="button" class="ghost-button" data-ln-refresh>Refresh</button><button type="button" class="primary-button" data-ln-close>Done</button></div></div>`;
    try {
      const graph = await api(`/api/datasets/${encodeURIComponent(currentId)}/lineage?depth=${depth}&includePlanned=${planned}&runOffset=${offset}`);
      if (ticket!==epoch || !dialog.open) return;
      currentGraph=graph;
      setText(dialog.querySelector("[data-ln-sync]"), "Version relationships");
      await paint(ticket);
    } catch(error) { if(ticket===epoch) dialog.querySelector("[data-ln-body]").innerHTML = errorView(error); }
  }
  async function paint(ticket) {
    const body = dialog.querySelector("[data-ln-body]");
    if (currentTab==="graph") body.innerHTML = renderLineageGraph(currentGraph);
    else if (currentTab==="runs") body.innerHTML = renderLineageRuns(currentGraph)+html`<div class="ln-page"><button type="button" data-ln-prev ${offset===0?"disabled":""}>Previous</button><span>Page ${Math.floor(offset/30)+1}</span><button type="button" data-ln-next ${currentGraph.nextRunOffset===null?"disabled":""}>Next</button></div>`;
    else {
      const impact = await api(`/api/datasets/${encodeURIComponent(currentId)}/impact`);
      if(ticket!==epoch) return;
      const refs = items => items.map(ref=>html`<article><div><b>${esc(ref.name || ref.id)}</b><small>${esc(ref.kindLabel)} · ${esc(ref.status)}</small></div><p>${esc(ref.reason)}</p>${ref.runId ? html`<button type="button" class="row-link" data-ln-run="${esc(ref.runId)}">View run ↗</button>`:""}</article>`).join("");
      body.innerHTML = html`<div class="wf-validation ${impact.canDelete?"success":"warning"}"><b>${impact.deleted?msg("Data set deleted, historical blood only"):impact.canDelete?msg("No activity dependent on blocking to delete"):msg("Existence of activity dependency, not deleted for the time being")}</b><p>${esc(impact.notice)}</p></div><h3>Activity dependency . ${impact.blocking.length}</h3><div class="ln-runs">${refs(impact.blocking) || markup('<p class="ln-help">No activity dependency</p>')}</div><h3>History quote . ${impact.historical.length}</h3><div class="ln-runs">${refs(impact.historical) || markup('<p class="ln-help">No history running references</p>')}</div>`;
    }
  }
  dialog.addEventListener("click",event=>{
    const button = event.target.closest("button"); if(!button) return;
    if(button.hasAttribute("data-ln-close")) dialog.close();
    else if(button.dataset.lnVersion) show(button.dataset.lnVersion);
    else if(button.dataset.lnRun) { dialog.close();openRunDetail(button.dataset.lnRun); }
    else if(button.dataset.lnTab) {currentTab=button.dataset.lnTab;show(currentId,false);}
    else if(button.hasAttribute("data-ln-refresh")) show(currentId,false);
    else if(button.hasAttribute("data-ln-prev")) {offset=Math.max(0,offset-30);show(currentId,false);}
    else if(button.hasAttribute("data-ln-next") && currentGraph.nextRunOffset!==null) {offset=currentGraph.nextRunOffset;show(currentId,false);}
  });
  dialog.addEventListener("change",event=>{
    if(event.target.matches("[data-ln-depth]")) depth=Number(event.target.value);
    if(event.target.matches("[data-ln-planned]")) planned=event.target.checked;
    show(currentId,false);
  });

  return {show};
}
