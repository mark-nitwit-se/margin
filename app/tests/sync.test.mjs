import assert from 'node:assert/strict';
import { test } from 'node:test';
import { errorText, isNoAnswer } from '../src/lib/answers.ts';
import { patchLibrary } from '../src/lib/lists.ts';
import { afterSave, afterSync, applyPage, extendLease, furthestHere, furthestOf, isBeforeText, keepReading, isNews, mayWrite, mergeDocument, mergeHighlights, needsAll, planContent, progressToSend, pull, sendProgress, showReading, Superseded, takeLease } from '../src/lib/syncrules.ts';

/** The store of `local.ts`, in memory. A `write` that throws changes nothing. */
class Memory {
  data = { documents: new Map(), highlights: new Map(), feeds: new Map(), views: new Map(), content: new Map(), settings: null, cursor: null };
  writes = 0;
  /** Whose turn it is, and who this tab is. As without the locks of the browser. */
  lease = undefined;
  me = undefined;
  async cursor() {
    return this.data.cursor;
  }
  async write(change, since) {
    if (!mayWrite(this.data.cursor, since, this.me === undefined ? undefined : this.lease?.by, this.me)) throw new Superseded('old');
    this.writes++;
    const d = structuredClone(this.data);
    change({
      clear(all) {
        for (const kind of ['documents', 'highlights', 'feeds', 'views']) d[kind].clear();
        if (all) [d.cursor] = [null, d.content.clear()];
      },
      deleteDocument(id) {
        d.documents.delete(id);
        d.content.delete(id);
        for (const h of [...d.highlights.values()]) if (h.doc_id === id) d.highlights.delete(h.id);
      },
      deleteRow: (kind, id) => d[kind].delete(id),
      putRow: (kind, row) => d[kind].set(row.id, row),
      setSettings: (s) => (d.settings = s),
      setCursor: (n) => (d.cursor = n),
    });
    this.data = d;
  }
  ids = (kind) => [...this.data[kind].keys()].sort().join(' ');
}

const page = (p) => ({ reset: false, upto: 1, next: null, deleted: {}, settings: null, feeds: [], views: [], documents: [], highlights: [], ...p });
const doc = (id, more) => ({ id, title: id, ...more });
const mark = (id, doc_id, more) => ({ id, doc_id, ...more });

/** Answers in turn, and keeps the questions. An error is thrown. */
function server(...answers) {
  const asked = [];
  const ask = async (from) => {
    asked.push(from);
    const answer = answers.shift();
    if (answer instanceof Error) throw answer;
    return answer;
  };
  return { ask, asked };
}

test('inserts, updates and deletions', async () => {
  const store = new Memory();
  const s = server(
    page({ upto: 5, next: 'p2', documents: [doc('a'), doc('b')], feeds: [{ id: 'f' }], settings: { theme: 'dark' } }),
    page({ upto: 5, highlights: [mark('h1', 'a'), mark('h2', 'b')], views: [{ id: 'v' }] }),
    page({ upto: 9, documents: [doc('a', { title: 'new' })], deleted: { documents: ['b'], highlights: ['h1'], feeds: ['f', 'unknown'], views: ['v'] } }),
  );
  assert.deepEqual(await pull(store, s.ask), { everything: true, documents: ['a', 'b'], highlights: [{ id: 'h1', doc_id: 'a' }, { id: 'h2', doc_id: 'b' }], other: true, deleted: { documents: [], highlights: [] } });
  assert.equal(store.data.cursor, 5);
  store.data.content.set('b', 'text');
  assert.deepEqual(await pull(store, s.ask), { everything: false, documents: ['a'], highlights: [], other: true, deleted: { documents: ['b'], highlights: ['h1'] } });
  assert.deepEqual(s.asked, [{}, { next: 'p2' }, { since: 5 }]);
  assert.equal(store.data.documents.get('a').title, 'new');
  // The highlight of the deleted document goes with it, although no answer names it. So does the text.
  assert.deepEqual(['documents', 'highlights', 'feeds', 'views', 'content'].map(store.ids), ['a', '', '', '', '']);
  assert.deepEqual(store.data.settings, { theme: 'dark' });
  assert.equal(store.data.cursor, 9);
});

