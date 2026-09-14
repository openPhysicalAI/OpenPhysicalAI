// Read-only live acceptance. All source access is via platform preview APIs, never SQL or S3 SDK.
import assert from 'node:assert/strict';
const base = process.env.OPA_API_URL || 'http://127.0.0.1:8080';
const id = process.env.OPA_DATASET_ID;
if (!id) throw new Error('Set OPA_DATASET_ID to the registered dataset version.');
const api = async (path, body, expected=200) => {
  const response=await fetch(base+path,{method:body?'POST':'GET',headers:{'Content-Type':'application/json'},body:body?JSON.stringify(body):undefined,signal:AbortSignal.timeout(60000)});
  assert.equal(response.status,expected,`HTTP status for ${path}`);
  return response.json();
};
const prefix=`/api/datasets/${id}/preview`;
const before=await api('/api/bootstrap');
const root=await api(prefix+'/browse');
assert.equal(root.readOnly,true);
const dataRoot=root.directories.find(d=>d.name==='EgoRaw');
assert.ok(dataRoot,'EgoDemo raw directory');
const tasks=await api(prefix+'/browse?'+new URLSearchParams({path:dataRoot.path,pageSize:'2'}));
if(tasks.nextCursor) {
  const second=await api(prefix+'/browse?'+new URLSearchParams({path:dataRoot.path,cursor:tasks.nextCursor,pageSize:'2'}));
  assert.notDeepEqual(tasks.directories,second.directories);
}
const task=tasks.directories[0]; assert.ok(task);
const clips=await api(prefix+'/browse?'+new URLSearchParams({path:task.path}));
const clip=clips.directories[0]; assert.ok(clip);
const episode=await api(prefix+'/episode?'+new URLSearchParams({path:clip.path}));
assert.ok(episode.media.length>=2);
assert.equal(episode.synchronization,'unverified');
for(const media of episode.media.slice(0,2)) {
  const grant=await api(prefix+'/media',{key:media.key,etag:media.etag});
  assert.equal(grant.readOnly,true); assert.equal(grant.decoded,false);
  assert.equal(grant.expiresIn,300); assert.ok(grant.url.startsWith('https://'));
  await api(prefix+'/media',{key:media.key,etag:'stale-test-etag'},409);
}
const meta=episode.metadata.find(m=>m.name==='metadata.json'); assert.ok(meta);
const readme=root.files.find(f=>f.name==='README_zh.md'); assert.ok(readme);
const doc=await api(prefix+'/document',{key:readme.key,etag:readme.etag});
assert.ok(doc.text.length>0); assert.equal(doc.renderAs,'plain_text');
const value=await api(prefix+'/metadata',{key:meta.key,etag:meta.etag});
assert.ok(value.value.task_info);
await api(prefix+'/media',{key:'../outside.mp4'},400);
await api(prefix+'/browse?path=..%2Foutside',undefined,400);
const after=await api('/api/bootstrap');
assert.equal(after.items.data.length,before.items.data.length);
assert.equal(after.runs.length,before.runs.length);
console.log(JSON.stringify({datasetId:id,task:task.name,clip:clip.name,media:episode.media.length,jsonFiles:episode.metadata.length,
  directoryIdMatchesMetadata:clip.name===value.value.task_info.episode_uuid,paginationVerified:Boolean(tasks.nextCursor),readOnly:true,passed:true}));
