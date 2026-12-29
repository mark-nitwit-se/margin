import assert from 'node:assert/strict';
import { test } from 'node:test';
import { FIELDS } from '../src/lib/fields.ts';
import { NeedsServer } from '../src/lib/filter.ts';
import { emptyList, fetchRows, isFilterQuery, Listing, listParams, MAX_ROWS, OVERLAP, PAGE, placeIn, problemQuery, reuseUnchanged, rowKey } from '../src/lib/listing.ts';
import { ApiError } from '../src/lib/requests.ts';

const doc = (id, more) => ({ id: String(id), rev: 1, title: `T${id}`, seen: false, tags: [], ...more });
/** The documents from `a` to `b`, both included. */
const docs = (a, b) => Array.from({ length: b - a + 1 }, (_, i) => doc(a + i));
const ids = (list) => list.map((d) => d.id);

/** A list on a server that has `now.docs`. With `now.hold`, a request waits until the test ends it. */
function setup(list) {
  const now = { docs: list, params: { location: 'inbox' }, open: null, hold: false, fail: null };
  const requests = [];
  const waiting = [];
  const errors = [];
  const s = emptyList();
  const listing = new Listing(s, {
    async get({ limit, offset, ...params }) {
      requests.push([offset, limit]);
      const answer = () => {
        if (now.fail) throw now.fail;
        return structuredClone((params.location === 'later' ? now.later : now.docs).slice(offset, offset + limit));
      };
      if (!now.hold) return answer();
      // What the server has when it reads the request, not when the answer arrives.
      const said = answer();
      return new Promise((resolve, reject) => waiting.push({ ok: () => resolve(said), fail: reject }));
    },
    params: () => now.params,
    openId: () => now.open,
    error: (e) => errors.push(e.message),
  });
  return { now, s, listing, requests, waiting, errors, ids: () => ids(s.docs) };
}

const sameIds = (t, a, b) => assert.deepEqual(t.ids(), ids(docs(a, b)));

// ---------------------------------------------------------------- which list

test('each view asks for its list', () => {
  const views = [
    { id: 'plain', query: 'tag:a', sort: 'saved', split: 'none' },
    { id: 'places', query: 'tag:a', sort: 'saved', split: 'location' },
    { id: 'seen', query: 'tag:a', sort: 'saved', split: 'seen' },
  ];
  const of = (view, category = '', tab = '') => {
    const p = listParams(view, views, category, tab);
    return p && JSON.parse(JSON.stringify(p));
  };
  assert.deepEqual(of({ kind: 'library', location: 'later' }), { location: 'later' });
  assert.deepEqual(of({ kind: 'library', location: 'later' }, 'pdf'), { location: 'later', category: 'pdf' });
  assert.deepEqual(of({ kind: 'feed', folder: 'News', unseenOnly: true }, 'pdf'), { location: 'feed', folder: 'News', seen: false }, 'the Feed has no categories');
  assert.deepEqual(of({ kind: 'feed', feedId: 'f', unseenOnly: false }), { location: 'feed', feed_id: 'f' });
  assert.deepEqual(of({ kind: 'search', q: ' harbour ' }), { q: 'harbour' });
  assert.deepEqual(of({ kind: 'search', q: 'tag:a harbour' }), { filter: 'tag:a harbour' });
  assert.equal(of({ kind: 'search', q: '  ' }), null);
  assert.deepEqual(of({ kind: 'view', id: 'plain' }, 'pdf', 'later'), { filter: 'tag:a', sort: 'saved' }, 'a view that is not split has no tab');
  assert.deepEqual(of({ kind: 'view', id: 'places' }, '', 'later'), { filter: 'tag:a', sort: 'saved', location: 'later' });
  assert.deepEqual(of({ kind: 'view', id: 'seen' }, '', 'unseen'), { filter: 'tag:a', sort: 'saved', seen: false });
  assert.deepEqual(of({ kind: 'view', id: 'seen' }), { filter: 'tag:a', sort: 'saved' });
  assert.equal(of({ kind: 'view', id: 'gone' }), null);
  assert.deepEqual(of({ kind: 'topic', topic: 'ai/agents' }), { filter: 'topic:ai/agents' });
  assert.deepEqual(of({ kind: 'problem', problem: 'no-topic' }), { filter: problemQuery('no-topic') });
  assert.deepEqual(of({ kind: 'problem', problem: 'paywall' }), { filter: 'problem:paywall' });
  assert.deepEqual(of({ kind: 'trash' }), { location: 'trash' });
  assert.equal(of({ kind: 'home' }), null);
});

