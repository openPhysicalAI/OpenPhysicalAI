import {html, ui, t, setText} from './i18n.js';

const MAX_POINTS = 512, MAX_DIMENSIONS = 64, MAX_VISIBLE = 4;
const PLOT = {width:560, height:188, left:66, right:18, top:18, bottom:38};
const COLORS = ['#3c6bce', '#0e9384', '#9863cc', '#d98932'];
const label = value => typeof value === 'string' ? value.slice(0, 512) : '';
const numericDtype = value => /^(?:float(?:16|32|64)?|u?int(?:8|16|32|64)?|double)$/i.test(value || '');
const supportedKey = key => typeof key === 'string' && key.length <= 256 && !/[\u0000-\u001f\u007f]/.test(key) && /^(?:observation\.state|action)(?:\.|$)/.test(key);

// A numeric image or arbitrary metadata column is not a state/action signal.
export function seriesFeatures(features = {}) {
  return Object.entries(features && typeof features === 'object' ? features : {}).filter(([key, feature]) => {
    const shape = feature?.shape;
    return supportedKey(key) && numericDtype(feature?.dtype) && Array.isArray(shape) && shape.length <= 1 && (!shape.length || Number.isInteger(shape[0]) && shape[0] > 0 && shape[0] <= MAX_DIMENSIONS);
  }).map(([key, feature]) => ({key, dtype:feature.dtype, dimensions:feature.shape[0] || 1}));
}

export function formatSeriesNumber(value) {
  if (!Number.isFinite(value)) return '—';
  if (value === 0) return '0';
  const magnitude = Math.abs(value);
  return magnitude >= 1e5 || magnitude < .001 ? value.toExponential(3) : Number(value.toPrecision(6)).toString();
}

export function normalizeSeries(result, expected = {}) {
  if (!result || !Array.isArray(result.points) || !result.points.length || result.points.length > Math.min(MAX_POINTS, expected.maxPoints ?? MAX_POINTS) || !Array.isArray(result.series) || result.series.length > MAX_DIMENSIONS) throw new Error(t('The curve response exceeds read limits or contains no sample points.'));
  if (expected.episodeIndex !== undefined && result.episodeIndex !== expected.episodeIndex) throw new Error(t('The curve response does not match the current episode. Please retry.'));
  let previous = -Infinity, previousFrame = -1;
  const points = result.points.map(point => {
    if (!point || !Number.isFinite(point.timestamp) || point.timestamp < 0 || point.timestamp > 1e12 || point.timestamp <= previous || !Number.isSafeInteger(point.frameIndex) || point.frameIndex <= previousFrame) throw new Error(t('Valid source timestamps or frame indices are missing. No curve was plotted.'));
    previous = point.timestamp; previousFrame = point.frameIndex;
    return {timestamp:point.timestamp, frameIndex:point.frameIndex};
  });
  const unique = new Set();
  const series = result.series.map(item => {
    if (!item || !supportedKey(item.key) || expected.key !== undefined && item.key !== expected.key || !Number.isInteger(item.dimension) || item.dimension < 0 || item.dimension >= (expected.dimensions ?? MAX_DIMENSIONS) || !Array.isArray(item.values) || item.values.length !== points.length || item.values.some(value => value !== null && typeof value !== 'number')) throw new Error(t('Curve dimensions or sampled values do not match the response.'));
    const id = `${item.key}:${item.dimension}`;
    if (unique.has(id)) throw new Error(t('Curve dimensions or sampled values do not match the response.'));
    unique.add(id);
    return {key:item.key, dimension:item.dimension, label:label(item.label) || `dim ${item.dimension}`, unit:label(item.unit), values:item.values.map(value => Number.isFinite(value) ? value : null)};
  });
  if (!series.length) throw new Error(t('This episode contains no available state or action values.'));
  if (expected.dimensions !== undefined && series.length !== expected.dimensions) throw new Error(t('Curve dimensions or sampled values do not match the response.'));
  const sampling = result.sampling || {};
  if (!Number.isSafeInteger(sampling.matchedRows) || sampling.matchedRows > 200000 || sampling.matchedRows < points.length || sampling.returnedPoints !== points.length || !['full', 'uniform'].includes(sampling.method) || (sampling.method === 'full') !== (sampling.matchedRows === points.length) || typeof sampling.partial !== 'boolean' || !sampling.partial && (points[0].frameIndex !== 0 || points.at(-1).frameIndex !== sampling.matchedRows - 1)) throw new Error(t('Valid sampling evidence is missing. No curve was plotted.'));
  return {episodeIndex:result.episodeIndex, points, series, sampling, source:result.source || {}, timeline:normalizeSeriesTimeline(result.timeline, points, sampling), warnings:(Array.isArray(result.warnings) ? result.warnings : []).filter(value => typeof value === 'string').slice(0, 32)};
}

