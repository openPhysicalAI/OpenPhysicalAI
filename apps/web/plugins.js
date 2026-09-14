import { html, ui, setText } from './i18n.js';

// Render only trusted platform capabilities. A manifest never supplies HTML or executable code.
export function renderPlugins(plugins, esc) {
  return html`<section class="card plugin-manager"><div class="card-head"><div><span class="eyebrow">Extensions</span><h2>Plugin management</h2><p>Extend file previews and dataset readers by capability. Disabling a plugin does not affect raw file management.</p></div><span class="tag">Trusted built-ins</span></div>
    <div class="plugin-grid">${plugins.map(plugin => html`<article class="plugin-card ${plugin.enabled ? '' : 'is-disabled'}">
      <div class="plugin-card-heading"><div class="plugin-monogram" aria-hidden="true">${esc(plugin.scope === 'dataset' ? 'DS' : 'FILE')}</div><div><h3>${esc(plugin.name)}</h3><small>${esc(plugin.id)} · v${esc(plugin.version)}</small></div><span class="tag ${plugin.enabled ? 'green' : ''}">${ui(plugin.enabled ? 'Enabled' : 'Disabled')}</span></div>
      <p>${esc(plugin.description)}</p><div class="plugin-card-footer"><span>${ui(plugin.scope === 'dataset' ? 'Dataset reader' : plugin.scope === 'asset' ? 'Asset and scene preview' : 'File preview')}</span><button class="ghost-button" type="button" data-plugin-toggle="${esc(plugin.id)}" data-enabled="${!plugin.enabled}" aria-pressed="${Boolean(plugin.enabled)}">${ui(plugin.enabled ? 'Disable plugin' : 'Enable plugin')}</button></div>
      <details><summary>Capabilities & version</summary><dl><dt>Runtime</dt><dd>${esc(plugin.runtime)}</dd><dt>Availability</dt><dd>${esc(plugin.availability)}</dd><dt>Digest</dt><dd><code>${esc(plugin.digest)}</code></dd></dl><pre>${esc(JSON.stringify(plugin.capabilities, null, 2))}</pre></details>
    </article>`).join('')}</div><p class="preview-hint">Only trusted code shipped with the platform is loaded. Third-party script uploads and execution are not supported. Installation does not verify every format, dependency or runtime.</p><p data-plugin-status role="status"></p></section>`;
}

export function mountPlugins(root, {api, escapeHtml: esc}) {
  const controller = new AbortController();
  let dead = false, generation = 0;
  root.innerHTML = html`<section class="card"><h2>Plugin management</h2><p role="status">Loading plugins…</p></section>`;
  async function refresh() {
    const token = ++generation;
    try {
      const result = await api('/api/plugins', {signal:controller.signal});
      if (!dead && token === generation) root.innerHTML = renderPlugins(result.plugins || [], esc);
    } catch (error) {
      if (!dead && token === generation) root.innerHTML = html`<section class="card"><h2>Plugin management</h2><p role="alert">${esc(error.message)}</p><button type="button" data-plugin-retry>Retry</button></section>`;
    }
  }
  root.addEventListener('click', async event => {
    if (event.target.closest('[data-plugin-retry]')) return refresh();
    const button = event.target.closest('[data-plugin-toggle]');
    if (!button || button.disabled) return;
    button.disabled = true;
    try {
      await api(`/api/plugins/${encodeURIComponent(button.dataset.pluginToggle)}`, {method:'PATCH', signal:controller.signal, body:JSON.stringify({enabled:button.dataset.enabled === 'true'})});
      if (dead) return;
      await refresh();
      if (!dead) setText(root.querySelector('[data-plugin-status]'), 'Plugin settings saved for new requests. Already-issued media links remain valid until they expire.');
    } catch (error) {
      if (!dead) { root.querySelector('[data-plugin-status]').textContent = error.message; button.disabled = false; }
    }
  }, {signal:controller.signal});
  refresh();
  return {dispose() {dead = true; controller.abort();}};
}
