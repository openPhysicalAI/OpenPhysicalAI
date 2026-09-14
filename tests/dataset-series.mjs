import assert from 'node:assert/strict';
import {readFile} from 'node:fs/promises';
import {setLocale} from '../apps/web/i18n.js';
import {seriesFeatures, normalizeSeries, normalizeSeriesTimeline, combineSeriesResults, plotGeometry, nearestSeriesPoint, formatSeriesNumber, renderSeriesControls, renderSeriesResult, renderPointInspection, mountDatasetSeries} from '../apps/web/dataset-series.js';

const esc = value => String(value ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;').replaceAll("'", '&#39;');
setLocale('en', {persist:false});
const features = {
  'observation.state':{dtype:'float32', shape:[3]}, action:{dtype:'float64', shape:[1]},
  'action.gripper':{dtype:'int32', shape:[]}, 'observation.state.pose':{dtype:'float32', shape:[64]},
  'observation.images.camera':{dtype:'video', shape:[480,640,3]},
  timestamp:{dtype:'float32', shape:[]}, episode_index:{dtype:'int64', shape:[1]},
  'observation.state.tooWide':{dtype:'float32', shape:[65]}, 'action.matrix':{dtype:'float32',shape:[4,4]},
  'action.text':{dtype:'string',shape:[1]}, 'actionbad':{dtype:'float32',shape:[1]},
};
assert.deepEqual(seriesFeatures(features).map(feature => feature.key), ['observation.state', 'action', 'action.gripper', 'observation.state.pose']);
assert.deepEqual(seriesFeatures(null), []);
const raw = {
  episodeIndex:12,
  features:[{key:'observation.state', dtype:'float32',dimensions:3,names:['shoulder','elbow','wrist'],unit:null}],
  points:[{frameIndex:0,timestamp:0},{frameIndex:9,timestamp:.3},{frameIndex:99,timestamp:3.3}],
  series:[
    {key:'observation.state', dimension:0, label:'shoulder', unit:null, values:[1,3,2]},
    {key:'observation.state', dimension:1, label:'elbow', unit:'rad', values:[2,null,4]},
    {key:'observation.state', dimension:2, label:'wrist', unit:null, values:[NaN,Infinity,-Infinity]},
  ],
  sampling:{method:'uniform',matchedRows:100,returnedPoints:3,partial:false},
  source:{key:'data/chunk-000/file-000.parquet',etag:'test',indexKey:'meta/episodes/chunk-000/file-000.parquet',indexEtag:'index-test',metadataDigest:'metadata-test',bytesRead:1024,objectBytes:1_000_000,rangeRequests:2},
  timeline:{status:'ready',basis:'lerobot_episode_timestamps',startSeconds:0,endSeconds:3.3,fps:30,streams:[{name:'observation.images.left',key:'videos/chunk-000/left/file-000.mp4',startSeconds:300,endSeconds:303.333333}],synchronizationVerified:false},
  warnings:[], readOnly:true,
};
const result = normalizeSeries(raw, {episodeIndex:12,key:'observation.state'});
assert.deepEqual(result.series[2].values, [null,null,null]);
assert.equal(result.series[0].unit, '');
assert.throws(() => normalizeSeries(raw, {episodeIndex:13}), /does not match/);
assert.throws(() => normalizeSeries(raw, {key:'action'}), /dimensions/);
assert.throws(() => normalizeSeries({...raw,points:[]}), /no sample points/);
assert.throws(() => normalizeSeries({...raw,points:Array(513).fill(raw.points[0])}), /exceeds/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:0,timestamp:null}]}), /timestamps/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:0,timestamp:NaN}]}), /timestamps/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:0,timestamp:2},{frameIndex:1,timestamp:1}]}), /timestamps/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:-1,timestamp:0}]}), /frame indices/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:0,timestamp:-1}]}), /timestamps/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:0,timestamp:1},{frameIndex:1,timestamp:1}]}), /timestamps/);
assert.throws(() => normalizeSeries({...raw,points:[{frameIndex:1,timestamp:0},{frameIndex:1,timestamp:1}]}), /frame indices/);
assert.throws(() => normalizeSeries({...raw,series:[{...raw.series[0],values:[1]}]}), /dimensions/);
assert.throws(() => normalizeSeries({...raw,series:[{...raw.series[0],values:[1,'3',null]}]}), /dimensions/);
assert.throws(() => normalizeSeries(raw, {maxPoints:2}), /exceeds/);
assert.throws(() => normalizeSeries(raw, {dimensions:4}), /dimensions/);
assert.throws(() => normalizeSeries({...raw,series:[raw.series[0],raw.series[0]]}), /dimensions/);
assert.throws(() => normalizeSeries({...raw,series:[{...raw.series[0],dimension:64}]}), /dimensions/);
assert.throws(() => normalizeSeries({...raw,sampling:{...raw.sampling,matchedRows:2}}), /sampling evidence/);
assert.throws(() => normalizeSeries({...raw,sampling:{...raw.sampling,method:'interpolated'}}), /sampling evidence/);
assert.throws(() => normalizeSeries({...raw,sampling:{...raw.sampling,returnedPoints:256}}), /sampling evidence/);
assert.throws(() => normalizeSeries({...raw,sampling:{...raw.sampling,method:'full'}}), /sampling evidence/);
assert.throws(() => normalizeSeries({...raw,points:raw.points.map(point => ({...point,frameIndex:point.frameIndex+1}))}), /sampling evidence/);
assert.equal(result.timeline.status, 'ready');
assert.equal(result.timeline.synchronizationVerified, false, 'timeline mapping does not claim sensor-level synchronization');
assert.equal(normalizeSeries({...raw,timeline:undefined}).timeline.status, 'unsupported', 'standalone curves still work without timing');
for (const bad of [null, {...raw.timeline,basis:'guessed_fps'}, {...raw.timeline,startSeconds:1}, {...raw.timeline,endSeconds:5}, {...raw.timeline,fps:0}, {...raw.timeline,streams:[]}, {...raw.timeline,streams:[{...raw.timeline.streams[0],key:'../other.mp4'}]}, {...raw.timeline,streams:[{...raw.timeline.streams[0],key:'https://example.com/other.mp4'}]}, {...raw.timeline,streams:[{...raw.timeline.streams[0],endSeconds:301}]}, {...raw.timeline,streams:[raw.timeline.streams[0],raw.timeline.streams[0]]}]) assert.equal(normalizeSeriesTimeline(bad,result.points,result.sampling).status, 'unsupported');
assert.equal(normalizeSeriesTimeline(raw.timeline,result.points,{...result.sampling,partial:true}).status, 'unsupported');
const actionRaw = {...raw,series:[{...raw.series[0],key:'action'}]};
const action = normalizeSeries(actionRaw,{key:'action',dimensions:1});
const combined = combineSeriesResults(result,action);
assert.equal(combined.series.length,4);
assert.equal(combined.source.bytesRead,2048);
assert.equal(combined.source.reads.length,2);
for (const field of ['key','etag','indexKey','indexEtag','metadataDigest']) {
  assert.throws(() => combineSeriesResults(result,{...action,source:{...action.source,[field]:'different'}}));
  assert.throws(() => combineSeriesResults({...result,source:{...result.source,[field]:undefined}}, {...action,source:{...action.source,[field]:undefined}}));
}
assert.throws(() => combineSeriesResults(result,{...action,points:action.points.map((point,index) => index === 1 ? {...point,timestamp:.31} : point)}));
assert.throws(() => combineSeriesResults(result,{...action,timeline:{...action.timeline,streams:[{...action.timeline.streams[0],startSeconds:1}]}}));
assert.throws(() => combineSeriesResults(result,result), 'duplicate feature sets must not merge');
assert.throws(() => combineSeriesResults({...result,series:Array(64).fill(result.series[0])},action), 'combined dimensional budget must be enforced');