// A curve can remain useful when video timing is absent. Fail closed for linked playback.
export function normalizeSeriesTimeline(timeline, points, sampling) {
  const unsupported = () => ({status:'unsupported', basis:label(timeline?.basis), reasonCode:label(timeline?.reasonCode), reason:label(timeline?.reason) || t('No trusted video time mapping; curves remain available independently.'), synchronizationVerified:false});
  if (!timeline || timeline.status !== 'ready') return unsupported();
  if (sampling.partial || timeline.basis !== 'lerobot_episode_timestamps' || timeline.startSeconds !== 0 || !Number.isFinite(timeline.endSeconds) || timeline.endSeconds <= 0 || !Number.isFinite(timeline.fps) || timeline.fps <= 0 || timeline.fps > 10000 || Math.abs(points[0].timestamp) > 1e-6 || Math.abs(timeline.endSeconds - points.at(-1).timestamp) > 1e-6 || !Array.isArray(timeline.streams) || !timeline.streams.length || timeline.streams.length > 32) return unsupported();
  const names = new Set(), streams = [];
  for (const stream of timeline.streams) {
    if (!stream || typeof stream.name !== 'string' || !stream.name || stream.name.length > 512 || names.has(stream.name) || typeof stream.key !== 'string' || !stream.key || stream.key.length > 4096 || /[\u0000-\u001f\u007f]/.test(stream.key) || stream.key.startsWith('/') || stream.key.split('/').some(part => part === '..') || stream.key.includes('://') || !Number.isFinite(stream.startSeconds) || stream.startSeconds < 0 || !Number.isFinite(stream.endSeconds) || stream.endSeconds <= stream.startSeconds || stream.endSeconds - stream.startSeconds + 1 / timeline.fps < timeline.endSeconds) return unsupported();
    names.add(stream.name); streams.push({...stream,name:stream.name,key:stream.key,startSeconds:stream.startSeconds,endSeconds:stream.endSeconds});
  }
  return {...timeline,status:'ready',basis:timeline.basis,startSeconds:0,endSeconds:timeline.endSeconds,fps:timeline.fps,streams,synchronizationVerified:false};
}

export function combineSeriesResults(first, second) {
  const identity = ['key','etag','indexKey','indexEtag','metadataDigest'];
  if (first.episodeIndex !== second.episodeIndex || first.series.length + second.series.length > MAX_DIMENSIONS || identity.some(key => typeof first.source[key] !== 'string' || !first.source[key] || first.source[key] !== second.source[key]) || JSON.stringify(first.points) !== JSON.stringify(second.points) || first.sampling.matchedRows !== second.sampling.matchedRows || first.sampling.method !== second.sampling.method || first.sampling.partial !== second.sampling.partial || JSON.stringify(first.timeline) !== JSON.stringify(second.timeline) || first.series.some(a => second.series.some(b => a.key === b.key))) throw new Error(t('The data revisions or timelines differ between reads. Curves were not combined; please read again.'));
  return {...first,series:[...first.series,...second.series],source:{...first.source,reads:[first.source,second.source],bytesRead:(first.source.bytesRead || 0) + (second.source.bytesRead || 0),rangeRequests:(first.source.rangeRequests || 0) + (second.source.rangeRequests || 0)},warnings:[...new Set([...first.warnings,...second.warnings])]};
}

