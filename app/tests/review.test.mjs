import assert from 'node:assert/strict';
import { test } from 'node:test';
import { DailyReview } from '../src/lib/review.ts';

const mark = (id, more) => ({ id, doc_id: 'd', text: id, review: null, updated_at: '1', done: false, ...more });

/** A review whose requests end when the test says so. */
function setup() {
  const calls = [];
  const changed = [];
  let day = '2026-01-01';
  let shown = null;
  const ask = (what) => new Promise((resolve, reject) => calls.push({ what, resolve, reject }));
  const review = new DailyReview({
    get: (day) => ask(`get ${day}`),
    done: (day, id) => ask(`done ${day} ${id}`),
    setReview: (h, to) => ask(`${h.id} ${h.review ?? 'normal'} ${to}`),
    today: () => day,
    isOffline: (e) => e.message === 'offline',
    isGone: (e) => e.message === 'gone',
    show: (r) => (shown = r),
    changed: (id, values) => changed.push([id, values.review]),
  });
  const settle = () => new Promise((r) => setImmediate(r));
  return {
    review, changed,
    calls: () => calls.map((c) => c.what),
    /** Ends the oldest request that is open, or the one with this text. */
    async end(value, what) {
      const [c] = calls.splice(what ? calls.findIndex((c) => c.what === what) : 0, 1);
      if (value instanceof Error) c.reject(value);
      else c.resolve(value);
      await settle();
    },
    async open(...items) {
      review.load();
      await this.end({ day, items });
    },
    of: (id) => shown.items.find((h) => h.id === id),
    left: () => shown.items.filter((h) => !h.done).map((h) => h.id).join(''),
    shown: () => shown,
    day: (d) => (day = d),
  };
}

test('an answer from before a change is not shown', async () => {
  const t = setup();
  await t.open(mark('a'), mark('b'));
  const old = { day: '2026-01-01', items: [mark('a', { note: 'old' }), mark('b')] };
  t.review.load();
  t.review.patch('a', { note: 'new' });
  await t.end(old);
  assert.equal(t.of('a').note, 'new');
  assert.deepEqual(t.calls(), ['get 2026-01-01'], 'it asks again');
  await t.end({ ...old, items: [mark('a', { note: 'newer' }), mark('b')] });
  assert.equal(t.of('a').note, 'newer');
  // Only the last of two loads counts.
  t.review.load();
  t.review.load();
  await t.end({ ...old, items: [mark('b')] });
  assert.equal(t.left(), 'ab');
  await t.end({ ...old, items: [mark('a')] });
  assert.equal(t.left(), 'a');
});

test('done shows at once, and comes back if that failed', async () => {
  const t = setup();
  await t.open(mark('a'), mark('b'));
  const a = t.of('a');
  const done = t.review.done(a);
  t.review.done(a);
  assert.deepEqual([t.left(), t.calls()], ['b', ['done 2026-01-01 a']]);
  const failed = assert.rejects(done, /500/);
  await t.end(new Error('500'));
  await failed;
  assert.equal(t.left(), 'ab');
  // An answer that does not know of it yet.
  t.review.done(t.of('a'));
  t.review.load();
  await t.end({ items: [mark('a'), mark('b')] }, 'get 2026-01-01');
  assert.equal(t.left(), 'b');
  await t.end({});
  assert.equal(t.left(), 'b');
  // Deleted on another device: the server knows what there is.
  t.review.done(t.of('b'));
  await t.end(new Error('gone'));
  await t.end({ items: [mark('a', { done: true })] });
  assert.deepEqual([t.shown().items.length, t.left()], [1, '']);
});

test('never, and back', async () => {
  const t = setup();
  await t.open(mark('a', { review: 'often' }), mark('b'));
  const a = t.of('a');
  const never = t.review.setFrequency(a, 'never');
  assert.deepEqual([t.left(), t.of('a').review, t.changed], ['b', 'never', [['a', 'never']]]);
  // The same key again, also with the row from before: nothing is sent.
  assert.equal(await t.review.setFrequency(a, 'never'), false);
  assert.deepEqual(t.calls(), ['a often never']);
  await t.end({ updated_at: '2' });
  assert.equal(await never, true);
  const back = t.review.setFrequency({ ...a, review: 'never' }, 'often');
  assert.deepEqual([t.left(), t.of('a').review], ['ab', 'often']);
  await t.end({ updated_at: '3' });
  await back;
  assert.deepEqual([t.of('a').review, t.of('a').updated_at], ['often', '3']);
  // It was done before, so it is done again.
  t.review.done(t.of('a'));
  await t.end({});
  t.review.setFrequency(t.of('a'), 'never');
  await t.end({ updated_at: '4' });
  t.review.setFrequency(t.of('a'), 'normal');
  await t.end({ updated_at: '5' });
  assert.equal(t.left(), 'b');
});

test('a frequency that the server refuses goes back to the last that it has', async () => {
  const t = setup();
  await t.open(mark('a'));
  const a = t.of('a');
  const [one, two] = [t.review.setFrequency(a, 'often'), t.review.setFrequency(a, 'rarely')];
  // The second key acts on the value of the first.
  assert.deepEqual(t.calls(), ['a normal often', 'a often rarely']);
  await t.end({ updated_at: '2' });
  assert.deepEqual([await one, t.of('a').review], [true, 'rarely']);
  const failed = assert.rejects(two, /500/);
  await t.end(new Error('500'));
  await failed;
  assert.equal(t.of('a').review, 'often');
  // The first fails, and the second does not.
  const first = assert.rejects(t.review.setFrequency(t.of('a'), 'never'), /500/);
  t.review.setFrequency(t.of('a'), 'rarely');
  await t.end(new Error('500'));
  await first;
  await t.end({ updated_at: '3' });
  assert.equal(t.of('a').review, 'rarely');
  // A highlight that is not in the review of today.
  t.review.setFrequency(mark('z', { review: 'never' }), 'normal');
  assert.deepEqual([t.calls(), t.changed.at(-1), t.left()], [['z never normal'], ['z', null], 'a']);
});

test('a new day, no connection, and another user', async () => {
  const t = setup();
  await t.review.lookAtDay();
  assert.deepEqual(t.calls(), [], 'nobody has looked at a review yet');
  await t.open(mark('a'));
  t.review.load();
  await t.end(new Error('offline'));
  assert.equal(t.left(), 'a', 'that of today stays');
  await t.review.lookAtDay();
  assert.deepEqual(t.calls(), []);
  t.day('2026-01-02');
  t.review.lookAtDay();
  assert.deepEqual(t.calls(), ['get 2026-01-02']);
  await t.end(new Error('offline'));
  assert.deepEqual(t.shown(), { error: 'offline', offline: true });
  await t.open(mark('b'));
  t.review.load();
  const change = t.review.setFrequency(t.of('b'), 'often');
  t.review.reset();
  await t.end({ items: [mark('b')] });
  await t.end({ updated_at: '2' });
  await change;
  assert.equal(t.shown(), null);
});