test('a search with a field is a query, and one with an address or a time is not', () => {
  for (const q of ['tag:a', 'harbour AND (author:b)', 'words__gt:5']) assert.ok(isFilterQuery(q), q);
  for (const q of ['harbour', 'at 10:30', ': a']) assert.ok(!isFilterQuery(q), q);
});

// ---------------------------------------------------------------- rows

test('a row is another one after each change that a list can show', () => {
  const old = Object.fromEntries(Object.keys(FIELDS.documents).map((f) => [f, null]));
  const without = Object.keys(old).filter((f) => rowKey({ ...old, [f]: 'other' }) === rowKey(old));
  // The server moves `rev` with each change of these, and no change that waits on this device has them.
  assert.deepEqual(without.sort(), ['category', 'content_html', 'content_rev', 'feed_id', 'full_text', 'id', 'images', 'language', 'last_opened_at', 'pdf_text', 'read_from', 'refetch', 'replaced_rev', 'text_size', 'url']);
});

test('a refresh keeps the objects of the rows that did not change', () => {
  const old = [doc(1), doc(2), doc(3), doc(4)];
  // A share and a write of a job leave `updated_at` as it is and move `rev`. A change that waits here does not even do that.
  const fresh = [doc(4), doc(1, { rev: 2, shared_at: 'now' }), doc(2, { tags: ['a'] }), doc(3), doc(5)];
  const kept = reuseUnchanged(old, fresh);
  assert.deepEqual(ids(kept), ['4', '1', '2', '3', '5']);
  assert.deepEqual(kept.map((d) => old.includes(d)), [true, false, false, true, false]);
});

test('the place of a document in a newer list, or of the first one after it that is still there', () => {
  const old = docs(1, 5);
  assert.equal(placeIn(old, [doc(9), doc(3)], '3', 0), 1);
  assert.equal(placeIn(old, [doc(1), doc(5)], '3', 0), 1);
  assert.equal(placeIn(old, [doc(1), doc(2)], '3', 0), 2, 'nothing after it is left');
  // It left the old list before, and another row took its place.
  assert.equal(placeIn(old, [doc(1), doc(4), doc(5)], 'gone', 3), 1);
});

test('many rows come in parts, and one more than asked for says if there are more', async () => {
  const all = docs(1, 2500);
  const asked = [];
  const fetch = async ({ offset, limit }) => (asked.push([offset, limit]), all.slice(offset, offset + limit));
  const { docs: rows, more } = await fetchRows(fetch, {}, 0, 2400);
  assert.deepEqual([rows.length, more, asked], [2400, true, [[0, MAX_ROWS], [1000, MAX_ROWS], [2000, 401]]]);
  assert.deepEqual([(await fetchRows(fetch, {}, 0, 2500)).more, (await fetchRows(fetch, {}, 2400, 200)).docs.length], [false, 100]);
  // A row that moved down between two parts comes twice.
  const moving = async ({ offset, limit }) => (offset ? [doc(1000), doc(1001)] : all.slice(0, limit));
  assert.deepEqual(ids((await fetchRows(moving, {}, 0, 1500)).docs).slice(-2), ['1000', '1001']);
});

// ---------------------------------------------------------------- pages

