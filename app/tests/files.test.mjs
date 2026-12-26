import assert from 'node:assert/strict';
import { test } from 'node:test';
import { afterFailure, fileKey, filesOf, getFile, hasRoom, isCurrent, jobKey, MAX_FILE, NEVER, nextGroup, nextTry, PDF, planFiles, RESERVE, toFree, withRoom } from '../src/lib/files.ts';
import { StoredImages } from '../src/lib/images.ts';
import { ApiError } from '../src/lib/requests.ts';

const MB = 1024 * 1024;
const ALL = { files: 'all', limit: 0 };
const image = (name, size) => ({ name, size, hash: name });
const pdf = (size, hash = 'h') => ({ name: PDF, size, hash });
const row = (id, time, files, more) => ({ id, content_rev: 1, time, files, ...more });
const mark = (doc, name, size, more) => ({ key: fileKey(doc, name), doc, name, size, hash: name === PDF ? 'h' : name, rev: 1, time: 0, ...more });
const keys = (list) => list.map((f) => f.key);

test('the files of a document', () => {
  assert.deepEqual(filesOf([{ hash: 'a', size: 1 }, { hash: 'b', size: 2 }, { hash: 'a', size: 1 }]), [image('a', 1), image('b', 2)]);
  assert.deepEqual(filesOf([], { size: 5, hash: 'x' }), [pdf(5, 'x')]);
  assert.deepEqual(filesOf([], null), []);
});

test('which files to fetch, and the smallest first', () => {
  const rows = [row('old', 1, [image('a', 5), image('b', 1)]), row('new', 9, [image('c', 5)]), row('p', 5, [pdf(50)])];
  assert.deepEqual(keys(planFiles(rows, [], ALL, null).fetch), ['old/b', 'new/c', 'old/a', 'p/file']);
  assert.deepEqual(keys(planFiles(rows, [], { files: 'images', limit: 0 }, null).fetch), ['old/b', 'new/c', 'old/a']);
  assert.equal(planFiles(rows, [], { files: 'images', limit: 0 }, null).total, 3);
  const none = planFiles(rows, [mark('old', 'a', 5), mark('p', PDF, 50)], { files: 'none', limit: 0 }, 'p');
  assert.deepEqual([none.fetch, none.remove, none.total], [[], ['old/a', 'p/file'], 0]);
  // What is here does not come again.
  const some = planFiles(rows, [mark('old', 'a', 5), mark('p', PDF, 50)], ALL, null);
  assert.deepEqual([keys(some.fetch), some.remove, some.have, some.total, some.bytes], [['old/b', 'new/c'], [], 2, 4, 55]);
  assert.deepEqual(planFiles(rows, [mark('p', PDF, 50)], { files: 'images', limit: 0 }, null).remove, ['p/file']);
});

test('the limit keeps what the user opened or saved last', () => {
  const rows = [row('a', 1, [pdf(40)]), row('b', 3, [pdf(40)]), row('c', 2, [pdf(40)]), row('small', 0, [image('i', 10)])];
  const limit = { files: 'all', limit: 100 };
  const plan = planFiles(rows, [], limit, null);
  // The two newest, and what still fits beside them.
  assert.deepEqual([keys(plan.fetch), plan.left, plan.total], [['small/i', 'b/file', 'c/file'], 1, 4]);
  // It is stable: with these here, nothing comes and nothing goes.
  const marks = plan.fetch;
  const again = planFiles(rows, marks, limit, null);
  assert.deepEqual([again.fetch, again.remove, again.have, again.left], [[], [], 3, 1]);
  // The user opens the oldest, which takes the place of the one that is the oldest now.
  const opened = planFiles([row('a', 9, [pdf(40)]), ...rows.slice(1)], marks, limit, null);
  assert.deepEqual([keys(opened.fetch), opened.remove], [['a/file'], ['c/file']]);
  // Not while that one is on the screen.
  const open = planFiles([row('a', 9, [pdf(40)]), ...rows.slice(1)], marks, limit, 'c');
  assert.deepEqual([keys(open.fetch), open.remove], [['a/file'], ['b/file']]);
  assert.deepEqual(planFiles(rows, marks, { files: 'all', limit: 5 }, 'c').remove.sort(), ['b/file', 'small/i']);
});

test('files that are too large, or of a size that nobody knows', () => {
  const rows = [row('huge', 3, [pdf(MAX_FILE + 1)]), row('over', 2, [pdf(200)]), row('unknown', 1, [pdf(null)]), row('fine', 0, [pdf(90)])];
  const plan = planFiles(rows, [], { files: 'all', limit: 100 }, null);
  assert.deepEqual([keys(plan.fetch), plan.large, plan.left], [['fine/file'], 2, 0]);
  assert.equal(plan.total, 4);
  assert.equal(planFiles(rows, [], ALL, null).large, 1);
});

