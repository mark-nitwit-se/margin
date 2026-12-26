import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';
import { ASK_AGAIN, canSkip, eventReader, HIDDEN_FOR, nextWait, Push, QUIET, REFUSED_FOR, SELDOM, SILENCE } from '../src/lib/push.ts';
import { ApiError, otherSession } from '../src/lib/requests.ts';

const settle = async () => {
  for (let i = 0; i < 20; i++) await null;
  await new Promise((go) => setImmediate(go));
};
async function pass(ms) {
  for (; ms > 0; ms -= 1000) {
    mock.timers.tick(Math.min(ms, 1000));
    await settle();
  }
}
beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1_000_000 });
});

const READY = 'event: ready\ndata: 7\n\n';
const CHANGED = 'event: changed\ndata:\n\n';

/** `connect(stream)` says what the server does. Without it, the stream opens and stays. */
function setUp(connect = (s) => s.heard(READY), locks = null) {
  const now = { away: false, hidden: false, connect, locks: true };
  const log = [];
  const streams = [];
  const push = new Push({
    connect: (heard, signal) =>
      new Promise((end, fail) => {
        const s = { heard, end, fail, signal, at: Date.now() };
        streams.push(s);
        signal.addEventListener('abort', () => fail(new ApiError(0, 'stopped')));
        now.connect(s);
      }),
    async alone(run, signal) {
      if (!locks) return run();
      if (!now.locks) return locks.now(run);
      await locks.get(signal);
      if (!signal.aborted) await run();
      locks.free();
    },
    hasLocks: () => now.locks,
    onQuiet: () => log.push('quiet'),
    away: () => now.away,
    hidden: () => now.hidden,
    onReady: (rev) => log.push(rev),
    onChanged: () => log.push('changed'),
    onHeard: () => log.push('heard'),
    onLost: () => log.push('lost'),
  });
  const open = () => streams.filter((s) => !s.signal.aborted).length;
  return { push, now, log, streams, open };
}

test('the events of a stream, in pieces of any length', () => {
  const text = `${READY}:\n\n${CHANGED}event: later\ndata: x\n\n`;
  for (let size = 1; size <= text.length; size++) {
    const got = [];
    const read = eventReader((...event) => got.push(event));
    for (let i = 0; i < text.length; i += size) read(text.slice(i, i + size));
    assert.deepEqual(got, [['ready', '7'], ['changed', ''], ['later', 'x']]);
  }
});

test('the wait for the next stream', () => {
  const waits = (end) => [0, 1, 2, 5, 6, 50].map((n) => nextWait(end, n, 1, 1));
  for (const end of ['closed', 0, 500, 503]) assert.deepEqual(waits(end), [1000, 2000, 4000, 32_000, 60_000, 60_000]);
  for (const end of ['silent', 404, 429]) assert.deepEqual(waits(end), Array(6).fill(REFUSED_FOR));
  assert.equal(nextWait('closed', 0, 0, 0), 500);
  assert.equal(nextWait('silent', 0, 0, 1), 1000);
});

test('the polling is slow only while the stream is good', () => {
  const now = 10_000_000;
  assert.equal(canSkip(now, now - SELDOM + 1, now - SILENCE + 1), true);
  assert.equal(canSkip(now, now - SELDOM, now), false);
  assert.equal(canSkip(now, now - 30_000, now - SILENCE), false);
  assert.equal(canSkip(now, now - 30_000, 0), false);
  assert.equal(canSkip(now, null, now), false);
});

test('a stream tells of changes, and one that says nothing is dead', async () => {
  const s = setUp();
  s.push.start();
  s.push.start();
  await settle();
  assert.deepEqual([s.log, s.streams.length], [[7, 'heard'], 1]);
  s.streams[0].heard(CHANGED);
  assert.deepEqual(s.log.slice(2), ['changed', 'heard']);
  // The heartbeats keep it.
  for (let i = 0; i < 10; i++) {
    await pass(25_000);
    s.streams[0].heard(':\n\n');
  }
  assert.equal(s.streams.length, 1);
  // Nothing comes: somebody asks if the server is there, and then the stream is given up.
  await pass(QUIET - 1000);
  assert.equal(s.log.includes('quiet'), false);
  await pass(2000);
  assert.equal(s.log.filter((l) => l === 'quiet').length, 1);
  await pass(SILENCE - QUIET - 2000);
  assert.equal(s.open(), 1);
  await pass(3000);
  assert.deepEqual([s.log.filter((l) => l === 'lost').length, s.streams.length, s.open()], [1, 2, 1]);
});

