// The local copy (`local.ts`, `copy.ts`) in an IndexedDB in memory. It holds the only copy of what the user changed offline.
import 'fake-indexeddb/auto';
import assert from 'node:assert/strict';
import { registerHooks } from 'node:module';
import { beforeEach, test } from 'node:test';
import { fileKey, PDF } from '../src/lib/files.ts';
import { deleteLocal, LocalStore, NoStorage } from '../src/lib/local.ts';
import { Superseded } from '../src/lib/syncrules.ts';

const values = new Map();
Object.defineProperty(globalThis, 'localStorage', {
  value: { getItem: (k) => values.get(k) ?? null, setItem: (k, v) => void values.set(k, String(v)), removeItem: (k) => void values.delete(k) },
});

// The app from after the next change of the stores: the same file with a higher `VERSION`.
registerHooks({
  load(url, context, next) {
    const loaded = next(url, context);
    if (!url.endsWith('local.ts?later')) return loaded;
    const source = String(loaded.source);
    const later = source.replace(/^const VERSION = (\d+);$/m, (_, n) => `const VERSION = ${Number(n) + 1};`);
    assert.notEqual(later, source, 'VERSION is not where this test looks for it');
    return { ...loaded, source: later };
  },
});
const { LocalStore: Later } = await import('../src/lib/local.ts?later');

let name = '';
let count = 0;
beforeEach(() => {
  name = `margin:http://test:user${++count}`;
});

const doc = (id, more) => ({ id, title: id, location: 'inbox', deleted_at: null, tags: [], edited_fields: [], highlight_count: 0, reading_progress: 0, updated_at: '2026-01-01T00:00:00.000Z', rev: 1, ...more });
const mark = (id, doc_id) => ({ id, doc_id, text: id, tags: [] });
const OWN = {
  queue: [{ id: 'e1', at: '2026-02-01T10:00:00.000Z', title: 'a', kind: 'move', target: 'a', from: 'inbox', to: 'archive' }],
  drafts: { 'document:a': { text: 'a note', base: '' } },
  problems: [{ id: 'p1', text: 'A problem' }],
  progress: { a: { reading_progress: 0.5 } },
};
const readOwn = async (store) => Object.fromEntries(await Promise.all(Object.keys(OWN).map(async (key) => [key, await store.get(key)])));

/** A copy after a sync up to 7, with something of the user in it. */
async function filled(Store = LocalStore) {
  const { store } = await Store.open(name);
  await store.write((t) => {
    t.putRow('documents', doc('a'));
    t.putRow('documents', doc('b'));
    t.putRow('highlights', mark('h', 'a'));
    t.putRow('feeds', { id: 'f' });
    t.putRow('views', { id: 'v' });
    t.setSettings({ theme: 'dark' });
    t.setCursor(7);
  }, null);
  await store.putContent([{ content: { id: 'a', content_rev: 1, content_html: '<p>x</p>', images: [] } }], true);
  for (const [key, value] of Object.entries(OWN)) await store.set(key, value);
  return store;
}

test('an upgrade keeps what only this device has, and drops the rows', async () => {
  (await filled()).close();
  const { store, lost, inMemory } = await Later.open(name);
  assert.deepEqual([lost, inMemory], [false, false]);
  assert.deepEqual(await readOwn(store), OWN);
  // The next sync brings all of it again.
  assert.deepEqual(await store.library(), { documents: [], highlights: [], feeds: [], views: [] });
  assert.deepEqual([await store.cursor(), await store.get('settings'), await store.kept()], [null, null, []]);
  // The new stores work, also the index of the highlights.
  await store.write((t) => {
    t.putRow('documents', doc('a'));
    t.putRow('highlights', mark('h', 'a'));
    t.setCursor(9);
  }, null);
  assert.equal((await store.forReader('a')).highlights.length, 1);
  await store.write((t) => t.deleteDocument('a'), 9);
  assert.deepEqual(await store.library(), { documents: [], highlights: [], feeds: [], views: [] });
  store.close();
});

test('the database of a newer version opens as it is', async () => {
  const newer = await filled(Later);
  const rows = await newer.library();
  newer.close();
  const before = (await indexedDB.databases()).find((d) => d.name === name).version;
  const { store, lost } = await LocalStore.open(name);
  assert.deepEqual([lost, await store.library(), await store.cursor(), await readOwn(store), (await store.kept()).length], [false, rows, 7, OWN, 1]);
  await store.write((t) => t.setCursor(8), 7);
  store.close();
  assert.equal((await indexedDB.databases()).find((d) => d.name === name).version, before);
  // Its own version still finds everything.
  const again = (await Later.open(name)).store;
  assert.deepEqual([await again.library(), await again.cursor(), await readOwn(again)], [rows, 8, OWN]);
  again.close();
});

