import {html, ui, t, setText} from './i18n.js';
import {mountDatasetSeries} from './dataset-series.js';
import {mountReaderPlayback} from './reader-playback.js';

export function renderReaderDescription(result, esc) {
  const summary = result.summary || {};
  return html`<div class="reader-overview"><div><span class="eyebrow">Dataset Reader</span><h3>LeRobot dataset explorer</h3><p>${esc(result.formatVersion || '')} · ${esc(result.plugin?.id || 'builtin.lerobot')} · v${esc(result.plugin?.version || '')}</p></div><span class="tag ${result.status === 'ready' ? 'green' : 'orange'}">${ui(result.status === 'ready' ? 'Reader available' : 'Limited reader support')}</span></div>
    <div class="reader-facts"><div><span>Episodes</span><b>${esc(summary.episodeCount ?? '—')}</b></div><div><span>FPS</span><b>${esc(summary.fps ?? '—')}</b></div><div><span>Features</span><b>${Object.keys(result.features || {}).length}</b></div></div>
    ${(result.warnings || []).map(warning => html`<p class="preview-warning">${esc(warning)}</p>`).join('')}
    <p class="preview-hint">Episodes and streams come from dataset metadata, not directory-based synchronization assumptions. Only bounded samples are read; source data is not copied into the database.</p>
    <details class="reader-feature-details"><summary>Features & read limits</summary><pre>${esc(JSON.stringify({features:result.features, limits:result.limits}, null, 2))}</pre></details>`;
}

// Preview streams must remain relative to a dataset; no manifest-supplied URL is opened.
export function validStream(stream) {
  const key = stream?.key;
  return typeof key === 'string' && key.length > 0 && key.length <= 2048 && !key.startsWith('/') && !key.includes('://') && !key.includes('\\') && !/[\u0000-\u001f]/.test(key) && !key.split('/').some(part => part === '.' || part === '..') && /\.mp4$/i.test(key);
}

export function streamBounds(stream, duration = Infinity) {
  const start = stream.startSeconds ?? 0, end = stream.endSeconds;
  if ((duration !== Infinity && (!Number.isFinite(duration) || duration <= 0)) || !Number.isFinite(start) || start < 0 || !Number.isFinite(end) || end <= start || start >= duration || end > duration + .1) return null;
  return end > duration ? {start, end:duration, truncated:true} : {start, end};
}

