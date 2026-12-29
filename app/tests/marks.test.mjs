import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Marks } from '../src/lib/marks.ts';
import { Order } from '../src/lib/order.ts';
import { apply, enqueue, markRange, requestsOf, rowOfChanged, rowOfNew, tagChange, waiting } from '../src/lib/queue.ts';
import { ApiError } from '../src/lib/requests.ts';

const TEXT = 'one two three four five six seven eight nine ten';
const flat = { text: TEXT, breaks: [], pages: [], pieces: [], images: [] };
const words = (from, to = from) => ({ start: TEXT.indexOf(from), end: TEXT.indexOf(to) + to.length });
const plain = { textOf: ({ start, end }) => TEXT.slice(start, end), pageOf: () => null };

const mark = (id, from, to, more) => {
  const { start, end } = words(from, to);
  return { id, doc_id: 'd', text: TEXT.slice(start, end), note: null, color: 'yellow', tags: [], start_offset: start, end_offset: end, page: null, text_page: null, image: null, review: null, created_at: '1', updated_at: '1', ...more };
};
const image = (id, at) => ({ ...mark(id, 'one', 'one'), text: 'A picture', start_offset: at, end_offset: at, image: 'https://example.com/a.png' });
/** What the server answers to a change of a range, a colour or tags. */
const answer = (h, change = {}) => rowOfChanged(h, change, '2');

const REFUSED = new ApiError(500, 'It broke.');
const GONE = new ApiError(404, 'Not found');
const OLD_TEXT = new ApiError(409, 'Select the text again.');

/** The highlights of a document, with requests that end when the test says so. */
function setup(...list) {
  const requests = [];
  const seen = { errors: [], undo: [], forgot: [], made: [], moved: 0, tags: 0, old: [], ranges: [], shows: 0 };
  const now = { may: true, waits: false, drafts: {} };
  const ask = (what, more) => new Promise((resolve, reject) => requests.push({ what, ...more, resolve, reject }));
  let shown = [];
  const marks = new Marks('d', {
    add: (doc, id, body, replaces) => ask('add', { doc, id, body, replaces }),
    update: (h, change) => ask(`update ${h.id}`, { h, change }),
    remove: (h) => ask(`remove ${h.id}`),
    load: (doc) => ask(`load ${doc}`),
    mayChange: () => now.may,
    waits: () => now.waits,
    draft: (id) => now.drafts[id],
    forgetDraft: (id) => seen.forgot.push(id),
    error: (e) => seen.errors.push(e.message),
    pushUndo: (label, run) => seen.undo.push({ label, run }),
    show: (all) => ((shown = all), seen.shows++),
    made: (id) => seen.made.push(id),
    moved: () => seen.moved++,
    tagsChanged: () => seen.tags++,
    textIsOld: (what) => seen.old.push(what),
    rangeSet: (id, range) => seen.ranges.push([id, range]),
  });
  marks.open(list);
  const settle = () => new Promise((r) => setImmediate(r));
  return {
    marks, seen, now, settle,
    requests: () => requests.map((r) => r.what),
    open: (n = 0) => requests[n],
    /** Ends the oldest request, or the one with this number. */
    async end(value, n = 0) {
      const [r] = requests.splice(n, 1);
      if (value instanceof Error) r.reject(value);
      else r.resolve(value);
      await settle();
    },
    /** Ends the oldest request as the server does if all is well. */
    ok() {
      const { h, change } = requests[0];
      return this.end(h ? answer(h, change) : { created_at: '2', updated_at: '2' });
    },
    ids: () => shown.map((h) => h.id).join(' '),
    of: (id) => shown.find((h) => h.id === id),
    texts: () => shown.map((h) => h.text),
  };
}

// ---------------------------------------------------------------- new highlights

