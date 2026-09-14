import { html, ui as msg, t } from './i18n.js';
import { runStatusLabel } from './run-state.js';
const captureTask=task=>['indoor-driving-capture','isaac-humanoid-capture'].includes(task);

export function renderRuntimePrerequisites(value,h) {
  if(!value?.checks?.length)return '';
  const reasons={gpu_without_rt_cores:'The detected GPU has no RT cores and cannot run Isaac rendering.',gpu_not_detected:'No GPU has been detected.',actual_rendering_required:'GPU model is only an eligibility hint. Actual rendering must be verified.',license_confirmed_telemetry_off:'Runtime license confirmed. Telemetry is off.',license_confirmation_required:'Explicit Isaac runtime license confirmation is required.'};
  return html`<section class="sim-readiness"><b>Isaac execution prerequisites</b>${(value.gpuModels||[]).length?html`<p>${h(value.gpuModels.join(' · '))}</p>`:''}${value.checks.map(c=>html`<p class="sim-check-${h(c.status)}">${msg(reasons[c.reason]||c.reason)}</p>`).join('')}</section>`;
}

export function runtimeStatus(runtime) {
  const v = runtime.verification || {};
  if (v.passed) return 'Physics check passed';
  if (v.status === 'not_verified' || !v.status) return 'Not verified';
  return runStatusLabel({status:v.status, execution:{mode:v.status === 'queued' ? 'ready' : 'remote'}});
}

export function renderCaptureReadiness(value,h) {
  const labels={engine:'Capture adapter',isaac_gpu:'Isaac GPU rendering prerequisites',isaac_license:'Isaac runtime license',resource:'Compute resource and runtime configuration',credential:'Local credential reference',gateway:'SSH gateway configuration',storage:'Default output storage configuration',remote:'Connectivity, image dependencies and writable storage'};
  const route=value.route || {};
  return html`<div class="sim-readiness-head"><b>Capture configuration checks</b><span class="tag ${value.registrationReady?'blue':''}">${msg(value.registrationReady?'Ready to create a pending task':'Configuration required')}</span></div><ul class="sim-readiness-list">${(value.checks||[]).map(c=>html`<li><span>${msg(labels[c.id] || c.id)}</span><b class="sim-check-${h(c.status)}">${msg(({passed:'Configured',blocked:'Not ready',unverified:'Verified during execution'})[c.status] || 'Not ready')}</b></li>`).join('')}</ul>${route.resourceName?html`<p>${h(route.resourceName)} · ${h(route.driver==='kubernetes'?'K8s':'SSH')}${route.namespace?` · ${h(route.namespace)}`:''}${route.gatewayName?` · SSH → ${h(route.gatewayName)}`:''}</p><p>${h(route.cpu)} CPU · ${h(route.memoryGiB)} GiB · ${h(route.gpuCount)} GPU</p>`:''}<p class="sim-capture-notice">This check only reads platform configuration. It does not connect to resources, pull images or prove storage is writable. Actual execution reports provide that evidence.</p>`;
}

export function renderRuntimeEvidence(runtime,h) {
  return html`<div class="sim-evidence-grid">${[['verification','Physics check'],['captureVerification','Capture verification']].map(([key,label])=>{
    const v=runtime[key]||{};
    return html`<div><span>${msg(label)}</span><b class="${v.passed?'sim-check-passed':''}">${msg(v.passed?'Verified':v.status==='not_verified'||!v.status?'Not verified':runStatusLabel({status:v.status,execution:{mode:v.status==='queued'?'ready':'remote'}}))}</b>${v.runId?html`<button class="row-link" data-sim="report" data-id="${h(v.runId)}">${msg('View evidence')}</button>`:''}</div>`;
  }).join('')}</div>`;
}