test('a highlight can come before its document', async () => {
  const store = new Memory();
  const s = server(page({ upto: 3, next: 'x', highlights: [mark('h', 'late')] }), page({ upto: 3, documents: [doc('late')] }));
  await pull(store, s.ask);
  assert.deepEqual([store.ids('highlights'), store.ids('documents')], ['h', 'late']);
});

test('a sync that breaks off keeps its cursor and starts again', async () => {
  const store = new Memory();
  const s = server(
    page({ upto: 5, next: 'p2', documents: [doc('gone'), doc('a')] }), new Error('no answer'),
    page({ upto: 7, documents: [doc('a')] }),
    page({ upto: 8, next: 'p2', documents: [doc('b')] }), new Error('no answer'),
    page({ upto: 9, documents: [doc('b')] }),
  );
  await assert.rejects(pull(store, s.ask));
  assert.equal(store.data.cursor, null);
  // The first sync has no deletions in it, so a document that was deleted in between must not stay.
  await pull(store, s.ask);
  assert.deepEqual([store.ids('documents'), store.data.cursor], ['a', 7]);
  await assert.rejects(pull(store, s.ask));
  assert.equal(store.data.cursor, 7);
  await pull(store, s.ask);
  assert.deepEqual([store.ids('documents'), store.data.cursor], ['a b', 9]);
  assert.deepEqual(s.asked, [{}, { next: 'p2' }, {}, { since: 7 }, { next: 'p2' }, { since: 7 }]);
});

test('a reset drops the copy, also in the middle', async () => {
  const store = new Memory();
  await pull(store, server(page({ upto: 5, documents: [doc('old')] })).ask);
  store.data.content.set('old', 'text');
  const s = server(page({ upto: 6, next: 'p2', documents: [doc('x')] }), { reset: true }, page({ upto: 2, documents: [doc('new')] }));
  const atReset = [];
  assert.equal((await pull(store, s.ask, () => atReset.push(store.ids('documents'), store.data.cursor))).everything, true);
  // The app hears of it when the copy is empty, before the first new page.
  assert.deepEqual(atReset, ['', null]);
  assert.deepEqual([store.ids('documents'), store.ids('content'), store.data.cursor], ['new', '', 2]);
  assert.deepEqual(s.asked, [{ since: 5 }, { next: 'p2' }, {}]);
  await assert.rejects(pull(store, server({ reset: true }, { reset: true }).ask), /twice/);
});

test('a sync without news writes nothing', async () => {
  const store = new Memory();
  await pull(store, server(page({ upto: 5 })).ask);
  const { writes } = store;
  assert.deepEqual(await pull(store, server(page({ upto: 5 })).ask), { everything: false, documents: [], highlights: [], other: false, deleted: { documents: [], highlights: [] } });
  assert.equal(store.writes, writes);
});

test('a page counts as a whole or not at all', async () => {
  const store = new Memory();
  await assert.rejects(store.write((t) => {
    applyPage(t, page({ documents: [doc('a')] }), true);
    throw new Error('full');
  }, null), /full/);
  assert.equal(store.ids('documents'), '');
});