test('a new highlight is there before the answer, and takes only the times from it', async () => {
  const t = setup(mark('z', 'nine'));
  const made = t.marks.add(words('two', 'three'), plain, { feed_text: true });
  const [id] = t.seen.made;
  assert.equal(t.ids(), `${id} z`, 'in the order of the text');
  assert.deepEqual([t.open().doc, t.open().id, t.open().replaces, t.open().body], ['d', id, [], { text: 'two three', start_offset: 4, end_offset: 13, page: undefined, text_page: undefined, note: undefined, color: undefined, review: undefined, tags: [], feed_text: true }]);
  // The user goes on before the answer.
  t.marks.patch(id, { note: 'mine' });
  await t.end({ id, text: 'other', note: null, tags: [], created_at: '5', updated_at: '6' });
  const { text, note, color, created_at, updated_at } = await made;
  assert.deepEqual([text, note, color, created_at, updated_at], ['two three', 'mine', 'yellow', '5', '6']);
});

test('a selection without words makes nothing', async () => {
  const t = setup();
  assert.equal(await t.marks.add({ start: 3, end: 4 }, plain, false), undefined);
  assert.deepEqual([t.requests(), t.seen.made, t.seen.shows], [[], [], 1]);
});

test('a new highlight takes the place of those that it touches, with all that they have', async () => {
  const a = mark('a', 'two', 'three', { note: 'first', tags: ['x', 'y'], color: 'pink', review: 'never' });
  const b = mark('b', 'five', 'six', { note: 'second', tags: ['y', 'z'], color: 'blue', review: 'often' });
  const t = setup(a, b, mark('c', 'nine'));
  t.now.drafts.b = 'second, not sent yet';
  const made = t.marks.add(words('three', 'five'), plain, { feed_text: false });
  const [id] = t.seen.made;
  assert.equal(t.ids(), `${id} c`);
  const { body, replaces } = t.open();
  assert.deepEqual(replaces, ['a', 'b']);
  assert.deepEqual([body.text, body.note, body.color, body.review, body.tags], ['two three four five six', 'first\nsecond, not sent yet', 'pink', 'often', ['x', 'y', 'z']]);
  await t.ok();
  // Only after the new one is safe, and one after the other.
  assert.deepEqual(t.requests(), ['remove a']);
  assert.deepEqual(t.seen.forgot, []);
  await t.end(null);
  assert.deepEqual([t.requests(), t.seen.forgot], [['remove b'], ['a']]);
  await t.end(null);
  assert.equal((await made).id, id);
  assert.deepEqual([t.ids(), t.seen.forgot, t.seen.errors], [`${id} c`, ['a', 'b'], []]);
});

test('a merge in which one delete fails keeps both, and its draft', async () => {
  const t = setup(mark('a', 'two', 'two', { note: 'one' }), mark('b', 'five', 'five', { note: 'two' }));
  const made = t.marks.add(words('two', 'five'), plain, { feed_text: false });
  const [id] = t.seen.made;
  await t.ok();
  await t.end(REFUSED);
  assert.equal(t.of('a').note, 'one', 'it is on the server, so it shows');
  await t.end(null);
  // It lies over the new one until the user deletes it.
  assert.equal((await made).id, id);
  assert.equal(t.of('b'), undefined);
  assert.deepEqual([t.seen.errors, t.seen.forgot], [['It broke.'], ['b']]);
});

test('a merge with a highlight that another device deleted says nothing, and forgets its draft', async () => {
  const t = setup(mark('a', 'two'));
  const made = t.marks.add(words('two', 'five'), plain, { feed_text: false });
  await t.ok();
  await t.end(GONE);
  assert.equal((await made).id, t.ids());
  assert.deepEqual([t.seen.errors, t.seen.forgot], [[], ['a']]);
});

test('a new highlight that the server refuses goes away, and the old ones come back', async () => {
  const a = mark('a', 'two', 'two', { note: 'one' });
  const t = setup(a, mark('b', 'nine'));
  const made = t.marks.add(words('two', 'five'), plain, { feed_text: false });
  await t.end(REFUSED);
  assert.equal(await made, undefined);
  assert.deepEqual([t.ids(), t.of('a'), t.requests(), t.seen.errors, t.seen.old], ['a b', a, [], ['It broke.'], []]);
});

