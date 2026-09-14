import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {setMaxListeners} from 'node:events';
import {setLocale} from '../apps/web/i18n.js';
import {playbackTimeline, sourceTime, episodeTime, createPlaybackController} from '../apps/web/reader-playback.js';

setMaxListeners(0);
setLocale('en', {persist:false});
const streams = [{key:'a.mp4',name:'left',startSeconds:370,endSeconds:403.1},{key:'b.mp4',name:'right',startSeconds:810,endSeconds:843.1}];
const sample = {episodeIndex:10,fps:30,dataPath:'data.parquet',indexKey:'index.parquet',indexEtag:'index-v1',metadataDigest:'info-v1'};
const result = {episodeIndex:10,source:{key:sample.dataPath,indexKey:sample.indexKey,indexEtag:sample.indexEtag,metadataDigest:sample.metadataDigest},timeline:{status:'ready',basis:'lerobot_episode_timestamps',startSeconds:0,endSeconds:33.0666667,fps:30,streams}};
assert.ok(playbackTimeline(result,sample,streams));
assert.equal(playbackTimeline({...result,timeline:{...result.timeline,startSeconds:1}},sample,streams),null);
assert.equal(playbackTimeline({...result,source:{...result.source,metadataDigest:'changed'}},sample,streams),null);
assert.equal(playbackTimeline({...result,source:{...result.source,indexEtag:'changed'}},sample,streams),null);
assert.equal(playbackTimeline({...result,timeline:{...result.timeline,streams:[streams[0],{...streams[1],startSeconds:370}]}},sample,streams),null);
assert.equal(playbackTimeline({...result,timeline:{...result.timeline,endSeconds:100}},sample,streams),null);
assert.equal(playbackTimeline({...result,episodeIndex:11},sample,streams),null);
assert.equal(playbackTimeline({...result,timeline:{...result.timeline,status:'unsupported'}},sample,streams),null);
assert.equal(sourceTime(streams[1],12.5),822.5);
assert.equal(episodeTime(streams[0],382.5),12.5);