const plot = plotGeometry(result.points, result.series[0].values);
assert.equal((plot.path.match(/M/g) || []).length, 1);
assert.equal((plot.path.match(/L/g) || []).length, 2);
assert.ok(plot.coordinates[1].x - plot.coordinates[0].x < (plot.coordinates[2].x - plot.coordinates[0].x) / 4, 'x position follows actual timestamp spacing, not row spacing');
const gaps = plotGeometry(result.points, result.series[1].values);
assert.equal((gaps.path.match(/M/g) || []).length, 2);
assert.doesNotMatch(gaps.path, /L/, 'null gaps must not be bridged');
assert.equal(gaps.coordinates[1].y, null);
assert.equal(plotGeometry(result.points, result.series[2].values).path, '');
assert.doesNotMatch(plotGeometry(result.points, [1e308,1e308,-1e308]).path, /NaN|Infinity/);
assert.doesNotMatch(plotGeometry([{frameIndex:1,timestamp:2}], [2]).path, /NaN|Infinity/);
assert.equal(nearestSeriesPoint(result.points, .1), 1);
assert.equal(nearestSeriesPoint(result.points, 20), 2);
assert.equal(nearestSeriesPoint(result.points, -1), 0);
assert.equal(nearestSeriesPoint(result.points, NaN), 0);
assert.equal(formatSeriesNumber(null), '—');
assert.equal(formatSeriesNumber(Infinity), '—');
assert.equal(formatSeriesNumber(0), '0');
assert.equal(formatSeriesNumber(.00001), '1.000e-5');

