import * as T from 'three';
import { disposeModel } from './asset-model.js';
import { buildAsset } from './asset-model.js';

export function applySavedPose(object,node) {
  object.position.fromArray(node.position);
  const [w,x,y,z]=node.quaternionWxyz;object.quaternion.set(x,y,z,w).normalize();
  object.scale.fromArray(node.scale);object.updateMatrixWorld(true);
}

export async function buildRoboDojo(entry,options) {
  const {buildUsdAsset}=await import('./usd-model.js');
  const root=new T.Group(),cache=new Map(),owned=[],nodes=[],warnings=[...entry.warnings];
  let loaded=0,failed=0,disposed=false,totalTriangles=0;
  const dispose=()=>{if(disposed)return;disposed=true;for(const model of cache.values())model.dispose?.();for(const obj of owned)disposeModel(obj);root.clear();};
  try {
    // Sequential distinct assets bound memory and broker concurrency. Repeated cubes share resources.
    for(const n of entry.nodes){
      options.signal.throwIfAborted();const object=new T.Group();object.name=n.label;
      const result={...n,object:null};nodes.push(result);
      if(n.kind==='box'){
        const mesh=new T.Mesh(new T.BoxGeometry(1,1,1),new T.MeshStandardMaterial({color:n.id==='Table'?0xaeb9cb:0xd5dce5,roughness:.85}));
        owned.push(mesh);object.add(mesh);loaded++;
      }else if(n.kind==='model'&&n.entry){
        try{
          let budget=0;
          const model=await buildAsset(n.entry,{signal:options.signal,read:async path=>{
            const response=await fetch(`${options.apiBase}/api/assets/${encodeURIComponent(n.assetId)}/preview/file?${new URLSearchParams({path,digest:n.entry.digest})}`,{signal:options.signal});
            if(!response.ok)throw Error(`Model dependency HTTP ${response.status}`);const bytes=await response.arrayBuffer();budget+=bytes.byteLength;if(budget>128*1024*1024)throw Error('Model budget exceeded');return bytes;
          }});
          owned.push(model.root);object.add(model.root);loaded+=model.loaded;failed+=model.failed;warnings.push(...model.warnings);result.status=model.failed?'partial':'loaded';
        }catch(e){options.signal.throwIfAborted();result.status='load_error';result.error=e.message;failed++;continue;}
      }else if(n.rootPath){
        try{
          let model=cache.get(n.rootPath);
          if(!model){
            if(cache.size>=16)throw Error('Layout preview budget: maximum 16 distinct USD assets');
            model=await buildUsdAsset({rootPath:n.rootPath},{...options,onProgress:p=>options.onProgress?.({...p,label:n.label})});
            cache.set(n.rootPath,model);warnings.push(...model.warnings.map(w=>`${n.label}: ${w}`));failed+=model.failed;
          }
          let triangles=0;model.root.traverse(o=>{if(o.isMesh)triangles+=(o.geometry.index?.count||o.geometry.attributes.position?.count||0)/3*(o.isInstancedMesh?o.count:1);});
          if(totalTriangles+triangles>4_000_000)throw Error('Layout preview budget: maximum 4 million rendered triangles');
          totalTriangles+=triangles;
          object.add(model.root.clone(true));loaded+=model.loaded;
          result.status=model.failed?'partial':'loaded';
        }catch(e){options.signal.throwIfAborted();result.status='load_error';result.error=e.message;warnings.push(`${n.label}: ${e.message}`);failed++;continue;}
      }else{failed++;warnings.push(`${n.label}: ${n.status} — ${n.sourceUri||n.directory}`);continue;}
      applySavedPose(object,n);root.add(object);result.object=object;
      const bounds=new T.Box3().setFromObject(object);result.worldBoundsMeters={min:bounds.min.toArray(),max:bounds.max.toArray()};
    }
    for(const ref of entry.references)warnings.push(`${ref.role}: ${ref.status}; ${ref.sourceUri} (not rendered)`);
    return {root,nodes,focusObjects:nodes.filter(n=>n.object&&!['Ground','Room'].includes(n.id)).map(n=>n.object),joints:[],loaded,failed,warnings,degraded:true,dispose,capabilities:{nodes:true,joints:false,collision:false,composition:true},dependencies:entry.dependencies};
  }catch(e){dispose();throw e;}
}
