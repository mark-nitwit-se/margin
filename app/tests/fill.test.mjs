import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Filler } from '../src/lib/fill.ts';
import { filesOf } from '../src/lib/files.ts';
import { ApiError } from '../src/lib/requests.ts';

/** A server with documents that have a text and one image each, and a device. Everything takes a turn, so that things can happen in between. */
function setup(count, options = {}) {
  const now = { time: 1000, choice: { keep: 'lists', files: 'all', limit: 0 }, away: false, hidden: false, locked: new Set(), full: false, open: true };
  const documents = new Map(Array.from({ length: count }, (_, i) => [`d${i}`, { id: `d${i}`, deleted_at: null, category: 'article', location: 'inbox', status: 'ready', content_rev: 1, saved_at: new Date(i).toISOString() }]));
  const [kept, marks, holds] = [new Map(), new Map(), new Set()];
  const asked = { texts: [], without: [], files: [], plans: 0, together: 0 };
  /** Called before each answer of the server. */
  const hooks = { content: async () => {}, file: async () => {}, put: async () => {} };
  const content = (id) => ({ id, content_rev: documents.get(id).content_rev, content_html: 'text', images: [{ url: 'u', hash: `h-${id}`, size: options.size ?? 10 }], file: null });
  const store = {
    async exclusive(what, run) {
      if (now.locked.has(what)) return false;
      assert.ok(!holds.has(what), `${what} runs twice`);
      holds.add(what);
      try {
        await run();
      } finally {
        holds.delete(what);
      }
      return true;
    },
    plan: async (ids) => ({ documents: [...documents.values()].filter((d) => !ids || ids.includes(d.id)), kept: [...kept.values()].filter((k) => !ids || ids.includes(k.id)) }),
    dropContent: async (ids) => ids.forEach((id) => kept.delete(id)),
    shorten: async (ids) => ids.forEach((id) => kept.set(id, { ...kept.get(id), size: 0, left: true })),
    async putContent(contents) {
      for (const { content: c, file, left } of contents) kept.set(c.id, { id: c.id, content_rev: c.content_rev, size: c.content_html.length, left, opened: false, files: filesOf(c.images, file) });
      return true;
    },
    async filePlan() {
      asked.plans++;
      return { rows: [...kept.values()].map((k) => ({ id: k.id, content_rev: k.content_rev, files: k.files, time: documents.has(k.id) ? Date.parse(documents.get(k.id).saved_at) : null })), marks: [...marks.values()] };
    },
    dropFiles: async (keys) => keys.forEach((key) => marks.delete(key)),
    async putFiles(files) {
      await hooks.put(files);
      for (const { mark } of files) marks.set(mark.key, mark);
    },
  };
  const state = { filling: false, copying: false, full: false, filesFull: false, filesFailed: 0 };
  const filler = new Filler(state, {
    store: () => (now.open ? store : null),
    choice: () => ({ ...now.choice }),
    away: () => now.away,
    isAway: async () => now.away,
    hidden: () => now.hidden,
    reading: () => null,
    async content(ids, without) {
      asked.texts.push(ids);
      asked.without.push(...without);
      await hooks.content(ids);
      return { documents: ids.filter((id) => documents.has(id)).map(content), rest: [] };
    },
    async file(doc, name, signal) {
      asked.files.push(`${doc}/${name}`);
      await hooks.file(doc, name, signal);
      if (signal.aborted) throw new ApiError(0, 'stopped');
      return { size: options.size ?? 10 };
    },
    estimate: async () => (now.full ? { quota: 1, usage: 1 } : null),
    isFull: (e) => e.message === 'full',
    stored() {},
    pause: () => new Promise((go) => setImmediate(go)),
    now: () => now.time,
  });
  filler.start();
  return { now, documents, kept, marks, asked, hooks, store, state, filler };
}

const complete = (s, n) => assert.deepEqual([s.kept.size, s.marks.size, s.state.filling, s.state.copying], [n, n, false, false]);
/** Lets a call in the background come to its end. */
const settle = async (s) => {
  for (let i = 0; i < 500; i++) await new Promise((go) => setImmediate(go));
  assert.deepEqual([s.state.filling, s.state.copying], [false, false]);
};

test('the texts come, and then their files', async () => {
  const s = setup(50);
  await s.filler.run();
  complete(s, 50);
  assert.deepEqual(s.asked.texts.map((ids) => ids.length), [20, 20, 10]);
  // There is nothing to do, so nothing happens.
  s.asked.plans = 0;
  await s.filler.run();
  assert.deepEqual([s.asked.texts.length, s.asked.files.length, s.asked.plans], [3, 50, 0]);
});