test('a new highlight in a text that the server has replaced asks for the new one, while the reader is open', async () => {
  for (const closed of [false, true]) {
    const t = setup();
    const made = t.marks.add(words('two'), plain, { feed_text: true });
    if (closed) t.marks.close();
    await t.end(OLD_TEXT);
    assert.equal(await made, undefined);
    assert.deepEqual([t.ids(), t.seen.errors, t.seen.old], ['', ['Select the text again.'], closed ? [] : ['new']]);
  }
});

test('a highlight of an image is left out of merges', async () => {
  const at = TEXT.indexOf('four');
  const t = setup(image('i', at));
  t.marks.add(words('three', 'five'), plain, { feed_text: false });
  assert.deepEqual([t.open().replaces, t.open().body.note], [[], undefined]);
  assert.ok(t.of('i'));
  // And a new one for an image takes in nothing.
  t.marks.addImage('https://example.com/b.png', at, 'Another', { feed_text: false, content_rev: 7 });
  const { body, replaces } = t.open(1);
  assert.deepEqual([body, replaces], [{ text: 'Another', start_offset: at, end_offset: at, image: 'https://example.com/b.png', feed_text: false, content_rev: 7 }, []]);
  assert.equal(t.of(t.seen.made[1]).image, 'https://example.com/b.png');
});

test('the pages of a PDF and its text do not merge with each other', async () => {
  const t = setup(mark('page', 'two', 'three', { page: 2 }), mark('text', 'two', 'three', { text_page: 2 }));
  t.marks.add({ ...words('three', 'four'), page: 2 }, plain, { feed_text: false });
  assert.deepEqual([t.open().replaces, t.open().body.page], [['page'], 2]);
  t.marks.add({ ...words('three', 'four'), page: 3 }, plain, { feed_text: false });
  assert.deepEqual(t.open(1).replaces, []);
  t.marks.add(words('three', 'four'), { ...plain, pageOf: () => 2 }, { feed_text: false });
  assert.deepEqual([t.open(2).replaces, t.open(2).body.page, t.open(2).body.text_page], [['text'], undefined, 2]);
});

test('the user deletes a new highlight before its request has an answer', async () => {
  // In the app the delete goes out after the answer to the first request (`order.ts`).
  const t = setup(mark('b', 'nine'));
  const made = t.marks.add(words('two'), plain, { feed_text: false });
  const [id] = t.seen.made;
  t.marks.remove(t.of(id));
  assert.equal(t.ids(), 'b');
  // A list of the server that has it already does not bring it back.
  t.marks.take([mark(id, 'two'), mark('b', 'nine')], Date.now() + 1000);
  assert.equal(t.ids(), 'b');
  await t.ok();
  assert.equal(await made, undefined, 'there is no highlight to go on with');
  await t.end(null);
  assert.deepEqual([t.ids(), t.seen.errors, t.seen.forgot], ['b', [], [id]]);

  // Refused: there is nothing to delete. Only what the new one replaced comes back.
  const u = setup(mark('a', 'two'));
  const refused = u.marks.add(words('two', 'three'), plain, { feed_text: false });
  const [gone] = u.seen.made;
  u.marks.remove(u.of(gone));
  assert.equal(u.ids(), '');
  await u.end(REFUSED);
  await refused;
  assert.equal(u.ids(), 'a');
  await u.end(GONE);
  assert.deepEqual([u.ids(), u.seen.errors], ['a', ['It broke.', 'Not found']]);
});