function combinedFeatures(features) {
  const state = features.find(feature => feature.key === 'observation.state') || features.find(feature => feature.key.startsWith('observation.state.'));
  const action = features.find(feature => feature.key === 'action') || features.find(feature => feature.key.startsWith('action.'));
  return state && action && state.dimensions + action.dimensions <= MAX_DIMENSIONS ? [state,action] : [];
}

// Each dimension uses its own y scale. Null values break a path, never become zero.
export function plotGeometry(points, values) {
  const finite = values.filter(Number.isFinite), {left, right, top, bottom, width, height} = PLOT;
  const minX = points[0].timestamp, maxX = points.at(-1).timestamp;
  const x = value => maxX > minX ? left + (value - minX) / (maxX - minX) * (width - left - right) : (left + width - right) / 2;
  if (!finite.length) return {path:'', coordinates:points.map(point => ({x:x(point.timestamp), y:null})), minX, maxX, yTicks:[]};
  const min = Math.min(...finite), max = Math.max(...finite), scale = Math.max(1, Math.abs(min), Math.abs(max));
  let minY = min / scale, maxY = max / scale;
  if (minY === maxY) {minY -= .05; maxY += .05;}
  const y = value => top + (maxY - value / scale) / (maxY - minY) * (height - top - bottom);
  const coordinates = values.map((value, index) => ({x:x(points[index].timestamp), y:Number.isFinite(value) ? y(value) : null}));
  let penDown = false;
  const path = coordinates.map(point => {
    if (point.y === null) {penDown = false; return '';}
    const command = `${penDown ? 'L' : 'M'}${point.x.toFixed(2)},${point.y.toFixed(2)}`;
    penDown = true; return command;
  }).join(' ');
  const yTicks = [0, .5, 1].map(ratio => ({y:top + ratio * (height - top - bottom), value:(maxY * (1 - ratio) + minY * ratio) * scale}));
  return {path, coordinates, minX, maxX, yTicks};
}

export function nearestSeriesPoint(points, fraction) {
  const clamped = Math.max(0, Math.min(1, Number.isFinite(fraction) ? fraction : 0));
  const target = points[0].timestamp * (1 - clamped) + points.at(-1).timestamp * clamped;
  let nearest = 0;
  for (let i = 1; i < points.length; i++) if (Math.abs(points[i].timestamp - target) < Math.abs(points[nearest].timestamp - target)) nearest = i;
  return nearest;
}

export function renderSeriesControls(features, esc) {
  return html`<div class="reader-series-heading"><div><span class="eyebrow">Signal Explorer</span><h4>State & action curves</h4></div><span class="tag blue">Read-only samples</span></div><p class="preview-hint">Numeric columns are read on request. The x-axis uses source timestamps; a trusted video mapping enables linked playback. Physical units are not inferred.</p>${features.length ? html`<div class="reader-series-controls"><label><span>Signal</span><select data-series-feature>${features.map(feature => html`<option value="${esc(feature.key)}">${esc(feature.key)} · ${esc(feature.dimensions)} D</option>`).join('')}</select></label><label><span>Maximum sample points</span><select data-series-budget><option value="256">256</option><option value="512">512</option></select></label><button type="button" class="ghost-button" data-series-load>Load state / action curves</button>${combinedFeatures(features).length ? html`<button type="button" class="ghost-button" data-series-load-both>Load state & action</button>` : ''}</div>` : html`<p class="preview-warning">Metadata declares no supported state or action columns. Numeric scalars and vectors up to 64 dimensions under observation.state / action are supported.</p>`}<p data-series-status role="status" aria-live="polite"></p><div data-series-result></div>`;
}

