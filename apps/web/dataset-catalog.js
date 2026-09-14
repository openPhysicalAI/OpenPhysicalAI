import { html, ui as msg, t } from './i18n.js';
const esc = value => String(value ?? '').replaceAll('&','&amp;').replaceAll('<','&lt;').replaceAll('>','&gt;').replaceAll('"','&quot;').replaceAll("'",'&#39;');
const facets = [['organizations','Dataset organization'],['formats','File formats'],['modalities','Modalities'],['embodiments','Embodiment'],['tasks','Task type'],['scenes','Scene type']];

export function catalogEditors() {
  return html`<details class="field-wide catalog-editor"><summary>Search catalog (JSON)</summary><p class="form-help">Classification and size only. Up to 16 KiB, 32 entries per list. Omit unknown values; this is not a quality certificate.</p><label class="field"><span>catalog</span><textarea name="catalog" rows="9" spellcheck="false" placeholder='{"schemaVersion":1,"organizations":["lerobot"],"formats":["parquet","mp4"],"modalities":["rgb","state","action"],"sampleUnit":"episode"}'></textarea></label></details>
  <details class="field-wide catalog-editor"><summary>Artifact and index references (JSON)</summary><p class="form-help">References to readers, schemas, manifests and indexes, not individual files or frames. References used in runs or published versions are immutable.</p><label class="field"><span>artifacts</span><textarea name="artifacts" rows="6" spellcheck="false" placeholder='{"schema":{"uri":"s3://bucket/dataset/schema.json"}}'></textarea></label></details>`;
}

export function parseCatalogFields(payload) {
  for (const key of ['catalog','artifacts']) {
    if (typeof payload[key] !== 'string') continue;
    try {
      payload[key] = payload[key].trim() ? JSON.parse(payload[key]) : (key === 'catalog' ? {schemaVersion:1} : {});
      if (!payload[key] || Array.isArray(payload[key]) || typeof payload[key] !== 'object') throw new Error();
    } catch { throw new Error(t('Field {0} must be a valid JSON object',key)); }
  }
  return payload;
}

export function renderCatalogSummary(catalog = {}) {
  const cells = facets.filter(([key])=>catalog[key]?.length).map(([key,label])=>html`<div><dt>${msg(label)}</dt><dd>${catalog[key].map(v=>`<span class="tag">${esc(v)}</span>`).join(' ')}</dd></div>`);
  if(catalog.sampleUnit) cells.push(html`<div><dt>Sample unit</dt><dd>${esc(catalog.sampleUnit)}</dd></div>`);
  for(const [key,label] of [['episodeCount','Episode count'],['frameCount','Frames'],['durationSeconds','Duration (seconds)'],['sizeBytes','Size (bytes)']]) {
    if(catalog.statistics?.[key] !== undefined) cells.push(html`<div><dt>${msg(label)}</dt><dd>${esc(catalog.statistics[key])}</dd></div>`);
  }
  return html`<section class="item-detail-section"><h3>Search catalog</h3><p class="form-help">Declared metadata for discovery and filtering. Execution requires independent verification.</p>${cells.length ? `<dl class="catalog-summary">${cells.join('')}</dl>` : html`<p>No catalog metadata yet</p>`}</section>`;
}

export function renderCatalogFilter(filter = {}) {
  const fields = [['organization','Dataset organization','lerobot'],['format','File formats','parquet'],['modality','Modalities','rgb'],['embodiment','Embodiment','unitree-h1'],['task','Task type','manipulation'],['scene','Scene type','indoor']];
  return html`<details class="catalog-filters" ${Object.keys(filter).length ? 'open' : ''}><summary>Catalog filters</summary><form id="dataset-catalog-filter" class="catalog-filter-grid">
    ${fields.map(([key,label,placeholder])=>html`<label class="field"><span>${msg(label)}</span><input name="${key}" value="${esc(filter[key])}" placeholder="${placeholder}" maxlength="80"></label>`).join('')}
    <label class="field"><span>Minimum episodes</span><input name="minEpisodes" type="number" min="0" step="1" max="9007199254740991" value="${esc(filter.minEpisodes)}" placeholder="100"></label>
    <label class="field"><span>Lifecycle</span><select name="lifecycle"><option value="">All</option>${[['draft','Draft'],['registered','Registered'],['published','Published'],['archived','Archived']].map(([value,label])=>html`<option value="${value}" ${filter.lifecycle===value?'selected':''}>${msg(label)}</option>`).join('')}</select></label>
    <div class="catalog-filter-actions"><button class="primary-button" type="submit">Apply filters</button><button class="ghost-button" type="button" data-action="catalog-clear">Clear catalog filters</button><small>Unknown values do not match filters.</small></div>
  </form></details>`;
}

// All matching and pagination happen in SQL; stale responses cannot replace a newer search.
export function createDatasetDirectory(api, onChange) {
  let key = '', filterKey = '', serial = 0, data = null, error = '', loading = false, offset = 0;
  return {
    invalidate() { key=''; serial++; },
    page(next) { offset=next; key=''; },
    read(filters, search, tags) {
      const params = new URLSearchParams({...filters});
      if(search.trim()) params.set('q',search.trim());
      if(tags.tags.length) { params.set('tags',tags.tags.join(',')); params.set('tagMatch',tags.mode); }
      if(tags.untagged) params.set('untagged','true');
      if(filterKey !== params.toString()) { offset=0; filterKey=params.toString(); }
      params.set('offset',offset); params.set('limit',20);
      if(key !== params.toString()) {
        key=params.toString(); data=null; error=''; loading=true;
        const request=++serial;
        api(`/api/datasets?${key}`).then(result=>{if(request!==serial)return;data=result;loading=false;onChange();})
          .catch(reason=>{if(request!==serial)return;error=reason.message;loading=false;onChange();});
      }
      return {items:data?.items||[],total:data?.pagination?.total||0,offset,hasMore:!!data?.pagination?.hasMore,error,loading};
    }
  };
}

export function renderCatalogPagination(result) {
  return html`<div class="catalog-pagination" aria-live="polite"><span>${result.loading?msg('Searching…'):result.error?esc(result.error):msg('{0} matching datasets · Page {1}',result.total,Math.floor(result.offset/20)+1)}</span><div><button class="ghost-button" data-action="catalog-page" data-offset="${Math.max(0,result.offset-20)}" ${result.offset===0||result.loading?'disabled':''}>Previous</button><button class="ghost-button" data-action="catalog-page" data-offset="${result.offset+20}" ${!result.hasMore||result.loading?'disabled':''}>Next</button></div></div>`;
}

export function renderCatalogProposal(proposal) {
  const {schemaVersion,evidence,...attributes}=proposal.catalog || {};
  return html`<div class="catalog-proposal"><details open><summary>Proposed attributes</summary><pre>${esc(JSON.stringify(attributes,null,2))}</pre></details>
    <details><summary>Field evidence and unknowns</summary>
      ${(proposal.evidence || []).map(e=>html`<article><b>${esc(e.field)}</b><small>${esc(e.source)}</small><p>${esc(e.quote)}</p></article>`).join('')}
      <p>These fields remain unknown; no inference is made:</p><ul>${(proposal.omitted || []).map(e=>html`<li><code>${esc(e.field)}</code> — ${esc(e.reason)}</li>`).join('')}</ul>
      ${(proposal.preservedFields || []).length ? html`<p>Existing fields preserved: ${esc(proposal.preservedFields.join(', '))}</p>` : ''}
    </details></div>`;
}
