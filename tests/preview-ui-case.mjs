// Optional live UI acceptance. Requires Playwright + Chrome and a registered EgoDemo.
// Uses the platform UI exclusively; rejects business-mutating requests.
import assert from 'node:assert/strict';
import { mkdtemp } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { pathToFileURL } from 'node:url';

const id = process.env.OPA_DATASET_ID;
assert.ok(id, 'Set OPA_DATASET_ID to the registered EgoDemo dataset ID.');
const modulePath = process.env.OPA_PLAYWRIGHT_MODULE;
const { chromium } = await import(modulePath ? pathToFileURL(modulePath).href : 'playwright');
const browser = await chromium.launch({channel:'chrome', headless:true});
const artifacts = await mkdtemp(join(tmpdir(), 'opa-preview-ui-'));
const page = await browser.newPage({viewport:{width:1440,height:1000}});
page.setDefaultTimeout(60000);
const errors = [], forbidden = [];
page.on('pageerror', e => errors.push(e.name));
await page.route('**/api/**', async route => {
  const request=route.request(), path=new URL(request.url()).pathname;
  if (!['GET','OPTIONS'].includes(request.method()) && !/\/preview\/(media|metadata|document)$/.test(path)) {
    forbidden.push(path); return route.abort();
  }
  return route.continue();
});
try {
  await page.goto(process.env.OPA_WEB_URL || 'http://127.0.0.1:4173/');
  await page.getByRole('button',{name:'DB Data Center',exact:true}).click();
  await page.locator(`[data-action="preview-dataset"][data-dataset-id="${id}"]`).click();
  await page.getByRole('button',{name:'EgoRaw directory',exact:true}).click();
  await page.locator('[data-entries] [data-directory]').first().click();
  await page.getByRole('button',{name:'Preview clip',exact:true}).first().click();
  await page.waitForFunction(() => document.querySelectorAll('video').length===1 && document.querySelector('video').readyState>=2);
  await page.getByLabel('Compare two videos',{exact:true}).check();
  await page.getByLabel('Linked playback',{exact:true}).check();
  await page.waitForFunction(() => document.querySelectorAll('video').length===2 && [...document.querySelectorAll('video')].every(v=>v.readyState>=2 && v.videoWidth>0));
  await page.getByRole('button',{name:'Play',exact:true}).click();
  await page.waitForFunction(() => [...document.querySelectorAll('video')].every(v=>!v.paused && v.currentTime>0));
  await page.getByRole('button',{name:'Pause',exact:true}).click();
  await page.locator('[data-rate]').selectOption('1.5');
  await page.locator('[data-timeline]').press('Home');
  await page.locator('[data-timeline]').press('PageUp');
  await page.getByRole('button',{name:'Refresh links',exact:true}).click();
  await page.waitForFunction(() => [...document.querySelectorAll('video')].every(v=>v.readyState>=2 && v.paused && v.playbackRate===1.5 && v.currentTime>0));
  await page.locator('[data-metadata-select]').selectOption('1');
  await page.getByText('Original intrinsics',{exact:true}).waitFor();
  const desktop=await page.evaluate(() => {
    const browser=document.querySelector('.ep-browser').getBoundingClientRect();
    const detail=document.querySelector('.ep-detail').getBoundingClientRect();
    const dialog=document.querySelector('#dataset-preview-dialog');
    return {sideBySide:detail.left>=browser.right,overflow:dialog.scrollWidth>dialog.clientWidth};
  });
  assert.equal(desktop.sideBySide,true); assert.equal(desktop.overflow,false);
  await page.locator('#dataset-preview-title').scrollIntoViewIfNeeded();
  await page.screenshot({path:join(artifacts,'desktop.png')});
  for (const width of [639,375]) {
    await page.setViewportSize({width,height:900});
    await page.getByRole('button',{name:'Preview clip',exact:true}).first().click();
    await page.getByLabel('Compare two videos',{exact:true}).check();
    await page.getByLabel('Linked playback',{exact:true}).check();
    await page.waitForFunction(() => document.querySelectorAll('video').length===2 && [...document.querySelectorAll('video')].every(v=>v.readyState>=2));
    await page.getByRole('button',{name:'Expand directory',exact:true}).waitFor();
    assert.equal(await page.locator('[data-browser-body]').isVisible(),false);
    assert.equal(await page.locator('#dataset-preview-dialog').evaluate(el=>el.scrollWidth>el.clientWidth),false);
    await page.locator('#dataset-preview-title').scrollIntoViewIfNeeded();
    await page.screenshot({path:join(artifacts,`narrow-${width}.png`)});
    await page.getByRole('button',{name:'Expand directory',exact:true}).click();
  }
  await page.getByRole('button',{name:'Dataset root',exact:true}).click();
  await page.locator('[data-json="README_zh.md"]').click();
  await page.waitForFunction(() => document.querySelector('[data-raw]').textContent.length>0);
  assert.equal(await page.locator('[data-playback]').isVisible(),false);
  assert.equal(await page.locator('.ep-raw').getAttribute('open'),'');
  await page.getByRole('button',{name:'Close preview',exact:true}).click();
  assert.equal(await page.locator('#dataset-preview-dialog').evaluate(el=>el.open),false);
  assert.deepEqual(errors,[]); assert.deepEqual(forbidden,[]);
  console.log(JSON.stringify({passed:true,widths:[1440,639,375],checks:['dual-video','play-pause','seek','rate-renewal','metadata','collapse','README','close','no-overflow','read-only'],artifacts}));
} finally {
  await browser.close();
}