test('the next page begins before the end of this one, and brings only what is new', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  assert.deepEqual([t.s.docs.length, t.s.more, t.s.number], [PAGE, true, 1]);
  await t.listing.loadMore();
  assert.deepEqual(t.requests.at(-1), [PAGE - OVERLAP, PAGE + OVERLAP + 1]);
  sameIds(t, 1, 400);
  // Three new rows at the top push known ones down. The new ones wait for a refresh.
  t.now.docs = [doc('a'), doc('b'), doc('c'), ...t.now.docs];
  await t.listing.loadMore();
  sameIds(t, 1, 450);
  assert.deepEqual([t.s.more, t.s.loadingMore, t.s.number], [false, false, 1]);
  const { length } = t.requests;
  await t.listing.loadMore();
  assert.equal(t.requests.length, length, 'there is nothing more to ask for');
});

test('a page of only known rows is skipped, because many new ones at the top pushed them down', async () => {
  const t = setup(docs(1, 1000));
  await t.listing.load();
  await t.listing.loadMore();
  sameIds(t, 1, 400);
  t.now.docs = [...docs(2001, 2250), ...t.now.docs];
  t.requests.length = 0;
  await t.listing.loadMore();
  // Rows 390 to 599 of the server are here already, so the next page follows at once.
  assert.deepEqual(t.requests, [[390, PAGE + OVERLAP + 1], [600, PAGE + 1]]);
  sameIds(t, 1, 550);
});

test('more new rows at the top than there are rows here look like a shorter list, and come after the others until a refresh', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  t.now.docs = [...docs(2001, 2420), ...t.now.docs];
  await t.listing.loadMore();
  assert.deepEqual(t.ids(), ids([...docs(1, 200), ...docs(2001, 2400)]));
  assert.equal(t.s.more, true);
  await t.listing.load(true);
  assert.deepEqual(t.ids(), ids([...docs(2001, 2420), ...docs(1, 180)]));
});

test('after a list got shorter, no row is left out', async () => {
  const t = setup(docs(1, 500));
  await t.listing.load();
  // The user opened 50 items of "Unseen", so the rows after them moved up by 50.
  t.now.docs = docs(51, 500);
  await t.listing.loadMore();
  // The page after row 190 begins at 241, so 201 to 240 are missing in it. The whole list has them.
  assert.deepEqual(t.requests.slice(1), [[PAGE - OVERLAP, PAGE + OVERLAP + 1], [0, 2 * PAGE + 1]]);
  sameIds(t, 1, 450);
  assert.equal(t.s.more, true);
});

test('a next page that fails waits for the user, and one runs at a time', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  t.now.fail = new Error('It broke.');
  await t.listing.loadMore();
  assert.deepEqual([t.s.moreError, t.s.loadingMore, t.errors], ['It broke.', false, []]);
  t.now.fail = null;
  await t.listing.loadMore();
  assert.equal(t.s.docs.length, PAGE);
  const [a, b] = [t.listing.loadMore(true), t.listing.loadMore(true)];
  assert.equal(a, b);
  await a;
  assert.deepEqual([t.s.docs.length, t.s.moreError], [400, '']);
});

test('a page of a list that the user left goes nowhere', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  t.now.hold = true;
  const page = t.listing.loadMore();
  t.now.later = docs(900, 901);
  t.now.params = { location: 'later' };
  const other = t.listing.load();
  assert.equal(t.s.loadingMore, false);
  t.waiting[1].ok();
  await other;
  t.waiting[0].ok();
  await page;
  assert.deepEqual(t.ids(), ['900', '901']);
  // The view changed, and its list did not begin to load yet.
  t.now.params = { location: 'inbox' };
  t.s.more = true;
  await t.listing.loadMore();
  assert.equal(t.waiting.length, 2);
});

// ---------------------------------------------------------------- loads

test('the older of two answers does not count, also if it comes last or fails', async () => {
  for (const end of ['ok', 'fail']) {
    const t = setup(docs(1, 3));
    t.now.later = docs(7, 8);
    t.now.hold = true;
    const first = t.listing.load();
    t.now.params = { location: 'later' };
    const second = t.listing.load();
    t.waiting[1].ok();
    await second;
    assert.equal(t.s.loading, false);
    t.waiting[0][end](new Error('It broke.'));
    await first;
    assert.deepEqual([t.ids(), t.s.number, t.s.loadError, t.errors], [['7', '8'], 1, '', []]);
  }
});