test('a second merge takes in a new highlight before its request has an answer', async () => {
  const a = mark('a', 'two', 'two', { note: 'one' });
  const before = Date.now();
  const t = setup(a);
  const first = t.marks.add(words('two', 'three'), plain, { feed_text: false });
  const second = t.marks.add(words('three', 'five'), plain, { feed_text: false });
  const [x, y] = t.seen.made;
  assert.deepEqual([t.ids(), t.open(1).replaces, t.open(1).body.text, t.open(1).body.note], [y, [x], 'two three four five', 'one']);
  await t.ok();
  assert.deepEqual(t.requests(), ['add', 'remove a']);
  await t.end(null, 1);
  assert.equal(await first, undefined);
  // Neither one of the first merge comes back: the old one with a list from before, the new one with any list until it is replaced.
  t.marks.take([a], before);
  t.marks.take([mark(x, 'two', 'three')], Date.now() + 1000);
  assert.equal(t.ids(), y);
  await t.ok();
  assert.deepEqual(t.requests(), [`remove ${x}`]);
  await t.end(null);
  assert.equal((await second).id, y);
  assert.deepEqual([t.ids(), t.seen.errors, t.seen.forgot], [y, [], ['a', x]]);
});

test('a second merge goes on if the first one is refused', async () => {
  const t = setup(mark('a', 'two', 'two', { note: 'one' }));
  const first = t.marks.add(words('two', 'three'), plain, { feed_text: false });
  const second = t.marks.add(words('three', 'five'), plain, { feed_text: false });
  const [x, y] = t.seen.made;
  await t.end(REFUSED);
  assert.equal(await first, undefined);
  // The first highlight is still on the server, so it shows, below the new one.
  assert.deepEqual([t.ids().split(' ').sort(), t.of('a').note], [['a', y].sort(), 'one']);
  await t.ok();
  await t.end(GONE);
  assert.equal((await second).id, y);
  assert.deepEqual([t.ids().split(' ').sort(), t.seen.errors, t.seen.forgot], [['a', y].sort(), ['It broke.'], [x]]);

  // Both are refused: the first one was never on the server, so it does not come back.
  const u = setup(mark('a', 'two'));
  u.marks.add(words('two', 'three'), plain, { feed_text: false });
  u.marks.add(words('three', 'five'), plain, { feed_text: false });
  await u.end(REFUSED);
  await u.end(REFUSED);
  assert.equal(u.ids(), 'a');
});

test('a new highlight whose answer was lost is one like the others as soon as a list has it', async () => {
  const t = setup();
  t.marks.add(words('two'), plain, { feed_text: false });
  const [id] = t.seen.made;
  await t.end(new ApiError(0, 'The server did not answer. The change may have arrived.'));
  assert.equal(t.ids(), '');
  t.marks.take([mark(id, 'two')], Date.now() + 1000);
  assert.equal(t.ids(), id);
  // The server refuses to delete it, so it is still there.
  t.marks.remove(t.of(id));
  assert.equal(t.ids(), '');
  await t.end(REFUSED);
  assert.equal(t.ids(), id);
});

// ---------------------------------------------------------------- answers and syncs

test('a list from before a change does not take it back', async () => {
  const [a, b, c] = [mark('a', 'one'), mark('b', 'two'), mark('c', 'nine')];
  const t = setup(a, b, c);
  const before = Date.now();
  t.marks.remove(a);
  t.marks.patch('b', { note: 'new' });
  const made = t.marks.add(words('five'), plain, { feed_text: false });
  const [id] = t.seen.made;
  const other = mark('other', 'seven');
  t.marks.take([a, b, c, other], before);
  assert.equal(t.ids(), `b ${id} other c`);
  assert.equal(t.of('b').note, 'new');
  // A new one stays as long as its request runs, whatever the time of the list is.
  t.marks.take([b, c], Date.now() + 1000);
  assert.equal(t.ids(), `b ${id} c`);
  assert.equal(t.of('b').note, null);
  await t.end(null);
  await t.ok();
  await made;
  t.marks.take([b, c], Date.now() + 1000);
  assert.equal(t.ids(), 'b c');
});

test('a list with nothing new does not paint again', () => {
  const list = [mark('a', 'one'), mark('b', 'two')];
  const t = setup(...list);
  t.marks.take(structuredClone([list[1], list[0]]), 0);
  assert.equal(t.seen.shows, 1);
});

// ---------------------------------------------------------------- delete and colour

