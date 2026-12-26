import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';
import { NOT_YET, Order, StuckError } from '../src/lib/order.ts';
import { enqueue, record, sameDocument, waiting } from '../src/lib/queue.ts';
import { Reach } from '../src/lib/reach.ts';
import { ApiError, isSessionError, OfflineError, Requests } from '../src/lib/requests.ts';

/** The order between requests that go out at once and the queue: with the real rules, a server and a copy in memory. */

const ALL = {};
const settle = async () => {
  for (let i = 0; i < 50; i++) await null;
  await new Promise((go) => setImmediate(go));
};
async function pass(ms) {
  for (; ms > 0; ms -= 500) {
    mock.timers.tick(Math.min(ms, 500));
    await settle();
  }
}
function watch(promise) {
  const w = { done: false };
  promise.then((value) => Object.assign(w, { done: true, value }), (error) => Object.assign(w, { done: true, error }));
  return w;
}

beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['setTimeout', 'Date'], now: Date.parse('2026-02-01T10:00:00Z') });
});

class Copy {
  store = true;
  ready = true;
  queue = [];
  soon = Promise.resolve();
  full = false;
  known = () => true;
  ids = 0;
  get holds() { return this.store && waiting(this.queue).length > 0; }
  get able() { return this.store && (this.ready || this.holds); }
  get leads() { return this.ready && this.holds; }
  async keep(change, { at, tried }) {
    await null;
    if (this.ready && !this.known(change)) return false;
    if (this.full) throw new Error('full');
    this.queue = enqueue(this.queue, change, { id: `e${++this.ids}`, at, title: '', tried });
    return true;
  }
  async record(change, at) {
    if (!this.queue.length) return;
    this.queue = record(this.queue, change, { id: `r${++this.ids}`, at, title: '' });
  }
  waitsFor = (c) => waiting(this.queue).some((e) => sameDocument(e, c));
}

/** `wire` has the requests of which the test decides the end. */
function setUp() {
  const wire = [];
  const s = { wire, up: true, copy: new Copy() };
  s.reach = new Reach({ away: false, offline: false, stranger: false });
  const fetcher = async (url, init = {}) => {
    const path = url.replace('http://server/api/v1', '');
    if (path === '/health') {
      if (s.up === 'hangs') return new Promise((_, no) => init.signal.addEventListener('abort', () => no(new Error('aborted'))));
      if (!s.up) throw new TypeError('Failed to fetch');
      return Response.json({ name: 'margin-server' });
    }
    return new Promise((yes, no) => {
      const r = { path, body: init.body && JSON.parse(init.body), aborted: false, answer: (v, status = 200) => yes(Response.json(v, { status })), fail: () => no(new TypeError('Failed to fetch')) };
      init.signal?.addEventListener('abort', () => ((r.aborted = true), no(new Error('aborted'))));
      wire.push(r);
    });
  };
  s.requests = new Requests(Promise.resolve(fetcher), s.reach, s.copy);
  s.requests.base = 'http://server';
  s.requests.token = 'a';
  s.order = new Order(s.reach, s.copy, () => s.requests.token);
  s.reach.start();
  const patch = (path, body) => (signal) => s.requests.change('PATCH', path, body, signal);
  s.move = (id, from, to) => watch(s.order.run({ kind: 'move', target: id, from, to }, patch(`/${id}`, { to }), () => 'queued'));
  s.color = (color, from) => watch(s.order.run({ kind: 'mark', target: 'h', doc: 'a', quote: '', color, from, add: [], remove: [] }, patch('/h', { color }), () => 'queued'));
  s.make = (id, body = {}) => watch(s.order.run({ kind: 'highlight', target: id, doc: 'a', body }, patch('/a/highlights', { id }), () => 'queued'));
  return s;
}

test('a request that hangs waits in the queue from the moment the app is offline, and its end changes nothing', async () => {
  const s = setUp();
  s.up = 'hangs';
  const archive = s.move('a', 'inbox', 'archive');
  await settle();
  assert.equal(s.wire.length, 1);
  await pass(20_000);
  assert.deepEqual([s.reach.offline, archive.value], [true, 'queued']);
  // It cannot arrive later either.
  assert.equal(s.wire[0].aborted, true);
  const later = s.move('a', 'archive', 'later');
  await settle();
  assert.equal(later.value, 'queued');
  s.wire[0].fail();
  await settle();
  assert.deepEqual(s.copy.queue.map((e) => [e.to, e.from, e.tried]), [['later', 'inbox', true]]);
});

