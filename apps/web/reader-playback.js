import {html, t, setText} from './i18n.js';

const EPS = .001, DRIFT = .15;
const finite = value => typeof value === 'number' && Number.isFinite(value);
const clamp = (value, min, max) => Math.max(min, Math.min(max, value));

// This is metadata-based preview alignment, never a claim about camera exposure or PTS accuracy.
export function playbackTimeline(result, sample, streams) {
  const timeline = result?.timeline;
  if (timeline?.status !== 'ready' || timeline.basis !== 'lerobot_episode_timestamps' || timeline.startSeconds !== 0 || !finite(timeline.endSeconds) || timeline.endSeconds < 0 || !finite(timeline.fps) || timeline.fps <= 0 || timeline.fps !== sample.fps || !Array.isArray(timeline.streams) || timeline.streams.length !== streams.length || !streams.length || result.episodeIndex !== sample.episodeIndex) return null;
  if (!result.source?.metadataDigest || result.source.metadataDigest !== sample.metadataDigest || result.source.indexEtag !== sample.indexEtag || result.source.indexKey !== sample.indexKey || result.source.key !== sample.dataPath) return null;
  const keys = new Set();
  for (const stream of streams) {
    const declared = timeline.streams.find(entry => entry.key === stream.key && entry.name === stream.name);
    if (!declared || keys.has(stream.key) || !finite(stream.startSeconds) || !finite(stream.endSeconds) || stream.startSeconds < 0 || stream.endSeconds <= stream.startSeconds || declared.startSeconds !== stream.startSeconds || declared.endSeconds !== stream.endSeconds || stream.startSeconds + timeline.endSeconds >= stream.endSeconds + EPS) return null;
    keys.add(stream.key);
  }
  return timeline;
}

export function sourceTime(stream, episodeTime) {return stream.startSeconds + episodeTime;}
export function episodeTime(stream, mediaTime) {return mediaTime - stream.startSeconds;}