test('a deleted highlight is gone at once, and comes back if that failed', async () => {
  const [a, b] = [mark('a', 'one'), mark('b', 'two')];
  const t = setup(a, b);
  t.marks.remove(a);
  assert.equal(t.ids(), 'b');
  await t.end(REFUSED);
  assert.deepEqual([t.ids(), t.seen.errors, t.seen.forgot], ['a b', ['It broke.'], []]);
  t.marks.remove(a);
  await t.end(null);
  assert.deepEqual([t.ids(), t.seen.forgot], ['b', ['a']]);
  // Another device deleted it. The user hears of the error, and it stays away.
  t.marks.remove(b);
  await t.end(GONE);
  assert.deepEqual([t.ids(), t.seen.errors.at(-1)], ['', 'Not found']);
});

test('a sync that brings a deleted highlight again before the refusal does not make two of it', async () => {
  const a = mark('a', 'one');
  const t = setup(a);
  t.marks.remove(a);
  t.marks.take([a], Date.now() + 1000);
  await t.end(REFUSED);
  assert.equal(t.ids(), 'a');
});

test('a colour shows with its answer, which touches nothing else', async () => {
  const t = setup(mark('a', 'one'));
  t.marks.setColor(t.of('a'), 'pink');
  assert.equal(t.of('a').color, 'yellow', 'not before');
  t.marks.patch('a', { note: 'new' });
  await t.ok();
  assert.deepEqual([t.of('a').color, t.of('a').note], ['pink', 'new']);
  t.marks.setColor(t.of('a'), 'blue');
  await t.end(REFUSED);
  assert.deepEqual([t.of('a').color, t.seen.errors], ['pink', ['It broke.']]);
});

// `order.ts` sends the second change only after the answer to the first one, so in the app the answers come in order.
test('the colour of the answer that comes last is the one that shows', async () => {
  const t = setup(mark('a', 'one'));
  const a = t.of('a');
  t.marks.setColor(a, 'pink');
  t.marks.setColor(a, 'blue');
  await t.ok();
  await t.ok();
  assert.equal(t.of('a').color, 'blue');
  t.marks.setColor(a, 'green');
  t.marks.setColor(a, 'yellow');
  await t.end(answer(a, { color: 'yellow' }), 1);
  await t.end(answer(a, { color: 'green' }));
  assert.equal(t.of('a').color, 'green');
});

// ---------------------------------------------------------------- tags

test('two quick edits of the tags go out one after the other, each with its difference', async () => {
  const t = setup(mark('a', 'one', 'one', { tags: ['x'] }));
  t.marks.setTags(t.of('a'), ['x', 'y']);
  t.marks.setTags(t.of('a'), ['x', 'y', 'z']);
  assert.deepEqual(t.of('a').tags, ['x', 'y', 'z']);
  await t.settle();
  assert.deepEqual([t.requests(), t.open().h.tags, t.open().change.tags], [['update a'], ['x'], ['x', 'y']]);
  // The answer to the first one does not take the second one back.
  await t.end(answer(t.of('a'), { tags: ['other', 'x', 'y'] }));
  assert.deepEqual(t.of('a').tags, ['x', 'y', 'z']);
  assert.deepEqual([t.open().h.tags, t.open().change.tags], [['x', 'y'], ['x', 'y', 'z']]);
  await t.end(answer(t.of('a'), { tags: ['other', 'x', 'y', 'z'] }));
  assert.deepEqual([t.of('a').tags, t.seen.tags], [['other', 'x', 'y', 'z'], 2]);
});

test('an edit of the tags that fails takes back only its own', async () => {
  const t = setup(mark('a', 'one', 'one', { tags: ['x', 'w'] }));
  t.marks.setTags(t.of('a'), ['w', 'y']);
  t.marks.setTags(t.of('a'), ['w', 'y', 'z']);
  await t.settle();
  await t.end(REFUSED);
  assert.deepEqual([t.of('a').tags, t.seen.errors], [['w', 'x', 'z'], ['It broke.']]);
  assert.deepEqual(t.requests(), ['update a'], 'the second one still goes');
  await t.end(answer(t.of('a'), { tags: ['w', 'x', 'z'] }));
  assert.deepEqual(t.of('a').tags, ['w', 'x', 'z']);
});