test('the user goes on while the request hangs and nobody knows that the app is offline', async () => {
  const s = setUp();
  s.up = 'hangs';
  const all = [s.move('a', 'inbox', 'archive'), s.move('a', 'archive', 'later'), s.move('b', 'inbox', 'archive')];
  await pass(3000);
  // The second one of the same document waits for the first. Another document does not.
  assert.deepEqual(s.wire.map((r) => r.path), ['/a', '/b']);
  await pass(17_000);
  assert.deepEqual(all.map((w) => w.value), ['queued', 'queued', 'queued']);
  assert.deepEqual(s.copy.queue.map((e) => [e.target, e.to]).sort(), [['a', 'later'], ['b', 'archive']]);
  assert.equal(s.wire.length, 2);
});

test('two quick clicks online: the second one wins, also when the first gets no answer', async () => {
  const s = setUp();
  const [one, two] = [s.color('pink', 'yellow'), s.color('blue', 'pink')];
  await settle();
  assert.equal(s.wire.length, 1);
  s.wire[0].fail();
  await settle();
  // The first one is in the queue, so the second one goes behind it and not past it.
  assert.deepEqual([s.wire.length, one.value, two.value], [1, 'queued', 'queued']);
  assert.deepEqual(s.copy.queue.map((e) => [e.kind, e.color, e.tried]), [['mark', 'blue', true]]);
});

test('two quick clicks online that both work go out in their order', async () => {
  const s = setUp();
  const [one, two] = [s.color('pink', 'yellow'), s.color('blue', 'pink')];
  await settle();
  s.wire[0].answer('one');
  await settle();
  assert.deepEqual([one.value, two.done, s.wire[1].body], ['one', false, { color: 'blue' }]);
  s.wire[1].answer('two');
  await settle();
  assert.deepEqual([two.value, s.copy.queue], ['two', []]);
});

test('a refusal does not hold up the next change', async () => {
  const s = setUp();
  const [one, two] = [s.move('a', 'inbox', 'x'), s.move('a', 'inbox', 'later')];
  await settle();
  s.wire[0].answer({ error: 'unknown location' }, 400);
  await settle();
  s.wire[1].answer('ok');
  await settle();
  assert.deepEqual([one.error.status, two.value, s.copy.queue], [400, 'ok', []]);
});

test('a highlight that is made, changed and deleted while its request hangs is not made twice', async () => {
  const s = setUp();
  s.up = 'hangs';
  s.make('n');
  await settle();
  const change = watch(s.order.run({ kind: 'mark', target: 'n', doc: 'a', quote: '', color: 'blue', from: 'yellow', add: [], remove: [] }, () => assert.fail('sent'), () => 'queued'));
  // The same text again: the mark is there, so the new one replaces it.
  s.make('m', { color: 'blue' });
  const gone = watch(s.order.run({ kind: 'unmark', target: 'n', doc: 'a' }, () => assert.fail('sent'), () => 'queued'));
  let settled = false;
  s.order.settledFor('n').then(() => (settled = true));
  await pass(500);
  assert.deepEqual([s.wire.length, settled], [1, false]);
  await pass(19_500);
  assert.deepEqual([change.value, gone.value, settled], ['queued', 'queued', true]);
  // The server can have the first one, so its deletion is sent.
  assert.deepEqual(s.copy.queue.map((e) => [e.kind, e.target]), [['highlight', 'm'], ['unmark', 'n']]);
});

test('while something waits, each change goes behind it, also while the copy cannot answer', async () => {
  const s = setUp();
  await s.copy.keep({ kind: 'move', target: 'a', from: 'inbox', to: 'archive' }, { at: '2026-02-01T09:00:00Z' });
  s.copy.ready = false;
  const later = s.move('a', 'archive', 'later');
  await settle();
  assert.deepEqual([later.value, s.wire.length, s.copy.queue.map((e) => e.to)], ['queued', 0, ['later']]);
  // With nothing in the queue and no rows, there is no copy to wait in.
  s.copy.queue = [];
  s.move('a', 'later', 'archive');
  await settle();
  assert.equal(s.wire.length, 1);
});

test('a document that the copy does not have goes to the server, or fails', async () => {
  const s = setUp();
  s.copy.known = () => false;
  const w = s.move('new', 'inbox', 'later');
  await settle();
  s.up = false;
  s.wire[0].fail();
  await settle();
  assert.deepEqual([w.error.status, s.copy.queue.length], [0, 0]);
  // Offline by now.
  const next = s.move('new', 'inbox', 'later');
  await settle();
  assert.ok(next.error instanceof OfflineError);
});

