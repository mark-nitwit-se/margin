import assert from 'node:assert/strict';
import { createHash, webcrypto } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { appWorker } from '../src/swparts.js';

const ORIGIN = 'https://margin.test';
const sha = (text) => createHash('sha256').update(text).digest('hex');
const page = (version) => `<html>${version}</html>`;
const settle = () => new Promise((go) => setTimeout(go, 5));
const never = () => new Promise(() => {});
const pathOf = (key) => {
  const url = new URL(typeof key === 'string' ? key : key.url, ORIGIN);
  return url.pathname + url.search;
};

/** The caches of a browser. `broken` names the calls that fail, `hangs` those that never end. */
function storage() {
  const all = new Map();
  const s = { all, broken: new Set(), hangs: new Set(), made: [] };
  const may = async (call) => {
    if (s.hangs.has(call)) await never();
    if (s.broken.has(call)) throw new DOMException('damaged', 'UnknownError');
  };
  const cache = (name) => ({
    keys: async () => (await may('cache.keys'), [...all.get(name).keys()].map((path) => ({ url: ORIGIN + path }))),
    put: async (key, res) => (await may('put'), void all.get(name)?.set(pathOf(key), { type: res.headers.get('Content-Type'), text: await res.text() })),
    delete: async (key) => (await may('cache.delete'), all.get(name).delete(pathOf(key))),
  });
  const read = (found) => found && new Response(found.text, { headers: { 'Content-Type': found.type } });
  s.caches = {
    has: async (name) => (await may('has'), all.has(name)),
    keys: async () => (await may('keys'), [...all.keys()]),
    delete: async (name) => (await may('delete'), all.delete(name)),
    async open(name) {
      await may('open');
      if (!all.has(name)) all.set(name, new Map()), s.made.push(name);
      return cache(name);
    },
    match: async (key, { cacheName }) => (await may('match'), read(all.get(cacheName)?.get(pathOf(key)))),
  };
  return s;
}

const APP = { '/': page('v1'), '/assets/app-1.js': 'app 1', '/assets/same-1.js': 'same', '/icons/i.png': 'icon' };
const PDFJS = { '/assets/pdf-1.js': 'pdf 1', '/pdfjs/a': 'a', '/pdfjs/b': 'b', '/pdfjs/c': 'c', '/pdfjs/d': 'd', '/pdfjs/e': 'e' };

/** `site` is what the server has. A path that it does not have gives the page, as Margin does. */
function setUp({ version = 'v1', app = APP, viewer = PDFJS, site = { ...app, ...viewer }, disk = storage() } = {}) {
  const net = { site, asked: [], down: false, status: 200, slow: null };
  const waits = [];
  const fetch = async (what) => {
    const path = pathOf(what);
    net.asked.push(path);
    if (net.slow) await net.slow;
    if (net.down) throw new TypeError('Failed to fetch');
    const text = net.site[path] ?? net.site['/'];
    const res = new Response(text, { status: net.status, headers: { 'Content-Type': text === net.site['/'] ? 'text/html' : 'text/plain' } });
    return res;
  };
  const list = (of) => Object.entries(of).map(([path, text]) => [path, sha(text)]);
  const worker = appWorker({ version, files: list(app), viewer: list(viewer), caches: disk.caches, fetch, digest: (b) => webcrypto.subtle.digest('SHA-256', b), wait: (ms) => new Promise((go) => waits.push({ ms, go })) });
  /** Lets all waits of up to this time end. */
  const pass = async (ms) => {
    await settle();
    for (const w of waits.filter((w) => w.ms <= ms)) w.go();
    await settle();
  };
  const ask = (path, mode = 'no-cors') => worker.answer({ url: ORIGIN + path, method: 'GET', mode, headers: new Headers() }, ORIGIN);
  return { worker, net, disk, pass, ask };
}
const names = (disk, cache) => [...(disk.all.get(cache)?.keys() ?? [])].sort();

