import { html, ui as msg } from './i18n.js';

const escapeHtml = value => String(value).replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#039;');
export const tagKey = tag => tag.trim().toLowerCase();

export function datasetTags(item) {
  const values = Array.isArray(item.tags) ? item.tags : [];
  const tags = new Map();
  for (const tag of values) {
    if (typeof tag === 'string' && tag.trim() && !tags.has(tagKey(tag))) tags.set(tagKey(tag), tag.trim());
  }
  return [...tags.values()];
}

export function tagFacets(items) {
  const facets = new Map();
  for (const item of items) for (const tag of datasetTags(item)) {
    const key = tagKey(tag);
    const facet = facets.get(key) || { key, label: tag, count: 0 };
    facet.count++;
    facets.set(key, facet);
  }
  return [...facets.values()].sort((a, b) => b.count - a.count || a.label.localeCompare(b.label));
}

export function filterByTags(items, { tags = [], mode = 'all', untagged = false } = {}) {
  return items.filter(item => {
    const keys = datasetTags(item).map(tagKey);
    if (untagged) return keys.length === 0;
    if (!tags.length) return true;
    return tags[mode === 'any' ? 'some' : 'every'](tag => keys.includes(tagKey(tag)));
  });
}

export function renderTagFilter(items, filter, resultCount) {
  const facets = tagFacets(items).filter(facet => !filter.tags.some(tag => tagKey(tag) === facet.key));
  return html`<div class="dataset-tag-filter">
    <div class="dataset-tag-toolbar">
      <label class="dataset-tag-select"><span>Filter by tags</span><select id="dataset-tag-select" aria-label="Add a tag filter"><option value="">Select a tag…</option>${facets.map(facet => html`<option value="${escapeHtml(facet.label)}">${escapeHtml(facet.label)} (${facet.count})</option>`).join('')}</select></label>
      ${filter.tags.length > 1 ? html`<select id="dataset-tag-mode" aria-label="Tag matching"><option value="all" ${filter.mode === 'all' ? 'selected' : ''}>Match all tags</option><option value="any" ${filter.mode === 'any' ? 'selected' : ''}>Match any tag</option></select>` : ''}
      <button type="button" class="dataset-tag-chip ${filter.untagged ? 'selected' : ''}" data-action="dataset-tags-untagged" aria-pressed="${filter.untagged}">Untagged</button>
      <span class="dataset-tag-count" role="status">${msg('Showing {0} of {1} datasets', resultCount, items.length)}</span>
    </div>
    ${filter.tags.length || filter.untagged ? html`<div class="dataset-tag-selection">${filter.tags.map(tag => html`<button type="button" class="dataset-tag-chip selected" data-action="dataset-tag-remove" data-tag="${escapeHtml(tag)}" aria-label="Remove tag filter ${escapeHtml(tag)}">${escapeHtml(tag)}<span aria-hidden="true">×</span></button>`).join('')}<button type="button" class="row-link" data-action="dataset-tags-clear">Clear tag filters</button></div>` : ''}
  </div>`;
}

export function renderDatasetTags(item) {
  const tags = datasetTags(item);
  if (!tags.length) return '';
  return html`<div class="dataset-row-tags">${tags.slice(0, 3).map(tag => html`<button type="button" class="dataset-tag-chip" data-action="dataset-tag-add" data-tag="${escapeHtml(tag)}" title="Filter by tag ${escapeHtml(tag)}">${escapeHtml(tag)}</button>`).join('')}${tags.length > 3 ? html`<span class="dataset-tag-overflow" title="${escapeHtml(tags.slice(3).join(', '))}">+${tags.length - 3}</span>` : ''}</div>`;
}