export function renderSimulationRegistry(model, h) {
  const engines = (model.simulators || []).filter(e => e.implementedOperations?.includes('physics_smoke'));
  const runtimes = model.simulationRuntimes || [];
  const resources = model.items.resource || [];
  return html`<section class="card sim-engine-section">
    <div class="card-head"><div><h2>Simulation engines</h2><p>Engine capabilities, runtime configurations and verification evidence are managed separately.</p></div><span class="tag blue">3 ENGINE ADAPTERS</span></div>
    <div class="sim-engine-grid">${engines.map((e,index) => html`<article class="sim-engine-card" data-engine="${h(e.id)}">
      <div class="sim-engine-icon">${['IS','MJ','GS'][index]}</div><div><h3>${h(e.name)}</h3><small>${msg('Adapter integrated · Runtime verification required')}</small></div>
      <div class="sim-format-list">${e.formats.map(f => html`<span>${h(f)}</span>`).join('')}</div>
      <p>${msg(e.id === 'isaac-sim' ? 'USD digital twins and sensors. Requires an NVIDIA GPU runtime.' : e.id === 'mujoco' ? 'CPU rigid-body dynamics and robot control. MJX is not included in this adapter.' : 'CPU / CUDA rigid-body and parallel simulation. Other solvers need separate validation.')}</p>
      <div class="sim-engine-footer"><a href="${h(e.documentationUrl)}" target="_blank" rel="noopener noreferrer">${msg('Official documentation')} ↗</a><button class="ghost-button" data-sim="add" data-engine="${h(e.id)}">${msg('Configure runtime')}</button></div>
    </article>`).join('')}</div>
    <div class="sim-capability-note"><b>${msg('Built-in capture and physics checks')}</b><span>${msg('MuJoCo indoor driving and Isaac H1 capture are verified separately. General scenes, replay and training are not integrated yet.')}</span></div>
  </section>
  <section class="card sim-capture-section"><div class="card-head"><div><span class="eyebrow">SCENE → CONTROL → CAPTURE → DATASET</span><h2>Indoor driving capture</h2><p>MuJoCo · Warehouse v1 · Differential drive and waypoint controller</p></div><button class="primary-button" data-sim="capture">${msg('New capture')}</button></div>
    <div class="sim-capture-spec"><span>RGB · 480 × 320 · 15 FPS</span><span>${msg('Depth · millimeters')}</span><span>${msg('State / action · synchronized timestamps')}</span><span>${msg('SHA-256 publication checks')}</span></div>
    <p class="sim-capture-notice">Wheel actuators drive the physics simulation, not a camera animation. Create, submit and publish are separate steps. Datasets are registered only after object readback verification.</p>
    ${(model.runs||[]).filter(r=>r.config?.executor?.task==='indoor-driving-capture').slice(0,8).map(r=>html`<article class="sim-runtime-row"><div class="sim-runtime-main"><h3>${h(r.name)} <span class="tag">${msg(runStatusLabel(r))}</span>${r.publication ? html`<span class="tag green">${msg('Dataset published')}</span>`:''}</h3><p>${h(r.config.captureSnapshot?.durationSeconds)} s · ${h(r.config.captureSnapshot?.speedMps)} m/s · ${h(r.resource)}</p><small>${h(r.id)}</small></div><div class="sim-runtime-actions"><button class="row-link" data-sim="report" data-id="${h(r.id)}">${msg('View run')}</button>${r.status==='completed' && r.execution?.resultValidation?.passed ? html`<button class="ghost-button" data-sim="capture-preview" data-id="${h(r.id)}">${msg('Preview & publish')}</button>`:''}</div></article>`).join('')}
  </section>
  <section class="card sim-capture-section"><div class="card-head"><div><span class="eyebrow">ISAAC SIM · UNITREE H1</span><h2>Humanoid video capture</h2><p>Official H1 locomotion policy · Indoor flat terrain · Fixed observer camera</p></div><button class="primary-button" data-sim="humanoid">${msg('New H1 capture')}</button></div><div class="sim-capture-spec"><span>RGB · 640 × 480 · 25 FPS</span><span>RGB-D · 19 DOF</span><span>200 Hz PHYSICS</span></div><p class="sim-capture-notice">Requires Isaac Sim 5.1.0, an RT-core GPU, H.264 encoding and access to official assets. Only verified outputs can be published. Arbitrary models and training are not supported.</p>${(model.runs||[]).filter(r=>r.config?.executor?.task==='isaac-humanoid-capture').slice(0,8).map(r=>html`<article class="sim-runtime-row"><div class="sim-runtime-main"><h3>${h(r.name)} <span class="tag">${msg(runStatusLabel(r))}</span>${r.publication?html`<span class="tag green">${msg('Dataset published')}</span>`:''}</h3><p>${h(r.config.captureSnapshot?.durationSeconds)} s · ${h(r.resource)}</p><small>${h(r.id)}</small></div><div class="sim-runtime-actions"><button class="row-link" data-sim="report" data-id="${h(r.id)}">${msg('View run')}</button>${r.status==='completed'&&r.execution?.resultValidation?.passed?html`<button class="ghost-button" data-sim="capture-preview" data-id="${h(r.id)}">${msg('Preview & publish')}</button>`:''}</div></article>`).join('')}</section>
  <section class="card"><div class="card-head"><div><h2>Simulation runtimes</h2><p>Bind an exact engine version, compute resource and execution environment. Configuration is frozen before submission.</p></div><button class="primary-button" data-sim="add">${msg('Add runtime')}</button></div>
    ${runtimes.length ? html`<div class="sim-runtime-list">${runtimes.map(r => {
      const resource = resources.find(x=>x.id===r.resourceId);
      return html`<article class="sim-runtime-row"><div class="sim-runtime-main"><h3>${h(r.name)}</h3><p>${h(r.engineId)} · ${h(r.engineVersion)} · ${h(r.backend.toUpperCase())} · ${h(resource?.name || r.resourceId)}</p><code>${h(r.containerImage || r.pythonExecutable)}</code>${renderRuntimeEvidence(r,h)}${renderRuntimePrerequisites(r.prerequisites,h)}</div>
        <div class="sim-runtime-actions">${r.engineId==='mujoco'?html`<button class="primary-button" data-sim="capture" data-runtime="${h(r.id)}">${msg('New capture')}</button>`:''}<button class="ghost-button" data-sim="check" data-id="${h(r.id)}">${msg('Create physics check')}</button><details><summary aria-label="More actions">•••</summary><div class="sim-more-menu"><button data-sim="edit" data-id="${h(r.id)}">${msg('Edit')}</button><button class="danger-inline" data-sim="delete" data-id="${h(r.id)}">${msg('Delete')}</button></div></details></div></article>`;
    }).join('')}</div>` : html`<div class="sim-empty"><span>◎</span><b>No runtimes configured</b><p>Choose an engine and bind an SSH machine or K8s cluster from Resource Center. Dependencies are not installed and tasks are not submitted automatically.</p></div>`}
  </section>
  ${(model.simulators || []).some(e=>e.managed) ? html`<details class="card sim-legacy"><summary>Other registered services (execution protocol not integrated)</summary>${model.simulators.filter(e=>e.managed).map(e=>html`<p>${h(e.name)} · ${h(e.endpoint)} <button class="row-link danger-inline" data-action="simulator-delete" data-simulator-id="${h(e.id)}" data-simulator-name="${h(e.name)}">${msg('Delete')}</button></p>`).join('')}</details>`:''}`;
}