export function mountDatasetReader(root, {datasetId, api, escapeHtml: esc}) {
  const controller = new AbortController();
  const header = root.closest('dialog')?.querySelector('.modal-head');
  const measureHeader = () => root.style.setProperty('--reader-header-offset', `${Math.ceil(header?.getBoundingClientRect().height || 90) + 6}px`);
  measureHeader();
  const headerObserver = typeof ResizeObserver === 'function' && header ? new ResizeObserver(measureHeader) : null;
  headerObserver?.observe(header);
  const base = `/api/datasets/${encodeURIComponent(datasetId)}`;
  let dead = false, generation = 0, sampleGeneration = 0, cursor = '', history = [], listing, selected, features = {}, videos = [], cleanups = [];
  const request = (path, body) => api(base + path, {signal:controller.signal, ...(body ? {method:'POST', body:JSON.stringify(body)} : {})});
  root.innerHTML = html`<section class="dataset-reader"><div data-reader-description><p role="status">Detecting dataset structure…</p></div><div data-reader-samples hidden><div class="reader-samples-layout"><aside><h4>Episodes</h4><p data-reader-list-status role="status"></p><div data-reader-list class="reader-sample-list"></div><div class="reader-pagination"><button type="button" class="ghost-button" data-reader-prev disabled>Previous</button><button type="button" class="ghost-button" data-reader-next disabled>Next</button></div></aside><main data-reader-detail><p class="reader-empty">Select an episode to explore its video streams</p></main></div></div></section>`;
  const $ = selector => root.querySelector(selector);
  function release() {cleanups.forEach(cleanup => cleanup()); cleanups = []; for (const video of videos) {video.pause(); video.removeAttribute('src'); video.load();} videos = []; }
  async function samples(nextCursor = '', mode = 'reset') {
    const token = ++generation;
    ++sampleGeneration; release(); selected = null;
    if (mode === 'reset') history = [];
    cursor = nextCursor;
    $('[data-reader-detail]').innerHTML = html`<p class="reader-empty">Select an episode to explore its video streams</p>`;
    $('[data-reader-list]').replaceChildren();
    $('[data-reader-prev]').disabled = true; $('[data-reader-next]').disabled = true;
    setText($('[data-reader-list-status]'), 'Reading episode index…');
    try {
      const result = await request('/reader/samples?' + new URLSearchParams({pageSize:'10', cursor}));
      if (dead || token !== generation) return;
      listing = result;
      $('[data-reader-list]').innerHTML = (result.samples || []).map(sample => html`<button type="button" data-reader-sample="${esc(sample.episodeIndex)}"><b>Episode ${esc(sample.episodeIndex)}</b><span>${esc(sample.length ?? '—')} ${ui('frames (declared metadata)')}</span><small>${esc((sample.tasks || []).join(' · '))}</small></button>`).join('');
      setText($('[data-reader-list-status]'), '{0} episodes on this page', (result.samples || []).length);
      $('[data-reader-prev]').disabled = !history.length;
      $('[data-reader-next]').disabled = !result.nextCursor;
      if (result.warnings?.length) $('[data-reader-list-status]').append(' · ' + result.warnings.join(' · '));
    } catch (error) {if (!dead && token === generation) $('[data-reader-list-status]').textContent = error.message;}
  }
  async function sample(index) {
    const token = ++sampleGeneration;
    release(); selected = index;
    root.querySelectorAll('[data-reader-sample]').forEach(button => button.setAttribute('aria-pressed', String(Number(button.dataset.readerSample) === index)));
    $('[data-reader-detail]').innerHTML = html`<p role="status">Reading episode…</p>`;
    try {
      const record = listing?.samples?.find(sample => sample.episodeIndex === index);
      const result = await request('/reader/sample', {episodeIndex:index, ...(record?.cursor ? {cursor:record.cursor} : {})});
      if (dead || token !== sampleGeneration) return;
      const streams = (result.streams || []).filter(validStream);
      $('[data-reader-detail]').innerHTML = html`<div class="reader-sample-heading"><h3>Episode ${esc(result.episodeIndex)}</h3><button type="button" class="ghost-button" data-reader-renew>Refresh links</button></div><p>${esc((result.tasks || []).join(' · '))}</p><section class="reader-playback" data-reader-playback></section><div class="reader-linked-layout"><div class="reader-media-column"><label class="reader-show-streams"><input type="checkbox" data-reader-show-streams/><span>Show all videos</span></label><div class="reader-streams reader-linked-streams">${streams.map((stream, i) => html`<article><h4>${esc(stream.name || stream.key)}</h4><video data-reader-video="${i}" controls playsinline preload="metadata" aria-label="${esc(stream.name || stream.key)}"></video><p data-reader-media-status role="status">Connecting source video...</p><small class="reader-clip-bounds">${ui('Clip interval')} ${esc(Number(stream.startSeconds).toFixed(3))}–${esc(Number(stream.endSeconds).toFixed(3))} s</small><details><summary>Source file path</summary><code>${esc(stream.key)}</code></details></article>`).join('')}</div>${!streams.length ? html`<p class="preview-warning">No supported video streams in this episode. Metadata is still available.</p>` : ''}</div><section class="reader-series" data-reader-series></section></div><details><summary>Episode metadata</summary>${(result.warnings || []).map(w => html`<p class="preview-warning">${esc(w)}</p>`).join('')}<pre>${esc(JSON.stringify(result, null, 2))}</pre></details>`;
      videos = streams.map((_, i) => $(`[data-reader-video="${i}"]`));
      let series;
      const playback = mountReaderPlayback($('[data-reader-playback]'), {sample:result, streams, videos, escapeHtml:esc, onTime:time => series?.setPlaybackTime(time)});
      series = mountDatasetSeries($('[data-reader-series]'), {datasetId, episodeIndex:index, cursor:record?.cursor, features, api, escapeHtml:esc, onTimeline:clock => playback.setTimeline(clock), onSeek:time => playback.seek(time)});
      cleanups.push(() => series.dispose(), () => playback.dispose());
      await Promise.all(streams.map(async (stream, i) => {
        const video = $(`[data-reader-video="${i}"]`), status = video.parentElement.querySelector('[data-reader-media-status]');
        video.muted = true;
        const mediaController = new AbortController();
        cleanups.push(() => mediaController.abort());
        const listen = (event, fn, once = false) => video.addEventListener(event, fn, {once, signal:mediaController.signal});
        let bounds = streamBounds(stream);
        if (!bounds) {setText(status, 'Invalid clip time range. Video has not been loaded.'); return;}
        listen('loadedmetadata', () => {
          if (dead || token !== sampleGeneration) return;
          bounds = streamBounds(stream, video.duration);
          if (!bounds) {video.pause(); video.removeAttribute('src'); setText(status, 'Invalid clip time range. Video has not been loaded.'); return;}
          status.textContent = `${video.videoWidth} × ${video.videoHeight} · ${video.duration.toFixed(2)} s${bounds.truncated ? ' · ' + t('Clip end trimmed to the actual media duration') : ''}`;
        }, true);
        listen('error', () => setText(status, 'Failed to load or decode; retry to refresh links. No position frame is generated.'));
        try {
          const media = await request('/preview/media', {key:stream.key});
          if (dead || token !== sampleGeneration) return;
          video.src = media.url;
          setText(status, 'A read-only media link has been obtained, waiting for the browser to resolve...');
        } catch (error) {if (!dead && token === sampleGeneration) status.textContent = error.message;}
      }));
    } catch (error) {if (!dead && token === sampleGeneration) $('[data-reader-detail]').innerHTML = html`<p role="alert">${esc(error.message)}</p>`;}
  }
  async function detect() {
    try {
      const result = await request('/reader');
      if (dead) return;
      if (result.status === 'not_detected') {root.hidden = true; return;}
      features = result.features || {};
      $('[data-reader-description]').innerHTML = renderReaderDescription(result, esc);
      if (result.status === 'ready') {$('[data-reader-samples]').hidden = false; await samples();}
    } catch (error) {
      if (!dead) $('[data-reader-description]').innerHTML = html`<div class="reader-overview"><div><h3>Dataset reader</h3><p>${esc(error.message)}</p><small>You can still browse raw files below.</small></div><button class="ghost-button" type="button" data-reader-retry>Retry</button></div>`;
    }
  }
  root.addEventListener('click', event => {
    const button = event.target.closest('button'); if (!button || button.disabled) return;
    if (button.hasAttribute('data-reader-retry')) detect();
    if (button.hasAttribute('data-reader-sample')) sample(Number(button.dataset.readerSample));
    if (button.hasAttribute('data-reader-next') && listing?.nextCursor) {history.push(cursor); samples(listing.nextCursor, 'next');}
    if (button.hasAttribute('data-reader-prev') && history.length) samples(history.pop(), 'previous');
    if (button.hasAttribute('data-reader-renew') && selected !== null) sample(selected);
  }, {signal:controller.signal});
  root.addEventListener('change', event => {if (event.target.matches('[data-reader-show-streams]')) $('.reader-linked-streams')?.classList.toggle('reader-streams-expanded', event.target.checked);}, {signal:controller.signal});
  detect();
  return {dispose() {dead = true; controller.abort(); headerObserver?.disconnect(); release();}};
}