const settle = async () => {for (let i=0;i<6;i++) await Promise.resolve();};
class Media extends EventTarget {
  constructor() {super();this._time=0;this.duration=1000;this.readyState=4;this.paused=true;this.seeking=false;this._rate=1;this.mode='ok';}
  get currentTime(){return this._time;}
  set currentTime(value){this._time=value;this.seeking=true;queueMicrotask(()=>{this.emit('seeking');this.seeking=false;this.emit('seeked');});}
  get playbackRate(){return this._rate;}
  set playbackRate(value){if(value!==this._rate){this._rate=value;queueMicrotask(()=>this.emit('ratechange'));}}
  emit(name){this.dispatchEvent(new Event(name));}
  pause(){if(!this.paused){this.paused=true;queueMicrotask(()=>this.emit('pause'));}}
  play(){if(this.mode==='reject')return Promise.reject(new Error('not allowed'));if(this.mode==='pending')return new Promise(resolve=>{this.finishPlay=()=>{this.paused=false;this.emit('play');resolve();};});if(this.paused){this.paused=false;queueMicrotask(()=>this.emit('play'));}return Promise.resolve();}
}
function fixture(){
  const videos=[new Media(),new Media()],ticks=new Map(),timers=new Map(),times=[],states=[];let id=0;
  const playback=createPlaybackController({sample,streams,videos,onTime:time=>times.push(time),onChange:state=>states.push(state),schedule:fn=>{ticks.set(++id,fn);return id;},unschedule:id=>ticks.delete(id),timer:fn=>{timers.set(++id,fn);return id;},untimer:id=>timers.delete(id)});
  for(const video of videos)video.emit('loadedmetadata');
  return {videos,ticks,timers,times,states,playback,tick(){const entries=[...ticks];ticks.clear();entries.forEach(([,fn])=>fn());}};
}
const f=fixture();await settle();f.playback.setTimeline(result);await settle();
assert.equal(f.videos[0].currentTime,370);assert.equal(f.videos[1].currentTime,810);
f.playback.play();await settle();assert.equal(f.playback.snapshot().status,'playing');assert.ok(f.videos.every(v=>!v.paused));
f.videos[0]._time=380;f.videos[1]._time=820;f.tick();assert.equal(f.times.at(-1),10);
f.playback.pause();await settle();assert.ok(f.videos.every(v=>v.paused));assert.equal(f.playback.snapshot().status,'paused');
f.playback.seek(20);await settle();assert.equal(f.videos[0].currentTime,390);assert.equal(f.videos[1].currentTime,830);assert.equal(f.times.at(-1),20);
f.playback.setRate(2);await settle();assert.ok(f.videos.every(v=>v.playbackRate===2));
// Native video controls are linked, not a competing second clock.
await f.videos[1].play();await settle();assert.equal(f.playback.snapshot().status,'playing');
f.videos[1].pause();await settle();assert.ok(f.videos.every(v=>v.paused));assert.equal(f.playback.snapshot().status,'paused');
f.videos[1].currentTime=815;await settle();assert.equal(f.videos[0].currentTime,375);assert.equal(f.times.at(-1),5);
f.playback.play();await settle();f.videos[1].readyState=1;f.videos[1].emit('waiting');await settle();assert.equal(f.playback.snapshot().status,'buffering');assert.ok(f.videos.every(v=>v.paused));
f.videos[1].readyState=4;f.videos[1].emit('canplay');await settle();assert.equal(f.playback.snapshot().status,'playing');
// Drift correction pauses the group and seeks using each stream's own offset.
f.videos[0]._time=376;f.videos[1]._time=819;f.tick();await settle();assert.equal(f.videos[1].currentTime,816);assert.equal(f.playback.snapshot().status,'playing');
f.playback.seek(result.timeline.endSeconds);await settle();f.playback.play();await settle();assert.equal(f.videos[0].currentTime,370,'explicit replay restarts only when asked');
f.videos[0]._time=sourceTime(streams[0],result.timeline.endSeconds);f.videos[1]._time=sourceTime(streams[1],result.timeline.endSeconds);f.tick();await settle();assert.equal(f.playback.snapshot().status,'ended');assert.ok(f.videos.every(v=>v.paused));
await f.videos[1].play();await settle();assert.equal(f.videos[1].currentTime,810,'native replay at the endpoint also restarts the episode');f.playback.pause();await settle();
f.playback.seek(12);await settle();f.playback.setTimeline(null);f.playback.setTimeline(result);await settle();assert.equal(f.playback.snapshot().currentTime,12,'reloading curves preserves the episode position');
f.videos[1].emit('error');await settle();f.playback.play();assert.equal(f.playback.snapshot().status,'error');
f.playback.setAll(false);await settle();f.playback.play();await settle();assert.equal(f.playback.snapshot().status,'playing','single master can be used if another stream fails');
f.playback.dispose();await settle();assert.equal(f.ticks.size,0);assert.equal(f.timers.size,0);assert.ok(f.videos.every(v=>v.paused));const count=f.times.length;f.videos[0].emit('timeupdate');assert.equal(f.times.length,count);
// Rejected and indefinitely pending play calls fail closed with no orphan media.
const rejected=fixture();await settle();rejected.playback.setTimeline(result);rejected.videos[1].mode='reject';rejected.playback.play();await settle();assert.equal(rejected.playback.snapshot().status,'error');assert.ok(rejected.videos.every(v=>v.paused));rejected.playback.dispose();
const pending=fixture();await settle();pending.playback.setTimeline(result);pending.videos[1].mode='pending';pending.playback.play();await settle();assert.ok(pending.timers.size);[...pending.timers.values()][0]();await settle();assert.equal(pending.playback.snapshot().status,'error');pending.videos[1].finishPlay();await settle();assert.ok(pending.videos.every(v=>v.paused));pending.playback.dispose();
const disposed=fixture();await settle();disposed.playback.setTimeline(result);disposed.videos.forEach(v=>{v.mode='pending';});disposed.playback.play();await settle();disposed.playback.dispose();disposed.videos[0].finishPlay();await settle();assert.ok(disposed.videos.every(v=>v.paused),'one late play promise cannot escape dispose while another remains pending');
const short=fixture();short.videos[0].duration=403.02;short.videos[0].emit('loadedmetadata');await settle();short.playback.setTimeline(result);short.playback.play();await settle();assert.equal(short.playback.snapshot().status,'error');assert.equal(short.timers.size,0,'permanent media-range mismatch is not reported as buffering');short.playback.dispose();
const source=await readFile('apps/web/dataset-reader.js','utf8');assert.match(source,/mountReaderPlayback/);assert.match(source,/onTimeline:clock => playback.setTimeline\(clock\)/);assert.match(source,/onSeek:time => playback.seek\(time\)/);assert.match(source,/series\?\.setPlaybackTime\(time\)/);
assert.match(source,/headerObserver\?\.disconnect\(\)/,'responsive header observation is released with the preview');
const styles=await readFile('apps/web/styles.css','utf8');assert.match(styles,/top: var\(--reader-header-offset, 96px\)/,'sticky media cannot hide under the dialog heading');
console.log('Linked playback tests passed: trusted offsets, controls, seek, buffering, drift, endpoint, stale promises, duration errors and disposal.');