export function renderCapturePreview(p, h) {
  const m=p.manifest;
  const quality=m.engineId==='isaac-sim'?html`<span>H1 · ${h(m.jointNames?.length)} DOF</span>`:html`<span>${msg('Collisions')} · ${h(m.collisionCount)}</span>`;
  return html`<div class="modal-panel"><div class="modal-head"><div><span class="eyebrow">PHYSICS-DRIVEN CAPTURE</span><h2>Capture preview & publication</h2></div><button type="button" class="icon-button" data-capture-close aria-label="Close">×</button></div><video class="sim-capture-video" aria-label="${h(t(m.engineId==='isaac-sim'?'Humanoid video':'Indoor driving video'))}" controls playsinline preload="metadata" src="${h(p.url)}"></video><div class="sim-capture-spec"><span>${h(m.frameCount)} ${msg('frames')}</span><span>${h(m.durationSeconds)} s</span><span>${h(Number(m.distanceMeters).toFixed(2))} m</span>${quality}</div><p class="sim-capture-notice">Video decoding was verified frame by frame. Depth and state share frame IDs and simulation timestamps. Publication re-reads every object and verifies its digest.</p><p role="status" data-publish-status>${p.datasetRef?`${h(t('Dataset published'))} · ${h(p.datasetRef)}`:''}</p><div class="modal-actions"><button type="button" class="ghost-button" data-capture-close>Close</button><button type="button" class="ghost-button" data-capture-dataset ${p.datasetRef?'':'hidden'}>View dataset</button><button type="button" class="primary-button" data-capture-publish ${p.datasetRef?'disabled':''}>${msg(p.datasetRef?'Dataset published':'Publish to Data Center')}</button></div></div>`;
}

