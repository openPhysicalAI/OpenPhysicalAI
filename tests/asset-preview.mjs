import assert from 'node:assert/strict';
import { OBJLoader } from 'three/addons/loaders/OBJLoader.js';
import { meshObjSource, numbers, restoreColladaFrame } from '../apps/web/asset-model.js';
import { Group, Vector3 } from 'three';

// Real Oven035 has faces and loose lines in one OBJ object. OBJLoader otherwise
// creates LineSegments for the whole object instead of the intended surface.
const fixture='o body\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\nl 1 2\np 3\n';
const {text,omitted}=meshObjSource(fixture);
assert.equal(omitted,2);
const parsed=new OBJLoader().parse(text);
assert.equal(parsed.children.length,1);
assert.equal(parsed.children[0].isMesh,true);
assert.equal(parsed.children[0].geometry.attributes.position.count,3);
assert.deepEqual(numbers('1 2 3',[0,0,0]),[1,2,3]);
for(const v of ['1 2','1 NaN 3','1 Infinity 3','1 1000001 3'])assert.throws(()=>numbers(v,[0,0,0]));
assert.deepEqual(numbers(null,[1,0,0]),[1,0,0]);
console.log('Asset preview: OBJ mixed-primitive regression and bounded transforms passed');
const dae=new Group();dae.rotation.x=-Math.PI/2;dae.scale.setScalar(.001);
const child=new Group();child.position.set(2,3,4);dae.add(child);
restoreColladaFrame(dae,'Z_UP');
assert.ok(child.getWorldPosition(new Vector3()).distanceTo(new Vector3(.002,.003,.004))<1e-12);
assert.equal(dae.scale.x,.001);
const yup=new Group();yup.rotation.y=.4;restoreColladaFrame(yup,'Y_UP');assert.equal(yup.rotation.y,.4);
console.log('Asset preview: DAE root rotation restored; authored nodes and units preserved');

// Test the actual worker wrapper with a stub library, without executing WASM.
const { readFile }=await import('node:fs/promises');
const { runInNewContext }=await import('node:vm');
const source=(await readFile(new URL('../apps/web/usd-worker.js',import.meta.url),'utf8')).replace("import '/vendor/usd/esm/worker.js';",'');
const requests=[];const worker={onmessage:()=>{},fetch:async(url,options)=>{requests.push({url,options});return {ok:true};}};
runInNewContext(source,{self:worker,URL,TypeError,Error});
const base=`http://127.0.0.1:8080/api/assets/a/preview/usd-files/${'a'.repeat(64)}/`;
worker.onmessage({data:{url:base+'root.usd'}});
await worker.fetch(base+'layers/a.usd');
assert.equal(requests.length,1);assert.equal(requests[0].options.redirect,'error');assert.equal(requests[0].options.credentials,'omit');
for(const path of ['https://example.com/a.usd',base+'../outside.usd',base+'%2e%2e/outside.usd',base+'a.usd?token=x',base+'a.usd#x'])
  await assert.rejects(worker.fetch(path),/Blocked dependency/);
assert.equal(requests.length,1);
assert.throws(()=>worker.onmessage({data:{url:base+'next.usd'}}),/One USD load/);
console.log('USD worker: external URLs, traversal, query strings and redirects blocked');

const {applySavedPose}=await import('../apps/web/robodojo-model.js');
const {Mesh,BoxGeometry,MeshBasicMaterial,Box3}=await import('three');
const table=new Mesh(new BoxGeometry(1,1,1),new MeshBasicMaterial());
applySavedPose(table,{position:[0,-.05,.74],quaternionWxyz:[1,0,0,0],scale:[1.4,1.1,.05]});
const cube=new Mesh(new BoxGeometry(.035,.035,.035),new MeshBasicMaterial());
applySavedPose(cube,{position:[.02876157,-.10248577,.7825],quaternionWxyz:[.9630134948755331,0,0,.2694531660374612],scale:[1,1,1]});
assert.ok(Math.abs(new Box3().setFromObject(cube).min.z-new Box3().setFromObject(table).max.z)<1e-8);
const stand=new Group(),tip=new Group();tip.position.set(0,-.5,0);stand.add(tip);
applySavedPose(stand,{position:[0,-.47,.765],quaternionWxyz:[.707,-.707,0,0],scale:[1,1,1]});
assert.ok(tip.getWorldPosition(new Vector3()).distanceTo(new Vector3(0,-.47,1.265))<1e-10);
const hostSource=await readFile(new URL('../apps/web/asset-viewer.js',import.meta.url),'utf8');
assert.ok(!hostSource.includes('format==='));
assert.match(hostSource,/class AssetViewer/);
console.log('Unified viewer: world poses, WXYZ quaternions, table contact and capability-independent host passed');