test('a refresh has as many rows as there were, in the same list', async () => {
  const t = setup(docs(1, 700));
  await t.listing.load();
  await t.listing.loadMore();
  const [first] = t.s.docs;
  t.s.focusIndex = 5;
  await t.listing.load(true);
  assert.deepEqual([t.requests.at(-1), t.s.docs.length, t.s.number, t.s.focusIndex], [[0, 401], 400, 1, 5]);
  assert.equal(t.s.docs[0], first);
  // Without `keepFocus` it is another list, at its top.
  await t.listing.load();
  assert.deepEqual([t.s.docs.length, t.s.number, t.s.focusIndex], [PAGE, 2, 0]);
});

test('a refresh that overtakes the first load of a list is that first load', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  await t.listing.loadMore();
  t.s.focusIndex = 7;
  t.now.later = docs(500, 900);
  t.now.params = { location: 'later' };
  await t.listing.load(true);
  assert.deepEqual([t.s.docs.length, t.s.number, t.s.focusIndex, t.listing.isCurrent], [PAGE, 2, 0, true]);
  t.now.params = { location: 'inbox' };
  assert.equal(t.listing.isCurrent, false);
});

test('an error of a refresh leaves the rows, and one of another list does not', async () => {
  const t = setup(docs(1, 3));
  await t.listing.load();
  t.now.fail = new Error('It broke.');
  await t.listing.load(true);
  assert.deepEqual([t.ids(), t.errors, t.s.loadError, t.s.loading], [['1', '2', '3'], ['It broke.'], '', false]);
  t.now.params = { location: 'later' };
  await t.listing.load();
  assert.deepEqual([t.ids(), t.errors.length, t.s.loadError], [[], 1, 'It broke.']);
  t.now.fail = new ApiError(400, 'Unknown field.');
  await t.listing.load();
  assert.deepEqual([t.s.listError, t.s.loadError], ['Unknown field.', '']);
  t.now.fail = new NeedsServer('import');
  await t.listing.load();
  assert.deepEqual([t.s.needsServer, t.s.listError], [true, '']);
  // A view without a list, such as Home.
  t.now.params = null;
  await t.listing.load();
  assert.deepEqual([t.s.needsServer, t.s.loading, t.ids()], [false, false, []]);
});

test('the end of a session is no error of the list', async () => {
  const t = setup(docs(1, 450));
  await t.listing.load();
  t.now.fail = new ApiError(401, 'Sign in again.');
  await t.listing.loadMore();
  assert.deepEqual([t.s.moreError, t.s.loadingMore, t.errors], ['', false, []]);
  // The app knows what to do with it, and the rows stay until then.
  t.now.params = { location: 'later' };
  await t.listing.load();
  assert.deepEqual([t.errors, t.s.loadError, t.s.listError, t.s.docs.length], [['Sign in again.'], '', '', PAGE]);
});

test('a next page that ends after a sign-out changes nothing', async () => {
  for (const end of ['ok', 'fail']) {
    const t = setup(docs(1, 450));
    await t.listing.load();
    t.now.hold = true;
    const page = t.listing.loadMore();
    t.listing.reset();
    // The next user has a page on its way, which the end of the old one must leave alone.
    const next = t.listing.load();
    t.waiting[1].ok();
    await next;
    const other = t.listing.loadMore();
    t.waiting[0][end](new Error('It broke.'));
    await page;
    assert.deepEqual([t.s.docs.length, t.s.loadingMore, t.s.moreError], [PAGE, true, '']);
    assert.equal(t.listing.loadMore(), other);
    t.waiting[2].ok();
    await other;
    assert.deepEqual([t.s.docs.length, t.s.loadingMore], [400, false]);
  }
});

test('after a sign-out nothing arrives, and the number of the list stays', async () => {
  const t = setup(docs(1, 3));
  await t.listing.load();
  t.now.hold = true;
  const late = t.listing.load(true);
  t.listing.reset();
  t.waiting[0].ok();
  await late;
  assert.deepEqual(t.s, { ...emptyList(), number: 1 });
});