test('a long random sequence ends with what the server has', async () => {
  let seed = 7;
  const random = (n) => (seed = (seed * 48271) % 2147483647) % n;
  // A small server: rows with the number of their last change, and what was deleted when.
  const rows = { documents: new Map(), highlights: new Map() };
  const deleted = [];
  const generation = Array(30).fill(0);
  let now = 0;
  const change = () => {
    now++;
    // An id never comes back after its deletion.
    const n = random(30);
    const id = `d${n}.${generation[n]}`;
    if (random(4) === 0) {
      if (!rows.documents.delete(id)) return;
      generation[n]++;
      deleted.push(['documents', id, now]);
      // As on the server, nobody hears of these.
      for (const h of [...rows.highlights.values()]) if (h.doc_id === id) rows.highlights.delete(h.id);
    } else if (random(3) === 0 && rows.documents.has(id)) {
      const h = `h${now}`;
      rows.highlights.set(h, { id: h, doc_id: id, rev: now });
    } else if (random(5) === 0 && rows.highlights.size) {
      const h = [...rows.highlights.keys()][random(rows.highlights.size)];
      rows.highlights.delete(h);
      deleted.push(['highlights', h, now]);
    } else rows.documents.set(id, { id, rev: now });
  };
  /**
   * One page, made only when it is asked for, as on the server: `upto` stays that of the first page, and each page has the rows
   * as they are now. A row that changed since then is not in it any more, and comes with the next sync. The place is the kind and the number
   * of the last row, because a deletion must not move the rows after it.
   */
  const KINDS = ['deleted', 'highlights', 'documents'];
  const pageFrom = ({ since, upto, kind, after }) => {
    const p = page({ upto, documents: [], highlights: [], deleted: {} });
    let room = 1 + random(5);
    for (let k = kind; k < KINDS.length; k++, after = since ?? 0) {
      const all = KINDS[k] === 'deleted' ? (since === undefined ? [] : deleted.map(([what, id, rev]) => ({ what, id, rev }))) : [...rows[KINDS[k]].values()];
      const left = all.filter((r) => r.rev > after && r.rev <= upto).sort((a, b) => a.rev - b.rev);
      for (const r of left.slice(0, room)) KINDS[k] === 'deleted' ? (p.deleted[r.what] ??= []).push(r.id) : p[KINDS[k]].push({ ...r });
      if (left.length > room) return { ...p, next: { since, upto, kind: k, after: room ? left[room - 1].rev : after } };
      room -= left.length;
    }
    return p;
  };
  const store = new Memory();
  let broken = 0;
  let between = 0;
  for (let round = 0; round < 400; round++) {
    for (let i = random(6); i > 0; i--) change();
    const sync = (steady) =>
      pull(store, async ({ since, next }) => {
        if (!steady) {
          if (random(12) === 0) throw new Error('no answer');
          if (random(60) === 0) return { reset: true };
          // The library changes while the pages are on their way.
          if (next) for (let i = random(4); i > 0; i--) change(between++);
        }
        return pageFrom(next ?? { since, upto: now, kind: 0, after: since ?? 0 });
      });
    if (!(await sync(false).catch(() => null))) broken++;
    // Now and then nothing changes for a while. Then the copy is what the server has.
    if (round % 5) continue;
    await sync(true);
    for (const kind of ['documents', 'highlights']) assert.deepEqual(Object.fromEntries(store.data[kind]), Object.fromEntries(rows[kind]), `round ${round}`);
  }
  assert.ok(broken > 10 && broken < 250 && between > 100, `${broken} ${between}`);
});

const nothing = { fetch: [], without: [], shorten: [], remove: [] };

test('which texts a device keeps', () => {
  const d = (id, location, more) => ({ id, location, category: 'article', status: 'ready', deleted_at: null, content_rev: 3, saved_at: '2026-01-01T00:00:00Z', ...more });
  const documents = [
    d('old', 'inbox'), d('new', 'later', { saved_at: '2026-02-01T00:00:00+00:00' }), d('short', 'shortlist', { saved_at: '2025-01-01T00:00:00Z' }), d('archive', 'archive'), d('feed', 'feed'),
    d('opened', 'feed'), d('pdf', 'inbox', { category: 'pdf', saved_at: '2026-01-15T00:00:00Z' }), d('image', 'later', { category: 'pdf', status: 'failed', saved_at: '2026-01-14T00:00:00Z' }),
    d('upload', 'inbox', { category: 'pdf', status: 'processing' }), d('failed', 'inbox', { status: 'failed' }), d('trash', 'inbox', { deleted_at: 'x' }), d('waits', 'inbox', { status: 'processing' }), d('stale', 'inbox', { saved_at: '2024-01-01T00:00:00Z' }),
  ];
  const kept = [
    { id: 'opened', content_rev: 3, opened: true, files: [] }, { id: 'trash', content_rev: 3, opened: true }, { id: 'stale', content_rev: 2, opened: false }, { id: 'gone', content_rev: 1, opened: true },
    { id: 'archive', content_rev: 3, opened: false },
  ];
  assert.deepEqual(planContent(documents, kept, 'lists'), { ...nothing, fetch: ['new', 'pdf', 'image', 'old', 'short', 'stale'], remove: ['trash', 'gone', 'archive'] });
  // An older version of the app stored the text, and nobody knows its files.
  assert.deepEqual(planContent([d('old', 'inbox')], [{ id: 'old', content_rev: 3, opened: false }], 'lists'), { ...nothing, fetch: ['old'] });
  assert.deepEqual(planContent(documents, [], 'library').fetch, ['new', 'pdf', 'image', 'old', 'archive', 'short', 'stale']);
  assert.deepEqual(planContent(documents, kept, 'nothing'), { ...nothing, remove: ['trash', 'stale', 'gone', 'archive'] });
});

