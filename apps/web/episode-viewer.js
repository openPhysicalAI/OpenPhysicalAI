import { html, markup, ui as msg, t, setText } from './i18n.js';
// Shared browser/client preview. Dataset content is data, never executable instructions.
export function metadataSummary(value, path = "") {
  const rows = [];
  const warnings = [];
  const task = value?.task_info;
  if (task) {
    for (const [key, title] of [['task_name','Task'],['task_description','Description'],['episode_uuid','Metadata episode ID'],['scene_id','Scene']]) {
      if (task[key] != null) rows.push([title, String(task[key])]);
    }
    const folderId = path.split('/').filter(Boolean).at(-1);
    if (task.episode_uuid && /^[0-9a-f-]{36}$/i.test(folderId || '') && task.episode_uuid !== folderId) {
      warnings.push('The folder and metadata episode IDs differ. Use the full source path to distinguish them.');
    }
  }
  if (value?.intrinsics) rows.push(['Original intrinsics', JSON.stringify(value.intrinsics)]);
  if (value?.undistorted_intrinsics) rows.push(['Undistorted intrinsics (declared)', JSON.stringify(value.undistorted_intrinsics)]);
  if (value?.distortion_model) rows.push(['Original distortion model', String(value.distortion_model)]);
  if (value?.undistorted_distortion_model) rows.push(['Undistorted distortion model', String(value.undistorted_distortion_model)]);
  if (Array.isArray(value?.frames)) {
    rows.push(['Metadata frame records', String(value.frames.length)]);
    rows.push(['First frame record field', Object.keys(value.frames[0] || {}).join(', ')]);
    warnings.push('Frame indexing, exterior direction, coordinates and their correspondence with video PTS have not yet been validated and are not used for automatic synchronization or 3D projection.');
  }
  if (!rows.length) rows.push(['Top-level JSON fields', Object.keys(value || {}).slice(0,30).join(', ')]);
  return {rows, warnings};
}

export function commonDuration(videos) {
  const durations = videos.filter(Boolean).map(v => v.duration).filter(n => Number.isFinite(n) && n > 0);
  return durations.length ? Math.min(...durations) : 0;
}

// A directory is not evidence that its videos share a camera rig or timeline.
export function previewSelection(media = [], selectedKey = '', compare = false) {
  if (!media.length) return [];
  const first = Math.max(0, media.findIndex(file => file.key === selectedKey));
  const second = media.findIndex((_, index) => index !== first);
  return compare && second >= 0 ? [first, second] : [first];
}

export function previewFileSize(bytes = 0) {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  const unit = Math.min(Math.floor(Math.log(bytes) / Math.log(1024)), 3);
  return `${(bytes / 1024 ** unit).toFixed(unit ? 1 : 0)} ${['B', 'KiB', 'MiB', 'GiB'][unit]}`;
}

const previewIcons = {
  folder: markup('<path d="M3 7V5a1 1 0 0 1 1-1h5l2 3h9a1 1 0 0 1 1 1v11a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1Z"/>'),
  video: markup('<rect x="3" y="4" width="18" height="16" rx="3"/><path d="m10 8 6 4-6 4Z"/>'),
  file: markup('<path d="M14 3H5v18h14V8Zm0 0v5h5M8 12h8m-8 4h6"/>'),
  search: markup('<circle cx="10.5" cy="10.5" r="6.5"/><path d="m16 16 5 5"/>'),
  refresh: markup('<path d="M20 7v5h-5M4 17v-5h5M6 7a7 7 0 0 1 12-2l2 3M4 16l2 3a7 7 0 0 0 12-2"/>'),
  play: markup('<path d="m8 4 12 8-12 8Z"/>'),
  pause: markup('<path d="M8 4v16M16 4v16"/>'),
  chevron: markup('<path d="m9 5 7 7-7 7"/>'),
};
const previewIcon = name => html`<svg class="ep-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${previewIcons[name] || previewIcons.file}</svg>`;

// The server registry is authoritative. File extensions alone never enable a renderer.
export function filePreviewAction(file) {
  const renderer = file?.preview?.renderer;
  return ['video', 'json', 'text', 'usd'].includes(renderer) ? renderer : null;
}

