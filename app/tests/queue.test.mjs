import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { apply, atOnce, before, canGo, cleanTags, describe, enqueue, givesUp, marksWith, mergedReview, metadataProblem, newId, nextSend, outcome, problemOf, record, requestsOf, scopeOfBulk, scopeOfList, sendQueue, stuck, waiting, without } from '../src/lib/queue.ts';
import { counts, tags as tagList } from '../src/lib/lists.ts';
import { AT, MINUTE, Refused, Server, Store, change, doc, edit, library, make, mark, move, randomSequence, range, seen, tag, trash, unmark } from './queue-model.mjs';

let ids = 0;
/** Adds changes one after the other, as a user makes them. */
const add = (queue, ...changes) => changes.reduce((q, c) => enqueue(q, c, { id: `e${++ids}`, at: AT, title: 'Title' }), queue);
const tried = (queue) => queue.map((e) => ({ ...e, tried: true }));

test('what the lists show for each kind', () => {
  const rows = library([doc('a', { tags: ['old'] }), doc('b', { deleted_at: AT }), doc('c', { highlight_count: 1 }), doc('f', { location: 'feed' })], [mark('h', 'c', { tags: ['x'] }), mark('g', 'c')]);
  const before = structuredClone(rows);
  const queue = add([], move('a', 'inbox', 'archive'), tag('a', ['old'], ['New ', 'favorite']), edit('a', { title: ' T ', author: '' }, { title: 'a', author: '' }), trash('b', false), trash('c', true),
    seen(['f'], true), make('n', 'a', { note: 'n', tags: ['Z', 'a'] }), change('h', 'c', { color: 'blue', from: 'yellow', add: ['y'], remove: ['x'] }), unmark('g', 'c'));
  const { documents: [a, b, c, f], highlights } = apply(rows, queue);
  assert.deepEqual([a.location, a.seen, a.tags, a.title, a.author, a.edited_fields, a.highlight_count, a.updated_at], ['archive', true, ['favorite', 'new'], 'T', null, ['title', 'author'], 1, AT]);
  assert.deepEqual([b.deleted_at, c.deleted_at, c.highlight_count, f.seen], [null, AT, 0, true]);
  assert.deepEqual(highlights.map((h) => [h.id, h.color, h.tags, h.note]), [['h', 'blue', ['y'], null], ['n', 'yellow', ['a', 'z'], 'n']]);
  // The lists and the counts follow.
  const shown = apply(rows, queue);
  assert.deepEqual([counts(shown).trash, counts(shown).archive, counts(shown).inbox, counts(shown).feed_unseen], [1, 1, 1, 0]);
  assert.deepEqual(tagList(shown).map((t) => t.name), ['favorite', 'new']);
  // Only a sync changes the rows themselves. Rows without a change are the same objects, and an empty queue costs nothing.
  assert.deepEqual(rows, before);
  assert.equal(apply(rows, add([], move('a', 'inbox', 'later'))).documents[1], rows.documents[1]);
  assert.equal(apply(rows, []), rows);
  // A document that is not here, or not any more.
  assert.deepEqual(apply(library([]), queue).documents, []);
});

test('a note that waits is in the lists, unless another device changed that note', () => {
  const rows = library([doc('a', { note: 'old' }), doc('b', { note: 'theirs' })], [mark('h', 'a')]);
  const shown = apply(rows, [], [['document:a', { text: 'mine', base: 'old' }], ['document:b', { text: 'mine', base: 'old' }], ['highlight:h', { text: ' n ', base: '' }]]);
  assert.deepEqual([...shown.documents.map((d) => d.note), shown.highlights[0].note], ['mine', 'theirs', 'n']);
});

test('changes of the same thing are one', () => {
  const [q] = [add([], move('a', 'inbox', 'later'), move('b', 'inbox', 'later'), move('a', 'later', 'archive'), move('a', 'archive', 'shortlist'))];
  assert.deepEqual(q.map((e) => [e.target, e.to, e.from]), [['b', 'later', 'inbox'], ['a', 'shortlist', 'inbox']]);
  const t = add([], tag('a', ['x'], ['x', 'y']), tag('a', ['x', 'y'], ['y', 'z']));
  assert.deepEqual([t.length, t[0].add, t[0].remove], [1, ['y', 'z'], ['x']]);
  const m = add([], edit('a', { title: 'T' }, { title: 'a' }), edit('a', { author: 'A' }, { author: '' }), edit('a', { title: 'T2' }, { title: 'T' }, ['title']));
  assert.deepEqual([m.length, m[0].set], [1, { title: 'T2', author: 'A' }]);
  // A new highlight takes its changes in.
  const h = add([], make('n', 'a', { tags: ['one'] }), change('n', 'a', { color: 'pink', from: 'yellow' }), change('n', 'a', { add: ['two'], remove: ['one'] }));
  assert.deepEqual([h.length, h[0].kind, h[0].body.color, h[0].body.tags], [1, 'highlight', 'pink', ['two']]);
  const s = add([], seen(['a'], true), seen(['b'], true), seen(['a', 'c'], true));
  assert.deepEqual(s.map((e) => e.ids), [['a', 'b', 'c']]);
  const k = add([], change('h', 'a', { color: 'pink', from: 'yellow' }), change('h', 'a', { color: 'blue', from: 'pink' }), change('h', 'a', { add: ['t'] }));
  assert.deepEqual([k.length, k[0].color, k[0].from, k[0].add], [1, 'blue', 'yellow', ['t']]);
});