test('another choice for the files stops no texts', async () => {
  for (const change of [{ limit: 500 }, { files: 'images' }]) {
    const s = setup(60);
    let done;
    s.hooks.content = async () => {
      if (s.asked.texts.length !== 2) return;
      Object.assign(s.now.choice, change);
      done = s.filler.filesChanged();
    };
    await s.filler.run();
    await done;
    await settle(s);
    assert.equal(s.kept.size, 60);
    assert.equal(s.asked.texts.flat().length, 60, 'no text comes twice');
    assert.equal(s.marks.size, change.limit ? 50 : 60);
  }
});

test('another choice for the texts starts a new plan, and forgets nothing', async () => {
  const s = setup(60);
  for (const i of [3, 4, 5]) s.documents.get(`d${i}`).location = 'archive';
  let done;
  s.hooks.content = async () => {
    if (s.asked.texts.length !== 1) return;
    s.now.choice.keep = 'library';
    done = s.filler.textsChanged();
  };
  await s.filler.run();
  await done;
  await settle(s);
  complete(s, 60);
  assert.equal(new Set(s.asked.texts.flat()).size, 60);
});

test('a new text while the files come, and a file that is stored while the texts come', async () => {
  const s = setup(30);
  s.hooks.file = async () => {
    if (s.asked.files.length !== 5) return;
    s.documents.set('new', { ...s.documents.get('d1'), id: 'new' });
    s.filler.changed(['new'], false);
    s.filler.run();
  };
  s.hooks.content = async () => {
    // The reader stored a file, or dropped one that it could not read.
    s.filler.filesDue = true;
    s.filler.run();
  };
  await s.filler.run();
  await settle(s);
  complete(s, 31);
});

test('a choice at any moment loses no work', async () => {
  // A call at each step of the server, one after the other.
  for (let step = 1; step < 45; step++) {
    const s = setup(45);
    let n = 0;
    const at = async () => {
      if (++n !== step) return;
      s.now.choice.limit = 10_000;
      s.filler.filesChanged();
    };
    Object.assign(s.hooks, { content: at, file: at, put: at });
    await s.filler.run();
    await settle(s);
    complete(s, 45);
  }
});

test('an error, a lost connection or another tab puts the work back', async () => {
  const s = setup(50);
  s.hooks.content = async () => {
    if (s.asked.texts.length === 2) throw new ApiError(500, 'no');
  };
  await s.filler.run();
  assert.deepEqual([s.kept.size, s.asked.files.length], [20, 0]);
  s.hooks.file = async () => {
    if (s.asked.files.length < 9) return;
    s.now.away = true;
    throw new ApiError(0, 'no answer');
  };
  await s.filler.run();
  assert.equal(s.kept.size, 50);
  assert.ok(s.marks.size < 12);
  s.hooks.file = async () => {};
  await s.filler.run();
  assert.ok(s.marks.size < 12, 'nothing comes while the server is away');
  s.now.away = false;
  s.now.hidden = true;
  await s.filler.run();
  assert.ok(s.marks.size < 12, 'nor while nobody looks');
  s.now.hidden = false;
  s.now.locked.add('files');
  await s.filler.run();
  assert.ok(s.marks.size < 12);
  s.now.locked.clear();
  await s.filler.run();
  complete(s, 50);
  // Another tab made the choice.
  const t = setup(45);
  t.hooks.file = async () => t.asked.files.length === 6 && (t.now.choice = { ...t.now.choice, limit: 100 });
  await t.filler.run();
  assert.deepEqual([t.kept.size, t.marks.size], [45, 10]);
});

test('a file that fails holds up nobody, and is given up in the end', async () => {
  const s = setup(5);
  s.hooks.file = async (doc) => {
    if (doc === 'd2') throw new ApiError(500, 'no');
  };
  await s.filler.run();
  assert.deepEqual([s.marks.size, s.state.filesFailed], [4, 0]);
  for (let i = 0; i < 20; i++) {
    s.now.time += 3_600_000;
    await s.filler.run();
  }
  assert.equal(s.asked.files.filter((f) => f.startsWith('d2')).length, 5);
  assert.equal(s.state.filesFailed, 1);
  // The user asks for it.
  s.hooks.file = async () => {};
  s.filler.ask();
  assert.equal(s.state.filesFailed, 0);
  await s.filler.run();
  assert.deepEqual([s.marks.size, s.state.filesFailed], [5, 0]);
});

test('a file of the wrong size is not tried again for the same content', async () => {
  const s = setup(3);
  const real = s.store.putContent;
  s.store.putContent = async (contents) => {
    await real(contents);
    if (s.kept.has('d1') && s.documents.get('d1').content_rev === 1) s.kept.get('d1').files[0].size = 11;
    return true;
  };
  await s.filler.run();
  s.now.time += 9e9;
  s.filler.filesDue = true;
  await s.filler.run();
  assert.equal(s.asked.files.filter((f) => f.startsWith('d1')).length, 1);
  assert.deepEqual([s.marks.size, s.state.filesFailed], [2, 1]);
  s.documents.get('d1').content_rev = 2;
  s.filler.changed(['d1'], false);
  await s.filler.run();
  assert.deepEqual([s.marks.size, s.state.filesFailed], [3, 0]);
});