test('on a full device, a change goes to the server unless an older one of the same document waits', async () => {
  const s = setUp();
  await s.copy.keep({ kind: 'move', target: 'a', from: 'inbox', to: 'archive' }, { at: '2026-02-01T09:00:00Z' });
  s.copy.full = true;
  const [same, other] = [s.move('a', 'archive', 'later'), s.move('b', 'inbox', 'later')];
  await settle();
  assert.equal(same.error.message, 'full');
  assert.deepEqual(s.wire.map((r) => r.path), ['/b']);
  s.wire[0].answer('ok');
  await settle();
  // The lists come from the copy, so it has to know.
  assert.deepEqual([other.value, s.copy.queue.map((e) => [e.target, !!e.sent])], ['ok', [['a', false], ['b', true]]]);
  // Nothing of `b` waits, so the next one goes out too, and is the one that shows.
  s.move('b', 'later', 'archive');
  await settle();
  s.wire[1].answer('ok');
  await settle();
  assert.deepEqual(s.copy.queue.map((e) => [e.target, e.to, !!e.sent]), [['a', 'archive', false], ['b', 'archive', true]]);
});

test('a change of a user who signed out goes nowhere', async () => {
  const s = setUp();
  const [one, two] = [s.move('a', 'inbox', 'archive'), s.move('a', 'archive', 'later')];
  await settle();
  s.requests.token = 'b';
  s.wire[0].fail();
  await settle();
  assert.ok(isSessionError(one.error) && isSessionError(two.error));
  assert.deepEqual([s.wire.length, s.copy.queue], [1, []]);
});

test('what cannot wait goes after the queue, or not at all', async () => {
  const s = setUp();
  const log = [];
  s.order.flush = async () => (log.push('flush'), s.copy.queue.length ? 'waits' : 'sent');
  const empty = () => watch(s.order.after(ALL, async () => (log.push('empty'), 'done')));
  assert.equal((await settle(), empty(), await settle(), log.join()), 'flush,empty');
  // A restore is on its way. It goes first.
  const restore = s.order.run({ kind: 'trash', target: 'x', trashed: false }, (signal) => s.requests.change('POST', '/x/restore', undefined, signal), () => 'queued');
  await settle();
  log.length = 0;
  let w = empty();
  await settle();
  assert.deepEqual([w.done, log], [false, []]);
  s.wire[0].answer('ok');
  await restore;
  await settle();
  assert.deepEqual([w.value, log], ['done', ['flush', 'empty']]);
  // It waits in the queue and does not get through.
  await s.copy.keep({ kind: 'trash', target: 'x', trashed: false }, { at: '2026-02-01T09:00:00Z' });
  log.length = 0;
  w = empty();
  await settle();
  assert.deepEqual([w.error.message, log], [NOT_YET, ['flush']]);
  // What only should go after it runs all the same.
  assert.equal(await s.order.after(ALL, async () => 'saved', false), 'saved');
  log.length = 0;
  // A send that takes too long.
  s.order.flush = () => new Promise(() => {});
  w = empty();
  await pass(21_000);
  assert.deepEqual([w.error.message, log], [NOT_YET, []]);
  // The user is gone by the time that the queue is sent.
  let sent;
  s.order.flush = () => new Promise((go) => (sent = go));
  w = empty();
  await settle();
  s.requests.token = 'b';
  sent('sent');
  await settle();
  assert.ok(w.error instanceof ApiError && isSessionError(w.error));
  assert.deepEqual(log, []);
});

test('offline, what cannot wait is refused at once', async () => {
  const s = setUp();
  s.up = false;
  await s.reach.check();
  await assert.rejects(s.order.after(ALL, () => assert.fail('sent')), OfflineError);
});

test('an action waits only for what matters for it', async () => {
  const s = setUp();
  s.move('a', 'inbox', 'archive');
  await settle();
  const asked = [];
  s.order.flush = async (scope, how) => (asked.push([scope, how.retry]), 'sent');
  // The request about `a` hangs. That is no reason to wait for these.
  assert.equal(await s.order.after({ kinds: ['trash'] }, async () => 'empty'), 'empty');
  assert.equal(await s.order.after({ ids: ['b'] }, async () => 'b'), 'b');
  assert.deepEqual(asked, [[{ kinds: ['trash'] }, true], [{ ids: ['b'] }, true]]);
  const w = watch(s.order.after({ ids: ['a'] }, async () => 'a'));
  await settle();
  assert.equal(w.done, false);
  s.wire[0].answer('ok');
  await settle();
  assert.equal(w.value, 'a');
  // One that does not get through is named, so that the user can do something.
  s.order.flush = async () => 'stuck';
  await assert.rejects(s.order.after(ALL, () => assert.fail('sent')), StuckError);
  assert.equal(await s.order.after(ALL, async () => 'counted', false), 'counted');
});

