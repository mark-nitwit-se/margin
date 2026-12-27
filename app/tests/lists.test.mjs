import assert from 'node:assert/strict';
import { test } from 'node:test';
import { NeedsServer, QueryError } from '../src/lib/filter.ts';
import * as lists from '../src/lib/lists.ts';

const at = (day, hour = 0) => new Date(Date.UTC(2026, 0, day, hour)).toISOString();
let n = 0;
const doc = (id, more) => ({
  id, title: `Title ${id}`, author: null, url: `https://example.com/${id}`, site_name: null, excerpt: null, note: null, tags: [], category: 'article', status: 'ready', location: 'inbox', seen: true, feed_id: null,
  word_count: 100, reading_progress: 0, highlight_count: 0, saved_at: at(++n), updated_at: at(1), last_opened_at: null, published_at: null, deleted_at: null, ...more,
});
const library = {
  documents: [
    doc('a', { word_count: 0, tags: ['x', '😀', '～'] }),
    doc('b', { word_count: 900, last_opened_at: at(5), reading_progress: 0.5, title: 'Read-later apps', author: 'Zoë' }),
    // The same time in another form.
    doc('c', { saved_at: '2026-01-02T01:00:00+01:00', word_count: 900, last_opened_at: at(6), reading_progress: 0.99, note: 'about apps' }),
    doc('d', { location: 'later', last_opened_at: at(4), reading_progress: 0.1, furthest_progress: 0.9, site_name: 'Later read' }),
    doc('e', { location: 'feed', category: 'rss', feed_id: 'f1', seen: false }),
    doc('f', { location: 'later', category: 'rss', feed_id: 'f1', tags: ['x'] }),
    doc('g', { location: 'feed', category: 'rss', feed_id: 'f2', seen: false }),
    doc('h', { deleted_at: at(9), location: 'archive', tags: ['x', 'gone'] }),
  ],
  highlights: [
    { id: 'h2', doc_id: 'd', tags: ['q'], created_at: at(3), start_offset: 5, page: null },
    { id: 'h1', doc_id: 'd', tags: [], created_at: at(3), start_offset: 9, page: null },
    { id: 'h3', doc_id: 'a', tags: ['q'], created_at: at(4), start_offset: 1, page: null },
    { id: 'h4', doc_id: 'h', tags: ['gone'], created_at: at(8), start_offset: 1, page: null },
    { id: 'h5', doc_id: 'not here', tags: [], created_at: at(8), start_offset: 1, page: null },
  ],
  feeds: [
    { id: 'f2', title: 'beta', folder: null, created_at: at(1) },
    { id: 'f1', title: 'Alpha', folder: 'News', created_at: at(2) },
    { id: 'f3', title: 'beta', folder: 'News', created_at: at(1) },
  ],
  views: [
    { id: 'v2', position: 2, created_at: at(1), query: 'words__gt:500', show_count: true },
    { id: 'v1', position: 1, created_at: at(2), query: 'words__gt:500', show_count: false },
    { id: 'v3', position: 2, created_at: at(2), query: 'import:3', show_count: true },
  ],
};
const ids = (p) => lists.listDocs(library, p).map((d) => d.id).join('');

test('what is in each list', () => {
  for (const [params, want] of [
    [{ location: 'inbox' }, 'cba'], [{ location: 'library' }, 'fdcba'], [{ location: 'feed' }, 'ge'], [{ location: 'trash' }, 'h'], [{}, 'gfedcba'], [{ location: 'nowhere' }, ''],
    [{ category: 'rss', location: 'later' }, 'f'], [{ tag: 'x' }, 'fa'], [{ feed_id: 'f1' }, 'fe'], [{ folder: 'News' }, 'fe'], [{ folder: 'None' }, ''], [{ location: 'feed', seen: false }, 'ge'], [{ seen: true }, 'fdcba'],
    [{ filter: 'words__gt:500' }, 'cb'], [{ filter: 'location:later', category: 'rss' }, 'f'], [{ filter: ' ' }, 'gfedcba'],
    [{ limit: 2 }, 'gf'], [{ limit: 2, offset: 5 }, 'ba'], [{ limit: 0 }, 'g'], [{ offset: 99 }, ''],
  ]) assert.equal(ids(params), want, JSON.stringify(params));
});