test('the app is installed all or nothing, and pdf.js is no part of that', async () => {
  const s = setUp();
  await s.worker.install();
  assert.deepEqual(names(s.disk, 'margin-app-v1'), Object.keys(APP).sort());
  assert.equal(s.disk.all.has('margin-viewer'), false);

  const bad = setUp({ site: { ...APP, '/icons/i.png': undefined } });
  await assert.rejects(bad.worker.install());
  assert.equal(bad.disk.all.size, 0);
  // The page of another version.
  const other = setUp({ site: { ...APP, '/': page('v2') } });
  await assert.rejects(other.worker.install());
  assert.equal(other.disk.all.size, 0);
  // The device is full. What was there before stays.
  const full = setUp();
  full.disk.broken.add('put');
  await assert.rejects(full.worker.install());
  assert.equal(full.disk.all.size, 0);
});

test('a new version takes over the assets that did not change, if they are right', async () => {
  const { disk, worker } = setUp();
  await worker.install();
  const app = { '/': page('v2'), '/assets/app-2.js': 'app 2', '/assets/same-1.js': 'same', '/icons/i.png': 'icon' };
  const next = setUp({ version: 'v2', app, disk });
  await next.worker.install();
  assert.deepEqual(next.net.asked.sort(), ['/', '/assets/app-2.js', '/icons/i.png']);
  await next.worker.cleanUp();
  assert.deepEqual([...disk.all.keys()], ['margin-app-v2']);

  // One is damaged, so it comes from the server and stops nothing.
  const damaged = setUp();
  await damaged.worker.install();
  damaged.disk.all.get('margin-app-v1').get('/assets/same-1.js').text = 'sa';
  const after = setUp({ version: 'v2', app, disk: damaged.disk });
  await after.worker.install();
  assert.ok(after.net.asked.includes('/assets/same-1.js'));
  assert.equal(damaged.disk.all.get('margin-app-v2').get('/assets/same-1.js').text, 'same');
});

test('an active worker repairs a cache that is gone or not complete', async () => {
  const s = setUp();
  await s.worker.install();
  s.net.asked.length = 0;
  await s.worker.repair();
  assert.deepEqual(s.net.asked, [], 'a look at a complete cache asks for nothing');
  s.disk.all.clear();
  await Promise.all([s.worker.repair(), s.worker.repair()]);
  assert.deepEqual(names(s.disk, 'margin-app-v1'), Object.keys(APP).sort());
  assert.equal(s.net.asked.length, 4);
  // Only what is missing.
  s.disk.all.get('margin-app-v1').delete('/icons/i.png');
  s.net.asked.length = 0;
  await s.worker.repair();
  assert.deepEqual(s.net.asked, ['/icons/i.png']);
  // Without the server, or with another version on it, nothing is stored and nothing fails.
  for (const change of [{ down: true }, { site: { ...APP, '/': page('v2') } }]) {
    s.disk.all.clear();
    Object.assign(s.net, change);
    await s.worker.repair();
    assert.equal(s.disk.all.size, 0);
    s.net.down = false;
  }
});

test('pdf.js comes bit by bit', async () => {
  const s = setUp({ site: { ...APP, ...PDFJS, '/pdfjs/a': undefined } });
  assert.equal(await s.worker.hasViewer(), false);
  assert.deepEqual(s.disk.made, [], 'a question makes no cache');
  await s.worker.fillViewer();
  assert.equal(names(s.disk, 'margin-viewer').length, 5);
  assert.equal(await s.worker.hasViewer(), false);
  s.net.site['/pdfjs/a'] = 'a';
  s.net.asked.length = 0;
  await s.worker.fillViewer();
  assert.deepEqual([s.net.asked, await s.worker.hasViewer()], [['/pdfjs/a'], true]);
  // The next version has one new file.
  const next = setUp({ version: 'v2', viewer: { ...PDFJS, '/pdfjs/b': 'b2' }, disk: s.disk });
  await next.worker.fillViewer();
  assert.deepEqual([next.net.asked, names(s.disk, 'margin-viewer').length], [['/pdfjs/b'], 6]);
  // The browser does not say.
  s.disk.broken.add('has');
  assert.equal(await s.worker.hasViewer(), null);
  await s.worker.fillViewer();
});

