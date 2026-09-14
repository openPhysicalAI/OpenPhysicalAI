import { loadUsd } from '/vendor/usd/esm/load.js';

export async function buildUsdAsset(entry,{apiBase,signal,onProgress}){
  const result=await loadUsd(new URL(entry.rootPath,apiBase).href,{
    signal:AbortSignal.any([signal,AbortSignal.timeout(120000)]),onProgress,workerUrl:'/usd-worker.js',wasmUrl:'/vendor/usd/wasm/usd_wasm_bg.wasm',
    maxLayers:256,maxLayerBytes:256*1024*1024,maxTextureBytes:64*1024*1024,
    maxTriangles:4_000_000,maxInstances:20000,maxConcurrentFetches:4,maxTextureSize:1024,textures:'preview'
  });
  try { await result.complete; } catch(e) {result.dispose();throw e;}
  // The component normalizes USD to Y-up/meters; our asset viewer is Z-up.
  const { Group }=await import('three');const root=new Group();root.rotation.x=Math.PI/2;root.add(result.root);
  let loaded=0;result.root.traverse(n=>{if(n.isMesh)loaded+=n.isInstancedMesh?n.count:1;});
  if(!loaded){result.dispose();throw new Error('USD contains no previewable mesh geometry. Check references, variants and supported geometry types.');}
  return {root,joints:[],loaded,failed:result.info.warnings.filter(w=>['layer-missing','layer-unreadable','texture-failed'].includes(w.code)).length,
    warnings:['USD geometry preview; no physics simulation. Unsupported materials may use fallback shading.',...result.info.warnings.map(w=>`${w.code}: ${w.message}`)],
    degraded:result.info.warnings.length>0,info:result.info,dispose:result.dispose};
}