test('a newer database without a store that this version needs is left alone', async () => {
  await new Promise((resolve, reject) => {
    const opening = indexedDB.open(name, 9);
    opening.onupgradeneeded = () => opening.result.createObjectStore('meta').put(OWN.queue, 'queue');
    opening.onsuccess = () => resolve(opening.result.close());
    opening.onerror = reject;
  });
  await assert.rejects(LocalStore.open(name), (e) => e instanceof NoStorage && /newer version/.test(e.message));
  const db = await new Promise((resolve) => {
    const opening = indexedDB.open(name);
    opening.onsuccess = () => resolve(opening.result);
  });
  const queue = await new Promise((resolve) => {
    const reading = db.transaction('meta').objectStore('meta').get('queue');
    reading.onsuccess = () => resolve(reading.result);
  });
  assert.deepEqual([db.version, queue], [9, OWN.queue]);
  db.close();
});

test('a write from an old cursor changes nothing', async () => {
  const store = await filled();
  const before = await store.library();
  const old = (t) => {
    t.clear(true);
    t.putRow('documents', doc('c'));
    t.setCursor(5);
  };
  for (const since of [null, 6]) await assert.rejects(store.write(old, since), Superseded);
  assert.deepEqual([await store.library(), await store.cursor(), (await store.kept()).length, await readOwn(store)], [before, 7, 1, OWN]);
  // An error in the middle of a write takes all of it back too.
  await assert.rejects(store.write((t) => { old(t); throw new Error('stop'); }, 7), /stop/);
  assert.deepEqual([await store.library(), await store.cursor()], [before, 7]);
  store.close();
});

/** The device has no space, until files of this many entries were deleted. A browser says so only when the transaction ends. */
function fullUntil(t, deletions) {
  const { put, delete: remove } = IDBObjectStore.prototype;
  let left = deletions;
  t.after(() => Object.assign(IDBObjectStore.prototype, { put, delete: remove }));
  IDBObjectStore.prototype.put = function (...args) {
    const request = put.apply(this, args);
    if (left > 0) request.addEventListener('success', () => this.transaction._abort('QuotaExceededError'));
    return request;
  };
  IDBObjectStore.prototype.delete = function (...args) {
    if (this.name === 'files') left--;
    return remove.apply(this, args);
  };
}

const file = (id, time) => ({ mark: { key: fileKey(id, PDF), doc: id, name: PDF, size: 30 * 1024 ** 2, hash: null, rev: 1, time }, blob: new Blob([id]) });

test('a full device gives up files for a change of the user', async (t) => {
  const store = await filled();
  await store.putContent([{ content: { id: 'b', content_rev: 1, content_html: '<p>y</p>', images: [] } }], true);
  await store.putFiles([file('a', 1), file('b', 2)]);
  let squeezed = 0;
  store.onsqueezed = () => squeezed++;
  fullUntil(t, 1);
  const next = [...OWN.queue, { ...OWN.queue[0], id: 'e2' }];
  assert.deepEqual(await store.change('queue', (queue) => [...queue, next[1]]), next);
  assert.deepEqual([await store.get('queue'), squeezed], [next, 1]);
  assert.ok(!(await store.file('a', PDF)), 'the file of the document that was opened first went');
  store.close();
});

test('a full device without files says so, and keeps what it has', async (t) => {
  const store = await filled();
  fullUntil(t, 1);
  await assert.rejects(store.change('queue', () => []), { name: 'QuotaExceededError' });
  await assert.rejects(store.write((tables) => tables.setCursor(8), 7), { name: 'QuotaExceededError' });
  assert.deepEqual([await readOwn(store), await store.cursor()], [OWN, 7]);
  store.close();
});