test('the texts of PDFs have a room of their own', () => {
  const pdf = (id, day, text_size, more) => ({ id, location: 'inbox', category: 'pdf', status: 'ready', deleted_at: null, content_rev: 1, saved_at: `2026-01-${day}T00:00:00Z`, text_size, ...more });
  const has = (id, more) => ({ id, content_rev: 1, opened: false, size: 40, files: [], ...more });
  const documents = [pdf('archive', 30, 40, { location: 'archive' }), pdf('new', 20, 40), pdf('scan', 19, 0), pdf('long', 18, 90), pdf('old', 10, 40), { ...pdf('article', '05', undefined), category: 'article' }];
  // The lists before the archive, and the newest first. A smaller one can still fit after one that does not.
  const plan = planContent(documents, [], 'library', true, 100);
  assert.deepEqual(plan, { fetch: ['archive', 'new', 'scan', 'long', 'old', 'article'], without: ['archive', 'long'], shorten: [], remove: [] });
  // After that there is nothing more to do.
  const kept = documents.map((d) => (plan.without.includes(d.id) ? has(d.id, { size: 0, left: true }) : has(d.id)));
  assert.deepEqual(planContent(documents, kept, 'library', true, 100), nothing);
  // The user opened one that had no room. It stays until the next plan of everything.
  const opened = kept.map((k) => (k.id === 'long' ? has('long', { size: 90, opened: true }) : k));
  assert.deepEqual(planContent([documents[3]], [opened[3]], 'library', false, 100), nothing);
  assert.deepEqual(planContent(documents, opened, 'library', true, 100).shorten, ['long']);
  // A new one takes the room of an old one, and the text comes back when there is room again.
  const more = [...documents, pdf('newer', 25, 40)];
  assert.deepEqual(planContent(more, kept, 'library', true, 100), { fetch: ['newer'], without: [], shorten: ['old'], remove: [] });
  const without = kept.map((k) => (k.id === 'old' ? has('old', { size: 0, left: true }) : k));
  assert.deepEqual(planContent(documents, without, 'library', true, 100).fetch, ['old']);
  // A plan of some documents knows nothing of the others. It needs them only for a text that is new.
  assert.equal(needsAll([documents[4]], [without[4]]), false);
  assert.equal(needsAll([{ ...documents[4], content_rev: 2 }], [without[4]]), true);
  assert.equal(needsAll([documents[2], documents[5]], []), false);
  // 5,000 of them.
  const many = Array.from({ length: 5000 }, (_, i) => pdf(`p${i}`, 10, 730_000));
  const some = planContent(many, [], 'library');
  assert.deepEqual([some.fetch.length, some.fetch.length - some.without.length], [5000, 143]);
});

test('the progress from the time without a connection', () => {
  const p = { progress: 0.6, base: 0.3 };
  assert.equal(sendProgress(p, 0.3), true);
  // The server can have an older one, for example after the user went back on another device.
  assert.equal(sendProgress(p, 0.1), true);
  assert.equal(sendProgress(p, 0.4), false, 'read further on another device');
  assert.equal(sendProgress({ progress: 0.1, base: 0.3 }, 0.3), true, 'went back here');
  assert.equal(sendProgress({ progress: 0.3, base: 0.3 }, 0.3), false, 'nothing new');
});

