// The Card API is the editing contract; legacy engine DTOs are display projections only.
export function resourcesFromArtifacts(artifacts = {}) {
  return Object.entries(artifacts).map(([key,config])=>({key,role:key,config}));
}
export function fromCard(item) {
  if(!item?.card) return item;
  const {card,...rest}=item;
  return {...rest,description:card.readme,catalog:card.attributes,resources:card.resources,
    artifacts:Object.fromEntries((card.resources || []).map(({key,role,config,...ref})=>[key,config === undefined ? ref : config]))};
}
export function cardPatch(payload, revision) {
  const {description,catalog,artifacts,resources,...rest}=payload;
  const card={schemaVersion:1};
  if(description !== undefined) card.readme=description;
  if(catalog !== undefined){const {schemaVersion,evidence,...attributes}=catalog;card.attributes=attributes;}
  if(resources !== undefined) card.resources=resources;
  else if(artifacts !== undefined) card.resources=resourcesFromArtifacts(artifacts);
  return {...rest,expectedRevision:revision,card};
}
export function cardEditors(html) {
  return html`<details class="field-wide catalog-editor"><summary>Dataset card · Attributes</summary><p class="form-help">Store only supported classifications and sizes; omit unknowns. Filters query these attributes directly.</p><label class="field"><span>attributes</span><textarea name="catalog" rows="8" spellcheck="false" placeholder='{"formats":["mp4"],"modalities":["rgb"]}'></textarea></label></details>
  <details class="field-wide catalog-editor"><summary>Dataset card · Resources</summary><p class="form-help">Reference Readers, Schemas, Manifests and indexes; keep large files and full inventories in object storage.</p><label class="field"><span>resources</span><textarea name="resources" rows="7" spellcheck="false" placeholder='[{"key":"info","role":"source_metadata","path":"meta/info.json"}]'></textarea></label></details>`;
}
export function parseResources(payload) {
  if(typeof payload.resources !== 'string') return;
  try{payload.resources=payload.resources.trim()?JSON.parse(payload.resources):[];if(!Array.isArray(payload.resources))throw new Error();}
  catch{throw new Error('resources must be a JSON array');}
}
