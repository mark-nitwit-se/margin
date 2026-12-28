import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ApiError } from '../src/lib/requests.ts';
import { Views } from '../src/lib/views.ts';

const view = (id, more) => ({ id, name: id, query: `tag:${id}`, on_home: false, ...more });
const REFUSED = new Error('It broke.');

/** The views on a server that answers when the test says so. */
async function setup(...rows) {
  const requests = [];
  const seen = { errors: [], arrived: 0 };
  const now = { open: null };
  const ask = (what) => new Promise((resolve, reject) => requests.push({ what, resolve, reject }));
  let shown;
  const views = new Views({
    get: () => ask('get'),
    order: (ids) => ask(`order ${ids.join('')}`),
    update: (id, patch) => ask(`update ${id} ${JSON.stringify(patch)}`),
    openId: () => now.open,
    show: (s) => (shown = s),
    arrived: () => seen.arrived++,
    error: (e) => seen.errors.push(e.message),
  });
  const t = {
    views, seen, now, ask,
    requests: () => requests.map((r) => r.what),
    /** Ends the oldest request, or the one with this number. */
    async end(value, n = 0) {
      const [r] = requests.splice(n, 1);
      if (value instanceof Error) r.reject(value);
      else r.resolve(value);
      await t.settle();
    },
    settle: () => new Promise((r) => setImmediate(r)),
    shown: () => shown,
    /** With `*` for those on Home. */
    names: () => shown.views.map((v) => v.id + (v.on_home ? '*' : '')).join(' '),
  };
  if (rows.length) {
    views.load();
    await t.end({ rows, local: false });
  }
  return t;
}

test('the views arrive, from the server or the copy', async () => {
  const t = await setup();
  const load = t.views.load();
  await t.end({ rows: [view('a')], local: true });
  assert.equal(await load, true);
  assert.deepEqual([t.names(), t.shown().loaded, t.shown().local, t.seen.arrived], ['a', true, true, 1]);
  const failed = assert.rejects(t.views.load());
  await t.end(REFUSED);
  await failed;
  assert.deepEqual([t.names(), t.shown().error, t.shown().loaded], ['a', 'It broke.', true], 'what was there stays');
  t.views.load();
  await t.end({ rows: [], local: false });
  assert.deepEqual([t.names(), t.shown().error, t.shown().local], ['', '', false]);
});

test('the open view stays if only the copy does not have it', async () => {
  const t = await setup(view('a'), view('new'));
  t.now.open = 'new';
  t.views.load();
  await t.end({ rows: [view('a')], local: true });
  assert.equal(t.names(), 'a new');
  // The copy has it by now, with another query.
  t.views.load();
  await t.end({ rows: [view('new', { query: 'x' }), view('a')], local: true });
  assert.deepEqual([t.names(), t.shown().views[0].query], ['new a', 'x']);
  t.views.load();
  await t.end({ rows: [view('a')], local: false });
  assert.equal(t.names(), 'a', 'the server knows better');
  // One that is not open goes with the copy too.
  t.now.open = null;
  t.views.load();
  await t.end({ rows: [], local: true });
  assert.equal(t.names(), '');
});

test('a list from before the answer to a change is not used, and neither is its error', async () => {
  for (const answer of [{ rows: [view('a')], local: true }, REFUSED]) {
    const t = await setup(view('a'));
    const load = t.views.load().catch(() => false);
    const change = t.views.change(() => t.ask('create'));
    await t.settle();
    await t.end([view('a'), view('b')], 1);
    await change;
    await t.end(answer);
    // It counts as an answer of the server, because the change was one.
    assert.equal(await load, false);
    assert.deepEqual([t.names(), t.shown().error, t.shown().local, t.seen.arrived], ['a b', '', false, 1]);
  }
});

test('the end of a session is no error of the views', async () => {
  const t = await setup(view('a'));
  const load = assert.rejects(t.views.load());
  await t.end(new ApiError(401, 'Sign in again.'));
  await load;
  assert.deepEqual([t.names(), t.shown().error], ['a', '']);
});

test('a change without an answer ends after 30 seconds, and the next one starts', async (c) => {
  const t = await setup(view('a'));
  c.mock.timers.enable({ apis: ['setTimeout'] });
  const first = t.views.change(() => t.ask('first'));
  const second = t.views.change(() => t.ask('second'));
  const failed = assert.rejects(first, /did not answer/);
  await t.settle();
  c.mock.timers.tick(29_999);
  await t.settle();
  assert.deepEqual(t.requests(), ['first']);
  c.mock.timers.tick(1);
  await failed;
  await t.settle();
  assert.deepEqual(t.requests(), ['first', 'second']);
  await t.end([view('b')], 1);
  await second;
  // Its answer still comes, and is too old.
  await t.end([view('a')]);
  assert.equal(t.names(), 'b');
});