test('a full device stops the files, and the user can ask while nobody looks', async () => {
  const s = setup(5);
  s.now.full = true;
  s.filler.ask();
  await s.filler.run();
  assert.deepEqual([s.kept.size, s.marks.size, s.state.filesFull], [5, 0, true]);
  // What the user asked for is over: later files wait until somebody looks.
  s.now.full = false;
  s.state.filesFull = false;
  s.now.hidden = true;
  s.filler.filesDue = true;
  await s.filler.run();
  assert.equal(s.marks.size, 0);
  s.filler.ask();
  await s.filler.run();
  complete(s, 5);
});

test('the files of a document that is gone for good go too', async () => {
  const s = setup(3);
  await s.filler.run();
  s.documents.delete('d1');
  s.kept.delete('d1');
  s.filler.changed([], true);
  await s.filler.run();
  assert.deepEqual([...s.marks.keys()].sort(), ['d0/h-d0', 'd2/h-d2']);
});

test('a stop ends all of it, and the next user starts at the beginning', async () => {
  const s = setup(30);
  s.hooks.content = async () => {
    s.hooks.content = async () => {};
    s.filler.stop();
  };
  await s.filler.run();
  assert.equal(s.asked.files.length, 0);
  assert.deepEqual(s.state, { filling: false, copying: false, full: false, filesFull: false, filesFailed: 0 });
  s.filler.start();
  await s.filler.run();
  complete(s, 30);
});

test('a lock that comes after a stop takes no work of the next user', async () => {
  for (const what of ['content', 'files']) {
    const s = setup(3);
    if (what === 'files') await s.filler.run();
    s.filler.start();
    if (what === 'files') s.filler.toPlan = new Set();
    const { exclusive } = s.store;
    s.store.exclusive = async (name, run) => {
      s.store.exclusive = exclusive;
      s.filler.stop();
      s.filler.start();
      await run();
      return true;
    };
    s.asked.plans = 0;
    await s.filler.run();
    assert.deepEqual([s.filler.toPlan, s.filler.filesDue, s.asked.plans], ['all', true, 0], what);
  }
});

test('while another tab brings the texts, this one plans no files', async () => {
  const s = setup(3);
  await s.filler.run();
  // The other tab started again with an empty copy, and told this one.
  s.kept.clear();
  s.filler.changed('all', false);
  s.now.locked.add('content');
  await s.filler.run();
  assert.equal(s.marks.size, 3);
  // It was closed before the end.
  s.now.locked.clear();
  await s.filler.run();
  assert.deepEqual([s.kept.size, s.marks.size, s.asked.files.length], [3, 3, 3]);
});

test('a plan whose rows a sync has just emptied deletes no file', async () => {
  const s = setup(3);
  await s.filler.run();
  const { filePlan } = s.store;
  s.store.filePlan = async () => {
    s.now.open = false;
    return { ...(await filePlan()), rows: [] };
  };
  s.filler.filesDue = true;
  await s.filler.run();
  assert.deepEqual([s.marks.size, s.filler.filesDue, s.state.copying], [3, true, false]);
  Object.assign(s.store, { filePlan });
  s.now.open = true;
  await s.filler.run();
  complete(s, 3);
  assert.equal(s.asked.files.length, 3);
});

test('a PDF whose text has no room here still has its file', async () => {
  const s = setup(3);
  const long = (id, day) => s.documents.set(id, { ...s.documents.get('d0'), id, category: 'pdf', text_size: 60 * 1024 * 1024, saved_at: `2026-01-0${day}T00:00:00Z` });
  long('p1', 1);
  long('p2', 2);
  await s.filler.run();
  assert.deepEqual(s.asked.without, ['p1']);
  assert.deepEqual([s.kept.get('p1').left, s.kept.get('p1').size, s.kept.get('p2').size], [true, 0, 4]);
  assert.ok(s.marks.size === 5);
  // A new one comes with a plan of some documents, and the oldest makes room.
  long('p3', 3);
  s.filler.changed(['p3'], false);
  await s.filler.run();
  assert.deepEqual(['p1', 'p2', 'p3'].map((id) => s.kept.get(id).size), [0, 0, 4]);
  // A change without a new text asks for nothing.
  const asked = s.asked.texts.length;
  s.filler.changed(['p1', 'p2', 'p3'], false);
  await s.filler.run();
  assert.equal(s.asked.texts.length, asked);
});