test('the furthest place from the time without a connection', () => {
  const at = (reading_progress, furthest_progress) => ({ reading_progress, furthest_progress });
  const now = (progress, furthest, feed_text = false) => ({ progress, furthest, feed_text });
  assert.equal(furthestOf(at(0.4)), 0.4, 'a row from before there was a furthest place');
  assert.equal(furthestOf(at(0.4, 0.7)), 0.7);
  assert.equal(furthestOf(at(0.9, 0.7)), 0.7, 'a look further on is not read');

  // The user reads to 60 % and goes back to 20 %.
  let p = keepReading(undefined, now(0.6, 0.6), 0.3);
  p = keepReading(p, now(0.2, 0), 0.9);
  assert.deepEqual(p, { progress: 0.2, furthest: 0.6, feed_text: false, base: 0.3 });
  assert.deepEqual(progressToSend(p, at(0.3, 0.3)), { reading_progress: 0.2, furthest_progress: 0.6 });
  assert.deepEqual(progressToSend(p, at(0.3)), { reading_progress: 0.2, furthest_progress: 0.6 });
  assert.deepEqual(progressToSend(p, at(0.3, 0.8)), { reading_progress: 0.2, furthest_progress: 0.6 }, 'the server keeps the higher one');
  assert.deepEqual(progressToSend(p, at(0.5, 0.5)), { furthest_progress: 0.6 }, 'another device moved on: its place stays');
  assert.equal(progressToSend(p, at(0.5, 0.6)), null);
  assert.equal(progressToSend(p, at(0.2, 0.6)), null, 'the server has both');
  // A look at the end. The furthest place goes along, or the server would take the end as read.
  assert.deepEqual(progressToSend(keepReading(undefined, now(1, 0), 0.3), at(0.3, 0.3)), { reading_progress: 1, furthest_progress: 0 });
  // Stored by an app from before there was a furthest place.
  assert.deepEqual(progressToSend({ progress: 0.6, base: 0.3, feed_text: false }, at(0.3, 0.3)), { reading_progress: 0.6, furthest_progress: 0.6 });
  assert.equal(keepReading({ progress: 0.6, base: 0.3, feed_text: false }, now(0.1, 0), 0).furthest, 0.6);
  // The full article came between: a place in the text of the feed means nothing in it.
  assert.deepEqual(keepReading({ progress: 0.9, furthest: 1, base: 0.7, feed_text: true }, now(0.1, 0.1), 0), { progress: 0.1, furthest: 0.1, base: 0, feed_text: false });
  // The same for a new version of an article. The number stays with the place, so that the server knows it too.
  const old = keepReading(undefined, { ...now(0.9, 0.9), content_rev: 7 }, 0.3);
  assert.equal(old.content_rev, 7);
  assert.deepEqual(keepReading(old, { ...now(0.1, 0.1), content_rev: 9 }, 0), { progress: 0.1, furthest: 0.1, base: 0, feed_text: false, content_rev: 9 });
  assert.equal(afterSave(old, false, at(0.1, 0.1)).content_rev, 7);
});

test('a save that gets through before the sync does not lose the furthest place', () => {
  const at = (reading_progress, furthest_progress) => ({ reading_progress, furthest_progress });
  const p = { progress: 0.2, furthest: 0.6, base: 0.3, feed_text: false };
  const left = afterSave(p, false, at(0.25, 0.3));
  assert.deepEqual(left, { progress: null, furthest: 0.6, base: 0.25, feed_text: false });
  assert.deepEqual(progressToSend(left, at(0.25, 0.3)), { furthest_progress: 0.6 });
  // Another device goes back before the next round. The place that the server had already does not go over that.
  assert.deepEqual(progressToSend(left, at(0.1, 0.3)), { furthest_progress: 0.6 });
  assert.equal(progressToSend(left, at(0.1, 0.6)), null);
  assert.equal(afterSave(p, false, at(0.25, 0.6)), null, 'the server has all of it');
  // The connection goes again: the new place starts from what the server has now.
  assert.deepEqual(keepReading(left, { progress: 0.4, furthest: 0.4, feed_text: false }, 0.25), { progress: 0.4, furthest: 0.6, base: 0.25, feed_text: false });
  // It is about the text of the feed, and the save was in the full article.
  assert.equal(afterSave({ progress: 1, furthest: 1, base: 0, feed_text: true }, false, at(0.1, 0.1)), null);
});