test('changes go one after the other, also after one that fails', async () => {
  const t = await setup(view('a'));
  const first = assert.rejects(t.views.change(() => t.ask('first')), /It broke/);
  const second = t.views.change(() => t.ask('second'));
  await t.settle();
  assert.deepEqual(t.requests(), ['first']);
  await t.end(REFUSED);
  await first;
  assert.deepEqual(t.requests(), ['second']);
  let settled = false;
  const all = t.views.settled().then(() => (settled = true));
  await t.settle();
  assert.equal(settled, false);
  await t.end([view('b')]);
  await Promise.all([second, all]);
  assert.equal(t.names(), 'b');
});

test('a new order shows at once, and goes back if the server refuses it', async () => {
  const t = await setup(view('a'), view('b'), view('c'));
  const move = t.views.move('c', 'a', false);
  assert.equal(t.names(), 'c a b');
  await t.settle();
  assert.deepEqual(t.requests(), ['order cab']);
  // A list from before does not take it back.
  t.views.load();
  await t.end({ rows: [view('a'), view('b'), view('c')], local: false }, 1);
  assert.equal(t.names(), 'c a b');
  await t.end(REFUSED);
  await move;
  assert.deepEqual([t.names(), t.seen.errors, t.requests()], ['a b c', ['It broke.'], ['get']]);
  // The list of the server decides, for example if another device was faster.
  await t.end({ rows: [view('b'), view('a'), view('c')], local: false });
  assert.equal(t.names(), 'b a c');
});

test('of several quick orders only the last one goes out after the first', async () => {
  const t = await setup(view('a'), view('b'), view('c'));
  const moves = [t.views.move('a', 'b', true), t.views.move('a', 'c', true), t.views.move('b', 'c', true)];
  assert.equal(t.names(), 'c b a');
  await t.settle();
  // The first is an old one by the time that its turn comes, so nothing but the last is sent.
  assert.deepEqual(t.requests(), ['order cba']);
  await t.end([view('c'), view('b'), view('a')]);
  await Promise.all(moves);
  assert.deepEqual([t.names(), t.requests(), t.seen.errors], ['c b a', [], []]);

  // One that is out already and fails takes nothing back from the newer one, and says nothing.
  const old = t.views.move('a', 'c', false);
  await t.settle();
  const newer = t.views.move('b', 'a', false);
  assert.equal(t.names(), 'b a c');
  await t.end(REFUSED);
  await old;
  assert.deepEqual([t.names(), t.requests(), t.seen.errors], ['b a c', ['order bac'], []]);
  await t.end([view('b'), view('a'), view('c')]);
  await newer;
});

test('a move to the same place, or with a view that is gone, does nothing', async () => {
  const t = await setup(view('a'), view('b'));
  await t.views.move('a', 'b', false);
  await t.views.move('b', 'a', true);
  await t.views.move('x', 'a', true);
  await t.views.move('a', 'x', true);
  assert.deepEqual([t.names(), t.requests()], ['a b', []]);
});

test('a view comes to Home at once, and leaves it again if the server refuses', async () => {
  const t = await setup(view('a'), view('b'));
  const put = t.views.putOnHome('a', true);
  assert.equal(t.names(), 'a* b');
  await t.settle();
  assert.deepEqual(t.requests(), ['update a {"on_home":true}']);
  await t.end(REFUSED);
  await put;
  assert.deepEqual([t.names(), t.seen.errors, t.requests()], ['a b', ['It broke.'], ['get']]);
  await t.end({ rows: [view('a'), view('b')], local: false });

  // On, and off before the answer: the answer to the first does not show the view again.
  const on = t.views.putOnHome('a', true);
  await t.settle();
  const off = t.views.putOnHome('a', false);
  await t.end([view('a', { on_home: true }), view('b')]);
  await on;
  assert.deepEqual([t.names(), t.requests()], ['a b', ['update a {"on_home":false}']]);
  await t.end([view('a'), view('b')]);
  await off;
  assert.equal(t.names(), 'a b');
});

test('after a sign-out nothing of the user is sent or shown', async () => {
  const t = await setup(view('a'), view('b'));
  const load = t.views.load();
  const move = t.views.move('a', 'b', true);
  await t.settle();
  const put = t.views.putOnHome('a', true);
  const waits = assert.rejects(t.views.change(() => assert.fail('it is not sent')), (e) => e instanceof ApiError && e.status === 401);
  t.views.reset();
  assert.deepEqual([t.names(), t.shown().loaded], ['', false]);
  await t.end([view('b'), view('a')], 1);
  await t.end({ rows: [view('a')], local: false });
  await Promise.all([load, move, put, waits]);
  assert.deepEqual([t.names(), t.shown().loaded, t.requests(), t.seen.errors], ['', false, [], []]);
});
