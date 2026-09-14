import { disposeModel } from './asset-model.js';
import { AssetViewer } from './asset-viewer.js';
import { buildPreview } from './asset-preview-plugins.js';
import { getLocale } from './i18n.js';
const tr=(zh,en)=>getLocale()==='zh-CN'?zh:en;
const dependencyLabel=value=>String(value??'').replace(/^https?:\/\/[^/]+\/api\/assets\/[^/]+\/preview\/usd-files\/[a-f0-9]{64}\//,'');

export function openAssetPreview({center,id,api,apiBase,escapeHtml:esc}){
  const dialog=document.createElement('dialog');dialog.className='asset-preview-dialog';
  dialog.setAttribute('aria-label',tr('Asset and scene preview','Asset and scene preview'));
  dialog.innerHTML=`<header class="ap-header"><div><span class="eyebrow">ASSET EXPLORER</span><h2>${tr('Asset and scene preview','Asset and scene preview')}</h2></div><button class="icon-button" data-close aria-label="${tr('Close','Close')}">×</button></header>
    <div class="ap-bindings" hidden></div><div class="ap-notice">${tr('Read geometric previews only, which do not represent physical validation or simulation of execution.','Read-only geometry preview, not physics validation or simulation.')}</div>
    <div class="ap-layout"><section class="ap-stage"><div class="ap-canvas"></div><div class="ap-toolbar"><button data-fit>${tr('Fit View','Fit view')}</button><button data-reset>${tr('Reset joints','Reset joints')}</button><label><input type="checkbox" data-collision>${tr('Collision Geometry','Collision geometry')}</label></div><p class="ap-progress" role="status"></p></section>
    <aside class="ap-inspector"><div class="ap-tabs"><button data-tab="nodes">${tr('Structure','Structure')}</button><button data-tab="joints">${tr('Joint','Joints')}</button><button data-tab="dependencies">${tr('Dependency','Dependencies')}</button><button data-tab="source">${tr('Source File','Source')}</button></div><div class="ap-summary"></div><div class="ap-panel"></div><div class="ap-warnings"></div></aside></div>`;
  document.body.append(dialog);dialog.showModal();
  const focusTask=document.createElement('button');focusTask.hidden=true;focusTask.textContent=tr('Mission area','Task area');dialog.querySelector('.ap-toolbar').prepend(focusTask);
  let disposed=false,controller=null,viewer=null,model=null,data=null,activeTab='nodes',epoch=0;
  const status=dialog.querySelector('.ap-progress'),panel=dialog.querySelector('.ap-panel'),warnings=dialog.querySelector('.ap-warnings');
  warnings.style.overflowWrap='anywhere';
  const resources=new Map();
  function cleanupModel(){controller?.abort();viewer?.dispose();viewer=null;model=null;resources.clear();}
  function close(){if(disposed)return;disposed=true;++epoch;cleanupModel();dialog.remove();}
  dialog.addEventListener('close',close,{once:true});dialog.querySelector('[data-close]').onclick=()=>dialog.close();
  function showPanel(){
    if(!data)return;
    dialog.querySelectorAll('[data-tab]').forEach(b=>b.classList.toggle('active',b.dataset.tab===activeTab));
    panel.replaceChildren();
    if(activeTab==='nodes'){
      for(const n of model?.nodes||[]){
        const row=document.createElement('details');row.className='ap-node';
        const summary=document.createElement('summary');summary.textContent=`${n.label} · ${n.status}`;row.append(summary);
        const inspect=document.createElement('pre');inspect.textContent=JSON.stringify({sourceUri:n.sourceUri,position:n.position,quaternionWxyz:n.quaternionWxyz,scale:n.scale,worldBoundsMeters:n.worldBoundsMeters,poseSource:n.poseSource,error:n.error},null,2);row.append(inspect);
        if(n.object){const button=document.createElement('button');button.textContent=tr('Positioning','Focus');button.onclick=()=>viewer.select(n.id);const label=document.createElement('label'),check=document.createElement('input');check.type='checkbox';check.checked=n.object.visible;check.onchange=()=>viewer.setVisible(n.id,check.checked);label.append(check,tr('Show','Visible'));row.append(button,label);}
        panel.append(row);
      }return;
    }
    if(activeTab==='source'){
      const pre=document.createElement('pre');pre.textContent=data.xml;panel.append(pre);
      if(data.format==='usd')for(const name of ['LICENSE','THIRD_PARTY_LICENSES']){
        const a=document.createElement('a');a.href=`/vendor/usd/${name}`;a.textContent=name;a.target='_blank';a.rel='noopener';a.style.display='block';panel.append(a);
      }
      return;
    }
    if(activeTab==='dependencies'){
      for(const d of data.dependencies){const row=document.createElement('div');row.className='ap-dependency';row.innerHTML=`<code>${esc(dependencyLabel(d.reference))}</code><small>${esc(resources.get(d.path)||d.status|| (d.previewSupported?tr('Not requested','Not requested'):tr('Do not support or path blocked','Unsupported or blocked path')))}</small>`;panel.append(row);}return;
    }
    if(!model?.joints.length){panel.textContent=tr('No interactive joints, or models are still loaded.','No interactive joints, or model is still loading.');return;}
    for(const j of model.joints){const label=document.createElement('label');label.className='ap-joint';const title=document.createElement('span');title.textContent=j.name;const output=document.createElement('output');output.textContent=`${j.value.toFixed(3)} ${j.unit}`;const input=document.createElement('input');input.type='range';input.min=j.min;input.max=j.max;input.step='any';input.value=j.value;input.setAttribute('aria-label',j.name);input.oninput=()=>{j.value=Number(input.value);j.apply(j.value);output.textContent=`${j.value.toFixed(3)} ${j.unit}`;};label.append(title,output,input);panel.append(label);}
  }
  function fit(){viewer?.fit();}
  dialog.querySelector('[data-fit]').onclick=fit;
  focusTask.onclick=()=>viewer?.fit(model?.focusObjects);
  dialog.querySelector('[data-reset]').onclick=()=>{viewer?.resetJoints();showPanel();};
  dialog.querySelector('[data-collision]').onchange=e=>viewer?.setCollision(e.target.checked);
  dialog.querySelectorAll('[data-tab]').forEach(b=>b.onclick=()=>{activeTab=b.dataset.tab;showPanel();});
  async function load(id,suppliedEntry=null){
    const token=++epoch;cleanupModel();controller=new AbortController();const signal=controller.signal;
    data=null;panel.replaceChildren();warnings.replaceChildren();dialog.querySelector('.ap-summary').textContent='';dialog.querySelector('[data-collision]').checked=false;
    dialog.querySelector('h2').textContent=tr('Loading assets...','Loading asset…');
    status.setAttribute('role','status');status.textContent=tr('Reading asset entry...','Reading asset entry…');let budget=0;const buffers=new Map();
    try{
      const entry=suppliedEntry||await api(`/api/assets/${encodeURIComponent(id)}/preview`,{signal});if(disposed||token!==epoch)return;data=entry;
      dialog.querySelector('h2').textContent=`${data.asset.name} · ${data.asset.version}`;
      dialog.querySelector('[data-reset]').hidden=true;dialog.querySelector('[data-collision]').parentElement.hidden=true;
      dialog.querySelector('.ap-summary').textContent=`${data.format.toUpperCase()} · ${data.summary.joints} ${tr('Joint','joints')} · ${data.summary.dependencies} ${tr('Dependency','dependencies')}`;
      viewer=new AssetViewer(dialog.querySelector('.ap-canvas'));
      const read=async path=>{
        if(!buffers.has(path))buffers.set(path,(async()=>{try{
          const response=await fetch(`${apiBase}/api/assets/${encodeURIComponent(id)}/preview/file?${new URLSearchParams({path,digest:entry.digest})}`,{signal});
          if(!response.ok){let message=`HTTP ${response.status}`;try{message=(await response.json()).error||message;}catch{}throw Error(message);}
          const buf=await response.arrayBuffer();budget+=buf.byteLength;if(budget>128*1024*1024)throw Error('Preview download budget exceeded');if(token===epoch)resources.set(path,tr('Read','Read'));return buf;
        }catch(e){if(token===epoch)resources.set(path,e.message);throw e;}})());return buffers.get(path);
      };
      const built=await buildPreview(entry,{apiBase,read,signal,onProgress:p=>{if(token===epoch)status.textContent=p.stage?`${p.label||data.format} · ${p.stage} · ${Math.round(p.fraction*100)}%`:`${tr('Loading geometry','Loading geometry')} ${p.loaded} · ${tr('Failed','failed')} ${p.failed}`;}});
      if(disposed||token!==epoch){if(built.dispose)built.dispose();else disposeModel(built.root);return;}model=built;
      if(built.dependencies)data.dependencies=built.dependencies;
      if(built.sourceText)data.xml=built.sourceText;
      dialog.querySelector('[data-reset]').hidden=!built.capabilities.joints;
      dialog.querySelector('[data-collision]').parentElement.hidden=!built.capabilities.collision;
      dialog.querySelector('[data-tab="joints"]').hidden=!built.capabilities.joints;
      if(activeTab==='joints'&&!built.capabilities.joints)activeTab='nodes';
      focusTask.hidden=!built.capabilities.composition;
      if(built.capabilities.composition)dialog.querySelector('.ap-notice').textContent=tr('The preview does not represent integrity or physical verification.','Composed using saved world poses. See dependency and material limitations. Preview does not certify completeness or physics.');
      dialog.querySelector('.ap-summary').textContent=`${data.format.toUpperCase()} · ${built.loaded} ${tr('Grid instance','mesh instances')} · ${data.dependencies.length} ${tr('Dependency','dependencies')}`;
      viewer.setModel(model);showPanel();
      warnings.innerHTML=`<details ${model.failed||model.degraded?'open':''}><summary>${tr('Preview scope and limits','Preview scope and limitations')} (${model.warnings.length})</summary><ul>${model.warnings.map(w=>`<li>${esc(w)}</li>`).join('')}</ul></details>`;
      status.textContent=`${model.failed||model.degraded?tr('Decline Preview. ','Degraded preview · '):''}${tr('Examples of grids loaded','Mesh instances loaded')}: ${model.loaded} · ${tr('Failed','Failed')}: ${model.failed} · ${tr('Drag rotation, roller scaling','Drag to orbit, scroll to zoom')}`;
    }catch(error){if(!disposed&&token===epoch){status.textContent=error.message;status.setAttribute('role','alert');showPanel();}}
  }
  if(center==='scenario'){
    controller=new AbortController();api(`/api/scenes/${encodeURIComponent(id)}/preview`,{signal:controller.signal}).then(result=>{
      if(result.entry){if(!disposed)load(id,result.entry);return;}
      if(disposed)return;const bar=dialog.querySelector('.ap-bindings');bar.hidden=false;
      bar.innerHTML=`<b>${esc(result.name)}</b><label>${tr('Encumbered assets','Bound asset')} <select aria-label="${tr('Selection of scene assets','Select scene asset')}">${result.bindings.filter(b=>b.asset).map(b=>`<option value="${esc(b.assetId)}">${esc(b.asset.name)} · ${esc(b.role)}</option>`).join('')}</select></label>`;
      dialog.querySelector('.ap-notice').textContent=tr('The scene is not yet available; the following is an item-by-item preview of the sequestered assets, not a post-assembly scenario.','No instance transforms are stored. This is a per-asset inspection, not an assembled scene. Unbound objects are not added automatically.');
      const select=bar.querySelector('select');select.onchange=()=>load(select.value);if(select.value)load(select.value);else status.textContent=tr('No previewable asset binding','No available asset bindings');
    }).catch(e=>{if(!disposed)status.textContent=e.message;});
  }else load(id);
  return {dispose:()=>dialog.close()};
}
