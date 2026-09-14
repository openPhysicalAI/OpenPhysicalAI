import * as T from 'three';
import { GLTFLoader } from 'three/addons/loaders/GLTFLoader.js';
import { OBJLoader } from 'three/addons/loaders/OBJLoader.js';
import { STLLoader } from 'three/addons/loaders/STLLoader.js';
import { ColladaLoader } from 'three/addons/loaders/ColladaLoader.js';

export const numbers=(s, fallback)=>{
  if (!s?.trim()) return [...fallback];
  const v=s.trim().split(/\s+/).map(Number);
  if(v.length!==fallback.length||v.some(x=>!Number.isFinite(x)||Math.abs(x)>1e6)) throw Error('Invalid or unbounded transform');
  return v;
};
export function meshObjSource(source){
  let omitted=0;
  const text=source.split('\n').filter(line=>{if(/^\s*[lp]\s/.test(line)){omitted++;return false;}return true;}).join('\n');
  return {text,omitted};
}
// ColladaLoader normalizes Z_UP to Y_UP at its synthetic root. URDF mesh
// coordinates must remain in the authored link frame (as in urdf-loader).
// Undo only that synthetic rotation; retain authored nodes and unit scaling.
export function restoreColladaFrame(scene,upAxis){
  if(upAxis==='Z_UP')scene.quaternion.identity();
  return scene;
}
const children=(el,tag)=>Array.from(el.children).filter(x=>x.tagName===tag);
const child=(el,tag)=>children(el,tag)[0];
const attrs=el=>Object.fromEntries(Array.from(el?.attributes||[]).map(a=>[a.name,a.value]));
const vec=(s,f=[0,0,0])=>new T.Vector3(...numbers(s,f));
function orient(group,a,urdf=false,angle=1){
  group.position.copy(vec(a[urdf?'xyz':'pos']));
  if(a.quat){const q=numbers(a.quat,[1,0,0,0]);group.quaternion.set(q[1],q[2],q[3],q[0]).normalize();}
  else {const e=numbers(a[urdf?'rpy':'euler'],[0,0,0]).map(v=>v*(urdf?1:angle));group.rotation.set(...e,urdf?'ZYX':'XYZ');}
  if(a.axisangle||a.xyaxes||a.zaxis)throw Error('Unsupported orientation encoding');
}
const neutral=()=>new T.MeshStandardMaterial({color:0xa3b8cb,roughness:.65,metalness:.1,side:T.DoubleSide});

