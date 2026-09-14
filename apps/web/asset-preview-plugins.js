import { buildAsset } from './asset-model.js';

// Trusted installed adapters only. Neither metadata nor an assistant can inject JS.
const plugins=new Map([
  ['builtin.scene-composition',async(entry,options)=>(await import('./robodojo-model.js')).buildRoboDojo(entry,options)],
  ['builtin.robot-model',async(entry,options)=>{
    const model=await buildAsset(entry,options);
    const nodes=[];model.root.traverse(object=>{if(object.userData.previewNode)nodes.push({id:object.uuid,label:object.name,status:'loaded',object});});
    return {...model,nodes,capabilities:{nodes:true,joints:model.joints.length>0,collision:true}};
  }],
  ['builtin.usd-asset',async(entry,options)=>{
    const model=await (await import('./usd-model.js')).buildUsdAsset(entry,options);
    return {...model,nodes:[{id:'root',label:entry.asset.name,sourceUri:entry.asset.sourceUri,status:'loaded',object:model.root}],capabilities:{nodes:true,joints:false,collision:false},
      sourceText:JSON.stringify({sourceUri:entry.asset.sourceUri,decoder:'@huggingface/usd-web-viewer 0.2.1',stats:model.info.stats,warnings:model.info.warnings},null,2),
      dependencies:[...model.info.dependencies.map(d=>({reference:d.url||d.path||d.kind,path:d.url||d.path,status:'read',previewSupported:true})),...model.info.warnings.filter(w=>['layer-missing','layer-unreadable','texture-failed'].includes(w.code)).map(w=>({reference:w.path||w.message,path:w.path,status:w.message,previewSupported:false}))]};
  }],
  ['builtin.robodojo-layout',async(entry,options)=>(await import('./robodojo-model.js')).buildRoboDojo(entry,options)]
]);
export async function buildPreview(entry,options){
  const loader=plugins.get(entry.pluginId);if(!loader)throw Error(`No installed viewer adapter: ${entry.pluginId}`);
  return loader(entry,options);
}