/** One controller owns all media events; no independent endpoint timers compete with it. */
export function createPlaybackController({sample, streams, videos, onChange = () => {}, onTime = () => {}, schedule = requestAnimationFrame, unschedule = cancelAnimationFrame, timer = setTimeout, untimer = clearTimeout}) {
  const abort = new AbortController(), listeners = {signal:abort.signal};
  let dead = false, timeline = null, current = 0, master = 0, all = true, rate = 1, intent = false, status = 'unavailable', reason = '', frame, stall, generation = 0, starting = false;
  const ready = videos.map(() => false), failures = videos.map(() => false), targets = new Map(), ignoredPauses = new Map(), playCommands = new Map();
  const selected = () => all ? videos.map((_, i) => i) : [master];
  const snapshot = () => ({status, reason, currentTime:current, endSeconds:timeline?.endSeconds ?? 0, master, all, rate, available:!!timeline, ready:selected().every(i => ready[i] && !failures[i]), playing:intent && status === 'playing'});
  const notify = () => {if (!dead) onChange(snapshot());};
  const cancelTick = () => {if (frame !== undefined) unschedule(frame); frame = undefined;};
  const clearStall = () => {if (stall !== undefined) untimer(stall); stall = undefined;};
  function pauseMedia() {
    for (let i = 0; i < videos.length; i++) if (!videos[i].paused) {ignoredPauses.set(i, (ignoredPauses.get(i) || 0) + 1); videos[i].pause();}
    cancelTick();
  }
  function stop(message = '', state = 'paused') {
    intent = false; ++generation; starting = false; clearStall(); pauseMedia();
    status = timeline ? state : 'unavailable'; reason = message; notify();
  }
  function publish(value) {current = clamp(value, 0, timeline?.endSeconds ?? Math.max(0, value)); onTime(current); notify();}
  function setPosition(i, value) {
    const target = sourceTime(streams[i], value);
    if (!ready[i] || Math.abs(videos[i].currentTime - target) < EPS) return;
    targets.set(i, target);
    try {videos[i].currentTime = target;} catch {failures[i] = true;}
  }
  function stallTimer() {
    if (stall !== undefined) return;
    stall = timer(() => {stall = undefined; if (!dead && intent) stop('Video buffering or seeking timed out. Retry or link only the master video.', 'error');}, 30000);
  }
  function suspend(message = 'Waiting for video buffers…') {
    if (!intent || dead) return;
    ++generation; starting = false; pauseMedia(); status = 'buffering'; reason = message; stallTimer(); notify();
  }
  function usable() {
    return !!timeline && selected().every(i => ready[i] && !failures[i] && videos[i].readyState >= 2 && !videos[i].seeking && sourceTime(streams[i], timeline.endSeconds) < videos[i].duration);
  }
  function tick() {
    frame = undefined;
    if (dead || !intent || status !== 'playing') return;
    const main = videos[master];
    const time = episodeTime(streams[master], main.currentTime);
    if (time >= timeline.endSeconds - EPS) {seek(timeline.endSeconds, false); status = 'ended'; notify(); return;}
    if (!usable() || selected().some(i => videos[i].paused)) {suspend(); return;}
    publish(time);
    const drifted = selected().some(i => Math.abs(episodeTime(streams[i], videos[i].currentTime) - current) > DRIFT);
    if (drifted) {suspend('Realigning videos…'); selected().forEach(i => setPosition(i, current)); resume(); return;}
    frame = schedule(tick);
  }
  async function resume() {
    if (dead || !intent || starting) return;
    if (selected().some(i => failures[i])) {stop('Some videos are unavailable. Refresh links or link only the master video.', 'error'); return;}
    if (selected().some(i => ready[i] && sourceTime(streams[i], timeline.endSeconds) >= videos[i].duration)) {stop('The media duration does not cover the episode. Linked playback stopped.', 'error'); return;}
    if (!usable()) {status = 'buffering'; reason = 'Waiting for video buffers…'; stallTimer(); notify(); return;}
    stallTimer(); const token = ++generation; starting = true;
    selected().forEach(i => {videos[i].playbackRate = rate;});
    try {
      await Promise.all(selected().map(i => {
        playCommands.set(i, token);
        return Promise.resolve(videos[i].play()).finally(() => {
          if (dead || !intent) videos[i].pause();
          if (playCommands.get(i) === token) playCommands.delete(i);
        });
      }));
      if (dead || token !== generation || !intent) {if (!intent || dead) pauseMedia(); return;}
      clearStall(); starting = false; status = 'playing'; reason = ''; notify(); cancelTick(); frame = schedule(tick);
    } catch {if (!dead && token === generation) stop('The browser could not play the video. Retry or check the media link.', 'error');}
  }
  function seek(value, keepPlaying = false) {
    if (!timeline || !finite(value) || dead) return;
    intent = keepPlaying; ++generation; starting = false; pauseMedia(); clearStall();
    publish(value); selected().forEach(i => setPosition(i, current));
    status = 'paused'; reason = '';
    if (keepPlaying) resume(); else notify();
  }
  function play() {
    if (!timeline || dead) return;
    if (selected().some(i => failures[i])) {stop('Some videos are unavailable. Refresh links or link only the master video.', 'error'); return;}
    if (selected().some(i => ready[i] && sourceTime(streams[i], timeline.endSeconds) >= videos[i].duration)) {stop('The media duration does not cover the episode. Linked playback stopped.', 'error'); return;}
    if (current >= timeline.endSeconds - EPS) seek(0);
    intent = true; selected().forEach(i => setPosition(i, current)); resume();
  }
  videos.forEach((video, i) => {
    video.addEventListener('loadedmetadata', () => {
      if (dead) return;
      ready[i] = finite(video.duration) && video.duration > streams[i].startSeconds && streams[i].endSeconds <= video.duration + .1;
      if (!ready[i]) {failures[i] = true; if (timeline && selected().includes(i)) stop('The media duration does not cover the episode. Linked playback stopped.', 'error'); return;}
      setPosition(i, current); notify(); if (intent) resume();
    }, listeners);
    video.addEventListener('play', () => {
      if (dead) return;
      if (playCommands.has(i)) {if (playCommands.get(i) !== generation || !intent) pauseMedia(); return;}
      if (!timeline) {if (video.currentTime >= streams[i].endSeconds - .02) setPosition(i, 0); return;} // Plain clip preview remains available without a validated clock.
      if (intent && selected().includes(i)) return;
      if (!selected().includes(i)) master = i;
      const position = clamp(episodeTime(streams[i], video.currentTime), 0, timeline.endSeconds);
      const time = position >= timeline.endSeconds - EPS ? 0 : position;
      seek(time, true);
    }, listeners);
    video.addEventListener('pause', () => {
      if (ignoredPauses.get(i)) {const count = ignoredPauses.get(i) - 1; if (count) ignoredPauses.set(i, count); else ignoredPauses.delete(i); return;}
      if (dead) return;
      if (timeline && intent && selected().includes(i)) {publish(episodeTime(streams[master], videos[master].currentTime)); stop();}
    }, listeners);
    video.addEventListener('ratechange', () => {
      if (!timeline || !selected().includes(i) || !finite(video.playbackRate) || video.playbackRate === rate) return;
      rate = clamp(video.playbackRate, .25, 2); selected().forEach(j => {videos[j].playbackRate = rate;}); notify();
    }, listeners);
    video.addEventListener('seeking', () => {
      if (dead) return;
      if (targets.has(i) && Math.abs(targets.get(i) - video.currentTime) <= .03) return;
      targets.delete(i);
      if (timeline) {
        if (!selected().includes(i)) return;
        seek(episodeTime(streams[i], video.currentTime), intent);
      } else {
        const bounded = clamp(video.currentTime, streams[i].startSeconds, Math.min(streams[i].endSeconds - EPS, video.duration));
        if (bounded !== video.currentTime) {targets.set(i, bounded); video.currentTime = bounded;}
      }
    }, listeners);
    video.addEventListener('seeked', () => {targets.delete(i); if (intent) resume();}, listeners);
    for (const event of ['canplay', 'loadeddata']) video.addEventListener(event, () => {if (!dead) {notify(); if (intent) resume();}}, listeners);
    video.addEventListener('waiting', () => {if (timeline && selected().includes(i)) suspend();}, listeners);
    video.addEventListener('error', () => {failures[i] = true; if (timeline && selected().includes(i)) stop('Some videos are unavailable. Refresh links or link only the master video.', 'error'); else notify();}, listeners);
    video.addEventListener('ended', () => {if (timeline && selected().includes(i)) stop('A video ended before the episode. Linked playback stopped.', 'error');}, listeners);
    video.addEventListener('timeupdate', () => {
      if (dead) return;
      if (!timeline && video.currentTime >= streams[i].endSeconds) {video.pause(); setPosition(i, Math.max(0, streams[i].endSeconds - streams[i].startSeconds - EPS));}
      if (timeline && i === master && status === 'playing') publish(episodeTime(streams[i], video.currentTime));
    }, listeners);
  });
  return {
    snapshot, play, pause:() => stop(), seek:value => seek(value, false),
    setTimeline(result) {
      const previousTime = ready[master] ? Math.max(0, episodeTime(streams[master], videos[master].currentTime)) : current;
      stop(); timeline = playbackTimeline(result, sample, streams); current = timeline ? clamp(previousTime, 0, timeline.endSeconds) : previousTime;
      status = timeline ? 'paused' : 'unavailable'; reason = result && !timeline ? 'The time mapping did not pass validation. Video and curves remain available independently.' : 'Load curves to enable linked video and signal playback.';
      if (timeline) {reason = ''; selected().forEach(i => setPosition(i, current)); onTime(current);}
      notify();
    },
    setMaster(index) {if (!Number.isInteger(index) || index < 0 || index >= videos.length || dead) return; stop(); master = index; if (timeline) seek(current); notify();},
    setAll(value) {stop(); all = !!value; if (timeline) seek(current); notify();},
    setRate(value) {if (![.25,.5,1,1.5,2].includes(value) || dead) return; rate = value; selected().forEach(i => {videos[i].playbackRate = rate;}); notify();},
    dispose() {stop(); dead = true; abort.abort(); targets.clear(); ignoredPauses.clear(); clearStall(); cancelTick();},
  };
}

