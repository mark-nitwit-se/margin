import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';
import { SELDOM } from '../src/lib/push.ts';
import { LONG_PAUSE, PAUSE, Reloads } from '../src/lib/reload.ts';
import { APART, EVERY, INSTEAD, Schedule, SETTLES, SOON } from '../src/lib/schedule.ts';

const settle = async () => {
  for (let i = 0; i < 20; i++) await null;
  await new Promise((go) => setImmediate(go));
};
async function pass(ms, step = 50) {
  for (; ms > 0; ms -= step) {
    mock.timers.tick(Math.min(ms, step));
    await settle();
  }
}
beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['setTimeout', 'Date'], now: 1_000_000 });
});
const wait = (ms) => new Promise((go) => setTimeout(go, ms));

/** A server and the tabs of one browser, which share a copy and the turn to sync. Tab 0 has the stream. */
function browser(tabs = 1) {
  const b = { rev: 1, copy: 0, at: null, turn: null, stream: true, slow: 100, tabs: [] };
  /** A pull. The server reads its rows in the middle of it. */
  const pull = async (tab) => {
    const began = Date.now();
    await wait(b.slow / 2);
    const { rev } = b;
    await wait(b.slow / 2);
    if (tab.closed) return;
    b.copy = Math.max(b.copy, rev);
    b.at = Date.now();
    tab.schedule.pulled(began);
    for (const other of b.tabs) if (other !== tab && !other.closed) other.schedule.pulledElsewhere(began);
  };
  for (let i = 0; i < tabs; i++) {
    const tab = { rounds: 0, busy: 0, skipped: 0, hidden: false, closed: false, away: false, own: false, work: false, fails: 0, writes: Promise.resolve() };
    tab.schedule = new Schedule({
      now: Date.now,
      async round() {
        if (b.turn) return tab.busy++, 'busy';
        b.turn = tab;
        tab.rounds++;
        tab.own = false;
        if (tab.fails) {
          tab.fails--;
          await wait(b.slow);
          b.turn = null;
          return 'failed';
        }
        await pull(tab);
        // What comes after the rows, such as notes.
        if (tab.long) await wait(tab.long);
        b.turn = null;
        return 'done';
      },
      ready: () => !tab.away,
      hidden: () => tab.hidden,
      hasWork: () => tab.work,
      hasOwn: () => tab.own,
      settled: () => tab.writes,
      nextSend: () => null,
      synced: () => b.at,
      after: () => tab.rounds || tab.skipped++,
    });
    b.tabs.push(tab);
  }
  /** The stream says something to tab 0, which tells the others. */
  const say = (told) => {
    if (!b.stream) return;
    b.tabs.forEach((tab, i) => {
      if (tab.closed) return;
      tab.schedule.heard(true);
      if (told) tab.schedule.told(i && !b.tabs[0].hidden ? INSTEAD : 0);
    });
  };
  b.change = () => (b.rev++, say(true));
  /** Time goes by, with the heartbeats. */
  b.live = async (ms) => {
    for (; ms > 0; ms -= 10_000) {
      say(false);
      await pass(Math.min(ms, 10_000));
    }
  };
  b.start = async () => {
    for (const tab of b.tabs) tab.schedule.start();
    say(false);
    await pass(500);
    assert.equal(b.copy, b.rev);
  };
  b.shows = async (within) => {
    const from = Date.now();
    while (b.copy < b.rev && Date.now() - from < 10 * SELDOM) await pass(50), say(false);
    const took = Date.now() - from;
    assert.ok(took <= within, `after ${took} ms`);
  };
  return b;
}

test('without a stream there is a round every 30 seconds, and with one every 5 minutes', async () => {
  const b = browser();
  b.stream = false;
  await b.start();
  await pass(5 * EVERY);
  assert.ok(b.tabs[0].rounds >= 5, `${b.tabs[0].rounds}`);
  const s = browser();
  await s.start();
  await s.live(SELDOM - 20_000);
  assert.equal(s.tabs[0].rounds, 1);
  await s.live(2 * EVERY);
  assert.equal(s.tabs[0].rounds, 2);
});

test('a change at any moment before or after an idle look shows soon', async () => {
  // Every 50 ms around each look, which come soon after 30 and 60 seconds, and some moments in between.
  const moments = [0, 1000, 5000, 15_000, 45_000];
  for (const look of [EVERY, 2 * EVERY]) for (let at = look - 2500; at < look + 1000; at += 50) moments.push(at);
  for (const at of moments) {
    const b = browser();
    await b.start();
    await b.live(at);
    b.change();
    await b.shows(SOON + 200).catch((e) => assert.fail(`${at} ms after the start: ${e.message}`));
  }
});

test('a change during a round gets one of its own', async () => {
  for (const at of [0, 50, 100, 150, 400, 799]) {
    const b = browser();
    b.slow = 200;
    b.tabs[0].long = 600;
    await b.start();
    await b.live(5000);
    b.change();
    await pass(SETTLES + at);
    b.change();
    await b.shows(8000);
    await b.live(2 * EVERY);
    assert.ok(b.tabs[0].rounds <= 3, `${b.tabs[0].rounds}`);
  }
});