test('the order of each sort, with the id for equal ones', () => {
  for (const [sort, want] of [
    ['saved', 'cba'], ['oldest', 'acb'], ['updated', 'cba'], ['opened', 'cba'], ['longest', 'cba'], ['shortest', 'cba'], ['highlighted', 'acb'], ['continue', 'b'], ['unknown', 'cba'],
  ]) assert.equal(ids({ location: 'inbox', sort }), want, sort);
  assert.equal(ids({ sort: 'continue' }), 'bd');
  assert.equal(ids({ sort: 'highlighted' }), 'adgfecb');
});

test('the search in the fields of the copy', () => {
  for (const [q, want] of [
    ['read', 'bd'], ['READ LAT', 'bd'], ['read-later', 'b'], ['zoë app', 'b'], ['apps', 'bc'], ['apps title', 'c'], ['app title', ''], ['ead', ''], ['???', 'gfedcba'], ['x', 'fa'], ['read nothing', ''],
  ]) assert.equal(ids({ q }), want, q);
  assert.equal(ids({ q: 'read', sort: 'saved' }), 'db');
});

test('the search finds the summary and the topics, and an old row has none', () => {
  const documents = [doc('p', { summary: 'About a <b>walrus</b>.', topics: ['ai/coding-agents'] }), doc('q')];
  const found = (q) => lists.listDocs({ ...library, documents }, { q }).map((d) => d.id).join('');
  assert.deepEqual(['walrus', 'coding-agents', 'title', 'nothing'].map(found), ['p', 'p', 'qp', '']);
});

test('a query that is wrong, or that needs the server', () => {
  assert.throws(() => ids({ filter: 'colour:red' }), QueryError);
  assert.throws(() => ids({ filter: 'import:3' }), NeedsServer);
});

test('counts, tags, feeds and views', () => {
  assert.deepEqual(lists.counts(library), { trash: 1, inbox: 3, later: 2, feed: 2, feed_unseen: 2, processing: 0, feeds_pending: 0 });
  // By code point, as in the database: the wide tilde is before the emoji.
  assert.deepEqual(lists.tags(library), [{ name: 'x', count: 2 }, { name: '～', count: 1 }, { name: '😀', count: 1 }]);
  assert.deepEqual(lists.feeds(library).map((f) => [f.id, f.unseen]), [['f1', 1], ['f2', 1], ['f3', 0]]);
  assert.deepEqual(lists.views(library).map((v) => [v.id, v.count]), [['v1', null], ['v2', 2], ['v3', null]]);
  assert.ok(!('position' in lists.views(library)[0]) && !('created_at' in lists.feeds(library)[0]));
});

test('highlights', () => {
  assert.deepEqual(lists.allHighlights(library).map((h) => [h.id, h.doc_title]), [['h3', 'Title a'], ['h1', 'Title d'], ['h2', 'Title d']]);
  assert.deepEqual(lists.allHighlights(library, 'q').map((h) => h.id), ['h3', 'h2']);
  assert.deepEqual(lists.highlightTags(library), [{ name: 'q', count: 2 }]);
  assert.deepEqual(lists.inTextOrder(library.highlights.filter((h) => h.doc_id === 'd')).map((h) => h.id), ['h2', 'h1']);
});

test('the highlights that the daily review never shows', () => {
  const out = { ...library, highlights: library.highlights.map((h) => ({ ...h, review: ['h1', 'h3', 'h4'].includes(h.id) ? 'never' : null })) };
  assert.deepEqual(lists.allHighlights(out, undefined, 'never').map((h) => h.id), ['h3', 'h1']);
  assert.deepEqual(lists.allHighlights(out, 'q', 'never').map((h) => h.id), ['h3']);
});

test('topics, their totals, the summaries and the matches of a query', () => {
  const documents = [
    doc('p', { summary: 'One', topics: ['ai', 'ai/agents'] }),
    doc('q', { summary: null, topics: ['ai/agents'], problem: 'captcha' }),
    doc('r'),
    doc('s', { summary: 'Gone', topics: ['ai', 'old'], problem: 'captcha', deleted_at: at(9) }),
    doc('t', { location: 'feed' }),
  ];
  const l = { ...library, documents };
  assert.deepEqual(lists.topics(l), [
    { name: 'ai', count: 1, description: '', made_by: null },
    { name: 'ai/agents', count: 2, description: '', made_by: null },
  ]);
  // A document with two topics of a group counts once.
  assert.deepEqual([...lists.topicTotals(l)], [['ai', 2]]);
  assert.deepEqual(lists.summaries(l), { done: 1, all: 3 });
  assert.equal(lists.matches(l, 'problem:captcha'), 1);
  assert.throws(() => lists.matches(l, 'organized:true'), NeedsServer);
});