export function mountReaderPlayback(root, {sample, streams, videos, escapeHtml:esc, onTime}) {
  root.innerHTML = html`<div class="reader-playback-heading"><div><span class="eyebrow">Episode Playback</span><h4>Video & signal playback</h4></div><span class="tag blue">Metadata time alignment</span></div><p class="preview-hint">Playback follows each video's episode offset. Browser alignment is best effort, not verified hardware synchronization or frame-level PTS alignment.</p><div class="reader-playback-controls"><button type="button" class="primary-button" data-playback-play disabled>Play</button><button type="button" class="ghost-button" data-playback-pause disabled>Pause</button><label><span>Master video</span><select data-playback-master>${streams.map((stream,i) => html`<option value="${i}">${esc(stream.name || stream.key)}</option>`).join('')}</select></label><label><span>Speed</span><select data-playback-rate><option value="0.25">0.25×</option><option value="0.5">0.5×</option><option value="1" selected>1×</option><option value="1.5">1.5×</option><option value="2">2×</option></select></label><label class="reader-playback-all"><input type="checkbox" data-playback-all checked/><span>Link all videos</span></label></div><label class="reader-playback-timeline"><span>Episode timeline</span><input type="range" min="0" max="0" step="0.001" value="0" data-playback-time disabled aria-label="Episode timeline"/><output data-playback-clock>0.000 / 0.000 s</output></label><p data-playback-status role="status" aria-live="polite"></p>`;
  const $ = selector => root.querySelector(selector), controller = new AbortController();
  const playback = createPlaybackController({sample, streams, videos, onTime, onChange(state) {
    const active = state.available && state.ready;
    $('[data-playback-play]').disabled = !active || state.playing;
    $('[data-playback-pause]').disabled = !state.available;
    $('[data-playback-time]').disabled = !active;
    $('[data-playback-time]').max = String(state.endSeconds);
    $('[data-playback-time]').value = String(state.currentTime);
    $('[data-playback-clock]').textContent = `${state.currentTime.toFixed(3)} / ${state.endSeconds.toFixed(3)} s`;
    $('[data-playback-master]').value = String(state.master);
    $('[data-playback-rate]').value = String(state.rate);
    $('[data-playback-status]').dataset.playbackState = state.status;
    setText($('[data-playback-status]'), state.reason || (state.status === 'playing' ? 'Playing in sync' : state.status === 'ended' ? 'At the episode\'s final frame' : state.available ? 'Paused. Move the timeline or click a curve to seek.' : 'Load curves to enable linked video and signal playback.'));
    videos.forEach((video,i) => video.parentElement?.classList.toggle('reader-master-stream', i === state.master));
  }});
  root.addEventListener('click', event => {if (event.target.closest('[data-playback-play]')) playback.play(); if (event.target.closest('[data-playback-pause]')) playback.pause();}, {signal:controller.signal});
  root.addEventListener('input', event => {if (event.target.matches('[data-playback-time]')) playback.seek(Number(event.target.value));}, {signal:controller.signal});
  root.addEventListener('change', event => {
    if (event.target.matches('[data-playback-master]')) playback.setMaster(Number(event.target.value));
    if (event.target.matches('[data-playback-rate]')) playback.setRate(Number(event.target.value));
    if (event.target.matches('[data-playback-all]')) playback.setAll(event.target.checked);
  }, {signal:controller.signal});
  playback.setTimeline(null);
  return {...playback, dispose() {controller.abort(); playback.dispose();}};
}
