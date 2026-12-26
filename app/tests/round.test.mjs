import assert from 'node:assert/strict';
import { test } from 'node:test';
import { enqueue, sendQueue, waiting } from '../src/lib/queue.ts';
import { ApiError } from '../src/lib/requests.ts';
import { syncRound } from '../src/lib/round.ts';
import { Superseded } from '../src/lib/syncrules.ts';

/** One round of the sync: with the real rules of the queue, and a store and a server in memory. */

const AT = '2026-02-01T10:00:00Z';
const broken = new ApiError(500, 'Something went wrong.');
const full = Object.assign(new Error('full'), { name: 'QuotaExceededError' });

/** `pulls` has the error of each pull, or nothing if it works. */
function setUp(changes, { pulls = [], request = async () => ({}), notes = async () => ({ sent: 0 }), away = false } = {}) {
  const s = { log: [], told: [], queue: changes.reduce((q, c, i) => enqueue(q, c, { id: `e${i}`, at: AT, title: 'T' }), []) };
  const store = {
    queue: async () => s.queue,
    change: async (change) => (s.queue = change(s.queue)),
    refused: async (e) => void s.log.push(`refused ${e.target}`),
  };
  s.store = store;
  s.steps = {
    pull: async () => {
      s.log.push('pull');
      const e = pulls.shift();
      if (e) throw e;
      s.queue = waiting(s.queue);
    },
    waits: () => waiting(s.queue).length > 0,
    send: () => sendQueue(store, { request: async (r) => (s.log.push(`send ${r.path}`), request(r)), isThere: async () => true, mayGo: () => true, now: () => Date.parse(AT) }),
    notes: async () => (s.log.push('notes'), notes()),
    lostNotes: async () => void s.log.push('lost notes'),
    progress: async () => void s.log.push('progress'),
    isFull: (e) => e === full,
    isAway: async () => away,
    mayGo: () => true,
    told: (sent, refused) => void s.told.push([sent, refused]),
  };
  return s;
}
const move = (target) => ({ kind: 'move', target, from: 'inbox', to: 'archive' });

test('a round: the rows, the queue, the rows again, the notes', async () => {
  const s = setUp([move('a')], { notes: async () => ({ sent: 1 }) });
  await syncRound(s.steps);
  assert.deepEqual(s.log, ['pull', 'send /api/documents/a', 'pull', 'notes', 'lost notes', 'progress', 'pull']);
  assert.deepEqual([s.told, s.queue], [[[1, 0], [1, 0]], []]);
});

test('a sync that the server cannot answer does not hold up the queue', async () => {
  const s = setUp([move('a'), move('b')], { pulls: [broken] });
  await assert.rejects(syncRound(s.steps), broken);
  // The notes compare with the rows, so they wait for them.
  assert.deepEqual(s.log, ['pull', 'send /api/documents/a', 'send /api/documents/b']);
  assert.deepEqual([s.told, waiting(s.queue)], [[[2, 0]], []]);
});

test('a sync that fails after the send leaves nothing that waits', async () => {
  const s = setUp([move('a')], { pulls: [null, broken] });
  await assert.rejects(syncRound(s.steps), broken);
  assert.deepEqual(s.log, ['pull', 'send /api/documents/a', 'pull']);
  // The rows here do not have it yet, so the entry stays on top of them.
  assert.deepEqual([waiting(s.queue).length, s.queue.map((e) => e.sent)], [0, [true]]);
});

test('a full device sends all the same, but does not say that a note is gone', async () => {
  const s = setUp([move('a')], { pulls: [full, full] });
  await assert.rejects(syncRound(s.steps), full);
  assert.deepEqual(s.log, ['pull', 'send /api/documents/a', 'pull', 'notes', 'progress']);
});

test('without a server nothing is sent, and another tab ends the round', async () => {
  const away = setUp([move('a')], { pulls: [broken], away: true });
  await assert.rejects(syncRound(away.steps), broken);
  assert.deepEqual(away.log, ['pull']);
  const other = setUp([move('a')], { pulls: [new Superseded('other tab')] });
  await assert.rejects(syncRound(other.steps), Superseded);
  assert.deepEqual(other.log, ['pull']);
});

test('a note that fails does not hold up the reading progress, and is told at the end', async () => {
  const s = setUp([], { notes: async () => ({ sent: 1, error: broken }) });
  await assert.rejects(syncRound(s.steps), broken);
  assert.deepEqual(s.log, ['pull', 'notes', 'lost notes', 'progress', 'pull']);
});