export function renderPointInspection(result, selected, pointIndex, esc, playbackTime = null) {
  const point = result.points[pointIndex];
  return html`<div class="reader-series-point-heading"><b>${ui(Number.isFinite(playbackTime) ? 'Nearest sample details' : 'Sample point details')}</b>${Number.isFinite(playbackTime) ? html`<span data-series-playback-time>${ui('Playback time')} ${esc(formatSeriesNumber(playbackTime))} s</span>` : ''}<span>${ui('Frame index')} ${esc(point.frameIndex)} · ${ui('Source timestamp (s)')} ${esc(formatSeriesNumber(point.timestamp))}</span></div><table><thead><tr><th>Dimension</th><th>Source value</th><th>Unit</th></tr></thead><tbody>${selected.map(index => result.series[index]).filter(Boolean).map(series => html`<tr><th scope="row">${esc(series.label)}<small>${esc(series.key)}</small></th><td>${esc(formatSeriesNumber(series.values[pointIndex]))}</td><td>${series.unit ? esc(series.unit) : ui('Not declared')}</td></tr>`).join('')}</tbody></table>`;
}

function renderChart(series, points, index, color, pointIndex, esc) {
  const plot = plotGeometry(points, series.values), point = plot.coordinates[pointIndex];
  const xTicks = [0, .5, 1].map(ratio => ({x:PLOT.left + ratio * (PLOT.width - PLOT.left - PLOT.right), value:plot.minX * (1 - ratio) + plot.maxX * ratio}));
  return html`<article class="reader-series-chart" style="--series-color:${color}"><div><h5>${esc(series.label)}</h5><span>${series.unit ? esc(series.unit) : ui('Unit not declared')}</span></div><svg data-series-chart="${index}" viewBox="0 0 ${PLOT.width} ${PLOT.height}" role="img" aria-label="${esc(series.key + ' · ' + series.label)}"><title>${esc(series.label)} · ${ui('Source timestamp (s)')}</title>${plot.yTicks.map(tick => html`<line class="series-grid" x1="${PLOT.left}" x2="${PLOT.width - PLOT.right}" y1="${tick.y}" y2="${tick.y}"/><text class="series-axis" x="${PLOT.left - 9}" y="${tick.y + 3}" text-anchor="end">${esc(formatSeriesNumber(tick.value))}</text>`).join('')}${xTicks.map(tick => html`<text class="series-axis" x="${tick.x}" y="${PLOT.height - 19}" text-anchor="middle">${esc(formatSeriesNumber(tick.value))}</text>`).join('')}<text class="series-axis series-axis-caption" x="${PLOT.width - PLOT.right}" y="${PLOT.height - 3}" text-anchor="end">${ui('Source timestamp (s)')}</text>${plot.path ? html`<path class="series-line" d="${plot.path}"/><line data-series-crosshair x1="${point.x}" x2="${point.x}" y1="${PLOT.top}" y2="${PLOT.height - PLOT.bottom}"/><circle data-series-marker cx="${point.x}" cy="${point.y ?? PLOT.top}" r="4" ${point.y === null ? 'hidden' : ''}/>` : html`<text class="series-empty" x="${PLOT.width / 2}" y="${PLOT.height / 2}" text-anchor="middle">No finite values</text>`}</svg></article>`;
}

export function renderSeriesResult(result, selected, pointIndex, esc, playbackTime = null) {
  const point = result.points[pointIndex];
  return html`<div class="reader-series-evidence"><b>${ui(result.sampling.partial ? 'Partial episode read' : result.sampling.method === 'full' ? 'Full episode read' : 'Uniform sampling')}</b><span>${ui('{0} of {1} source rows shown', result.points.length, result.sampling.matchedRows)}</span><span>${esc(formatSeriesNumber(result.points[0].timestamp))}–${esc(formatSeriesNumber(result.points.at(-1).timestamp))} s</span></div>${result.sampling.partial ? html`<p class="preview-warning">This is a partial read and does not represent the complete episode.</p>` : ''}${result.warnings.map(warning => html`<p class="preview-warning">${esc(warning)}</p>`).join('')}${result.timeline?.status !== 'ready' ? html`<p class="preview-hint">${esc(result.timeline?.reason || t('No trusted video time mapping; curves remain available independently.'))}</p>` : ''}<details class="reader-series-dimensions" open><summary>Choose dimensions (up to 4)</summary><div>${result.series.map((series, index) => html`<label><input type="checkbox" data-series-dimension="${index}" ${selected.includes(index) ? 'checked' : ''} ${!selected.includes(index) && selected.length >= MAX_VISIBLE ? 'disabled' : ''}/><span>${esc(series.label)}<small>${esc(series.key)}</small></span></label>`).join('')}</div></details><p class="preview-hint">Each dimension has its own scale. Missing values create gaps, without interpolation. Hover to inspect; click a curve or move the sample slider to seek linked video. During playback values represent the nearest sample, not exact values at the playhead.</p><div class="reader-series-charts">${selected.map((index, order) => renderChart(result.series[index], result.points, index, COLORS[order], pointIndex, esc)).join('')}</div><label class="reader-series-slider"><span>Select sample point</span><input type="range" data-series-point min="0" max="${result.points.length - 1}" step="1" value="${pointIndex}" aria-label="Select sample point" aria-valuetext="${esc(t('Frame {0}, source timestamp {1} seconds', point.frameIndex, formatSeriesNumber(point.timestamp)))}"/></label><div data-series-inspection class="reader-series-inspection">${renderPointInspection(result, selected, pointIndex, esc, playbackTime)}</div><details class="reader-series-source"><summary>Read source & sampling evidence</summary><pre>${esc(JSON.stringify({source:result.source, sampling:result.sampling, timeline:result.timeline, videoSynchronizationVerified:false}, null, 2))}</pre></details>`;
}