export function renderCaptureResult(run,h) {
  if(!captureTask(run.config?.executor?.task) || run.status!=='completed' || !run.execution?.resultValidation?.passed)return '';
  const m=run.execution?.result?.capture?.manifest || {};
  const published=run.publication?.sha256Verified === true && run.publication?.datasetRef;
  return html`<section class="item-detail-section"><h3>Simulation capture</h3><p><span class="tag ${published?'green':'blue'}">${msg(published?'Dataset published':'Capture complete · Awaiting publication')}</span> ${h(m.frameCount)} ${msg('frames')} · ${h(m.durationSeconds)} s</p>${published?html`<code>${h(run.publication.datasetRef)}</code><p class="sim-capture-notice">Publication status comes from the server publication record. The worker report below is a snapshot from capture completion and is not rewritten after publication.</p>`:''}<button class="ghost-button" data-sim="capture-preview" data-id="${h(run.id)}">${msg('Preview & publish')}</button></section>`;
}

export function mountSimulation({api,getModel,escapeHtml:h,refresh,toast,openRunDetail,openDataset}) {
  const dialog = document.createElement('dialog'); dialog.id='simulation-runtime-dialog'; dialog.className='modal'; document.body.append(dialog);
  let editingId=null;
  let editingRevision=null;
  const captureDialog=document.createElement('dialog');captureDialog.className='modal';captureDialog.id='indoor-capture-dialog';document.body.append(captureDialog);
  captureDialog.addEventListener('click',e=>{if(e.target.closest('[data-capture-close]')){captureDialog.querySelector('video')?.pause();captureDialog.close();}});
  captureDialog.addEventListener('cancel',()=>captureDialog.querySelector('video')?.pause());
  function openCapture(runtimeId='',humanoid=false){
    const runtimes=(getModel().simulationRuntimes||[]).filter(r=>humanoid?r.engineId==='isaac-sim'&&r.engineVersion==='5.1.0':r.engineId==='mujoco');
    captureDialog.innerHTML=html`<form><div class="modal-head"><h2>New capture</h2><button type="button" class="icon-button" data-capture-close aria-label="Close">×</button></div><p class="modal-intro">Built-in scene: 12 × 8 m warehouse, three shelves and a differential-drive robot. Linux requires MuJoCo, imageio, imageio-ffmpeg and OSMesa. Dependencies are not installed automatically.</p><div class="form-grid"><label class="field field-wide"><span>Name</span><input name="name" required maxlength="120" value="Indoor driving capture"></label><label class="field field-wide"><span>Simulation runtimes</span><select name="runtimeId" required><option value="">${msg('Select a MuJoCo runtime')}</option>${runtimes.map(r=>option(r.id,`${r.name} · ${r.engineVersion}`,'')).join('')}</select></label><label class="field"><span>Duration (seconds)</span><input name="durationSeconds" type="number" min="5" max="30" value="12" required></label><label class="field"><span>Speed (m/s)</span><input name="speedMps" type="number" min="0.2" max="0.8" step="0.1" value="0.6" required></label></div><p class="sim-runtime-hint">Outputs use a new run-specific prefix in the default object store. Up to 30 seconds of video; 600-second execution deadline. Submission requires separate confirmation.</p><p role="alert" data-capture-error></p><div class="modal-actions"><button class="ghost-button" type="button" data-capture-close>Cancel</button><button class="primary-button" type="submit">Create pending task</button></div></form>`;
    const form=captureDialog.querySelector('form');
    if(humanoid){
      form.querySelector('h2').textContent=t('New H1 capture');
      form.querySelector('.modal-intro').textContent=t('Official H1 locomotion policy · Indoor flat terrain · Fixed observer camera');
      form.elements.name.value='Isaac H1 humanoid capture';
      form.elements.durationSeconds.value='5'; form.elements.durationSeconds.max='10';
      form.elements.speedMps.disabled=true; form.elements.speedMps.closest('label').hidden=true;
      form.elements.runtimeId.options[0].textContent=t('Select an Isaac Sim 5.1.0 runtime');
      form.querySelector('.sim-runtime-hint').textContent=t('H1 capture is 5–10 seconds at 25 FPS, with a 600-second execution deadline. Official USD dependencies are not bundled. Policy sources and hashes are recorded.');
    }
    const readiness=document.createElement('section');readiness.className='sim-readiness';readiness.setAttribute('aria-live','polite');form.querySelector('.form-grid').after(readiness);
    const submit=form.querySelector('[type="submit"]');submit.disabled=true;
    let checkTicket=0, registrationReady=false;
    async function check(){
      const ticket=++checkTicket;registrationReady=false;submit.disabled=true;
      const id=form.elements.runtimeId.value;
      if(!id){readiness.textContent=t('Select a runtime to check capture configuration');return;}
      readiness.textContent=t('Checking capture configuration…');
      try {
        const result=await api(`/api/simulation-runtimes/${encodeURIComponent(id)}/readiness`);
        if(ticket!==checkTicket || !captureDialog.contains(form))return;
        registrationReady=result.registrationReady===true;
        readiness.innerHTML=renderCaptureReadiness(result,h);submit.disabled=!registrationReady;
      } catch(error){if(ticket===checkTicket && captureDialog.contains(form))readiness.textContent=error.message;}
    }
    form.elements.runtimeId.addEventListener('change',check);
    form.elements.runtimeId.value=runtimeId;
    check();
    form.addEventListener('submit',async e=>{
      if(!registrationReady){e.preventDefault();return;}
      e.preventDefault();const button=e.submitter;button.disabled=true;const body=Object.fromEntries(new FormData(e.target));body.durationSeconds=Number(body.durationSeconds);if(!humanoid)body.speedMps=Number(body.speedMps);
      try{const {run}=await api(`/api/simulation/${humanoid?'humanoid':'indoor'}-captures`,{method:'POST',body:JSON.stringify(body)});captureDialog.close();await refresh({quiet:true});await openRunDetail(run.id);}catch(error){captureDialog.querySelector('[data-capture-error]').textContent=error.message;}finally{button.disabled=false;}
    });captureDialog.showModal();
  }
  async function capturePreview(id){
    const p=await api(`/api/simulation/captures/${encodeURIComponent(id)}/preview`);
    let datasetRef=p.datasetRef;
    captureDialog.innerHTML=renderCapturePreview(p,h);
    if(p.manifest.engineId==='isaac-sim')captureDialog.querySelector('video').setAttribute('aria-label',t('Humanoid video'));
    captureDialog.querySelector('[data-capture-dataset]').addEventListener('click',async()=>{
      if(!datasetRef || !openDataset)return;
      captureDialog.querySelector('video')?.pause();captureDialog.close();await openDataset(datasetRef);
    });
    captureDialog.querySelector('[data-capture-publish]').addEventListener('click',async e=>{
      const button=e.currentTarget;button.disabled=true;const status=captureDialog.querySelector('[data-publish-status]');status.textContent=t('Reading back and verifying artifacts…');
      try{const p=await api(`/api/simulation/captures/${encodeURIComponent(id)}/publish`,{method:'POST',body:'{}'});datasetRef=p.run.publication.datasetRef;status.textContent=`${t('Dataset published')} · ${datasetRef}`;button.textContent=t('Dataset published');captureDialog.querySelector('[data-capture-dataset]').hidden=false;await refresh({quiet:true});}catch(error){status.textContent=error.message;button.disabled=false;}
    });captureDialog.showModal();
  }
  const option=(id,name,selected)=>html`<option value="${h(id)}" ${id===selected?'selected':''}>${h(name)}</option>`;
  function open(engineId='mujoco',runtime=null) {
    editingId=runtime?.id || null;
    editingRevision=runtime?.revision ?? null;
    const model=getModel(), engines=model.simulators.filter(e=>e.implementedOperations?.includes('physics_smoke'));
    const resources=model.items.resource.filter(r=>['ssh_machine','kubernetes_cluster'].includes(r.resourceType));
    const selectedEngine=runtime?.engineId || engineId;
    dialog.innerHTML=html`<form id="simulation-runtime-form"><div class="modal-head"><div><span class="eyebrow">SIMULATION RUNTIME</span><h2>${msg(editingId?'Edit runtime':'Add runtime')}</h2></div><button type="button" class="icon-button" data-sim-close aria-label="Close">×</button></div>
      <p class="modal-intro">This saves configuration only. Create a physics check and confirm submission separately. No software is installed and no license is accepted automatically.</p>
      <div class="form-grid">
        <label class="field field-wide"><span>Name</span><input name="name" required maxlength="120" value="${h(runtime?.name || '')}" placeholder="MuJoCo · Development"></label>
        <label class="field"><span>Simulation engines</span><select name="engineId">${engines.map(e=>option(e.id,e.name,selectedEngine)).join('')}</select></label>
        <label class="field"><span>Exact version</span><input name="engineVersion" required value="${h(runtime?.engineVersion || '')}" placeholder="3.x.y / 0.x.y / 5.x.y"></label>
        <label class="field field-wide"><span>Compute resources</span><select name="resourceId" required><option value="">${msg('Select a compute resource')}</option>${resources.map(r=>option(r.id,`${r.name} · ${r.resourceType}`,runtime?.resourceId)).join('')}</select></label>
        <label class="field"><span>Physics backend</span><select name="backend"></select></label>
        <label class="field"><span>GPU count</span><input name="gpuCount" type="number" min="0" max="1" readonly value="0"></label>
        <label class="field field-wide"><span>Absolute Python path</span><input name="pythonExecutable" required value="${h(runtime?.pythonExecutable || '/opt/sim/bin/python')}" placeholder="/opt/sim/bin/python"><small>SSH: interpreter on the remote machine. K8s: interpreter inside the image. Isaac Sim may use python.sh.</small></label>
        <label class="field field-wide" data-sim-image><span>Digest-pinned image</span><input name="containerImage" value="${h(runtime?.containerImage || '')}" placeholder="registry/team/sim@sha256:..."><small>The K8s image must include the exact engine version and dependencies, support a non-root user and writable /tmp. The platform does not build images.</small></label>
        <label class="field"><span>CPU cores</span><input name="cpu" type="number" min="1" max="64" required value="${h(runtime?.cpu || 2)}"></label>
        <label class="field"><span>Memory GiB</span><input name="memoryGiB" type="number" min="1" max="256" required value="${h(runtime?.memoryGiB || 8)}"></label>
        <label class="field field-wide" data-isaac-license><span>Isaac runtime license</span><span><input type="checkbox" name="acceptIsaacLicense" ${runtime?.acceptIsaacLicense?'checked':''}>${msg('I have read and authorize acceptance of the NVIDIA Isaac Sim runtime license. Telemetry remains off.')}</span><a href="https://docs.isaacsim.omniverse.nvidia.com/5.1.0/installation/install_container.html" target="_blank" rel="noopener noreferrer">${msg('View license requirements')}</a></label>
      </div><p class="sim-runtime-hint" data-sim-hint></p><p role="alert" data-sim-error></p>
      <div class="modal-actions"><button type="button" class="ghost-button" data-sim-close>Cancel</button><button class="primary-button" type="submit">Save configuration</button></div></form>`;
    const form=dialog.querySelector('form');
    function update(resetBackend=false) {
      const e=engines.find(x=>x.id===form.elements.engineId.value);
      const current=resetBackend ? e.backends[0] : (form.elements.backend.value || runtime?.backend || e.backends[0]);
      form.elements.backend.innerHTML=e.backends.map(b=>option(b,b.toUpperCase(),current)).join('');
      form.elements.gpuCount.value=(e.requiresGpu || form.elements.backend.value==='cuda')?'1':'0';
      const resource=resources.find(r=>r.id===form.elements.resourceId.value);
      const k8s=resource?.resourceType==='kubernetes_cluster';
      form.querySelector('[data-sim-image]').hidden=false;
      form.elements.containerImage.required=k8s; form.elements.containerImage.disabled=false;
      form.querySelector('[data-sim-image] small').textContent=t('K8s requires registry/image@sha256. SSH optionally uses an existing digest-pinned image or sha256 image ID; leave blank for host Python.');
      form.querySelector('[data-isaac-license]').hidden=e.id!=='isaac-sim';
      form.querySelector('[data-sim-hint]').textContent=e.versionPolicy;
    }
    form.addEventListener('change',e=>update(e.target.name==='engineId'));
    update(); dialog.showModal();
  }
  dialog.addEventListener('click',e=>{if(e.target.closest('[data-sim-close]')) dialog.close();});
  dialog.addEventListener('submit',async e=>{
    e.preventDefault(); const form=e.target, button=e.submitter; button.disabled=true;
    const data=Object.fromEntries(new FormData(form)); ['cpu','memoryGiB','gpuCount'].forEach(k=>data[k]=Number(data[k])); data.containerImage ||= '';
    data.acceptIsaacLicense=form.elements.engineId.value==='isaac-sim'&&form.elements.acceptIsaacLicense.checked;
    if (editingRevision !== null) data.expectedRevision=editingRevision;
    try { await api(`/api/simulation-runtimes${editingId?`/${encodeURIComponent(editingId)}`:''}`,{method:editingId?'PATCH':'POST',body:JSON.stringify(data)}); dialog.close(); await refresh({quiet:true}); toast(t('Runtime saved. Nothing has been submitted.')); }
    catch(error) { form.querySelector('[data-sim-error]').textContent=error.message; }
    finally {button.disabled=false;}
  });
  document.addEventListener('click',async event=>{
    const button=event.target.closest('[data-sim]'); if(!button) return;
    const action=button.dataset.sim, id=button.dataset.id;
    const r=getModel().simulationRuntimes?.find(r=>r.id===id);
    if(action==='add') return open(button.dataset.engine || 'mujoco');
    if(action==='edit' && r) return open(r.engineId,r);
    if(action==='capture') return openCapture(button.dataset.runtime || '');
    if(action==='humanoid') return openCapture('',true);
    button.disabled=true;
    try {
      if(action==='check') { const {run}=await api(`/api/simulation-runtimes/${encodeURIComponent(id)}/checks`,{method:'POST',body:'{}'}); await refresh({quiet:true}); await openRunDetail(run.id); }
      if(action==='report') await openRunDetail(id);
      if(action==='capture-preview') await capturePreview(id);
      if(action==='delete' && confirm(t('Delete this runtime configuration? Remote software, resources and historical runs will remain.'))) { await api(`/api/simulation-runtimes/${encodeURIComponent(id)}`,{method:'DELETE'}); await refresh({quiet:true}); }
    } catch(error) {toast(error.message,'error');} finally {button.disabled=false;}
  });
  return {open};
}