export function renderUsdInspection(result, esc) {
  return html`<div class="usd-inspection"><dl><div><dt>Format</dt><dd>${esc(result.format)}</dd></div><div><dt>Status</dt><dd>${esc(result.status)}</dd></div><div><dt>Prims</dt><dd>${esc(result.summary?.primCount ?? '—')}</dd></div><div><dt>Dependencies</dt><dd>${esc(result.summary?.dependencyCount ?? '—')}</dd></div></dl>
    <dl>${Object.entries(result.metadata || {}).map(([key, value]) => html`<div><dt>${esc(key)}</dt><dd>${esc(JSON.stringify(value))}</dd></div>`).join('')}</dl>
    ${(result.dependencies || []).length ? html`<h4>External dependencies (not loaded)</h4><ul>${result.dependencies.map(dep => html`<li><span class="tag">${esc(dep.kind)}</span> <code>${esc(dep.assetPath)}</code></li>`).join('')}</ul>` : ''}
    ${(result.prims || []).length ? html`<details class="usd-prims"><summary>Inspect authored prims</summary><div>${result.prims.map(prim => html`<p><code>${esc(prim.path)}</code><span>${esc(prim.typeName || prim.specifier)}</span></p>`).join('')}</div></details>` : ''}
    ${[...(result.warnings || []), ...(result.limitations || [])].map(w => html`<p class="preview-warning">${esc(w)}</p>`).join('')}</div>`;
}