test('what each end means', async () => {
  // It breaks again and again: the waits grow.
  const s = setUp((x) => (x.heard(READY), x.end()));
  s.push.start();
  await pass(125_000);
  assert.ok(s.streams.length >= 6 && s.streams.length <= 10, `${s.streams.length}`);
  // It lived for a while: the next one comes at once.
  s.now.connect = (x) => x.heard(READY);
  const before = s.streams.length;
  while (s.streams.length === before) await pass(1000);
  const last = s.streams.at(-1);
  await pass(40_000);
  const n = s.streams.length;
  last.end();
  await settle();
  await pass(1000);
  assert.equal(s.streams.length, n + 1);

  for (const status of [404, 429]) {
    const s = setUp((x) => x.fail(new ApiError(status, '')));
    s.push.start();
    await pass(REFUSED_FOR - 1000);
    // Neither the connection nor the window changes that.
    s.push.wake();
    s.now.hidden = true;
    s.push.look();
    s.now.hidden = false;
    s.push.look();
    await settle();
    assert.deepEqual([s.streams.length, s.log], [1, []]);
    await pass(2000);
    assert.equal(s.streams.length, 2);
  }
  // A proxy holds it back.
  const held = setUp(() => {});
  held.push.start();
  await pass(2 * SILENCE + 5000);
  assert.equal(held.streams.length, 2);
  await pass(REFUSED_FOR - 20_000);
  assert.equal(held.streams.length, 2);
  // Nobody is signed in any more.
  for (const e of [new ApiError(401, ''), otherSession()]) {
    const s = setUp((x) => x.fail(e));
    s.push.start();
    await pass(REFUSED_FOR);
    assert.equal(s.streams.length, 1);
  }
});

test('the stream is open while somebody sees the app, and a minute more', async () => {
  const s = setUp();
  const see = async (hidden) => {
    s.now.hidden = hidden;
    s.push.look();
    await settle();
  };
  s.now.hidden = true;
  s.push.start();
  await settle();
  assert.equal(s.streams.length, 0);
  await see(false);
  await see(true);
  await pass(HIDDEN_FOR - 1000);
  await see(false);
  s.streams[0].heard(':\n\n');
  await pass(30_000);
  assert.deepEqual([s.streams.length, s.open()], [1, 1]);
  await see(true);
  s.streams[0].heard(':\n\n');
  await pass(30_000);
  s.streams[0].heard(':\n\n');
  await pass(30_000);
  assert.equal(s.open(), 0);
  await see(false);
  await pass(1000);
  assert.equal(s.open(), 1);
  s.push.stop();
  await pass(5000);
  assert.equal(s.open(), 0);
  await see(false);
  assert.equal(s.open(), 0);
});

test('without a server there are no streams, and one at once when it is back', async () => {
  const s = setUp();
  s.push.start();
  await settle();
  s.now.away = true;
  s.streams[0].fail(new ApiError(0, ''));
  await pass(300_000);
  assert.equal(s.streams.length, 1);
  s.now.away = false;
  s.push.wake();
  await settle();
  assert.equal(s.streams.length, 2);
});

test('one tab has the stream, and the next one takes it', async () => {
  const queue = [];
  let held = false;
  const locks = {
    async get(signal) {
      while (held && !signal.aborted) await new Promise((go) => (queue.push(go), signal.addEventListener('abort', go)));
      if (!signal.aborted) held = true;
    },
    free() {
      held = false;
      queue.splice(0).forEach((go) => go());
    },
  };
  const [one, two] = [setUp(undefined, locks), setUp(undefined, locks)];
  one.push.start();
  two.push.start();
  await settle();
  assert.deepEqual([one.open(), two.open()], [1, 0]);
  one.push.stop();
  await settle();
  assert.deepEqual([one.open(), two.open()], [0, 1]);
});

test('without locks there is one stream too, and a hidden tab gives it up at once', async () => {
  let held = false;
  const locks = {
    async now(run) {
      if (held) return false;
      held = true;
      await run();
      held = false;
      return true;
    },
  };
  const tabs = [1, 2, 3].map(() => setUp(undefined, locks));
  for (const t of tabs) {
    t.now.locks = false;
    t.push.start();
  }
  const open = () => tabs.map((t) => t.open());
  await pass(20_000);
  assert.deepEqual(open(), [1, 0, 0]);
  tabs[0].now.hidden = true;
  tabs[0].push.look();
  await settle();
  assert.deepEqual(open(), [0, 0, 0]);
  await pass(ASK_AGAIN);
  assert.equal(tabs[1].open() + tabs[2].open(), 1);
  assert.equal(tabs[0].open(), 0);
  tabs[0].now.hidden = false;
  tabs[0].push.look();
  await pass(20_000);
  assert.equal(open().reduce((a, b) => a + b), 1);
});