test('while changes wait here, the tags of an answer do not count', async () => {
  const t = setup(mark('a', 'one'));
  t.now.waits = true;
  t.marks.setTags(t.of('a'), ['x']);
  await t.settle();
  // A sync brought another tag in the meantime.
  t.marks.patch('a', { tags: ['other', 'x'] });
  await t.ok();
  assert.deepEqual([t.of('a').tags, t.seen.tags], [['other', 'x'], 1]);
});

test('nothing changes when no change is possible', () => {
  const a = mark('a', 'one');
  const t = setup(a);
  t.now.may = false;
  t.marks.remove(a);
  t.marks.setTags(a, ['x']);
  assert.deepEqual([t.requests(), t.seen.shows], [[], 1]);
});

// ---------------------------------------------------------------- the range

test('a new range shows at once, and an undo gives the old one back', async () => {
  const t = setup(mark('a', 'two', 'two', { note: 'n' }), mark('b', 'one'));
  const saving = t.marks.setRange(t.of('a'), words('two', 'four'), flat, false);
  assert.deepEqual([t.of('a').text, t.seen.moved, t.ids()], ['two three four', 1, 'b a']);
  assert.equal(t.open().h.text, 'two', 'the queue wants to know what the user saw');
  // A list of the server does not count until the answer.
  t.marks.take([mark('a', 'two'), mark('b', 'one')], Date.now() + 1000);
  assert.equal(t.of('a').text, 'two three four');
  await t.ok();
  await saving;
  assert.equal(t.seen.undo[0].label, 'Highlight changed');
  const undo = t.seen.undo[0].run();
  assert.deepEqual([t.open().change.range, t.seen.ranges], [{ start_offset: 4, end_offset: 7, text: 'two' }, []]);
  await t.ok();
  assert.equal(await undo, undefined);
  assert.deepEqual(t.seen.ranges, [['a', { start_offset: 4, end_offset: 7, text: 'two' }]]);
});

test('a range that the server refuses goes back, unless it is another one by now', async () => {
  for (const [error, message, old] of [[REFUSED, 'It broke.', []], [OLD_TEXT, 'Select the text again.', ['range']]]) {
    const t = setup(mark('a', 'two'));
    t.marks.setRange(t.of('a'), words('two', 'four'), flat, false);
    await t.end(error);
    assert.deepEqual([t.of('a').text, t.of('a').end_offset, t.seen.errors, t.seen.undo, t.seen.old], ['two', 7, [message], [], old]);
  }
  const t = setup(mark('a', 'two'));
  t.marks.setRange(t.of('a'), words('two', 'four'), flat, false);
  t.marks.setRange(t.of('a'), words('two', 'five'), flat, false);
  await t.end(REFUSED);
  assert.equal(t.of('a').text, 'two three four five');
});

test('a new range says which text it is in, and its undo too', async () => {
  const t = setup(mark('a', 'two'));
  t.marks.setRange(t.of('a'), words('two', 'four'), flat, false, 7);
  assert.equal(t.open().change.content_rev, 7);
  await t.ok();
  assert.ok(!('content_rev' in t.of('a')));
  t.seen.undo[0].run();
  // The document can have a new version by then, and the old range means nothing in it.
  assert.equal(t.open().change.content_rev, 7);
});

test('a server that leaves the range out counts as a refusal', async () => {
  const t = setup(mark('a', 'two'));
  t.marks.setRange(t.of('a'), words('two', 'four'), flat, false);
  await t.end(mark('a', 'two'));
  assert.deepEqual([t.of('a').text, t.seen.errors, t.seen.undo], ['two', ['This server cannot change a highlight yet.'], []]);
});