test('an undo leaves nothing to send', () => {
  const nothing = [
    [move('a', 'inbox', 'archive'), move('a', 'archive', 'inbox')],
    [move('a', 'inbox', 'archive'), move('a', 'archive', 'later'), move('a', 'later', 'archive'), move('a', 'archive', 'inbox')],
    [trash('a', true), trash('a', false)],
    [tag('a', [], ['x']), tag('a', ['x'], [])],
    [tag('a', ['x'], []), tag('a', [], ['x'])],
    [seen(['a'], true), seen(['a'], false)],
    [make('n', 'a'), change('n', 'a', { color: 'blue', from: 'yellow' }), unmark('n', 'a')],
    [change('h', 'a', { color: 'blue', from: 'yellow' }), change('h', 'a', { color: 'yellow', from: 'blue' })],
    [edit('a', { title: 'T' }, { title: 'a' }), edit('a', { title: 'a' }, { title: 'T' }, ['title'], ['title'])],
    [edit('a', { title: 'T' }, { title: 'E' }, ['title']), edit('a', { title: 'E' }, { title: 'T' }, ['title'])],
  ];
  for (const changes of nothing) assert.deepEqual(add([], ...changes), [], JSON.stringify(changes));
  // The user typed the old title by hand: then it counts as theirs, and that is a change.
  assert.equal(add([], edit('a', { title: 'T' }, { title: 'a' }), edit('a', { title: 'a' }, { title: 'T' }, ['title'])).length, 1);
  // A deletion takes the changes of the highlight along.
  assert.deepEqual(add([], change('h', 'a', { add: ['x'] }), unmark('h', 'a')).map((e) => e.kind), ['unmark']);
});

test('the range of a highlight', () => {
  const [a, b, c] = [range(0, 5), range(0, 9), range(2, 9)];
  const from = (r, fromRange, more) => change('h', 'a', { range: r, fromRange, ...more });
  // The last one counts, as a whole, and the user sees the words from before.
  const [e, ...rest] = add([], from(b, a, { quote: 'old words' }), change('h', 'a', { color: 'pink', from: 'yellow', quote: b.text }), from(c, b, { quote: b.text }));
  assert.deepEqual([rest, e.range, e.fromRange, e.color, e.quote], [[], c, a, 'pink', 'old words']);
  assert.deepEqual(requestsOf(e)[0].body, { color: 'pink', add_tags: [], remove_tags: [], ...c });
  assert.deepEqual(problemOf(e, 404, 'No.').values.find(([name]) => name === 'New text'), ['New text', c.text]);
  // Back to the first range is nothing, and the rest stays.
  assert.deepEqual(add([], from(b, a), from(c, b), from(a, c)), []);
  const left = add([], from(b, a), change('h', 'a', { add: ['x'] }), from(a, b));
  assert.deepEqual([left.length, left[0].range, left[0].add], [1, undefined, ['x']]);
  // The server can have the first one, so the old range is sent.
  assert.deepEqual(add(tried(add([], from(b, a))), from(a, b))[0].range, a);
  // A new highlight that waits gets the range itself.
  const [made, ...none] = add([], make('n', 'a', { text_page: 2, note: 'n', tags: ['t'] }), change('n', 'a', { range: { ...b, text_page: 1 }, fromRange: a }), change('n', 'a', { range: c, fromRange: b }));
  assert.deepEqual([none, made.kind, made.body.start_offset, made.body.end_offset, made.body.text, made.body.text_page, made.body.note, made.body.tags], [[], 'highlight', 2, 9, c.text, undefined, 'n', ['t']]);
  // It goes with the number of its text, and with none if it has none.
  const numbered = add([], from(b, a, { content_rev: 7 }), change('h', 'a', { color: 'pink', from: 'yellow' }));
  assert.deepEqual(requestsOf(numbered[0])[0].body, { color: 'pink', add_tags: [], remove_tags: [], ...b, content_rev: 7 });
  assert.equal(add(numbered, from(c, b, { content_rev: 9 }))[0].content_rev, 9);
  assert.ok(!('content_rev' in add(numbered, from(a, b, { content_rev: 9 }))[0]));
  assert.equal(add([], make('n', 'a', { content_rev: 7 }), change('n', 'a', { range: b, fromRange: a, content_rev: 9 }))[0].body.content_rev, 9);
  assert.equal(add([], make('n', 'a', { content_rev: 7 }), change('n', 'a', { color: 'pink' }))[0].body.content_rev, 7);
  assert.deepEqual(add(tried(add([], make('n', 'a'))), change('n', 'a', { range: b, fromRange: a })).map((x) => x.kind), ['highlight', 'mark']);
  // The lists have it at once, and nothing else changes.
  const rows = library([doc('a')], [mark('h', 'a', { note: 'n', tags: ['t'], text_page: 3 })]);
  const { updated_at: _, ...shown } = apply(rows, add([], from(c, a))).highlights[0];
  const { updated_at: __, ...was } = rows.highlights[0];
  assert.deepEqual(shown, { ...was, ...c, text_page: null });
  // An entry of an older version has none.
  const old = { id: 'o', at: AT, title: '', kind: 'mark', target: 'h', doc: 'a', quote: 'q', color: 'blue', add: [], remove: [] };
  assert.deepEqual(requestsOf(old)[0].body, { color: 'blue', add_tags: [], remove_tags: [] });
  assert.equal(apply(rows, [old]).highlights[0].text, 'text h');
});

