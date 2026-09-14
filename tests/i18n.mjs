import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { zhCN } from '../apps/web/locales/zh-CN.js';
import { DEFAULT_LOCALE, LOCALE_STORAGE_KEY, getLocale, readLocale, normalizeLocale, setLocale, translate, html, markup, ui } from '../apps/web/i18n.js';
import { centers } from '../packages/shared/src/catalog.mjs';
import { renderDatasetActions, renderDatasetName } from '../apps/web/dataset-actions.js';

assert.equal(DEFAULT_LOCALE, 'en');
assert.equal(getLocale(), 'en');
assert.equal(readLocale(), 'en');
assert.equal(normalizeLocale('fr'), 'en');
assert.equal(readLocale({getItem(){throw Error('blocked');}}), 'en');
const values = new Map();
const storage = {getItem:key=>values.get(key), setItem:(key,value)=>values.set(key,value)};
assert.deepEqual(setLocale('zh-CN', {storage}), {locale:'zh-CN',saved:true});
assert.equal(values.get(LOCALE_STORAGE_KEY), 'zh-CN');
assert.equal(readLocale(storage), 'zh-CN');
assert.equal(translate('Scene Center'), zhCN['Scene Center']);
assert.deepEqual(setLocale('en', {storage}), {locale:'en',saved:true});
assert.equal(readLocale(storage), 'en');
assert.equal(setLocale('zh-CN',{storage:{setItem(){throw Error('blocked');}}}).saved, false);
assert.throws(()=>setLocale('fr',{storage}), /Unsupported/);
setLocale('en', {persist:false});
for(const center of centers) for(const key of ['name','actionLabel','assistantName']) assert.ok(zhCN[center[key]], `${center.id}.${key} must be translated`);

const visible = value => value.replace(/<!--[\s\S]*?-->/g, '');
const dataName = zhCN.Delete;
assert.equal(visible(html`<button data-action="delete">Delete</button>`), '<button data-action="delete">Delete</button>');
assert.match(markup('<input placeholder="Enter a name">'), /data-i18n-placeholder/);
assert.match(html`<option value="draft">Draft</option>`, /value="draft"/);
assert.match(visible(html`<option value="draft">Draft</option>`), />Draft</);
assert.equal(visible(html`<code>Delete</code><pre>Scene Center</pre><textarea>Cancel</textarea>`), '<code>Delete</code><pre>Scene Center</pre><textarea>Cancel</textarea>');
assert.equal(visible(html`<b>${dataName}</b>`), `<b>${dataName}</b>`, 'business data matching a translation key must remain untouched');
assert.match(visible(html`<button aria-label="View details for ${'A &amp; B'} ${'v1'}">Details</button>`), /aria-label="View details for A &amp; B v1"/);
assert.doesNotMatch(ui('View details for {0} {1}','--><script>bad</script>','v1'), /<script>/);
assert.match(ui('View details for {0} {1}','--><script>bad</script>','v1'), /&lt;script&gt;/);
const dataset={id:'data-1',name:dataName,version:'v1'};
assert.ok(visible(renderDatasetName(dataset)).includes(`>${dataName}</button>`));
assert.match(visible(renderDatasetActions(dataset)), />Preview<\/button>/);
assert.match(visible(renderDatasetActions(dataset)), />Process<\/button>/);
setLocale('zh-CN', {persist:false});
assert.ok(visible(renderDatasetActions(dataset)).includes(`>${zhCN.Preview}</button>`));
assert.ok(visible(renderDatasetName(dataset)).includes(`>${dataName}</button>`));
assert.match(html`<option value="draft">Draft</option>`, /value="draft"/);
assert.ok(visible(html`<option value="draft">Draft</option>`).includes(zhCN.Draft));
assert.equal(translate(zhCN.Draft, 'en'), 'Draft');

const source = await readFile('apps/web/index.html','utf8');
assert.match(source, /<html lang="en">/);
assert.match(source, /data-locale-select/);
assert.doesNotMatch(source, /\p{Script=Han}/u);
for (const [key,value] of Object.entries(zhCN)) {
  assert.ok(key && value, 'no empty translation');
  assert.doesNotMatch(key, /\p{Script=Han}/u);
  assert.deepEqual([...value.matchAll(/\{\d+\}/g)].map(m=>m[0]).sort(), [...key.matchAll(/\{\d+\}/g)].map(m=>m[0]).sort(), `preserve interpolation parameters: ${key}`);
}
console.log(`Language defaults, persistence, fallback, safe interpolation and ${Object.keys(zhCN).length} Simplified Chinese messages verified.`);