test('the range in the text of a PDF has its page, also after an undo', async () => {
  const pages = [{ page: 1, at: 0 }, { page: 2, at: 14 }];
  const t = setup(mark('a', 'four', 'four', { text_page: 2 }));
  t.marks.setRange(t.of('a'), words('three', 'four'), { ...flat, pages }, true);
  assert.equal(t.of('a').text_page, 1);
  await t.ok();
  t.seen.undo[0].run();
  assert.equal(t.open().change.range.text_page, 2);
});

// The reader saves a resize by the keys as it closes: `endRange(true)`, and then `marks.close()`.
test('a range that is saved as the reader closes goes to its end', async () => {
  const t = setup(mark('a', 'two'));
  const saving = t.marks.setRange(t.of('a'), words('two', 'four'), flat, false);
  t.marks.close();
  assert.deepEqual([t.requests(), t.seen.moved], [['update a'], 1]);
  await t.ok();
  await saving;
  assert.deepEqual([t.seen.undo.length, t.seen.errors], [1, []]);
  t.seen.undo[0].run();
  assert.deepEqual(t.requests(), ['load d']);
});

test('a refusal after the reader closed says so, and touches nothing on the screen', async () => {
  for (const [error, message] of [[REFUSED, 'It broke.'], [OLD_TEXT, 'Select the text again.']]) {
    const t = setup(mark('a', 'two'));
    const saving = t.marks.setRange(t.of('a'), words('two', 'four'), flat, true);
    t.marks.close();
    await t.end(error);
    await saving;
    assert.deepEqual([t.of('a').text, t.seen.moved, t.seen.old, t.seen.undo, t.seen.errors], ['two', 1, [], [], [message]]);
  }
});

/** A document whose highlight went from "two" … "five" to "three", and is closed now. */
async function closedAfter() {
  const t = setup(mark('a', 'two', 'five'));
  t.marks.setRange(t.of('a'), words('three'), flat, false);
  await t.ok();
  t.marks.close();
  return { t, undo: t.seen.undo[0].run() };
}

test('an undo after the reader closed asks for the highlights of its document', async () => {
  const { t, undo } = await closedAfter();
  assert.deepEqual(t.requests(), ['load d']);
  // Images and the pages of a PDF are in nobody's way.
  await t.end([mark('a', 'three'), image('i', 5), mark('p', 'two', 'two', { page: 1 })]);
  assert.equal(t.open().change.range.text, 'two three four five');
  await t.ok();
  assert.equal(await undo, undefined);
  // The reader that is open by then shows it.
  assert.equal(t.seen.ranges[0][1].text, 'two three four five');
});

test('an undo says what did not come back', async () => {
  const cases = [
    { list: [], says: 'This highlight is gone.' },
    { list: GONE, says: 'This highlight is gone.' },
    { list: [mark('a', 'two', 'five')], says: 'Nothing changed. Another highlight is there now.' },
    { list: [mark('a', 'three'), mark('b', 'five')], sends: 'two three four', says: 'Undone up to the next highlight.' },
    { list: [mark('a', 'three')], sends: 'two three four five', ends: GONE, says: 'This highlight is gone.' },
  ];
  for (const { list, sends, ends, says } of cases) {
    const { t, undo } = await closedAfter();
    await t.end(list);
    assert.equal(t.open()?.change.range.text, sends);
    if (sends) await (ends ? t.end(ends) : t.ok());
    assert.equal(await undo, says);
    assert.equal(t.seen.ranges.length, sends && !ends ? 1 : 0);
  }
  // The undo of the app shows any other error.
  for (const step of [0, 1]) {
    const { t, undo } = await closedAfter();
    const failed = assert.rejects(undo, /It broke/);
    if (step) await t.end([mark('a', 'three')]);
    await t.end(REFUSED);
    await failed;
  }
});

// ---------------------------------------------------------------- the reader closed