test('new content, and documents that go', () => {
  const old = mark('d', PDF, 5);
  // The number changed and the file did not.
  assert.deepEqual(planFiles([row('d', 1, [pdf(5)], { content_rev: 2 })], [old], ALL, null).fetch, []);
  const next = planFiles([row('d', 1, [pdf(6, 'other')], { content_rev: 2 })], [old], ALL, null);
  assert.deepEqual([keys(next.fetch), next.remove, next.fetch[0].rev], [['d/file'], [], 2]);
  // The old one stays until the new one is here, also while nobody knows how large that is. It goes if the new one never comes.
  const unsized = planFiles([row('d', 1, [pdf(null, 'other')], { content_rev: 2 })], [old], ALL, null);
  assert.deepEqual([unsized.fetch, unsized.remove, unsized.have], [[], [], 0]);
  assert.deepEqual(planFiles([row('d', 1, [pdf(6, 'other')], { content_rev: 2 })], [old], { files: 'all', limit: 5 }, null).remove, ['d/file']);
  // Images: one is new and one is gone.
  const images = planFiles([row('d', 1, [image('a', 1), image('c', 1)], { content_rev: 2 })], [mark('d', 'a', 1), mark('d', 'b', 1)], ALL, null);
  assert.deepEqual([keys(images.fetch), images.remove], [['d/c'], ['d/b']]);
  // Out of the scope or deleted.
  assert.deepEqual(planFiles([], [old], ALL, null).remove, ['d/file']);
  // While the rows come again, or before the first look at the content, nothing goes and nothing comes. It takes its space.
  const unknown = planFiles([row('d', null, []), row('e', 1, [pdf(8)])], [old], { files: 'all', limit: 10 }, null);
  assert.deepEqual([unknown.fetch, unknown.remove, unknown.left], [[], [], 1]);
  // The reader brought it, and only the number says what it is.
  assert.equal(isCurrent({ hash: null, rev: 2 }, pdf(5), 2), true);
  assert.equal(isCurrent({ hash: null, rev: 2 }, pdf(5, null), 3), false);
  assert.equal(isCurrent({ hash: 'h', rev: 2 }, undefined, 3), false);
});

test('small files come together, and one that fails waits', () => {
  const jobs = [1, 1, 1, 1, 1, 3 * MB, 3 * MB, 90 * MB].map((size, i) => mark('d', `f${i}`, size));
  const tried = new Map();
  const names = (from) => nextGroup(from, tried, 1000).map((j) => j.name);
  assert.deepEqual(names(jobs), ['f0', 'f1', 'f2', 'f3']);
  assert.deepEqual(names(jobs.slice(4)), ['f4', 'f5']);
  assert.deepEqual(names(jobs.slice(6)), ['f6']);
  assert.deepEqual(names(jobs.slice(7)), ['f7']);
  tried.set(jobKey(jobs[0]), afterFailure(undefined, 500, 1000));
  assert.deepEqual(names(jobs), ['f1', 'f2', 'f3', 'f4']);
  assert.deepEqual(names(jobs.slice(0, 1)), []);
  assert.equal(nextTry(jobs.slice(0, 1), tried), 31_000);
  // It waits longer each time, and after five times it is given up.
  let last;
  const waits = [0, 429, 503, 408, 0].map((status) => (last = afterFailure(last, status, 0)).at / 1000);
  assert.deepEqual(waits, [30, 60, 120, 240, NEVER]);
  // What the server does not have never comes again, but a newer version of it does.
  tried.set(jobKey(jobs[0]), afterFailure(undefined, 404, 0));
  assert.equal(nextTry(jobs.slice(0, 1), tried), null);
  assert.deepEqual(nextGroup([{ ...jobs[0], rev: 2 }], tried, 0).length, 1);
});