test('a progress that waits shows on the row', () => {
  const row = { category: 'article', full_text: null, reading_progress: 0.3, furthest_progress: 0.5 };
  const shown = (p, of = row) => {
    const d = { ...of };
    showReading(d, p);
    return [d.reading_progress, d.furthest_progress];
  };
  assert.deepEqual(shown(null), [0.3, 0.5]);
  assert.deepEqual(shown({ progress: 0.1, furthest: 0.4, base: 0.3, feed_text: false }), [0.1, 0.5]);
  assert.deepEqual(shown({ progress: 0.2, furthest: 0.8, base: 0.3, feed_text: false }), [0.2, 0.8]);
  assert.deepEqual(shown({ progress: 0.9, furthest: 0.1, base: 0.3, feed_text: false }), [0.9, 0.5]);
  assert.deepEqual(shown({ progress: null, furthest: 0.8, base: 0.3, feed_text: false }), [0.3, 0.8]);
  // Read to the end in the text of the feed.
  const waits = { progress: 1, furthest: 1, base: 0, feed_text: true };
  const item = { category: 'rss', reading_progress: 0, furthest_progress: 0 };
  assert.deepEqual(shown(waits, { ...item, full_text: 'pending' }), [1, 1]);
  assert.deepEqual(shown(waits, { ...item, full_text: 'done' }), [0, 0], 'the full article is there');
  // Only what waits here counts beside the answer of the server, which can have a furthest place that the user set back.
  assert.equal(furthestHere(row, null), 0);
  assert.equal(furthestHere(row, { progress: 0.2, furthest: 0.4, base: 0.3, feed_text: false }), 0.4);
  assert.equal(furthestHere({ ...item, full_text: 'done' }, waits), 0);
  // A new version of the article took the place of the text at 9. Only that counts, and not a copy of an image, which moves `content_rev`.
  const old = { progress: 0.9, furthest: 0.9, base: 0.3, feed_text: false, content_rev: 7 };
  assert.deepEqual(shown(old, { ...row, content_rev: 9, replaced_rev: 9 }), [0.3, 0.5]);
  assert.equal(furthestHere({ ...row, content_rev: 9, replaced_rev: 9 }, old), 0);
  assert.deepEqual(shown(old, { ...row, content_rev: 9, replaced_rev: null }), [0.9, 0.9]);
  assert.deepEqual(shown({ ...old, content_rev: 9 }, { ...row, content_rev: 11, replaced_rev: 9 }), [0.9, 0.9]);
});

test('what is from before a new version of an article', () => {
  // A text on this device, and a row with highlights that a sync brought before or after it.
  assert.equal(isBeforeText({ content_rev: 7 }, { replaced_rev: 9 }), true);
  assert.equal(isBeforeText({ content_rev: 9 }, { replaced_rev: 9 }), false);
  assert.equal(isBeforeText({ content_rev: 7 }, { replaced_rev: null }), false, 'only images came');
  assert.equal(isBeforeText({ content_rev: 7 }, {}), false, 'stored before there were new versions');
  assert.equal(isBeforeText({ content_rev: 7 }, null), false);
  assert.equal(isBeforeText({}, { replaced_rev: 9 }), false, 'nobody knows');
});

test('highlights of an answer do not undo what the user just did', () => {
  const h = (id, note = null) => ({ id, text: id, note, color: 'yellow', tags: [], start_offset: 0, end_offset: 1 });
  const shown = [h('a', 'mine'), h('new'), h('b')];
  const ids = (list) => list.map((x) => `${x.id}${x.note ?? ''}`).sort().join(' ');
  assert.equal(ids(mergeHighlights(shown, [h('a', 'old'), h('b', 'theirs'), h('removed'), h('c')], new Set(['a', 'new', 'removed']))), 'amine btheirs c new');
  assert.equal(mergeHighlights(shown, [h('b'), h('a', 'mine'), h('new')], new Set()), shown);
  assert.equal(ids(mergeHighlights(shown, [h('b')], new Set())), 'b');
});

const news = (p) => ({ everything: false, documents: [], highlights: [], other: false, deleted: { documents: [], highlights: [] }, ...p });