export async function buildAsset(data,{read,signal,onProgress}){
  const doc=new DOMParser().parseFromString(data.xml,'application/xml');
  if(doc.querySelector('parsererror'))throw Error('Invalid model XML');
  const root=new T.Group(),joints=[],warnings=[...data.warnings],jobs=[],cache=new Map();
  let loaded=0,failed=0,triangles=0;
  const manager=new T.LoadingManager();
  // Embedded GLB images are allowed; external URIs in GLB/DAE are never fetched.
  manager.setURLModifier(url=>{if(url.startsWith('blob:')||url.startsWith('data:image/'))return url;throw Error('External model resource blocked');});
  const dep=ref=>data.dependencies.find(d=>d.reference===ref&&d.previewSupported&&d.path);
  async function mesh(ref){
    const d=dep(ref);if(!d)throw Error('Unsupported or blocked dependency: '+ref);
    if(!cache.has(d.path))cache.set(d.path,(async()=>{
      const buffer=await read(d.path);if(signal.aborted)throw Error('Preview closed');
      const ext=d.path.split('.').pop().toLowerCase();let object;
      if(ext==='glb')object=(await new GLTFLoader(manager).parseAsync(buffer,'')).scene;
      else if(ext==='obj'){
        // OBJLoader treats mixed face/line objects as lines. A simulation mesh
        // contains faces; omit auxiliary authoring lines/points explicitly.
        const {text,omitted}=meshObjSource(new TextDecoder().decode(buffer));
        if(omitted)warnings.push(`${ref}: omitted ${omitted} auxiliary OBJ line/point records; displaying mesh faces.`);
        object=new OBJLoader(manager).parse(text);
      }
      else if(ext==='stl')object=new T.Mesh(new STLLoader(manager).parse(buffer),neutral());
      else if(ext==='dae'){
        const text=new TextDecoder().decode(buffer);
        const xml=new DOMParser().parseFromString(text,'application/xml');
        const up=xml.querySelector('COLLADA > asset > up_axis')?.textContent.trim();
        object=restoreColladaFrame(new ColladaLoader(manager).parse(text,'').scene,up);
      }
      else throw Error('Unsupported geometry: '+ext);
      object.traverse(n=>{if(n.isMesh){triangles+=(n.geometry.index?.count||n.geometry.attributes.position?.count||0)/3;if(ext==='obj')n.material=neutral();}});
      if(triangles>2_000_000)throw Error('Preview triangle budget exceeded');
      if(signal.aborted){disposeModel(object);throw Error('Preview closed');}
      return object;
    })());
    return (await cache.get(d.path)).clone(true);
  }
  const addMesh=(parent,ref,scale,material)=>jobs.push(async()=>{
    try{const m=await mesh(ref);m.scale.multiply(vec(scale,[1,1,1]));if(material)m.traverse(n=>{if(n.isMesh)n.material=material;});if(signal.aborted)return;parent.add(m);loaded++;}
    catch(e){if(!signal.aborted){failed++;warnings.push(`${ref}: ${e.message}`);}}
    onProgress?.({loaded,failed,total:jobs.length});
  });
  function primitive(a,urdf){
    const type=urdf?a.type:(a.type||'sphere');let g;
    if(type==='box'){const s=numbers(a.size,[1,1,1]).map(x=>x*(urdf?1:2));g=new T.BoxGeometry(...s);}
    else if(type==='sphere')g=new T.SphereGeometry(urdf?Number(a.radius):numbers(a.size,[1])[0],20,14);
    else if(type==='cylinder'||type==='capsule'){
      const s=urdf?[Number(a.radius),Number(a.length)/2]:numbers(a.size,[1,1]);
      g=type==='capsule'?new T.CapsuleGeometry(s[0],2*s[1],8,16):new T.CylinderGeometry(s[0],s[0],2*s[1],20);g.rotateX(Math.PI/2);
    }else throw Error('Unsupported primitive: '+type);
    return new T.Mesh(g,neutral());
  }
  function joint(name,type,axis,range,apply){
    if(!['revolute','continuous','prismatic','hinge','slide'].includes(type))return;
    const linear=['prismatic','slide'].includes(type);
    const bounds=range|| (linear?[-.1,.1]:[-Math.PI,Math.PI]);
    if(bounds.some(x=>!Number.isFinite(x))||bounds[0]>=bounds[1]||axis.lengthSq()<1e-12){warnings.push('Invalid joint: '+name);return;}
    const value=Math.max(bounds[0],Math.min(bounds[1],0));apply(value);
    joints.push({name,type,min:bounds[0],max:bounds[1],value,unit:linear?'m':'rad',apply});
  }
  if(data.format==='urdf'){
    const links=new Map(), attached=new Set();
    for(const el of children(doc.documentElement,'link')){
      const name=el.getAttribute('name');if(links.has(name))throw Error('Duplicate URDF link');
      const group=new T.Group();group.name=name;group.userData.previewNode=true;links.set(name,group);
      for(const visual of [...children(el,'visual'),...children(el,'collision')]){
        const frame=new T.Group();orient(frame,attrs(child(visual,'origin')),true);frame.userData.collision=visual.tagName==='collision';frame.visible=!frame.userData.collision;group.add(frame);
        const geometry=child(visual,'geometry')?.firstElementChild;if(!geometry)continue;
        const a=attrs(geometry);
        if(geometry.tagName==='mesh')addMesh(frame,a.filename,a.scale,null);
        else try{const m=primitive({...a,type:geometry.tagName},true);frame.add(m);}catch(e){warnings.push(e.message);}
      }
    }
    const edges=new Map();
    for(const el of children(doc.documentElement,'joint')){
      const parent=child(el,'parent')?.getAttribute('link'),kid=child(el,'child')?.getAttribute('link');
      if(!links.has(parent)||!links.has(kid)||parent===kid||attached.has(kid))throw Error('Invalid URDF link tree');
      let p=parent;while(edges.has(p)){p=edges.get(p);if(p===kid)throw Error('URDF link cycle');}
      edges.set(kid,parent);attached.add(kid);
      const frame=new T.Group(),motion=new T.Group();orient(frame,attrs(child(el,'origin')),true);frame.add(motion);motion.add(links.get(kid));links.get(parent).add(frame);
      const a=attrs(el),axis=vec(child(el,'axis')?.getAttribute('xyz'),[1,0,0]).normalize(),limit=attrs(child(el,'limit'));
      const range=limit.lower!==undefined&&limit.upper!==undefined?[Number(limit.lower),Number(limit.upper)]:null;
      joint(a.name,a.type,axis,range,v=>a.type==='prismatic'?motion.position.copy(axis).multiplyScalar(v):motion.quaternion.setFromAxisAngle(axis,v));
    }
    for(const [name,g] of links)if(!attached.has(name))root.add(g);
  }else{
    const compiler=child(doc.documentElement,'compiler'),angle=compiler?.getAttribute('angle')==='radian'?1:Math.PI/180;
    if(compiler?.hasAttribute('eulerseq')&&compiler.getAttribute('eulerseq')!=='xyz')throw Error('Unsupported MJCF Euler sequence');
    const defs=new Map();
    function defaults(el,inherited={}){const current={...inherited,...attrs(child(el,'geom'))};defs.set(el.getAttribute('class')||'',current);for(const d of children(el,'default'))defaults(d,current);}
    for(const d of children(doc.documentElement,'default'))defaults(d);
    const meshes=new Map(Array.from(doc.querySelectorAll('asset > mesh')).map(n=>[n.getAttribute('name'),attrs(n)]));
    const materials=new Map(Array.from(doc.querySelectorAll('asset > material')).map(n=>[n.getAttribute('name'),attrs(n)]));
    const textures=new Map(Array.from(doc.querySelectorAll('asset > texture')).map(n=>[n.getAttribute('name'),attrs(n)]));
    const materialCache=new Map();
    function mat(name,rgba){
      const a=materials.get(name)||{},key=name||rgba||'default';if(materialCache.has(key))return materialCache.get(key);
      const c=numbers(rgba||a.rgba,[.65,.72,.8,1]);const m=new T.MeshStandardMaterial({color:new T.Color(...c.slice(0,3)),opacity:c[3],transparent:c[3]<1,roughness:.65,side:T.DoubleSide});materialCache.set(key,m);
      const tex=textures.get(a.texture),d=dep(tex?.file);
      if(d)jobs.push(async()=>{try{const buf=await read(d.path);if(signal.aborted)return;const bitmap=await createImageBitmap(new Blob([buf]),{imageOrientation:'flipY'});if(signal.aborted){bitmap.close();return;}if(bitmap.width*bitmap.height>16_777_216){bitmap.close();throw Error('Texture exceeds pixel budget');}const t=new T.Texture(bitmap);t.colorSpace=T.SRGBColorSpace;t.needsUpdate=true;m.map=t;m.needsUpdate=true;}catch(e){warnings.push('Texture: '+e.message);}});
      return m;
    }
    function body(el,parent,depth=0,inheritedClass=''){
      if(depth>100)throw Error('MJCF nesting limit');
      const frame=new T.Group();orient(frame,attrs(el),false,angle);frame.name=el.getAttribute('name')||'body';frame.userData.previewNode=true;parent.add(frame);
      const contents=new T.Group();frame.add(contents);const cls=el.getAttribute('childclass')||inheritedClass;
      const js=children(el,'joint');if(js.length>1)warnings.push('Multiple joints on one body are not animated: '+frame.name);
      if(js.length===1){const a=attrs(js[0]),type=a.type||'hinge',axis=vec(a.axis,[0,0,1]).normalize(),pivot=vec(a.pos);
        const range=a.range?numbers(a.range,[0,1]).map(x=>x*(type==='hinge'?angle:1)):null;
        if(a.ref&&Number(a.ref)!==0)warnings.push('Joint reference offset not applied: '+a.name);
        joint(a.name||frame.name,type,axis,range,v=>{if(type==='slide'){contents.position.copy(axis).multiplyScalar(v);}else{contents.quaternion.setFromAxisAngle(axis,v);contents.position.copy(pivot).sub(pivot.clone().applyQuaternion(contents.quaternion));}});
      }
      for(const elg of children(el,'geom')){
        const a={...defs.get(''),...defs.get(elg.getAttribute('class')||cls),...attrs(elg)};
        if(a.fromto){warnings.push('fromto geometry omitted');continue;}
        if(numbers(a.rgba||materials.get(a.material)?.rgba,[1,1,1,1])[3]===0)continue;
        const frame=new T.Group();try{orient(frame,a,false,angle);}catch(e){warnings.push(e.message);continue;}
        frame.userData.collision=a.class==='collision'||(a.group==='0'&&a.contype!=='0');frame.visible=!frame.userData.collision;contents.add(frame);
        if(a.mesh){const meshDef=meshes.get(a.mesh);if(!meshDef){warnings.push('Missing mesh definition: '+a.mesh);continue;}
          if(meshDef.refquat||meshDef.refpos){const q=numbers(meshDef.refquat,[1,0,0,0]);if(q.some((x,i)=>x!==[1,0,0,0][i])||meshDef.refpos){warnings.push('Mesh reference transform omitted: '+a.mesh);continue;}}
          addMesh(frame,meshDef.file,meshDef.scale,mat(a.material,a.rgba));
        }else try{const m=primitive(a,false);m.material=mat(a.material,a.rgba);frame.add(m);}catch(e){warnings.push(e.message);}
      }
      for(const b of children(el,'body'))body(b,contents,depth+1,cls);
    }
    const world=child(doc.documentElement,'worldbody');if(world)body(world,root);
  }
  let next=0;await Promise.all(Array.from({length:Math.min(4,jobs.length)},async()=>{while(next<jobs.length&&!signal.aborted){const job=jobs[next++];await job();}}));
  if(signal.aborted){disposeModel(root);throw Error('Preview closed');}
  return {root,joints,warnings,loaded,failed};
}

export function disposeModel(root){
  const geometries=new Set(),materials=new Set();root?.traverse(n=>{if(n.geometry)geometries.add(n.geometry);for(const m of [n.material].flat().filter(Boolean))materials.add(m);});
  for(const g of geometries)g.dispose();for(const m of materials){for(const t of Object.values(m))if(t?.isTexture){t.source?.data?.close?.();t.dispose();}m.dispose();}
}