test('without locks, one of two tabs has the turn', async (t) => {
  Object.defineProperty(navigator, 'locks', { value: undefined, configurable: true });
  t.after(() => delete navigator.locks);
  const one = await filled();
  const two = (await LocalStore.open(name)).store;
  const ran = [];
  let [enter, leave] = [];
  const inside = new Promise((go) => (enter = go));
  const end = new Promise((go) => (leave = go));
  const first = one.exclusive('sync', async () => {
    ran.push('one');
    enter();
    await end;
    // The turn is that of this tab, so it may write.
    await one.write((t) => t.setCursor(8), 7);
  });
  await inside;
  assert.equal(await two.exclusive('sync', async () => void ran.push('two')), false);
  // Other work has a turn of its own.
  assert.equal(await two.exclusive('push', async () => void ran.push('push')), true);
  leave();
  assert.equal(await first, true);
  assert.equal(await two.exclusive('sync', async () => void ran.push('two')), true);
  assert.deepEqual([ran, await two.cursor()], [['one', 'push', 'two'], 8]);
  // At the same moment.
  const both = await Promise.all([one, two].map((store) => store.exclusive('sync', () => new Promise((go) => setTimeout(go, 20)))));
  assert.deepEqual(both.sort(), [false, true]);
  // A tab that slept lost its turn to another one. It may not write any more, whatever its cursor says.
  await one.exclusive('sync', async () => {
    await two.set('lock:sync', { by: 2, until: Date.now() + 10_000 });
    await assert.rejects(one.write((t) => t.setCursor(9), 8), Superseded);
  });
  assert.equal(await one.exclusive('sync', async () => {}), false);
  assert.equal(await one.cursor(), 8);
  one.close();
  two.close();
});

test('a store that closes ends what runs in it', async () => {
  const store = await filled();
  const running = store.exclusive('sync', () => new Promise(() => {}));
  await new Promise((go) => setTimeout(go, 10));
  store.close();
  await assert.rejects(running, /closed/);
});

// ---------------------------------------------------------------- the copy of the user

/** A tab of the app: its `copy`. Each one is new, as after a reload. */
const tab = async () => (await import(`../src/lib/copy.ts?tab${++count}`)).copy;
const [SERVER, USER] = ['http://test', 'copy'];
const databases = async () => (await indexedDB.databases()).map((d) => d.name).filter((n) => n.includes(`:${USER}`)).sort();

test('the changes that wait survive a reload, and a sign-out deletes the copy', async () => {
  name = `margin:${SERVER}:${USER}`;
  const store = (await LocalStore.open(name)).store;
  await store.write((t) => {
    t.putRow('documents', doc('a'));
    t.putRow('documents', doc('b'));
    t.setCursor(3);
  }, null);
  await store.putContent([{ content: { id: 'a', content_rev: 1, content_html: '<p>x</p>', images: [] } }], true);
  await store.putFiles([file('a', 1)]);
  store.close();

  const first = await tab();
  await first.open(SERVER, USER);
  assert.deepEqual([first.problem, first.ready, first.holds], ['', true, false]);
  assert.equal(await first.keep({ kind: 'move', target: 'a', from: 'inbox', to: 'archive' }, { at: '2026-02-01T10:00:00.000Z' }), true);
  first.setDraft('document:b', { text: 'mine', base: '' });
  // The next read waits for the write of the draft.
  assert.deepEqual(await first.store.get('drafts'), { 'document:b': { text: 'mine', base: '' } });
  first.close();

  const second = await tab();
  await second.open(SERVER, USER);
  assert.deepEqual(second.queue.map((e) => [e.kind, e.target, e.to, e.title]), [['move', 'a', 'archive', 'a']]);
  assert.deepEqual([second.leads, second.drafts.get('document:b')?.text], [true, 'mine']);
  const { documents } = await second.library();
  assert.deepEqual(documents.map((d) => [d.id, d.location, d.note]), [['a', 'archive', undefined], ['b', 'inbox', 'mine']]);
  assert.match(await second.unsaved(), /1 change/);
  assert.deepEqual([await databases(), values.has(`margin.waits:${name}`)], [[name, `${name}:files`], true]);

  await second.forget();
  assert.deepEqual([await databases(), values.has(`margin.waits:${name}`), second.queue, second.drafts.size, second.store], [[], false, [], 0, null]);
  // The next one who signs in finds nothing.
  const third = await tab();
  await third.open(SERVER, USER);
  assert.deepEqual([third.ready, third.queue, third.drafts.size], [false, [], 0]);
  await third.forget();
});

test('a deletion takes the files of the copy along', async () => {
  const store = await filled();
  await store.putFiles([file('a', 1)]);
  store.close();
  await deleteLocal(name);
  assert.ok(!(await indexedDB.databases()).some((d) => d.name.startsWith(name)));
});