test('how often the daily review shows a highlight', () => {
  const review = (to, from, more) => change('h', 'a', { review: to, fromReview: from, ...more });
  const [e, ...rest] = add([], review('often', 'normal'), change('h', 'a', { color: 'pink', from: 'yellow' }), review('never', 'often'));
  assert.deepEqual([rest, e.review, e.fromReview, e.color], [[], 'never', 'normal', 'pink']);
  assert.deepEqual(requestsOf(e)[0].body, { color: 'pink', add_tags: [], remove_tags: [], review: 'never' });
  assert.deepEqual(describe(e).values, [['Color', 'pink'], ['Daily review', 'Never again']]);
  // "Never again" and its undo leave nothing, and the rest stays.
  assert.deepEqual(add([], review('never', 'rarely'), review('rarely', 'never')), []);
  const [left] = add([], review('never', 'normal'), change('h', 'a', { add: ['x'] }), review('normal', 'never'));
  assert.deepEqual([left.review, left.add], [undefined, ['x']]);
  // The server can have the first one.
  assert.equal(add(tried(add([], review('never', 'normal'))), review('normal', 'never'))[0].review, 'normal');
  // The lists have it at once. A row from before has no such field.
  const { review: _, ...older } = mark('h', 'a');
  for (const row of [mark('h', 'a'), older]) assert.equal(apply(library([doc('a')], [row]), add([], review('never', 'normal'))).highlights[0].review, 'never');
  assert.equal(apply(library([doc('a')], [mark('h', 'a', { review: 'often' })]), add([], review('normal', 'often'))).highlights[0].review, null);
  // A new highlight that waits takes it in.
  const q = add([], make('n', 'a'), change('n', 'a', { review: 'rarely', fromReview: 'normal' }));
  assert.deepEqual([q.length, requestsOf(q[0])[0].body.review, apply(library([doc('a')]), q).highlights[0].review], [1, 'rarely', 'rarely']);
  // An entry of an older version has none.
  const old = { id: 'o', at: AT, title: '', kind: 'mark', target: 'h', doc: 'a', quote: 'q', color: 'blue', add: [], remove: [] };
  assert.equal(apply(library([doc('a')], [mark('h', 'a', { review: 'often' })]), [old]).highlights[0].review, 'often');
  assert.equal(add([old], review('never', 'often'))[0].fromReview, 'often');
});

test('a change of a highlight that is deleted already', () => {
  const [a, b] = [range(0, 5), range(0, 9)];
  const mark = (r, fromRange) => change('h', 'a', { range: r, fromRange });
  // Resize, delete, and then the undo of the resize.
  const deleted = add([], mark(b, a), unmark('h', 'a'));
  assert.deepEqual(deleted.map((e) => e.kind), ['unmark']);
  assert.equal(add(deleted, mark(a, b)), deleted);
  assert.equal(add(deleted, change('h', 'a', { color: 'blue', from: 'yellow' })), deleted);
  assert.equal(add(tried(deleted), mark(a, b)).length, 1);
  // Another highlight has nothing to do with it.
  assert.equal(add(deleted, change('g', 'a', { color: 'blue', from: 'yellow' })).length, 2);
});

test('the highlight of an image that waits', () => {
  const rows = library([doc('a')]);
  const q = add([], make('n', 'a', { text: 'A cat', start_offset: 4, end_offset: 4, image: 'https://a.test/i' }), change('n', 'a', { color: 'blue', from: 'yellow' }));
  const h = apply(rows, q).highlights[0];
  assert.deepEqual([q.length, h.image, h.start_offset, h.end_offset, h.color, h.text], [1, 'https://a.test/i', 4, 4, 'blue', 'A cat']);
  assert.equal(requestsOf(q[0])[0].body.image, 'https://a.test/i');
});