test('a document that changes during a sync of many pages stays open', async () => {
  const store = new Memory();
  // The user opens `b` after the first page. It is above `upto` then, and in none of the pages.
  const first = await pull(store, server(page({ upto: 5, next: 'p2', documents: [doc('a')] }), page({ upto: 5, documents: [doc('c')] })).ask);
  assert.equal(store.data.documents.has('b'), false);
  const shown = { rev: 6, content_rev: 1, status: 'ready', deleted_at: null };
  assert.equal(afterSync('b', first, null, shown), 'nothing');
  const second = await pull(store, server(page({ upto: 6, documents: [doc('b', shown)] })).ask);
  assert.equal(afterSync('b', second, store.data.documents.get('b'), shown), 'take');
  const third = await pull(store, server(page({ upto: 7, deleted: { documents: ['b'] } })).ask);
  assert.equal(afterSync('b', third, null, shown), 'close');
});

test('what the reader does after a sync', () => {
  const row = (more) => ({ rev: 5, content_rev: 2, status: 'ready', deleted_at: null, ...more });
  const does = (copy, shown) => afterSync('a', news({ documents: ['a'] }), copy, row(shown));
  assert.equal(does(row({ rev: 6 })), 'take');
  assert.equal(does(row({ rev: 4 })), 'nothing', 'the screen is newer');
  assert.equal(does(row({ rev: 6, content_rev: 6 })), 'load');
  assert.equal(does(row({ rev: 6, status: 'failed' })), 'load');
  assert.equal(does(row({ rev: 6, content_rev: 6 }), { status: 'processing' }), 'nothing');
  assert.equal(does(row({ rev: 6, deleted_at: 'x' })), 'close');
  assert.equal(does(row({ rev: 4, deleted_at: 'x' })), 'nothing', 'restored here since');
  assert.equal(does(row({ rev: 6, deleted_at: 'x' }), { deleted_at: 'x' }), 'take', 'opened from the Trash');
});

test('a tab that slept does not write over a newer sync', async () => {
  const store = new Memory();
  await pull(store, server(page({ upto: 5, documents: [doc('a', { title: 'one' })] })).ask);
  let time = 0;
  const turn = (me, lease) => (lease && (store.lease = lease), (store.me = me), !!lease);
  assert.ok(turn(1, takeLease(store.lease, 1, time)));
  // Tab 1 sleeps between its question and its answer, and tab 2 does a whole sync.
  const slow = async () => {
    time = 60_000;
    assert.ok(turn(2, takeLease(store.lease, 2, time)));
    await pull(store, server(page({ upto: 9, documents: [doc('a', { title: 'three' })] })).ask);
    store.lease = undefined;
    store.me = 1;
    // Its timer wakes up first. It must not take the turn again, although nobody has it.
    assert.equal(extendLease(store.lease, 1, time), null);
    return page({ upto: 7, documents: [doc('a', { title: 'two' })] });
  };
  await assert.rejects(pull(store, slow), Superseded);
  assert.deepEqual([store.data.documents.get('a').title, store.data.cursor], ['three', 9]);
});

test('a first sync that slept does not mix with that of another tab', async () => {
  const store = new Memory();
  store.lease = takeLease(undefined, 1, 0);
  store.me = 1;
  const answers = [
    async () => page({ upto: 5, next: 'p2', documents: [doc('a')] }),
    async () => {
      // Another tab starts again, and breaks off after its first page. The cursor is still null.
      [store.lease, store.me] = [takeLease(store.lease, 2, 60_000), 2];
      await assert.rejects(pull(store, server(page({ upto: 6, next: 'p2', documents: [doc('b')] }), new Error('no answer')).ask), /no answer/);
      [store.lease, store.me] = [undefined, 1];
      return page({ upto: 5, documents: [doc('c')] });
    },
  ];
  await assert.rejects(pull(store, () => answers.shift()()), Superseded);
  assert.deepEqual([store.ids('documents'), store.data.cursor], ['b', null]);
});