export function mountDatasetSeries(root, {datasetId, episodeIndex, cursor, features, api, escapeHtml:esc, onTimeline = () => {}, onSeek = () => {}}) {
  const controller = new AbortController();
  let pending, generation = 0, dead = false, result = null, selected = [], pointIndex = 0, playbackTime = null;
  const available = seriesFeatures(features);
  root.innerHTML = renderSeriesControls(available, esc);
  const $ = selector => root.querySelector(selector);
  const setLoading = loading => {for (const name of ['load','load-both']) if ($(`[data-series-${name}]`)) $(`[data-series-${name}]`).disabled = loading;};
  const reset = () => {++generation; pending?.abort(); pending = null; result = null; playbackTime = null; onTimeline(null); $('[data-series-result]').replaceChildren(); setLoading(false); if ($('[data-series-load]')) setText($('[data-series-load]'), 'Load state / action curves');};
  function render() {if (!dead && result) {$('[data-series-result]').innerHTML = renderSeriesResult(result, selected, pointIndex, esc, playbackTime); inspect(pointIndex, playbackTime);}}
  function inspect(index, currentTime = null) {
    if (dead || !result || !Number.isInteger(index) || index < 0 || index >= result.points.length) return;
    pointIndex = index; playbackTime = Number.isFinite(currentTime) ? currentTime : null;
    if (!$('[data-series-point]')) return;
    $('[data-series-point]').value = String(index);
    $('[data-series-point]').setAttribute('aria-valuetext', t('Frame {0}, source timestamp {1} seconds', result.points[index].frameIndex, formatSeriesNumber(result.points[index].timestamp)));
    $('[data-series-inspection]').innerHTML = renderPointInspection(result, selected, index, esc, playbackTime);
    root.querySelectorAll('[data-series-chart]').forEach(chart => {
      const point = plotGeometry(result.points, result.series[Number(chart.dataset.seriesChart)].values).coordinates[index];
      const duration = result.points.at(-1).timestamp - result.points[0].timestamp;
      const crosshairX = playbackTime !== null && duration > 0 ? PLOT.left + (playbackTime - result.points[0].timestamp) / duration * (PLOT.width - PLOT.left - PLOT.right) : point.x;
      const line = chart.querySelector('[data-series-crosshair]'), marker = chart.querySelector('[data-series-marker]');
      line?.setAttribute('x1', crosshairX); line?.setAttribute('x2', crosshairX);
      if (marker) {marker.setAttribute('cx', point.x); marker.setAttribute('cy', point.y ?? PLOT.top); marker.toggleAttribute('hidden', point.y === null);}
    });
  }
  async function load(both = false) {
    reset(); const token = generation, key = $('[data-series-feature]').value, maxPoints = Number($('[data-series-budget]').value);
    const requested = both ? combinedFeatures(available) : available.filter(feature => feature.key === key);
    if (!requested.length || ![256, 512].includes(maxPoints)) return;
    pending = new AbortController(); setLoading(true);
    setText($('[data-series-status]'), 'Reading the current episode\'s numeric columns…');
    try {
      const responses = [];
      for (const feature of requested) {
        const key = feature.key;
        if (both) setText($('[data-series-status]'), 'Reading {0} sequentially ({1} / {2})…', key, responses.length + 1, requested.length);
        const response = await api(`/api/datasets/${encodeURIComponent(datasetId)}/reader/series`, {method:'POST', signal:pending.signal, body:JSON.stringify({episodeIndex, ...(cursor ? {cursor} : {}), maxPoints, columns:[key]})});
        if (dead || token !== generation) return;
        responses.push(normalizeSeries(response, {episodeIndex, key, maxPoints, dimensions:feature.dimensions}));
      }
      result = responses.length === 2 ? combineSeriesResults(...responses) : responses[0];
      selected = responses.length === 2 ? [0,1,responses[0].series.length,responses[0].series.length + 1].filter((index,position) => position % 2 === 0 || responses[Math.floor(position / 2)].series.length > 1) : result.series.slice(0, Math.min(3, result.series.length)).map((_, index) => index); pointIndex = 0;
      render(); setText($('[data-series-status]'), 'Curves loaded from source data.');
      setText($('[data-series-load]'), 'Read again');
      onTimeline(result);
    } catch (error) {if (!dead && token === generation) {setText($('[data-series-status]'), 'Read failed: {0}', error.message); setText($('[data-series-load]'), 'Retry');}}
    finally {if (!dead && token === generation) {setLoading(false); pending = null;}}
  }
  const seek = index => {inspect(index); if (result && result.timeline.status === 'ready' && Number.isInteger(index) && result.points[index]) onSeek(result.points[index].timestamp);};
  const chartPoint = event => {
    const chart = event.target.closest('[data-series-chart]'); if (!chart || !result) return null;
    const rect = chart.getBoundingClientRect(); if (rect.width <= 0) return null;
    const x = (event.clientX - rect.left) / rect.width * PLOT.width;
    return nearestSeriesPoint(result.points, (x - PLOT.left) / (PLOT.width - PLOT.left - PLOT.right));
  };
  root.addEventListener('click', event => {
    if (dead) return;
    if (event.target.closest('[data-series-load]') && !event.target.closest('button').disabled) load();
    else if (event.target.closest('[data-series-load-both]') && !event.target.closest('button').disabled) load(true);
    else {const index = chartPoint(event); if (index !== null) seek(index);}
  }, {signal:controller.signal});
  root.addEventListener('change', event => {
    if (event.target.matches('[data-series-feature],[data-series-budget]')) {reset(); setText($('[data-series-status]'), 'Selection changed. Click Load to read it.');}
    if (event.target.matches('[data-series-dimension]') && result) {
      const index = Number(event.target.dataset.seriesDimension);
      if (index < 0 || index >= result.series.length) return;
      if (event.target.checked && selected.length < MAX_VISIBLE) selected.push(index); else selected = selected.filter(value => value !== index);
      render();
      $(`[data-series-dimension="${index}"]`)?.focus();
    }
  }, {signal:controller.signal});
  root.addEventListener('input', event => {if (event.target.matches('[data-series-point]')) seek(Number(event.target.value));}, {signal:controller.signal});
  root.addEventListener('pointermove', event => {
    const index = chartPoint(event); if (index !== null) inspect(index);
  }, {signal:controller.signal});
  onTimeline(null);
  return {
    setPlaybackTime(timestamp) {
      if (dead || !result || result.timeline.status !== 'ready' || !Number.isFinite(timestamp)) return;
      const start = result.points[0].timestamp, end = result.points.at(-1).timestamp;
      const clamped = Math.max(start, Math.min(end, timestamp));
      inspect(nearestSeriesPoint(result.points, end > start ? (clamped - start) / (end - start) : 0), clamped);
    },
    dispose() {if (dead) return; dead = true; ++generation; pending?.abort(); controller.abort(); onTimeline(null);},
  };
}