test('a change while an own one is on its way waits for that, and is not lost', async () => {
  const b = browser();
  const [tab] = b.tabs;
  await b.start();
  await b.live(5000);
  let land;
  tab.writes = new Promise((go) => (land = go));
  b.change();
  await pass(1000);
  assert.equal(tab.rounds, 1);
  // Another one in the meantime.
  b.change();
  land();
  await b.shows(200);
  assert.equal(tab.rounds, 2);
  // The own change plans its round while the one of the server waits.
  await b.live(5000);
  tab.writes = new Promise((go) => (land = go));
  b.change();
  await pass(500);
  tab.own = true;
  tab.schedule.changed();
  land();
  await b.shows(SOON + 200);
  assert.equal(tab.rounds, 3);
});

test('after a failure the next try has its own time, and brings the change', async () => {
  const b = browser();
  const [tab] = b.tabs;
  await b.start();
  await b.live(5000);
  tab.fails = 2;
  b.change();
  await pass(1000);
  assert.deepEqual([tab.rounds, tab.schedule.failures], [2, 1]);
  // Changes that go on do not make it try more often.
  for (let i = 0; i < 6; i++) b.change(), await pass(500);
  assert.equal(tab.rounds, 2);
  await b.shows(20_000);
  assert.deepEqual([tab.rounds, tab.schedule.failures], [4, 0]);
});

test('a pull of another tab that began before the change does not count for it', async () => {
  for (const [gone, slow] of [['hidden', 100], ['closed', 100], ['hidden', 1000], ['closed', 1000]]) {
    for (let at = 0; at <= 1.5 * slow + 150; at += slow / 10) {
      const b = browser(2);
      const [a, other] = b.tabs;
      other.long = 1000;
      await b.start();
      b.slow = slow;
      await pass(3000);
      // The other tab syncs because of a change of its own.
      other.own = true;
      other.schedule.changed();
      await pass(SOON + at);
      b.change();
      if (gone === 'closed') {
        await pass(slow);
        other.closed = true;
        // The browser gives its turn to the next one.
        if (b.turn === other) b.turn = null;
      } else other.hidden = true;
      await b.shows(5000).catch((e) => assert.fail(`${gone}, ${at}: ${e.message}`));
      assert.ok(a.rounds >= 1);
    }
  }
});

test('two tabs make one round for one change, and the other one steps in', async () => {
  const b = browser(2);
  await b.start();
  await b.live(5000);
  const before = b.tabs.map((t) => t.rounds);
  b.change();
  await b.shows(500);
  await b.live(10_000);
  assert.deepEqual(b.tabs.map((t, i) => t.rounds - before[i]), [1, 0]);
  // The tab with the stream cannot.
  b.tabs[0].away = true;
  b.change();
  await b.shows(INSTEAD + 500);
  // Nobody sees the one with the stream.
  b.tabs[0].away = false;
  b.tabs[0].hidden = true;
  b.change();
  await b.shows(APART + 500);
  // It makes up for it when somebody does.
  b.tabs[1].hidden = true;
  b.change();
  await b.live(5000);
  b.tabs[0].hidden = false;
  b.tabs[0].schedule.look();
  await b.shows(300);
});

test('changes that keep coming do not make more than a round a second, and a slow one gets longer pauses', async () => {
  const b = browser();
  const [tab] = b.tabs;
  await b.start();
  await b.live(5000);
  for (let i = 0; i < 200; i++) b.change(), await pass(50);
  assert.ok(tab.rounds >= 8 && tab.rounds <= 12, `${tab.rounds}`);
  await b.shows(1500);
  b.slow = 1000;
  const n = tab.rounds;
  for (let i = 0; i < 400; i++) b.change(), await pass(50);
  assert.ok(tab.rounds - n <= 6, `${tab.rounds - n}`);
});

test('a clock that somebody sets back does not start round after round', async () => {
  const b = browser();
  await b.start();
  await b.live(5000);
  let back = 0;
  const { needs } = b.tabs[0].schedule;
  needs.now = () => Date.now() - back;
  b.change();
  back = 3_600_000;
  await pass(60_000);
  assert.ok(b.tabs[0].rounds <= 5, `${b.tabs[0].rounds}`);
});

test('nothing starts after the end, also not what waited', async () => {
  const b = browser();
  const [tab] = b.tabs;
  await b.start();
  let land;
  tab.writes = new Promise((go) => (land = go));
  await b.live(3000);
  b.change();
  await pass(500);
  tab.schedule.stop();
  tab.schedule.told();
  assert.equal(tab.schedule.asked, false);
  land();
  await pass(60_000);
  assert.equal(tab.rounds, 1);
  // The next user.
  tab.writes = Promise.resolve();
  tab.schedule.start();
  await pass(500);
  b.change();
  await b.shows(1500);
});

test('the lists load at once for one change, and every few seconds while they keep coming', async () => {
  const at = [];
  let busy = false;
  const start = Date.now();
  const lists = new Reloads(() => at.push(Date.now() - start), () => busy);
  lists.ask();
  await pass(PAUSE);
  lists.ask();
  assert.deepEqual(at, [0, PAUSE]);
  await pass(10_000);
  at.length = 0;
  const from = Date.now() - start;
  for (let i = 0; i < 20; i++) lists.ask(), await pass(1000);
  await pass(LONG_PAUSE);
  assert.deepEqual(at.map((t) => t - from), [0, 2000, 7000, 12_000, 17_000, 22_000]);
  // Not while the user types.
  await pass(10_000);
  at.length = 0;
  busy = true;
  lists.ask();
  lists.ask();
  await pass(20_000);
  assert.equal(at.length, 0);
  busy = false;
  await pass(500);
  assert.equal(at.length, 1);
  // They loaded for another reason, or the user is gone.
  lists.ask();
  lists.done();
  await pass(20_000);
  assert.equal(at.length, 1);
});