test('a proxy that changes JavaScript does not stop pdf.js, and the next version does not trust that file', async () => {
  const s = setUp({ site: { ...APP, ...PDFJS, '/assets/pdf-1.js': 'pdf 1 /* proxy */' } });
  await s.worker.fillViewer();
  assert.equal(await s.worker.hasViewer(), true);
  s.net.asked.length = 0;
  await s.worker.fillViewer();
  assert.deepEqual(s.net.asked, []);
  s.net.down = true;
  assert.equal(await (await s.ask('/assets/pdf-1.js')).text(), 'pdf 1 /* proxy */');
  const next = setUp({ version: 'v2', disk: s.disk });
  await next.worker.fillViewer();
  assert.deepEqual(next.net.asked, ['/assets/pdf-1.js']);
  assert.equal(names(s.disk, 'margin-viewer').length, 6);
});

test('which requests the worker answers', () => {
  const s = setUp();
  const answer = (path, more) => s.worker.answer({ url: ORIGIN + path, method: 'GET', mode: 'cors', headers: new Headers(), ...more }, ORIGIN);
  for (const [path, more] of [['/api/me'], ['/api'], ['/api/x', { mode: 'navigate' }], ['/api/v1'], ['/api/v1/me'], ['/api/v1/exports/download?ticket=x', { mode: 'navigate' }], ['/s/secret', { mode: 'navigate' }], ['/s/', { mode: 'navigate' }], ['/s', { mode: 'navigate' }], ['/s/secret'], ['/icons/i.png', { method: 'POST' }], ['/icons/i.png', { headers: new Headers({ Authorization: 'x' }) }], ['/'], ['/other']]) assert.equal(answer(path, more), null, path);
  assert.equal(answer('', { url: 'https://other.test/icons/i.png' }), null);
  for (const [path, more] of [['/any/page', { mode: 'navigate' }], ['/shared', { mode: 'navigate' }], ['/icons/i.png'], ['/pdfjs/a']]) answer(path, more).catch(() => {});
});

const PATHS = [['/', 'navigate'], ['/assets/app-1.js'], ['/icons/i.png'], ['/assets/pdf-1.js'], ['/pdfjs/a']];

test('online every request gets its answer, whatever the caches do', async () => {
  for (const calls of [[], ['match'], ['open', 'has', 'keys', 'match', 'put', 'delete', 'cache.keys', 'cache.delete']])
    for (const way of ['broken', 'hangs'])
      for (const [path, mode] of PATHS)
        for (const slow of [false, true]) {
          const s = setUp();
          for (const call of calls) s.disk[way].add(call);
          let come;
          if (slow) s.net.slow = new Promise((go) => (come = go));
          const res = s.ask(path, mode);
          await s.pass(1500);
          come?.();
          assert.equal(await (await res).text(), s.net.site[path], `${path} ${way} ${calls} ${slow}`);
          assert.deepEqual(s.disk.made, []);
        }
  // An error of the server is an answer too, if the cache has nothing better.
  for (const way of ['broken', 'hangs'])
    for (const [path, mode] of PATHS) {
      const s = setUp();
      s.disk[way].add('match');
      s.net.status = 502;
      const res = s.ask(path, mode);
      await s.pass(10_000);
      await s.pass(10_000);
      assert.equal((await res).status, 502);
    }
});

test('without the server, the caches answer', async () => {
  const s = setUp();
  await s.worker.install();
  await s.worker.fillViewer();
  const all = { ...APP, ...PDFJS };
  for (const [path, mode] of PATHS) {
    Object.assign(s.net, { down: true, slow: null, status: 200 });
    assert.equal(await (await s.ask(path, mode)).text(), all[path]);
    // The server hangs.
    Object.assign(s.net, { down: false, slow: never() });
    const hangs = s.ask(path, mode);
    await s.pass(1500);
    assert.equal(await (await hangs).text(), all[path]);
    // A proxy says that it is gone.
    Object.assign(s.net, { slow: null, status: 503 });
    assert.equal(await (await s.ask(path, mode)).text(), all[path]);
  }
  // Nobody has it: the error of the browser.
  s.disk.all.clear();
  Object.assign(s.net, { down: true, status: 200 });
  for (const [path, mode] of PATHS) await assert.rejects(s.ask(path, mode), TypeError);
});

test('the build can put the parts in a worker that is no module', () => {
  const parts = readFileSync(new URL('../src/swparts.js', import.meta.url), 'utf8');
  assert.deepEqual([parts.match(/^export /gm).length, /^import /m.test(parts)], [1, false]);
  new Function(parts.replace('export function', 'function'));
});