export function mountEpisodeViewer(root, {datasetId, api, escapeHtml: esc, initialPath = ''}) {
  let dead = false, generation = 0, episodeGeneration = 0, metadataGeneration = 0;
  let path = initialPath, pageData, episodeData, history = [], cursor = '', linked = false, comparing = false;
  let mediaStates = [], selectedPath = null;
  const controller = new AbortController();
  const base = `/api/datasets/${encodeURIComponent(datasetId)}/preview`;
  const call = (endpoint, body) => api(base + endpoint, {signal:controller.signal, ...(body ? {method:'POST', body:JSON.stringify(body)} : {})});
  root.innerHTML = html`<section class="episode-viewer">
    <header class="ep-heading"><div><h3>Files & Episode Preview</h3><p class="preview-hint">Browse files, play videos and inspect capture metadata</p></div><span class="ep-badge"><i></i>Read-only preview</span></header>
    <nav class="ep-breadcrumb" data-breadcrumb aria-label="Dataset catalog"></nav>
    <div class="ep-workspace">
    <aside class="ep-browser" aria-label="File browser">
      <div class="ep-browser-head"><h4>${previewIcon('folder')} Data Directory</h4><div class="ep-browser-actions"><button class="ghost-button ep-browser-toggle" type="button" data-command="toggle-browser" aria-expanded="true">Collapse directory</button><button class="ghost-button ep-icon-button" type="button" data-command="refresh" aria-label="Refresh directory" title="Refresh directory">${previewIcon('refresh')}</button></div></div>
      <div data-browser-body>
      <label class="ep-search">${previewIcon('search')}<input data-search aria-label="Filter this page" placeholder="Filter files or folders on this page"></label>
      <p data-browser-status role="status" class="ep-browser-status"></p><div data-entries class="episode-entries"></div>
      <div class="episode-pagination"><div><button class="ghost-button" type="button" data-command="previous" aria-label="Previous" disabled>‹</button><span data-page-info></span><button class="ghost-button" type="button" data-command="next" aria-label="Next" disabled>›</button><label><select data-page-size aria-label="Items per page"><option value="10">10 per page</option><option value="25" selected>25 per page</option><option value="50">50 per page</option></select></label></div></div>
      <button class="ghost-button ep-open-directory" type="button" data-command="episode">${previewIcon('video')} Preview of the current directory</button>
      <p class="ep-browser-note">Read on demand · No file copies · No GPU needed</p>
      </div>
    </aside>
    <main class="ep-detail" aria-label="Episode workspace">
    <section data-preview-empty class="ep-empty"><span class="ep-empty-icon">${previewIcon('video')}</span><span class="eyebrow">Dataset Preview</span><h3>Select a video or episode</h3><p>Play a video from the file list, or open a directory to preview an episode<br>Videos play independently; enable side-by-side comparison when needed</p><div><span>01 Browse</span><span>02 Select</span><span>03 Preview</span></div><small>Files in one directory do not imply a shared event or camera setup</small></section>
    <section data-episode hidden>
      <header class="ep-clip-head"><div><span class="eyebrow">Media Preview</span><h3 data-episode-title></h3></div><span class="ep-format-badge" data-episode-count>Loading</span></header>
      <details class="ep-source-path"><summary>Source file path</summary><code data-episode-path></code></details>
      <p data-episode-status role="status" class="ep-status-note"></p>
      <div data-videos class="episode-videos"></div>
      <div data-playback class="ep-playback">
        <div class="episode-tools"><div class="ep-transport"><button class="primary-button" type="button" data-command="play" disabled>${previewIcon('play')} Play</button><button class="ghost-button" type="button" data-command="pause" disabled aria-label="Pause">${previewIcon('pause')}</button></div><label class="ep-link"><input type="checkbox" data-compare>Compare two videos</label><label class="ep-link" data-link-control hidden><input type="checkbox" data-link>Linked playback</label><label class="ep-rate">Speed<select data-rate><option value="0.5">0.5×</option><option value="1" selected>1×</option><option value="1.5">1.5×</option><option value="2">2×</option></select></label><button class="ghost-button ep-renew" type="button" data-command="renew" disabled title="Refresh read-only media links">${previewIcon('refresh')} Refresh Link</button></div>
        <label class="episode-timeline"><span>Playback position</span><output data-clock>Media not loaded</output><input aria-label="Playback position" data-timeline type="range" min="0" max="0" step="0.01" value="0" disabled></label>
        <p class="ep-sync-note" data-sync-note>Independent playback: no shared viewpoints or timeline are assumed.</p>
      </div>
      <section class="episode-metadata"><div class="ep-metadata-head"><h4>${previewIcon('file')} Documentation description and collection of information</h4><label><span class="ep-sr-only">Metadata file</span><select data-metadata-select></select></label></div><p data-metadata-status role="status" class="ep-metadata-status"></p><div data-metadata-summary></div><details class="ep-raw"><summary>View raw content <span>JSON ≤512 KiB · Text ≤64 KiB</span></summary><pre data-raw></pre></details></section>
    </section>
    </main></div>
  </section>`;
  const $ = selector => root.querySelector(selector);
  const error = (selector, e) => { if (!dead && e.name !== 'AbortError') $(selector).textContent = e.message; };
  function collapseBrowser(collapsed) {
    $('.ep-browser').classList.toggle('is-collapsed', collapsed);
    const button=$('[data-command="toggle-browser"]');
    button.setAttribute('aria-expanded', String(!collapsed));
    setText(button, collapsed?'Expand directory':'Collapse directory');
  }
  function release() {
    mediaStates.forEach(s => { s.disposed=true; s.mediaController?.abort(); s.video.pause(); s.video.removeAttribute('src'); s.video.load(); });
    mediaStates = [];
    for (const command of ['play', 'pause', 'renew']) $(`[data-command="${command}"]`).disabled = true;
    updateClock();
  }
  function renderEntries() {
    const query = $('[data-search]').value.toLowerCase();
    const dirs = (pageData?.directories || []).filter(d => d.name.toLowerCase().includes(query));
    const files = (pageData?.files || []).filter(f => f.name.toLowerCase().includes(query));
    $('[data-entries]').innerHTML = dirs.map(d => html`<div class="episode-entry ${selectedPath===d.path?'is-selected':''}"><button class="ep-entry-main" type="button" data-directory="${esc(d.path)}" title="${esc(d.name)}">${previewIcon('folder')}<span>${esc(d.name)}<small>Directory</small></span>${previewIcon('chevron')}</button><button class="ep-entry-action" type="button" data-clip="${esc(d.path)}" aria-pressed="${selectedPath===d.path}">${previewIcon('play')} Preview Snippet</button></div>`).join('')
      + files.map(f => {const action = filePreviewAction(f); return html`<div class="episode-entry ep-file-entry ${selectedPath===f.key?'is-selected':''}"><span class="ep-entry-main">${previewIcon(action==='video'?'video':'file')}<span title="${esc(f.name)}">${esc(f.name)}<small>${esc(previewFileSize(Number(f.sizeBytes || 0)))}</small></span></span>${action==='video' ? html`<button class="ep-entry-action" type="button" data-media="${esc(f.key)}">${previewIcon('play')} Play Video</button>` : action ? html`<button class="ep-entry-action" type="button" data-json="${esc(f.key)}">${msg(action==='json'?'View JSON':action==='usd'?'Inspect USD':'View documentation')}</button>` : markup('<span class="ep-file-type">No preview plugin</span>')}</div>`;}).join('')
      || markup('<div class="ep-list-empty">No matching file or directory<small>Filters only over the current loaded page</small></div>');
  }
  async function browse(nextPath = path, nextCursor = '', mode = 'reset') {
    collapseBrowser(false);
    const token = ++generation;
    if (nextPath !== path) { ++episodeGeneration; ++metadataGeneration; release(); $('[data-episode]').hidden = true; $('[data-preview-empty]').hidden = false; selectedPath = null; }
    path = nextPath; cursor = nextCursor;
    if (mode === 'reset') history = [];
    setText($('[data-browser-status]'), 'Reading only loading directories...');
    pageData = null;
    $('[data-entries]').innerHTML = markup('<div class="ep-list-empty"><span class="spinner"></span><small>Reading source directory</small></div>');
    $('[data-command="next"]').disabled = true; $('[data-command="previous"]').disabled = true;
    try {
      const data = await call('/browse?' + new URLSearchParams({path, cursor, pageSize:$('[data-page-size]').value}));
      if (dead || generation !== token) return;
      pageData = data;
      const parts = path.split('/').filter(Boolean);
      $('[data-breadcrumb]').innerHTML = html`<button type="button" data-directory="">${previewIcon('folder')} Data Set Root Directory</button>` + parts.map((part,i) => html`<span>/</span><button type="button" ${i===parts.length-1?'aria-current="location"':''} title="${esc(part)}" data-directory="${esc(parts.slice(0,i+1).join('/')+'/')}">${esc(part)}</button>`).join('');
      setText($('[data-browser-status]'), 'This page · {0} directories · {1} files', data.directories.length, data.files.length);
      if (data.previewWarning) $('[data-browser-status]').append(' · ' + data.previewWarning);
      setText($('[data-page-info]'), 'Page {0}', history.length+1);
      $('[data-page-info]').title = data.isTruncated ? 'And follow-up.' : 'Current Table of Contents, End Page';
      $('[data-command="next"]').disabled = !data.nextCursor;
      $('[data-command="previous"]').disabled = history.length === 0;
      renderEntries();
    } catch(e) { if (generation === token && !dead) { error('[data-browser-status]', e); $('[data-entries]').innerHTML=markup('<div class="ep-list-empty">Directory cannot be loaded for the time being<small>Please check for connections and refresh and retry.</small></div>'); } }
  }
  function updateClock() {
    const videos = mediaStates.map(s=>s.video);
    const duration = commonDuration(linked ? videos : videos.slice(0,1));
    $('[data-timeline]').max = String(duration);
    $('[data-timeline]').disabled = !duration;
    const t = videos[0]?.currentTime || 0;
    $('[data-timeline]').value = String(Math.min(t,duration));
    const drift = linked && videos.length > 1 ? ` • Poor playtime ${Math.abs(videos[1].currentTime-t).toFixed(3)} seconds` : '';
    $('[data-clock]').textContent = `${t.toFixed(2)} / ${duration.toFixed(2)} sec ${drift}`;
  }
  function seek(seconds) {
    for (const s of linked ? mediaStates : mediaStates.slice(0,1)) {
      if (Number.isFinite(s.video.duration)) s.video.currentTime = Math.max(0,Math.min(seconds,s.video.duration));
    }
  }
  function play() {
    const states = linked ? mediaStates : mediaStates.slice(0,1);
    states.forEach(s => s.video.play().catch(()=>{ if (!dead) setText($('[data-episode-status]'), 'Some videos are not ready or are being played by browsers. Please try again.'); }));
  }
  async function authorize(s, preserve = false) {
    if (s.disposed || dead) return;
    const token = (s.requestGeneration || 0) + 1;
    s.requestGeneration = token;
    const file = {...s.file};
    s.busy = true;
    const seconds = s.video.currentTime || 0, resume = preserve && !s.video.paused;
    try {
      const media = await call('/media',{key:file.key,etag:file.etag});
      if (dead || s.disposed || token !== s.requestGeneration) return;
      s.expiresAt = media.expiresAt;
      const rate = Number($('[data-rate]').value) || 1;
      s.video.defaultPlaybackRate = rate;
      s.video.playbackRate = rate;
      s.video.src = media.url;
      if (preserve) s.video.addEventListener('loadedmetadata',()=>{
        if (!dead && !s.disposed && token === s.requestGeneration && s.file.key === file.key) { s.video.currentTime = Math.min(seconds,s.video.duration); if(resume) s.video.play().catch(()=>{}); }
      },{once:true});
      setText(s.info, 'A read-only media link has been obtained, waiting for the browser to resolve...');
    } catch(e) { if (!dead && !s.disposed && token === s.requestGeneration) { s.info.textContent=e.message; s.video.pause(); } }
    finally { if(token === s.requestGeneration) s.busy=false; }
  }
  function showVideos(selectedKey = '') {
    release();
    const media = episodeData.media || [];
    $('[data-playback]').hidden = !media.length;
    const selection = previewSelection(media, selectedKey, comparing);
    $('[data-compare]').disabled = media.length < 2;
    $('[data-compare]').checked = comparing;
    $('[data-link-control]').hidden = !comparing;
    $('[data-link]').checked = linked;
    setText($('[data-sync-note]'), comparing ? 'Side-by-side comparison does not imply a shared episode, matching cameras or synchronized timestamps.' : 'Independent playback: no shared viewpoints or timeline are assumed.');
    $('[data-videos]').innerHTML = selection.map((selected,index)=>html`<article><div class="ep-camera-head"><span class="ep-camera-index">${String(index+1).padStart(2,'0')}</span><label><span>${comparing?`Video ${index+1}`:msg('Select video')}</span><select data-channel="${index}" aria-label="${comparing?`Video ${index+1}`:'Select video'}">${media.map((f,i)=>html`<option value="${i}" ${i===selected?'selected':''}>${esc(f.key.split('/').slice(-2).join('/'))}</option>`).join('')}</select></label></div><video aria-label="Video player ${index+1}" controls playsinline preload="metadata"></video><p data-video-info role="status">Connecting source video...</p></article>`).join('');
    for (const command of ['play', 'pause', 'renew']) $(`[data-command="${command}"]`).disabled = !media.length;
    $('[data-videos]').querySelectorAll('article').forEach((article,i)=>{
      const video=article.querySelector('video'), s={video,file:media[selection[i]],info:article.querySelector('[data-video-info]'),disposed:false,busy:false,expiresAt:0,mediaController:new AbortController()};
      const listen = (event, handler) => video.addEventListener(event, handler, {signal:s.mediaController.signal});
      mediaStates.push(s); video.muted=true; video.controls=i===0 || !linked;
      listen('loadedmetadata',()=>{ s.info.textContent=`${video.videoWidth} x ${video.videoHeight} . ${video.duration.toFixed(2)} seconds . Original video`; updateClock(); });
      listen('error',()=>{ setText(s.info, 'Failed to load or decode; retry to refresh links. No position frame is generated.'); });
      if (i===0) {
        listen('timeupdate', updateClock);
        listen('play',()=>{ if(linked) mediaStates.slice(1).forEach(other=>other.video.play().catch(()=>{})); });
        listen('pause',()=>{ if(linked) mediaStates.slice(1).forEach(other=>other.video.pause()); });
        listen('seeked',()=>{ if(linked) mediaStates.slice(1).forEach(other=>{if(Number.isFinite(other.video.duration)) other.video.currentTime=Math.min(video.currentTime,other.video.duration);}); });
        listen('ratechange',()=>{ if(linked) mediaStates.slice(1).forEach(other=>{other.video.playbackRate=video.playbackRate;}); });
      }
      authorize(s);
    });
  }
  async function loadMetadata(file) {
    const token=++metadataGeneration;
    $('[data-raw]').closest('details').open=false;
    $('[data-metadata-summary]').replaceChildren(); $('[data-raw]').textContent='';
    setText($('[data-metadata-status]'), filePreviewAction(file) === 'usd' ? 'Inspecting USD…' : 'Reading content…');
    try {
      const renderer = filePreviewAction(file);
      if (!renderer) throw new Error(t('No preview plugin'));
      const isText = renderer === 'text';
      const result=await call(renderer === 'usd'?'/usd':isText?'/document':'/metadata',{key:file.key,etag:file.etag});
      if(dead || token!==metadataGeneration) return;
      if(renderer === 'usd') {
        setText($('[data-metadata-status]'), 'USD static inspection · External dependencies not loaded · No 3D rendering');
        $('[data-metadata-summary]').innerHTML = renderUsdInspection(result, esc);
        $('[data-raw]').textContent = JSON.stringify(result, null, 2);
        return;
      }
      if(isText) {
        setText($('[data-metadata-status]'), 'Source description file . Displays only in plain text, does not execute commands or HTML');
        $('[data-raw]').textContent=result.text;
        $('[data-raw]').closest('details').open=true;
        return;
      }
      const summary=metadataSummary(result.value,file.key.split('/').slice(0,-1).join('/'));
      $('[data-metadata-status]').textContent=`${previewFileSize(result.sizeBytes)} . Source file declaration value, semantics and coordinates are not yet validated`;
      $('[data-metadata-summary]').innerHTML=summary.warnings.map(w=>html`<p class="preview-warning"><b>Pending verification</b>${esc(w)}</p>`).join('') + html`<dl>${summary.rows.map(([label,value])=>html`<div><dt>${esc(label)}</dt><dd>${esc(value)}</dd></div>`).join('')}</dl>`;
      $('[data-raw]').textContent=JSON.stringify(result.value,null,2);
    } catch(e) { if(token===metadataGeneration) error('[data-metadata-status]',e); }
  }
  async function loadEpisode(episodePath=path, selectedFile=null) {
    const token=++episodeGeneration; ++metadataGeneration; release();
    selectedPath=selectedFile?.key || episodePath; comparing=false; linked=false; renderEntries();
    if (window.matchMedia('(max-width: 760px)').matches) collapseBrowser(true);
    $('[data-preview-empty]').hidden=true;
    $('[data-episode]').hidden=false; $('[data-episode-title]').textContent=selectedFile?.name || episodePath.split('/').filter(Boolean).at(-1) || 'Current directory';
    $('[data-episode-path]').textContent=selectedFile?.key || episodePath || '/'; setText($('[data-episode-count]'), 'Loading');
    setText($('[data-episode-status]'), 'Reading clips and direct subdirectories (up to 5 limited lists)...');
    $('[data-playback]').hidden=true;
    $('[data-videos]').replaceChildren(); $('[data-raw]').textContent=''; $('[data-metadata-summary]').replaceChildren(); $('[data-metadata-select]').replaceChildren(); $('[data-metadata-status]').textContent='';
    try {
      const result=await call('/episode?'+new URLSearchParams({path:episodePath}));
      if(dead || token!==episodeGeneration) return;
      // A file selected on a later browse page may be outside episode's bounded listing.
      if(selectedFile && !result.media.some(file=>file.key===selectedFile.key)) result.media.unshift(selectedFile);
      episodeData=result;
      $('[data-episode-count]').textContent=`${result.media.length} Video . ${result.metadata.length} Metadata`;
      $('[data-episode-status]').textContent=`${result.partial?'Displays only the contents of the restricted list. ':''}${result.media.length?'The source video is read-only and is not modelled.':'This directory does not find a direct playable video. Please go to the next level of the directory.'}`;
      showVideos(selectedFile?.key);
      $('[data-metadata-select]').innerHTML=result.metadata.map((f,i)=>html`<option value="${i}">${esc(f.key.split('/').slice(-2).join('/'))}</option>`).join('');
      if(result.metadata.length) loadMetadata(result.metadata[0]);
      else setText($('[data-metadata-status]'), 'There are no JSON metadata in the current range.');
    } catch(e) { if(token===episodeGeneration && !dead) { error('[data-episode-status]',e); setText($('[data-episode-count]'), 'Loading failed'); } }
  }
  root.addEventListener('click', event=>{
    const button=event.target.closest('button'); if(!button) return;
    if(button.hasAttribute('data-directory')) { $('[data-search]').value=''; browse(button.dataset.directory); }
    if(button.hasAttribute('data-clip')) loadEpisode(button.dataset.clip);
    if(button.dataset.media) { const file=pageData?.files.find(f=>f.key===button.dataset.media); if(file) loadEpisode(path,file); }
    if(button.dataset.json) {
      ++episodeGeneration; release(); $('[data-videos]').replaceChildren();
      $('[data-episode]').hidden=false; $('[data-preview-empty]').hidden=true; $('[data-playback]').hidden=true;
      const file=pageData.files.find(f=>f.key===button.dataset.json);
      if(file) {
        episodeData={media:[],metadata:[file],path};
        selectedPath=file.key; renderEntries();
        if (window.matchMedia('(max-width: 760px)').matches) collapseBrowser(true);
        $('[data-episode-title]').textContent=file.name; $('[data-episode-path]').textContent=file.key; $('[data-episode-count]').textContent=filePreviewAction(file)==='usd'?'USD':filePreviewAction(file)==='json'?'JSON':t('Document');
        setText($('[data-episode-status]'), 'Read-only file view');
        $('[data-metadata-select]').innerHTML=html`<option value="0">${esc(file.name)}</option>`;
        loadMetadata(file);
      }
    }
    const command=button.dataset.command;
    if(command==='toggle-browser') collapseBrowser(!$('.ep-browser').classList.contains('is-collapsed'));
    if(command==='refresh') browse();
    if(command==='next' && pageData?.nextCursor) { history.push(cursor); browse(path,pageData.nextCursor,'next'); }
    if(command==='previous' && history.length) browse(path,history.pop(),'previous');
    if(command==='episode') loadEpisode();
    if(command==='play') play();
    if(command==='pause') mediaStates.forEach(s=>s.video.pause());
    if(command==='renew') mediaStates.forEach(s=>authorize(s,true));
  },{signal:controller.signal});
  root.addEventListener('change',event=>{
    const el=event.target;
    if(el.matches('[data-compare]')) { const key=mediaStates[0]?.file.key; comparing=el.checked; linked=false; showVideos(key); }
    if(el.matches('[data-link]')) { linked=el.checked; mediaStates.forEach((s,i)=>{s.video.controls=i===0||!linked;}); if(linked)seek(mediaStates[0]?.video.currentTime||0); }
    if(el.matches('[data-rate]')) mediaStates.forEach(s=>{s.video.defaultPlaybackRate=Number(el.value);s.video.playbackRate=Number(el.value);});
    if(el.matches('[data-page-size]')) browse();
    if(el.matches('[data-metadata-select]')) { const file=episodeData?.metadata[Number(el.value)]; if(file)loadMetadata(file); }
    if(el.matches('[data-channel]')) {
      const s=mediaStates[Number(el.dataset.channel)], file=episodeData.media[Number(el.value)];
      if(s && file) {
        s.video.pause(); s.file=file; s.expiresAt=0; authorize(s);
        if(!comparing) {
          selectedPath=file.key; renderEntries();
          $('[data-episode-title]').textContent=file.name;
          $('[data-episode-path]').textContent=file.key;
        }
      }
    }
  },{signal:controller.signal});
  $('[data-search]').addEventListener('input',renderEntries,{signal:controller.signal});
  $('[data-timeline]').addEventListener('input',e=>seek(Number(e.target.value)),{signal:controller.signal});
  const renewTimer=setInterval(()=>{
    if(document.hidden || dead) return;
    mediaStates.forEach(s=>{if(s.expiresAt && Date.now()/1000>s.expiresAt-45) { s.expiresAt=0; authorize(s,true); }});
  },10000);
  browse(initialPath);
  return {dispose(){dead=true; controller.abort(); clearInterval(renewTimer); release();}};
}