test('whose turn it is', () => {
  const mine = takeLease(undefined, 1, 0);
  assert.equal(takeLease(mine, 2, 9000), null);
  assert.equal(takeLease(mine, 2, 11_000).by, 2);
  assert.equal(extendLease(mine, 1, 11_000).until, 21_000, 'late, but nobody took it');
  assert.equal(extendLease({ by: 2, until: 0 }, 1, 11_000), null);
  // With the locks of the browser there is no note, and the cursor alone says it.
  assert.equal(mayWrite(5, 5), true);
  assert.equal(mayWrite(6, 5), false);
  assert.equal(mayWrite(5, 5, undefined, 1), false);
});

test('an old answer does not take back a change', () => {
  const shown = { rev: 5, content_rev: 1, tags: ['new'], content_html: 'x', status: 'ready' };
  assert.equal(mergeDocument(shown, { ...shown, rev: 4, tags: [] }), shown);
  assert.deepEqual(mergeDocument(shown, { ...shown, rev: 6, tags: ['theirs'] }).tags, ['theirs']);
  const merged = mergeDocument(shown, { ...shown, rev: 4, tags: [], content_rev: 3, replaced_rev: 3, content_html: 'y' });
  assert.deepEqual([merged.rev, merged.tags, merged.content_html, merged.content_rev, merged.replaced_rev], [5, ['new'], 'y', 3, 3]);
});

test('which changes of a sync the lists do not have yet', () => {
  const own = new Set(['d', 'h']);
  assert.equal(isNews(news({ highlights: [{ id: 'h', doc_id: 'x' }] }), own), false, 'an edit of a highlight');
  assert.equal(isNews(news({ documents: ['d'], highlights: [{ id: 'new', doc_id: 'd' }] }), own), false, 'a new highlight');
  assert.equal(isNews(news({ documents: ['d'], deleted: { documents: [], highlights: ['h'] } }), own), false);
  assert.equal(isNews(news({ highlights: [{ id: 'other', doc_id: 'x' }] }), own), true);
  assert.equal(isNews(news({ documents: ['d', 'x'] }), own), true);
  assert.equal(isNews(news({ deleted: { documents: ['x'], highlights: [] } }), own), true);
  assert.equal(isNews(news({ other: true }), own), true);
  assert.equal(isNews(news({ documents: ['d'] }), new Set([true])), true);
});

test('a small sync in the library in memory', () => {
  const library = { documents: [doc('a'), doc('b'), doc('c')], highlights: [mark('h1', 'a'), mark('h2', 'b'), mark('h3', 'c')], feeds: [], views: [] };
  const fresh = { documents: [doc('b', { title: 'new' }), doc('d')], highlights: [mark('h4', 'd')], feeds: [{ id: 'f' }], views: [] };
  const next = patchLibrary(library, fresh, { documents: ['a', 'b', 'd'], highlights: ['h3', 'h4'] });
  assert.deepEqual(next.documents.map((d) => d.title), ['new', 'c', 'd']);
  // Those of `a` go with it. Those of `b`, which only changed, stay.
  assert.deepEqual(next.highlights.map((h) => h.id), ['h2', 'h4']);
  assert.deepEqual(next.feeds, [{ id: 'f' }]);
  assert.equal(library.documents.length, 3);
});

test('which answers are those of a server', () => {
  const margin = errorText('{"error":"The server had a problem with its database."}');
  assert.equal(margin, 'The server had a problem with its database.');
  for (const body of ['<html>Bad gateway</html>', '', 'null', '{"error":{"code":1}}', '{"message":"x"}']) assert.equal(errorText(body), null, body);
  assert.equal(isNoAnswer(500, margin), false);
  assert.equal(isNoAnswer(503, margin), false, 'the database is busy');
  for (const status of [500, 502, 503, 504, 521, 530]) assert.equal(isNoAnswer(status, null), true, `${status}`);
  for (const status of [502, 504, 520, 522, 530]) assert.equal(isNoAnswer(status, 'text'), true, `${status}`);
  for (const status of [400, 409, 413]) assert.equal(isNoAnswer(status, null), false, `${status}`);
  assert.equal(isNoAnswer(404, null), true, 'a proxy that lost the server');
  assert.equal(isNoAnswer(404, 'not found'), false);
  for (const status of [401, 403, 429]) {
    assert.equal(isNoAnswer(status, null), true, `${status}: the login of a proxy`);
    assert.equal(isNoAnswer(status, 'Sign in again.'), false, `${status}`);
  }
});