// ---------------------------------------------------------------- the focus, and what is open

test('after the reader closes, the focus stays on its document, though rows before it are gone', async () => {
  const t = setup(docs(1, 9));
  await t.listing.load();
  t.now.open = '6';
  t.listing.opened('6');
  assert.deepEqual([t.s.focusIndex, t.s.fromList, t.s.docs[5].seen], [5, true, true]);
  // Items of "Unseen" that were read.
  t.now.docs = [doc(3), doc(6), doc(8)];
  t.now.open = null;
  t.listing.closed();
  await t.listing.load(true);
  assert.equal(t.s.docs[t.s.focusIndex].id, '6');
  // Any other refresh keeps the place in the list.
  t.now.docs = [doc(8), doc(3), doc(6)];
  await t.listing.load(true);
  assert.equal(t.s.focusIndex, 1);
  // A change on another device: the document is gone too, and the next one that is left has the focus.
  t.now.docs = [doc(8), doc(6)];
  t.listing.keepDocument();
  await t.listing.load(true);
  assert.equal(t.s.docs[t.s.focusIndex].id, '6');
  t.now.docs = [];
  t.listing.keepDocument();
  await t.listing.load(true);
  assert.equal(t.s.focusIndex, 0);
});

test('a document from the address is looked for in the first load of its list', async () => {
  for (const [id, found] of [['3', true], ['99', false]]) {
    const t = setup(docs(1, 5));
    t.now.open = id;
    t.listing.openedElsewhere(true);
    await t.listing.load();
    assert.deepEqual([t.s.fromList, t.s.focusIndex, t.s.place], found ? [true, 2, 2] : [false, 0, 0]);
    // Only that one load looks.
    t.now.docs = [doc(99), ...docs(1, 5)];
    await t.listing.load(true);
    assert.deepEqual([t.s.fromList, t.s.focusIndex], found ? [true, 3] : [false, 0]);
  }
  // A highlight on another screen opens a document of no list.
  const t = setup(docs(1, 5));
  await t.listing.load();
  t.now.open = '3';
  t.listing.openedElsewhere();
  await t.listing.load(true);
  assert.equal(t.s.fromList, false);
});

test('the neighbours of an open document that left its list are those of its place', async () => {
  const t = setup(docs(1, 5));
  await t.listing.load();
  t.now.open = '3';
  t.listing.opened('3');
  assert.deepEqual([t.listing.neighbourIndex(-1), t.listing.neighbourIndex(1)], [1, 3]);
  t.listing.drop('3');
  assert.deepEqual([t.s.docs[t.listing.neighbourIndex(-1)].id, t.s.docs[t.listing.neighbourIndex(1)].id], ['2', '4']);
  // One before it goes too.
  t.listing.drop('1');
  assert.deepEqual([t.s.docs[t.listing.neighbourIndex(-1)].id, t.s.docs[t.listing.neighbourIndex(1)].id], ['2', '4']);
  // The same after a refresh.
  t.now.docs = [doc(8), doc(2), doc(4), doc(5)];
  await t.listing.load(true);
  assert.deepEqual([t.s.docs[t.listing.neighbourIndex(-1)].id, t.s.docs[t.listing.neighbourIndex(1)].id], ['2', '4']);
});

test('a row that goes away moves the focus with its document', async () => {
  const t = setup(docs(1, 4));
  await t.listing.load();
  t.s.focusIndex = 2;
  t.listing.drop('1');
  assert.equal(t.s.docs[t.s.focusIndex].id, '3');
  t.listing.drop('3');
  assert.equal(t.s.docs[t.s.focusIndex].id, '4');
  t.listing.drop('4');
  assert.equal(t.s.docs[t.s.focusIndex].id, '2');
  t.listing.drop('not here');
  t.listing.patch(doc(2, { title: 'New' }));
  t.listing.patch(doc(50));
  assert.deepEqual(t.s.docs.map((d) => d.title), ['New']);
});