test('what the server can have already is taken back with a request', () => {
  const again = (first, ...rest) => add(tried(add([], first)), ...rest).map((e) => [e.kind, e.tried]);
  assert.deepEqual(again(move('a', 'inbox', 'archive'), move('a', 'archive', 'inbox')), [['move', true]]);
  assert.deepEqual(again(trash('a', true), trash('a', false)), [['trash', true]]);
  assert.deepEqual(again(make('n', 'a'), unmark('n', 'a')), [['unmark', undefined]]);
  // The server answers the same highlight again, without what changed since. So that goes on its own.
  assert.deepEqual(again(make('n', 'a'), change('n', 'a', { color: 'blue', from: 'yellow' })), [['highlight', true], ['mark', undefined]]);
  const t = add(tried(add([], tag('a', [], ['x']))), tag('a', ['x'], []));
  assert.deepEqual([t[0].add, t[0].remove], [[], ['x']]);
  const s = add(tried(add([], seen(['a', 'b'], true))), seen(['a'], false));
  assert.deepEqual(s.map((e) => [e.seen, e.ids]), [[true, ['b']], [false, ['a']]]);
  // An online change without an answer comes in as one that was tried.
  const [e] = enqueue([], move('a', 'inbox', 'later'), { id: 'x', at: AT, title: '', tried: true });
  assert.equal(add([e], move('a', 'later', 'inbox')).length, 1);
});

test('seen and moved', () => {
  // A move makes the document seen, so "unseen" from before is of no use, and one from after counts.
  assert.deepEqual(add([], seen(['a', 'b'], false), move('a', 'feed', 'later')).map((e) => e.ids ?? e.target), [['b'], 'a']);
  const rows = library([doc('a', { location: 'feed' })]);
  const q = add([], seen(['a'], true), move('a', 'feed', 'later'), seen(['a'], false));
  assert.equal(apply(rows, q).documents[0].seen, false);
});