test('a change goes to its end after the reader closed, without anything for the screen', async () => {
  const t = setup(mark('a', 'two'), mark('b', 'nine'));
  const made = t.marks.add(words('two', 'four'), plain, { feed_text: false });
  t.marks.setTags(t.of('b'), ['x']);
  await t.settle();
  t.marks.close();
  await t.ok();
  await t.ok();
  assert.deepEqual([t.requests(), t.seen.tags], [['remove a'], 0], 'the old highlight still goes');
  await t.end(null);
  assert.ok(await made);
});

// ---------------------------------------------------------------- offline

test('offline, what shows is what the queue gives with the rows of the last sync, and each change is sent once', async () => {
  // The real order and the real queue, with a server that is not there. The answers are those of `api.ts`.
  const copy = {
    queue: [],
    able: true,
    get holds() { return waiting(this.queue).length > 0; },
    async keep(change, { at, tried }) {
      this.queue = enqueue(this.queue, change, { id: `e${this.queue.length}${at}`, at, title: '', tried });
      return true;
    },
    waitsFor: () => false,
  };
  const order = new Order({ away: true, offline: true, mayChange() {}, whenLost: () => () => {} }, copy, () => 'me');
  const never = () => assert.fail('nothing goes out');
  const rows = [mark('a', 'two', 'two', { tags: ['x'], note: 'n' }), mark('b', 'six'), mark('c', 'nine'), image('i', 5), mark('p', 'ten', 'ten', { text_page: 3 })];
  let shown = [];
  const undo = [];
  const marks = new Marks('d', {
    add: (doc, id, body, replaces) => order.run({ kind: 'highlight', target: id, doc, body, replaces }, never, () => rowOfNew(id, doc, body, order.time())),
    update: (h, { range, color, tags }) => {
      const { add, remove } = tags ? tagChange(h.tags, tags) : { add: [], remove: [] };
      return order.run({ kind: 'mark', target: h.id, doc: 'd', quote: h.text, color, from: h.color, add, remove, ...(range && { range, fromRange: markRange(h) }) }, never, () => rowOfChanged(h, { ...(range && { range }), ...(color && { color }), ...(tags && { tags }) }, order.time()));
    },
    remove: (h) => order.run({ kind: 'unmark', target: h.id, doc: 'd' }, never, () => null),
    load: never,
    mayChange: () => true,
    waits: () => copy.holds,
    draft: () => undefined,
    forgetDraft() {},
    error: (e) => assert.fail(e.message),
    pushUndo: (label, run) => undo.push(run),
    show: (list) => (shown = list),
    made() {}, moved() {}, tagsChanged() {}, textIsOld() {}, rangeSet: (id, range) => marks.showRange(id, range),
  });
  marks.open(rows);
  const same = () => {
    const plainRow = ({ updated_at, created_at, ...h }) => h;
    const byId = (a, b) => (a.id < b.id ? -1 : 1);
    const { highlights } = apply({ documents: [], highlights: rows, feeds: [], views: [] }, copy.queue);
    assert.deepEqual(shown.map(plainRow).sort(byId), highlights.map(plainRow).sort(byId));
  };
  const merged = await marks.add(words('two', 'three'), plain, { feed_text: false });
  same();
  await marks.setColor(marks.find('b'), 'pink');
  marks.setTags(marks.find(merged.id), ['x', 'y']);
  await new Promise((r) => setImmediate(r));
  same();
  await marks.setRange(marks.find('b'), words('six', 'seven'), flat, false);
  same();
  assert.equal(await undo[0](), undefined);
  same();
  // In a text without pages the old page goes, here and in the queue.
  await marks.setRange(marks.find('p'), words('nine', 'ten'), flat, false);
  assert.equal(marks.find('p').text_page, null);
  same();
  await marks.remove(marks.find('c'));
  same();
  assert.deepEqual(copy.queue.flatMap(requestsOf).map((r) => `${r.method} ${r.path.replace(merged.id, 'new')}`).sort(), ['DELETE /highlights/a', 'DELETE /highlights/c', 'PATCH /highlights/b', 'PATCH /highlights/p', 'POST /documents/d/highlights']);
});