test('files leave room for what counts more', async () => {
  assert.equal(hasRoom({ quota: RESERVE + 10, usage: 0 }, 10), true);
  assert.equal(hasRoom({ quota: RESERVE + 10, usage: 1 }, 10), false);
  assert.equal(hasRoom(null, 10), true);
  const marks = [mark('new', PDF, 10, { time: 9 }), mark('old', PDF, 10, { time: 1 }), mark('open', PDF, 10, { time: 0 })];
  assert.deepEqual(toFree(marks, 'open', 5), ['old/file']);
  assert.deepEqual(toFree(marks, 'open', 15), ['old/file', 'new/file']);
  assert.deepEqual(toFree(marks, 'open', 500), ['old/file', 'new/file']);

  // A change of the user is written as soon as enough files are gone.
  const isFull = (e) => e.message === 'full';
  let files = 3;
  const write = async () => {
    if (files > 1) throw new Error('full');
    return 'stored';
  };
  const free = async () => files > 0 && (files--, true);
  let waits = 0;
  const wait = async () => void waits++;
  assert.equal(await withRoom(write, isFull, free, wait), 'stored');
  assert.deepEqual([files, waits], [1, 2]);
  await assert.rejects(withRoom(async () => { throw new Error('full'); }, isFull, free, wait), /full/);
  assert.equal(files, 0);
  // Deleting does not help, so most of the files stay.
  [files, waits] = [100, 0];
  await assert.rejects(withRoom(async () => { throw new Error('full'); }, isFull, free, wait), /full/);
  assert.deepEqual([files, waits], [97, 3]);
  files = 3;
  await assert.rejects(withRoom(async () => { throw new Error('other'); }, isFull, free, wait), /other/);
  assert.equal(files, 3);
});

const tick = () => new Promise((go) => setImmediate(go));
const never = () => new Promise(() => {});
/** A blob whose content `read` gives. */
const blobOf = (read) => ({ type: 'application/pdf', arrayBuffer: async () => read() });
const bytes = (n) => new ArrayBuffer(n);
const broken = () => { throw new DOMException('no', 'NotReadableError'); };

/** A device with one PDF of `size`, and a server. `log` has what happened. */
function reading({ read, size = 5, find, server = async () => ({ bytes: bytes(size), type: 'server' }), more } = {}) {
  const log = [];
  const src = {
    find: find ?? (async () => read && { blob: blobOf(read), mark: mark('d', PDF, size, more), file: pdf(size), content_rev: 1 }),
    server: server && (async (signal) => (log.push('asked'), signal.addEventListener('abort', () => log.push('stopped')), server(signal))),
    drop: () => log.push('dropped'),
    arrived: (content, replace) => log.push(replace ? 'replaced' : 'kept'),
  };
  const get = (rev = 1) => {
    const w = { end: 'waits' };
    getFile(src, rev).then((r) => (w.end = typeof r === 'string' ? r : r.type), (e) => (w.end = e));
    return w;
  };
  return { log, get };
}
/** Without the end of the request itself, which always comes. */
const did = (log) => log.filter((l) => l !== 'stopped');

test('a file comes from this device, and else from the server', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const run = async (options, rev) => {
    const r = reading(options);
    const w = r.get(rev);
    await tick();
    return [w.end, ...did(r.log)];
  };
  assert.deepEqual(await run({ read: () => bytes(5) }), ['application/pdf']);
  assert.deepEqual(await run({}), ['server', 'asked', 'kept']);
  assert.deepEqual(await run({ find: async () => { throw new Error('closed'); } }), ['server', 'asked', 'kept']);
  // The wrong length is lost for good. An error can be over soon, so nothing goes before the server gave another.
  assert.deepEqual(await run({ read: () => bytes(0) }), ['server', 'dropped', 'asked', 'kept']);
  assert.deepEqual(await run({ read: broken }), ['server', 'asked', 'replaced']);
  // An older file is not the one on the screen.
  assert.deepEqual(await run({ read: () => bytes(5), more: { hash: null } }, 2), ['server', 'asked', 'kept']);

  // Without a connection.
  const server = null;
  assert.deepEqual(await run({ server, read: () => bytes(5), more: { hash: null } }, null), ['application/pdf']);
  assert.deepEqual(await run({ server }), ['missing']);
  assert.deepEqual(await run({ server, read: () => bytes(3) }), ['missing', 'dropped']);
  assert.deepEqual(await run({ server, read: broken }), ['unread']);
});

test('the server does not answer after all', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const run = async (options, status = 0) => {
    const r = reading({ ...options, server: async () => { throw new ApiError(status, 'server'); } });
    const w = r.get(2);
    await tick();
    return [w.end.message ?? w.end, ...did(r.log)];
  };
  // An older file is better than an error, but not if Margin itself says no.
  const old = { read: () => bytes(5), more: { hash: null } };
  assert.deepEqual(await run(old), ['application/pdf', 'asked']);
  assert.deepEqual(await run(old, 404), ['server', 'asked']);
  assert.deepEqual(await run({}), ['server', 'asked']);
  assert.deepEqual(await run({ read: broken }), ['unread', 'asked']);
});