test('a sign-out ends the requests of the old session, and the next one does not wait for them', async () => {
  const s = setUp();
  s.up = 'hangs';
  const [old, behind] = [s.move('a', 'inbox', 'archive'), s.move('a', 'archive', 'later')];
  const action = watch(s.order.after(ALL, () => assert.fail('sent')));
  await settle();
  s.order.reset();
  s.requests.token = 'b';
  await settle();
  assert.equal(s.wire[0].aborted, true);
  assert.ok([old, behind, action].every((w) => isSessionError(w.error)));
  assert.equal(await s.order.after(ALL, async () => 'empty'), 'empty');
  assert.deepEqual([s.wire.length, s.copy.queue], [1, []]);
});

test('the time of a change always grows, also when the clock goes back', async () => {
  const s = setUp();
  s.up = false;
  await s.reach.check();
  s.move('a', 'inbox', 'archive');
  await settle();
  mock.timers.setTime(Date.parse('2026-01-31T10:00:00Z'));
  s.move('a', 'archive', 'later');
  await settle();
  assert.deepEqual(s.copy.queue.map((e) => [e.to, e.at]), [['later', '2026-02-01T10:00:00.001Z']]);
  // After a new start, only the queue knows the last time.
  const next = new Order(s.reach, s.copy, () => 'a');
  assert.equal(next.time(), '2026-02-01T10:00:00.002Z');
});

test('a new highlight is safe after a second, although its request still runs', async () => {
  const s = setUp();
  const [slow, move] = [s.make('n'), s.move('b', 'inbox', 'later')];
  await pass(500);
  assert.deepEqual([slow.done, s.copy.queue], [false, []]);
  await pass(1000);
  assert.deepEqual([slow.value, s.copy.queue.map((e) => [e.kind, e.tried]), s.wire[0].aborted], ['queued', [['highlight', true]], true]);
  // Other changes go on waiting for their answer.
  assert.deepEqual([move.done, s.wire[1].aborted, s.reach.away], [false, false, false]);
});

test('a new highlight that the copy cannot keep waits for its answer', async () => {
  const s = setUp();
  s.copy.known = () => false;
  const w = s.make('n');
  await pass(3000);
  assert.deepEqual([w.done, s.wire[0].aborted], [false, false]);
  s.wire[0].answer('made');
  await settle();
  assert.equal(w.value, 'made');
});

test('a hanging change that the copy cannot keep fails at once, and does not hold up the next one', async () => {
  const s = setUp();
  s.up = 'hangs';
  s.copy.known = (c) => c.to !== 'archive';
  const [one, two] = [s.move('a', 'inbox', 'archive'), s.move('a', 'inbox', 'later')];
  await pass(20_000);
  assert.deepEqual([one.error.status, s.wire[0].aborted, two.value], [0, true, 'queued']);
});

test('what the change is about is asked only when it has to wait', async () => {
  const s = setUp();
  let asked = 0;
  const all = () => watch(s.order.run(async () => (asked++, { kind: 'seen', target: '', ids: ['f'], seen: true }), (signal) => s.requests.change('POST', '/seen', {}, signal), () => 'queued'));
  const online = all();
  await settle();
  s.wire[0].answer('ok');
  await settle();
  assert.deepEqual([online.value, asked], ['ok', 0]);
  s.up = false;
  await s.reach.check();
  const offline = all();
  await settle();
  assert.deepEqual([offline.value, asked, s.copy.queue[0].ids], ['queued', 1, ['f']]);
});

test('what was sent does not hold up the next change', async () => {
  const s = setUp();
  await s.copy.keep({ kind: 'move', target: 'a', from: 'inbox', to: 'archive' }, { at: '2026-02-01T09:00:00Z' });
  s.copy.queue = s.copy.queue.map((e) => ({ ...e, tried: true, sent: true }));
  s.move('a', 'archive', 'later');
  await settle();
  s.wire[0].answer('ok');
  await settle();
  // Until a sync brings the row, the newer one is on top.
  assert.deepEqual(s.copy.queue.map((e) => [e.to, e.sent]), [['later', true]]);
});

test('a queued request that hangs ends when the app goes away', async () => {
  const s = setUp();
  s.up = 'hangs';
  const w = watch(s.requests.sendWhileThere('PATCH', '/a', {}));
  await settle();
  s.reach.check();
  await pass(20_000);
  assert.deepEqual([s.wire[0].aborted, w.error.status], [true, 0]);
  await assert.rejects(s.requests.sendWhileThere('PATCH', '/b', {}), ApiError);
  assert.equal(s.wire.length, 1);
});

test('a queued request that hangs while the server answers others ends too', async () => {
  const s = setUp();
  const w = watch(s.requests.sendWhileThere('PATCH', '/a', {}));
  await pass(100_000);
  assert.deepEqual([w.done, s.reach.away], [false, false]);
  await pass(25_000);
  assert.deepEqual([s.wire[0].aborted, w.error.status, s.reach.away], [true, 0, false]);
});