let output = renderSeriesControls(seriesFeatures(features), esc);
assert.match(output, /Load state \/ action curves/);
assert.match(output, /data-series-load-both/);
assert.doesNotMatch(output.replace(/<!--.*?-->/g, ''), /[\u4e00-\u9fff]/);
output = renderSeriesResult(result, [0,1,2], 1, esc);
assert.match(output, /Uniform sampling/);
assert.match(output, /3 of 100 source rows shown/);
assert.match(output, /Unit not declared/);
assert.match(output, /No finite values/);
assert.match(output, /Source timestamp \(s\)/);
assert.match(output, /videoSynchronizationVerified/);
assert.match(output, /type="range"/);
assert.match(output, /aria-label="Select sample point"/);
assert.doesNotMatch(output.replace(/<!--.*?-->/g, ''), /[\u4e00-\u9fff]/);
assert.match(renderSeriesResult({...result, sampling:{...result.sampling,partial:true}}, [0], 0, esc), /partial read/);
assert.match(renderSeriesResult({...result, sampling:{...result.sampling,method:'full'}}, [0], 0, esc), /Full episode read/);
assert.match(renderPointInspection(result, [1], 1, esc), /<td>—<\/td>/);
assert.match(renderPointInspection(result, [0], 1, esc), /<td>3<\/td>/);
assert.match(renderPointInspection(result, [0], 1, esc, .4), /data-series-playback-time/);
assert.match(renderPointInspection(result, [0], 1, esc, .4), /0.4/);
assert.match(renderPointInspection(result, [0], 1, esc, .4), /0.3/, 'playback and nearest sampled timestamps must remain distinct');
const malicious = normalizeSeries({...raw,series:[{...raw.series[0],label:'<script>alert(1)</script>',unit:'" onload="alert(1)'}],warnings:['<img src=x onerror=x>'],source:{key:'<script>bad</script>'}});
output = renderSeriesResult(malicious, [0], 0, esc);
assert.doesNotMatch(output, /<script>|<img|unit="/);
assert.match(output, /&lt;script&gt;/);
assert.match(renderSeriesControls([{key:'action.<script>',dimensions:1}], esc), /action.&lt;script&gt;/);
setLocale('zh-CN', {persist:false});
assert.match(renderSeriesControls(seriesFeatures(features), esc), /\u72b6\u6001\u4e0e\u52a8\u4f5c\u66f2\u7ebf/);
assert.match(renderSeriesResult(result, [0], 0, esc), /\u5747\u5300\u62bd\u6837/);

// Lifecycle constraints stay explicit: no automatic data reads; every panel owns abort/stale guards.
const source = await readFile('apps/web/dataset-series.js', 'utf8');
assert.match(source, /pending\?\.abort\(\)/);
assert.match(source, /token !== generation/);
assert.match(source, /signal:pending.signal/);
assert.match(source, /columns:\[key\]/);
assert.match(source, /controller\.abort\(\)/);
assert.doesNotMatch(source, /new Function|eval\(/);
const reader = await readFile('apps/web/dataset-reader.js', 'utf8');
assert.match(reader, /cleanups\.push\(\(\) => series\.dispose\(\)(?:,|\))/);
const styles = await readFile('apps/web/styles.css', 'utf8');
assert.match(styles, /\.reader-samples-layout > main\s*\{[^}]*min-width:\s*0/, 'large signal content must not widen the grid column');
assert.match(styles, /\.reader-series-inspection table\s*\{[^}]*min-width:\s*0[^}]*table-layout:\s*fixed/, 'sample details must override the global 690px table minimum');

// Exercise the real async controller with a minimal panel host (not a browser snapshot).
setLocale('en', {persist:false});
const nodes = new Map();
for (const name of ['feature','budget','load','load-both','result','status','point','inspection']) nodes.set(`[data-series-${name}]`, {
  dataset:{}, disabled:false, value:name === 'feature' ? 'observation.state' : name === 'budget' ? '256' : '', innerHTML:'', textContent:'',
  attributes:{}, setAttribute(key,value) {this.attributes[key] = value;},
  replaceChildren() {this.innerHTML = '';},
  closest(selector) {return ['load','load-both'].includes(name) && [`[data-series-${name}]`,'button'].includes(selector) ? this : null;},
  matches(selector) {return selector.split(',').includes(`[data-series-${name}]`);},
});
const crosshair = {attributes:{},setAttribute(key,value) {this.attributes[key] = value;}};
const marker = {...crosshair,attributes:{},toggleAttribute() {}};
const chart = {dataset:{seriesChart:'0'},getBoundingClientRect:() => ({left:0,width:560}),closest:selector => selector === '[data-series-chart]' ? chart : null,querySelector:selector => selector === '[data-series-crosshair]' ? crosshair : selector === '[data-series-marker]' ? marker : null};
const listeners = new Map();
const panel = {
  innerHTML:'', querySelector:selector => nodes.get(selector), querySelectorAll:selector => selector === '[data-series-chart]' ? [chart] : [],
  addEventListener(event, fn, options) {listeners.set(event, {fn,signal:options.signal});},
};
const requests = [];
const timelines = [], seeks = [];
const api = (path, options) => new Promise((resolve,reject) => requests.push({path, options, resolve, reject}));
const view = mountDatasetSeries(panel, {datasetId:'data-example@1',episodeIndex:12,cursor:'trusted-cursor',features,api,escapeHtml:esc,onTimeline:result => timelines.push(result),onSeek:timestamp => seeks.push(timestamp)});
const emit = (event, target, extra = {}) => {const listener = listeners.get(event); if (!listener.signal.aborted) listener.fn({target,...extra});};
const flush = () => new Promise(resolve => setImmediate(resolve));
assert.equal(requests.length, 0, 'mount must not fetch numerical columns');
assert.deepEqual(timelines,[null], 'mount invalidates any previous timeline');
view.setPlaybackTime(.3);
assert.equal(seeks.length,0);
emit('click', nodes.get('[data-series-load]'));
assert.equal(requests.length, 1);
assert.deepEqual(JSON.parse(requests[0].options.body), {episodeIndex:12,cursor:'trusted-cursor',maxPoints:256,columns:['observation.state']});
assert.match(requests[0].path, /data-example%401\/reader\/series$/);
nodes.get('[data-series-feature]').value = 'action';
emit('change', nodes.get('[data-series-feature]'));
assert.equal(requests[0].options.signal.aborted, true);
assert.equal(requests.length, 1, 'changing feature must not fetch automatically');
assert.equal(timelines.at(-1),null);
emit('click', nodes.get('[data-series-load]'));
assert.equal(requests.length, 2);
requests[0].resolve(raw);
await new Promise(resolve => setImmediate(resolve));
assert.equal(nodes.get('[data-series-result]').innerHTML, '', 'stale result must not replace newer pending request');
assert.match(nodes.get('[data-series-status]').textContent, /Reading/);
requests[1].resolve(actionRaw);
await new Promise(resolve => setImmediate(resolve));
assert.match(nodes.get('[data-series-result]').innerHTML, /Uniform sampling/);
assert.equal(nodes.get('[data-series-load]').disabled, false);
assert.equal(timelines.at(-1).timeline.status,'ready');
view.setPlaybackTime(.4);
assert.equal(seeks.length,0, 'programmatic playback updates must never seek recursively');
assert.equal(nodes.get('[data-series-point]').value,'1');
assert.match(nodes.get('[data-series-inspection]').innerHTML,/0.4/);
assert.match(nodes.get('[data-series-inspection]').innerHTML,/0.3/);
assert.notEqual(crosshair.attributes.x1,marker.attributes.cx, 'actual playback crosshair stays distinct from sampled marker');
view.setPlaybackTime(Infinity);
assert.equal(nodes.get('[data-series-point]').value,'1');
emit('pointermove',chart,{clientX:540});
assert.equal(nodes.get('[data-series-point]').value,'2');
assert.equal(seeks.length,0, 'hover inspects without repositioning videos');
emit('click',chart,{clientX:540});
assert.deepEqual(seeks,[3.3]);
nodes.get('[data-series-point]').value='1';
emit('input',nodes.get('[data-series-point]'));
assert.deepEqual(seeks,[3.3,.3]);
view.setPlaybackTime(-2);
assert.equal(nodes.get('[data-series-point]').value,'0');
view.setPlaybackTime(9999);
assert.equal(nodes.get('[data-series-point]').value,'2');
emit('click', nodes.get('[data-series-load]'));
assert.equal(requests.length, 3);
requests[2].reject(new Error('bounded read test failure'));
await new Promise(resolve => setImmediate(resolve));
assert.match(nodes.get('[data-series-status]').textContent, /bounded read test failure/);
assert.equal(nodes.get('[data-series-result]').innerHTML, '', 'failed read cannot leave an old chart labelled as current');
assert.equal(nodes.get('[data-series-load]').disabled, false);
// Two-feature reads are sequential, separately bounded, and publish one atomic combined result.
emit('click', nodes.get('[data-series-load-both]'));
assert.equal(requests.length,4);
assert.deepEqual(JSON.parse(requests[3].options.body).columns,['observation.state']);
requests[3].resolve(raw);
await flush();
assert.equal(requests.length,5);
assert.deepEqual(JSON.parse(requests[4].options.body).columns,['action']);
assert.equal(nodes.get('[data-series-result]').innerHTML,'', 'first half must not appear as a completed combined read');
assert.equal(timelines.at(-1),null);
nodes.get('[data-series-budget]').value='512';
emit('change',nodes.get('[data-series-budget]'));
assert.equal(requests[4].options.signal.aborted,true);
requests[4].resolve(actionRaw);
await flush();
assert.equal(timelines.at(-1),null, 'stale second response cannot reactivate playback');
assert.equal(nodes.get('[data-series-result]').innerHTML,'');
emit('click',nodes.get('[data-series-load-both]'));
requests[5].resolve(raw);
await flush();
requests[6].resolve({...actionRaw,source:{...actionRaw.source,etag:'changed'}});
await flush();
assert.equal(timelines.at(-1),null);
assert.equal(nodes.get('[data-series-result]').innerHTML,'', 'mismatched sources cannot be displayed as simultaneous curves');
assert.equal(nodes.get('[data-series-load-both]').disabled,false);
emit('click',nodes.get('[data-series-load-both]'));
requests[7].resolve(raw);
await flush();
requests[8].resolve(actionRaw);
await flush();
assert.equal(timelines.at(-1).series.length,4);
assert.equal((nodes.get('[data-series-result]').innerHTML.match(/data-series-chart=/g) || []).length,3, 'default dimensions include two state and one scalar action');
assert.match(nodes.get('[data-series-result]').innerHTML,/data-series-chart="3"/);
// Standalone curves with missing mappings must not seek the video.
emit('click',nodes.get('[data-series-load]'));
requests[9].resolve({...actionRaw,timeline:undefined});
await flush();
assert.equal(timelines.at(-1).timeline.status,'unsupported');
const beforeUnsupportedSeeks = seeks.length;
emit('click',chart,{clientX:540});
assert.equal(seeks.length,beforeUnsupportedSeeks);
emit('click', nodes.get('[data-series-load]'));
const before = nodes.get('[data-series-status]').textContent;
view.dispose();
assert.equal(requests[10].options.signal.aborted, true);
assert.equal(timelines.at(-1),null);
const callbacksAfterDispose = timelines.length;
view.dispose();
view.setPlaybackTime(.5);
assert.equal(timelines.length,callbacksAfterDispose,'dispose is idempotent');
requests[10].resolve(actionRaw);
await new Promise(resolve => setImmediate(resolve));
assert.equal(nodes.get('[data-series-status]').textContent, before);
assert.equal(nodes.get('[data-series-result]').innerHTML, '', 'disposed panel must ignore eventual response');
console.log('Dataset curves UI contracts passed: bounded signals, validated timeline mapping, sequential same-version state/action reads, playback/sample distinction, no hover seek, stale-request/disposal guards');