test('a slow device and the server race, and nothing is written twice', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const pass = async (ms) => {
    await tick();
    t.mock.timers.tick(ms);
    await tick();
  };
  const after = (ms, value) => () => new Promise((go) => setTimeout(() => go(value), ms));
  const size = 150 * MB;
  const slow = (local, remote) => reading({ size, read: after(local, bytes(size)), server: after(remote, { bytes: bytes(size), type: 'server' }) });
  // It gets 8.5 seconds before anybody is asked.
  let r = slow(8000, 1000);
  let w = r.get();
  await tick();
  await pass(8000);
  assert.deepEqual([w.end, r.log], ['application/pdf', []]);
  // It ends first, so the download stops.
  r = slow(15_000, 60_000);
  w = r.get();
  await tick();
  await pass(8499);
  assert.deepEqual(r.log, []);
  await pass(1);
  assert.deepEqual([w.end, r.log], ['waits', ['asked']]);
  await pass(6500);
  assert.deepEqual([w.end, r.log], ['application/pdf', ['asked', 'stopped']]);
  // The server ends first. The file on the device is the right one, so it stays.
  r = slow(60_000, 2000);
  w = r.get();
  await tick();
  await pass(8500);
  await pass(2000);
  assert.deepEqual([w.end, did(r.log)], ['server', ['asked']]);
  // The server fails while the device still reads.
  r = reading({ size, read: after(20_000, bytes(size)), server: async () => { throw new ApiError(0, 'gone'); } });
  w = r.get();
  await tick();
  await pass(8500);
  assert.equal(w.end, 'waits');
  await pass(11_500);
  assert.equal(w.end, 'application/pdf');
});

test('a browser that does not answer has a limit', async (t) => {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const r = reading({ find: never });
  const online = r.get();
  await tick();
  t.mock.timers.tick(999);
  await tick();
  assert.deepEqual([online.end, r.log], ['waits', []]);
  t.mock.timers.tick(1);
  await tick();
  assert.deepEqual([online.end, did(r.log)], ['server', ['asked', 'kept']]);
  // The search is only slow, because a large file is being written.
  const late = reading({ find: () => new Promise((go) => setTimeout(() => go({ blob: blobOf(() => bytes(5)), mark: mark('d', PDF, 5), file: pdf(5), content_rev: 1 }), 3000)), server: never });
  const found = late.get();
  await tick();
  t.mock.timers.tick(1000);
  await tick();
  t.mock.timers.tick(2000);
  await tick();
  assert.equal(found.end, 'application/pdf');
  // Without a connection.
  for (const options of [{ find: never }, { read: never }]) {
    const alone = reading({ ...options, server: null }).get(null);
    await tick();
    t.mock.timers.tick(9999);
    await tick();
    assert.equal(alone.end, 'waits');
    t.mock.timers.tick(2);
    await tick();
    assert.equal(alone.end, 'unread');
  }
});

test('an image that does not show comes from the server once', async () => {
  const asked = [];
  let works = true;
  const images = new StoredImages(async (hash, fresh) => {
    asked.push([hash, fresh]);
    if (!works) throw new Error('offline');
    return new Blob([hash], { type: 'image/png' });
  });
  /** `src` gives back another form of the address, as in a browser. */
  const img = (hash) => {
    const classes = new Set();
    let src = '';
    return { dataset: { stored: hash, original: `HTTPS://Site/ä ${hash}` }, classList: { add: (c) => classes.add(c), remove: (c) => classes.delete(c), contains: (c) => classes.has(c) }, get src() { return src; }, set src(to) { src = to.startsWith('blob:') ? to : new URL(to).href; } };
  };
  const wait = () => new Promise((go) => setTimeout(go, 5));
  const [one, twin] = [img('a'), img('a')];
  await Promise.all([images.fill(one), images.fill(twin)]);
  const first = one.src;
  assert.ok(first.startsWith('blob:') && twin.src === first);
  assert.equal(images.retry(one), true);
  assert.equal(images.retry(twin), true);
  await wait();
  assert.deepEqual(asked, [['a', false], ['a', true]]);
  assert.ok(one.src !== first && one.src === twin.src);
  // The new one does not show either.
  assert.equal(images.retry(one), false);
  assert.equal(images.retry(one), false);

  // Offline: the original site is tried, and then it ends, whatever form its address has.
  const other = img('b');
  await images.fill(other);
  works = false;
  let turns = 0;
  while (images.retry(other)) {
    assert.ok(++turns < 5, 'it does not end');
    await wait();
  }
  assert.deepEqual([turns, other.src], [1, 'https://site/%C3%A4%20b']);
  other.classList.add('missing');
  // The connection is back: a new copy takes the mark away.
  works = true;
  await images.fill(other);
  assert.ok(other.src.startsWith('blob:') && !other.classList.contains('missing'));
  assert.equal(images.retry({ dataset: {}, src: 'https://site/x' }), false);
  images.close();
});