test('tags and metadata follow the rules of the server', () => {
  assert.deepEqual(cleanTags([' B', 'a', 'b', '', '  ']), ['a', 'b']);
  // The server has the same cases (`metadata_tests.rs`).
  const { cases, lengths } = JSON.parse(readFileSync(new URL('../../server/src/metadata_cases.json', import.meta.url), 'utf8'));
  for (const c of cases) assert.equal(metadataProblem(c.set, c.found), c.error ?? '', JSON.stringify(c));
  for (const c of lengths) assert.equal(metadataProblem({ [c.field]: 'é'.repeat(c.length) }, c.found ? [c.field] : []), c.error ?? '', JSON.stringify(c));
  assert.match(newId(), /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
});

// ---------------------------------------------------------------- sending

/** Sends the queue. `there`: the server is there when a request gets no answer. */
let clock = Date.parse('2026-03-01T00:00:00Z');
const run = (store, request, { there = false, mayGo = () => true } = {}) => sendQueue(store, { request, isThere: async () => there, mayGo, now: () => clock });

test('sends the oldest first, one at a time, and keeps what was sent until the next sync', async () => {
  const rows = library([doc('a'), doc('b', { deleted_at: AT }), doc('c')], [mark('h', 'a')]);
  const s = new Server(rows);
  const store = new Store(rows, add([], trash('c', true), make('n', 'a'), unmark('h', 'a'), move('c', 'inbox', 'later'), trash('b', false)));
  let running = 0;
  const send = async (r) => {
    assert.equal(++running, 1);
    await null;
    s.handle(r);
    running--;
  };
  assert.deepEqual(await run(store, send), { sent: 5, refused: 0 });
  assert.deepEqual(s.log, ['POST /documents/b/restore', 'POST /documents/a/highlights', 'DELETE /highlights/h', 'PATCH /documents/c', 'DELETE /documents/c']);
  assert.deepEqual([store.entries.length, waiting(store.entries).length], [5, 0]);
  // They are not sent again.
  assert.deepEqual(await run(store, send), { sent: 0, refused: 0 });
});

test('what each answer means', async () => {
  const [m, t, back, h, k, u] = add([], move('a', 'inbox', 'later'), trash('b', true), trash('c', false), make('n', 'd'), change('g', 'd', { add: ['x'] }), unmark('z', 'd'));
  assert.deepEqual([m, t, back, h, k, u].map((e) => outcome(e, 404)), ['refused', 'done', 'refused', 'refused', 'refused', 'done']);
  assert.deepEqual([undefined, 0, -1, 401, 429, 503, 500, 409, 400, 413].map((s) => outcome(h, s)), ['unclear', 'unclear', 'stop', 'stop', 'stop', 'stop', 'failed', 'refused', 'refused', 'refused']);
  assert.equal(problemOf(h, 409, '').text, 'A highlight could not be saved: the text of "Title" changed.');
  assert.equal(problemOf(h, 400, 'This PDF has no text view yet.').text, 'A highlight could not be saved: This PDF has no text view yet.');
  assert.equal(problemOf(h, 404, '').text, 'A highlight could not be saved: "Title" was deleted on another device.');
  assert.deepEqual([problemOf(h, 404, '').quote, problemOf(h, 404, '', 'my note').note], ['words', 'my note']);
  assert.equal(problemOf(m, 404, '').text, '"Title" was deleted on another device, so your change was not saved.');
});

test('no answer keeps everything, a refusal is told and the rest goes on', async () => {
  const rows = library([doc('a'), doc('b')]);
  const queue = add([], move('a', 'inbox', 'later'), make('n', 'gone'), move('gone', 'inbox', 'later'), tag('gone', [], ['x']), tag('b', [], ['x']));
  const s = new Server(rows);
  const store = new Store(rows, queue);
  let answers = 1;
  const first = await run(store, async (r) => {
    if (!answers--) throw new Refused(0);
    s.handle(r);
  });
  assert.deepEqual([first.sent, first.refused, first.error.status], [1, 0, 0]);
  assert.deepEqual([store.entries.length, waiting(store.entries).length, store.entries.filter((e) => e.tried).length], [5, 4, 2]);
  assert.deepEqual(await run(store, async (r) => s.handle(r)), { sent: 1, refused: 3 });
  // Each one is told, also with the same words: what the user wanted is different.
  const gone = '"Title" was deleted on another device, so your change was not saved.';
  assert.deepEqual(store.problems.map((p) => [p.text, p.values]), [['A highlight could not be saved: "Title" was deleted on another device.', []], [gone, [['Moved to', 'Later']]], [gone, [['Tags added', 'x']]]]);
  assert.deepEqual([s.documents.get('a').location, s.documents.get('b').tags, waiting(store.entries)], ['later', ['x'], []]);
});


test('one change that never gets through does not hold up the others, and is told in the end', async () => {
  const rows = library([doc('a'), doc('b')]);
  for (const error of [new Refused(0), new Error('This is not an answer of a Margin server.'), new Refused(500, 'Something went wrong.')]) {
    const s = new Server(rows);
    const store = new Store(rows, add([], make('n', 'a'), change('n', 'a', { add: ['x'] }), move('a', 'inbox', 'later'), move('b', 'inbox', 'later')));
    store.entries = [...tried(store.entries.slice(0, 1)), ...store.entries.slice(1)];
    let tries = 0;
    const send = async (r) => {
      if (r.path.endsWith('/highlights')) throw (tries++, error);
      s.handle(r);
    };
    // Also the move of the same document: it does not need the highlight.
    assert.deepEqual(await run(store, send, { there: true }), { sent: 2, refused: 0 });
    assert.deepEqual([s.documents.get('a').location, s.documents.get('b').location, waiting(store.entries).length], ['later', 'later', 1]);
    // It is not sent again at once, and not for long only because time goes by.
    assert.deepEqual([await run(store, send, { there: true }), tries], [{ sent: 0, refused: 0 }, 1]);
    assert.ok(nextSend(store.entries, clock) > 0);
    clock += 60 * MINUTE;
    assert.equal(nextSend(store.entries, clock), 0);
    await run(store, send, { there: true });
    assert.equal(stuck(store.entries).length, 1);
    // Offline in between: that says nothing about the change.
    clock += 6 * MINUTE;
    assert.ok((await run(store, async () => { throw new Refused(0); }, { there: false })).error);
    assert.equal(stuck(store.entries)[0].failed.times, 2);
    // Others got through since, so after some tries it is given up, with its text.
    for (let i = 0; i < 3; i++, clock += 6 * MINUTE) await run(store, send, { there: true });
    assert.deepEqual([tries, waiting(store.entries).length, store.problems.length, store.problems[0].quote], [5, 0, 1, 'words']);
  }
});

test('a server that cannot write takes nothing away from the user', async () => {
  const ids = ['a', 'b', 'c', 'd', 'e'];
  const rows = library(ids.map((id) => doc(id)));
  const s = new Server(rows);
  const store = new Store(rows, add([], ...ids.map((id) => move(id, 'inbox', 'later'))));
  let asked = 0;
  const full = async () => {
    asked++;
    throw new Refused(500, 'Something went wrong.');
  };
  // Not all of them each time.
  assert.equal((await run(store, full)).error.status, 500);
  assert.equal(asked, 3);
  // For half a day.
  for (let i = 0; i < 12 * 12; i++, clock += 5 * MINUTE) await run(store, full);
  assert.deepEqual([waiting(store.entries).length, store.problems.length], [5, 0]);
  clock += 5 * MINUTE;
  assert.deepEqual(await run(store, async (r) => s.handle(r)), { sent: 5, refused: 0 });
  // One change alone has nothing to compare with. It takes a day.
  const failure = { times: 100, since: 0, again: 0, why: '' };
  assert.deepEqual([givesUp(failure, 23 * 60 * MINUTE), givesUp(failure, 24 * 60 * MINUTE), givesUp({ ...failure, others: true }, 10 * MINUTE), givesUp({ ...failure, others: true, times: 4 }, 60 * MINUTE)], [false, true, true, false]);
});

test('a highlight that does not get through holds up only what depends on it', async () => {
  const rows = library([doc('a', { highlight_count: 3 })], [mark('h1', 'a'), mark('h2', 'a'), mark('h3', 'a')]);
  const s = new Server(rows);
  const store = new Store(rows, add([], { ...make('n', 'a'), replaces: ['h1'] }, unmark('h1', 'a'), unmark('h2', 'a'), change('h3', 'a', { color: 'blue', from: 'yellow' })));
  // Sent before, so a change of it is a request of its own.
  store.entries = add(tried(store.entries.slice(0, 1)).concat(store.entries.slice(1)), change('n', 'a', { color: 'pink', from: 'yellow' }));
  await run(store, async (r) => {
    if (r.method === 'POST') throw new Refused(0);
    s.handle(r);
  }, { there: true });
  assert.deepEqual([...s.highlights.values()].map((h) => [h.id, h.color]), [['h1', 'yellow'], ['h3', 'blue']]);
  assert.deepEqual(waiting(store.entries).map((e) => [e.kind, e.target]), [['highlight', 'n'], ['unmark', 'h1'], ['mark', 'n']]);
});

test('a merged highlight that is refused leaves the old ones', async () => {
  const rows = library([doc('a', { highlight_count: 3 })], [mark('h1', 'a'), mark('h2', 'a'), mark('other', 'a')]);
  const s = new Server(rows);
  const merged = { ...make('n', 'a', { note: 'both' }), replaces: ['h1', 'h2'] };
  const store = new Store(rows, add([], merged, unmark('h1', 'a'), unmark('h2', 'a'), unmark('other', 'a')));
  assert.equal(apply(rows, store.entries).highlights.length, 1);
  const order = [];
  await run(store, async (r) => {
    order.push(r.method);
    if (r.method === 'POST') throw new Refused(409);
    s.handle(r);
  });
  assert.deepEqual([[...s.highlights.keys()], store.problems.length, store.problems[0].note], [['h1', 'h2'], 1, 'both']);
  assert.deepEqual(apply(s.rows(), store.entries).highlights.map((h) => h.id), ['h1', 'h2']);
  // While it only fails, they are not deleted either.
  const again = new Store(rows, add([], merged, unmark('h1', 'a')));
  await run(again, async () => { throw new Refused(500); });
  assert.equal(waiting(again.entries).length, 2);
  assert.deepEqual(without(again.entries, again.entries[0]), []);
});

test('another title is not the one of a job any more', () => {
  const title = (value) => apply(library([doc('a', { title: 'Of the job', found_title: 'Old' })]), add([], edit('a', { title: value }, { title: 'Of the job' }))).documents[0];
  assert.deepEqual([title('Old').found_title, title('Mine').found_title], [null, null]);
  assert.equal(title('Of the job').found_title, 'Old');
});

test('what the user did is in the problem', () => {
  const all = add([], edit('a', { excerpt: 'A long summary', author: '' }, {}), move('b', 'inbox', 'archive'), change('h', 'c', { color: 'blue', from: 'pink', add: ['x', 'y'], remove: ['z'] }), seen(['a', 'b'], true));
  assert.deepEqual(all.map((e) => problemOf(e, 400, 'No.').values), [
    [['Summary from the page', 'A long summary'], ['Author', 'Removed']],
    [['Moved to', 'Archive']],
    [['Color', 'blue'], ['Tags added', 'x, y'], ['Tags removed', 'z']],
    [['Marked as seen', '2 items']],
  ]);
  assert.deepEqual([describe(all[1]).text, describe(all[2]).quote], ['A move of "Title"', 'q']);
  // The title is not known while the copy is made again.
  assert.equal(problemOf({ ...all[1], title: '' }, 404, '').text, 'A document was deleted on another device, so your change was not saved.');
});

test('nothing is sent for a user who is gone', async () => {
  const store = new Store(library([doc('a')]), add([], seen(Array.from({ length: 2500 }, (_, i) => `d${i}`), true), move('a', 'inbox', 'later')));
  let [asked, here] = [0, true];
  const result = await run(store, async () => { asked++; here = false; }, { mayGo: () => here });
  assert.deepEqual([asked, result.sent, waiting(store.entries).length], [1, 0, 2]);
});

test('a change that comes in late does not go over a newer one', () => {
  const late = (queue, change, at = '2026-01-31T10:00:00.000Z') => enqueue(queue, change, { id: `late${++ids}`, at, title: 'Title', tried: true });
  // Archive hung, the user pressed Later, and then the first request failed.
  let q = late(add([], move('a', 'archive', 'later')), move('a', 'inbox', 'archive'));
  assert.deepEqual(q.map((e) => [e.to, e.tried]), [['later', true]]);
  q = late(add([], change('h', 'a', { color: 'blue', from: 'pink' })), change('h', 'a', { color: 'pink', from: 'yellow', add: ['x'] }));
  assert.deepEqual(q.map((e) => [e.color, e.add, e.tried]), [['blue', ['x'], true]]);
  q = late(add([], edit('a', { title: 'New' }, { title: 'Old' })), edit('a', { title: 'Old', author: 'A' }, { title: 'a', author: '' }));
  assert.deepEqual(q.map((e) => [e.set, e.tried]), [[{ title: 'New', author: 'A' }, true]]);
  q = late(add([], trash('a', false)), trash('a', true));
  assert.deepEqual(q.map((e) => e.trashed), [false]);
  q = late(add([], seen(['a', 'b'], false)), seen(['a'], true));
  assert.equal(apply(library([doc('a', { seen: true })]), q).documents[0].seen, false);
  q = late(add([], unmark('n', 'a')), make('n', 'a'));
  assert.deepEqual(q.map((e) => e.kind), ['unmark']);
  // One of another document stays as it is, and a newer one wins as always.
  q = late(add([], move('b', 'inbox', 'later')), move('a', 'inbox', 'archive'));
  assert.deepEqual(q.map((e) => [e.target, e.to, e.tried]), [['b', 'later', undefined], ['a', 'archive', true]]);
  q = late(add([], move('a', 'inbox', 'later')), move('a', 'later', 'archive'), '2026-03-01T10:00:00.000Z');
  assert.deepEqual(q.map((e) => e.to), ['archive']);
});

test('a change that went past the queue is shown and not sent again', () => {
  const more = () => ({ id: `r${++ids}`, at: '2026-02-02T10:00:00.000Z', title: '' });
  let q = record(add([], move('b', 'inbox', 'later')), move('a', 'inbox', 'archive'), more());
  assert.deepEqual([apply(library([doc('a')]), q).documents[0].location, waiting(q).map((e) => e.target)], ['archive', ['b']]);
  // Together with others that wait, it goes with them.
  q = record(add([], seen(['b'], true)), seen(['a'], true), more());
  assert.deepEqual(waiting(q).map((e) => e.ids), [['b', 'a']]);
});

test('a change in the middle of the send', async () => {
  const rows = library([doc('a')]);
  const s = new Server(rows);
  const store = new Store(rows, add([], move('a', 'inbox', 'later')));
  await run(store, async (r) => {
    // The user goes on while the first request is on its way.
    if (!s.log.length) store.entries = add(store.entries, move('a', 'later', 'inbox'));
    s.handle(r);
  });
  assert.deepEqual([s.documents.get('a').location, s.log.length], ['inbox', 2]);
  // A highlight that is deleted while it is on its way is deleted there too.
  store.entries = add([], make('n', 'a'));
  await run(store, async (r) => {
    if (r.method === 'POST') store.entries = add(store.entries, unmark('n', 'a'));
    s.handle(r);
  });
  assert.equal(s.highlights.size, 0);
});

test('tags go on top of those that the server has now', async () => {
  // The user saw `x`. Another device added `other` and removed nothing.
  const rows = library([doc('a', { tags: ['other', 'x'] })], [mark('h', 'a', { tags: ['other', 'x'] })]);
  const s = new Server(rows);
  await run(new Store(rows, add([], tag('a', ['x'], ['mine']), change('h', 'a', { add: ['mine'], remove: ['x'] }))), async (r) => s.handle(r));
  assert.deepEqual([s.documents.get('a').tags, s.highlights.get('h').tags], [['mine', 'other'], ['mine', 'other']]);
  // Also when nobody here knows the document, such as while the copy is made again.
  assert.deepEqual(requestsOf(add([], tag('a', ['x'], ['mine']))[0])[0].body, { add_tags: ['mine'], remove_tags: ['x'] });
  // A new highlight keeps its own tags when a change follows before the next sync.
  const store = new Store(rows, add(tried(add([], make('n', 'a', { tags: ['one'] }))), change('n', 'a', { add: ['two'] })));
  await run(store, async (r) => s.handle(r));
  assert.deepEqual(s.highlights.get('n').tags, ['one', 'two']);
});

test('many items are marked in parts', () => {
  const [e] = add([], seen(Array.from({ length: 2500 }, (_, i) => `d${i}`), true));
  assert.deepEqual(requestsOf(e).map((r) => r.body.select.ids.length), [1000, 1000, 500]);
});

test('what the lists showed offline is what the server has after the send, in 2000 random sequences', async () => {
  for (let seed = 1; seed <= 2000; seed++) {
    await randomSequence(seed, (rows) => {
      const model = new Server(rows);
      return { model, handle: async (r) => model.handle(r), rows: async () => model.rows() };
    });
  }
});

test('which changes a list or a bulk action waits for', () => {
  const queue = add([], move('a', 'inbox', 'archive'), tag('b', [], ['x']), edit('c', { title: 'T' }, { title: 'c' }), trash('d', true), seen(['e', 'f'], true), make('n', 'g'), change('h', 'g', { color: 'blue' }));
  const kinds = (scope) => before(queue, scope).map((e) => e.kind).sort().join();
  const list = (p) => kinds(scopeOfList(p));
  assert.equal(kinds({}), 'highlight,mark,metadata,move,seen,tags,trash');
  assert.equal(list({ location: 'trash' }), 'trash');
  assert.equal(list({ location: 'inbox', category: 'pdf' }), 'move,trash');
  assert.equal(list({ tag: 'x' }), 'tags,trash');
  assert.equal(list({ location: 'feed', seen: false, feed_id: 'f' }), 'move,seen,trash');
  assert.equal(list({ q: 'word' }), 'metadata,trash');
  assert.equal(list({ filter: 'tag:x AND words__lt:100' }), 'tags,trash');
  assert.equal(list({ filter: 'NOT (location:feed OR highlights__gt:0)' }), 'highlight,move,seen,trash');
  assert.equal(list({ filter: 'word author:x' }), 'metadata,trash');
  assert.equal(list({ filter: 'shared:true' }), 'trash');
  assert.equal(list({ filter: 'topic:ai OR kind:news OR language:en OR problem:any OR organized:false OR organize_version__lt:2' }), 'trash');
  // Every change of a document changes the time of its last change. And nobody knows what a query means that is not valid.
  for (const filter of ['updated__gt:7daysago', 'opened__gt:1', 'nothing:1', 'tag:"x']) assert.equal(list({ filter }), kinds({}), filter);
  // An action waits for what it would mix with too.
  assert.equal(kinds(scopeOfBulk({ list: { location: 'inbox' } }, { add_tag: 'y' })), 'move,tags,trash');
  assert.equal(kinds(scopeOfBulk({ ids: ['a', 'b'] }, { move: 'later' })), 'move');
  assert.equal(kinds(scopeOfBulk({ ids: ['b'] }, { remove_tag: 'x' })), 'tags');
  assert.equal(kinds(scopeOfBulk({ ids: ['z'] }, { delete: true })), '');
  assert.equal(kinds({ ids: ['f'] }), 'seen');
  assert.equal(kinds({ ids: ['g'] }), 'highlight,mark');
});

test('only what an action waits for is tried again, with what has to go before it', () => {
  const failed = { times: 3, since: 0, again: 9e15, why: 'x' };
  const queue = add([], make('n', 'g'), { ...make('m', 'g'), replaces: ['n2'] }, unmark('n2', 'g'), trash('d', true)).map((e) => ({ ...e, failed }));
  const again = (scope) => atOnce(queue, scope).filter((e) => e.failed.again === 0).map((e) => e.target);
  assert.deepEqual([again({ kinds: ['trash'] }), again({ kinds: ['unmark'] }), again({ kinds: ['tags'] })], [['d'], ['m', 'n2'], []]);
  assert.deepEqual([canGo(queue, { ids: ['g'] }, 1), canGo(atOnce(queue), { ids: ['g'] }, 1), canGo([], {}, 1)], [false, true, false]);
});

test('the frequency of a highlight that takes the place of others', () => {
  const of = (...reviews) => mergedReview(reviews.map((review) => ({ review })));
  assert.deepEqual([of(), of(null), of('never'), of('never', 'never'), of('often', 'never')], [undefined, undefined, 'never', 'never', 'often']);
  // "Never" is not for the text of the others.
  assert.deepEqual([of('never', null), of('never', 'rarely', 'often'), of(null, 'often')], [undefined, 'rarely', undefined]);
});

test('highlights of a review with the changes that wait', () => {
  const rows = [mark('b', 'x'), mark('a', 'y', { review: 'often' }), mark('gone', 'x')];
  const queue = add([], change('a', 'y', { review: 'never', add: ['t'] }), unmark('gone', 'x'), make('new', 'x'), move('x', 'inbox', 'later'));
  assert.deepEqual(marksWith(rows, queue).map((h) => [h.id, h.review, h.tags]), [['b', null, []], ['a', 'never', ['t']]]);
  assert.equal(rows[1].review, 'often');
  assert.deepEqual(marksWith(rows, []), rows);
});
