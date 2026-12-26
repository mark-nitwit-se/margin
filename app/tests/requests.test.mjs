import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';
import { isConflict, leaveField, orphans, unsaved } from '../src/lib/drafts.ts';
import { QueryError } from '../src/lib/filter.ts';
import { Reach } from '../src/lib/reach.ts';
import { ApiError, isSessionError, OfflineError, Requests } from '../src/lib/requests.ts';

const health = () => Response.json({ name: 'margin-server' });
const hang = (init) => new Promise((_, no) => init?.signal?.addEventListener('abort', () => no(new Error('aborted'))));
const settle = async () => {
  for (let i = 0; i < 30; i++) await null;
  await new Promise((go) => setImmediate(go));
};
/** The clock goes on in small steps, so that what waits for a promise in between runs. */
async function pass(ms) {
  for (; ms > 0; ms -= 500) {
    mock.timers.tick(Math.min(ms, 500));
    await settle();
  }
}
const after = (ms, make) => new Promise((go) => setTimeout(() => go(make()), ms));

beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['setTimeout', 'Date'] });
});

/** `answers` has a function for each path. What it throws is a connection that broke. */
function setUp(answers, { ready = true } = {}) {
  const log = [];
  const state = { away: false, offline: false, stranger: false };
  const reach = new Reach(state);
  const copy = { ready, able: ready, soon: Promise.resolve(), leads: false };
  const told = { back: 0, refused: 0, ended: 0, changed: [] };
  reach.onBack = () => told.back++;
  reach.onRefused = () => told.refused++;
  const fetcher = async (url, init) => {
    const path = url.replace('http://server', '');
    log.push(`${init?.method ?? 'GET'} ${path}`);
    return answers[path](init);
  };
  const requests = new Requests(Promise.resolve(fetcher), reach, copy);
  requests.base = 'http://server';
  requests.token = 'a';
  requests.onSessionEnd = () => told.ended++;
  requests.onChange = (path) => told.changed.push(path);
  reach.start();
  return { reach, requests, copy, told, log, answers };
}
/** Keeps the end of a promise, so that a test can look before it is there. */
function watch(promise) {
  const w = { done: false };
  promise.then((value) => Object.assign(w, { done: true, value }), (error) => Object.assign(w, { done: true, error }));
  return w;
}
const broken = () => {
  throw new TypeError('Failed to fetch');
};
const slowly = (ms, make) => () => after(ms, make);

test('a read and then the check fail: offline, and the copy answers', async () => {
  const s = setUp({ '/x': broken, '/api/health': broken });
  const read = watch(s.requests.read('/x', async () => 'copy'));
  await settle();
  assert.equal(read.value, 'copy');
  assert.equal(s.reach.offline, true);
  await assert.rejects(s.requests.change('POST', '/x', {}), OfflineError);
  assert.equal(s.told.refused, 1);
  assert.ok(!s.log.includes('POST /x'));
  // The server comes back: once, and not for each answer after that.
  s.answers['/x'] = () => Response.json('server');
  s.answers['/api/health'] = health;
  await pass(3000);
  assert.deepEqual([s.reach.offline, s.told.back], [false, 1]);
  assert.equal(await s.requests.read('/x'), 'server');
  assert.equal(s.told.back, 1);
});

test('one request fails, but the server is there', async () => {
  const s = setUp({ '/x': broken, '/api/health': health });
  await assert.rejects(s.requests.read('/x', async () => 'copy'), (e) => e.status === 0);
  assert.deepEqual([s.reach.away, s.told.back], [false, 0]);
});

for (const delay of [2000, 5000, 9000])
  test(`every answer takes ${delay} ms`, async () => {
    const s = setUp({ '/x': slowly(delay, () => Response.json('server')), '/w': slowly(delay, () => Response.json('done')), '/api/health': slowly(delay, health) });
    for (let i = 0; i < 4; i++) {
      const [read, write] = [watch(s.requests.read('/x', async () => 'copy')), watch(s.requests.change('PATCH', '/w', {}))];
      await pass(delay + 1000);
      assert.deepEqual([read.value, write.value], ['server', 'done']);
    }
    await pass(20_000);
    assert.deepEqual([s.reach.away, s.told.back, s.told.refused], [false, 0, 0]);
  });

test('a large answer that comes slowly keeps the app online, also when the check gets no turn', async () => {
  let push;
  const body = new ReadableStream({ start: (c) => (push = c) });
  const s = setUp({ '/big': () => new Response(body), '/api/health': hang });
  const read = watch(s.requests.read('/big', async () => 'copy'));
  const text = JSON.stringify('x'.repeat(40));
  for (const char of text) {
    push.enqueue(new TextEncoder().encode(char));
    await pass(1000);
    assert.equal(s.reach.away, false);
  }
  push.close();
  await settle();
  assert.equal(read.value, 'x'.repeat(40));
});

test('a server that hangs: offline after the check, and what was sent is not given up', async () => {
  let answer;
  const s = setUp({ '/x': hang, '/w': () => new Promise((go) => (answer = go)), '/api/health': hang });
  const [read, write] = [watch(s.requests.read('/x', async () => 'copy')), watch(s.requests.change('PATCH', '/w', {}))];
  await pass(18_000);
  assert.deepEqual([s.reach.offline, read.done], [false, false]);
  await pass(2000);
  assert.deepEqual([s.reach.offline, read.value, write.done], [true, 'copy', false]);
  answer(Response.json('done'));
  await settle();
  // An answer is an answer: the app is online again.
  assert.deepEqual([write.value, s.reach.offline, s.told.back], ['done', false, 1]);
});

test('an upload that takes long is no reason to go offline', async () => {
  const s = setUp({ '/up': slowly(60_000, () => Response.json('done')), '/x': slowly(59_000, () => Response.json('server')), '/api/health': hang });
  const [up, read] = [watch(s.requests.change('POST', '/up', new FormData())), watch(s.requests.read('/x', async () => 'copy'))];
  await pass(50_000);
  assert.equal(s.reach.away, false);
  await pass(12_000);
  assert.deepEqual([up.value, read.value], ['done', 'server']);
});

test('without a usable copy the app never goes offline', async () => {
  const s = setUp({ '/x': slowly(60_000, () => Response.json('server')), '/bad': broken, '/api/health': broken }, { ready: false });
  const read = watch(s.requests.read('/x', async () => 'copy'));
  await assert.rejects(s.requests.read('/bad', async () => 'copy'), (e) => e.status === 0);
  await pass(59_000);
  assert.deepEqual([s.reach.away, read.done], [false, false]);
  await pass(2000);
  assert.equal(read.value, 'server');
});

test('the copy shows a slow start, and changes still go out', async () => {
  const s = setUp({ '/x': slowly(8000, () => Response.json('server')), '/w': () => after(100, () => Response.json('done')), '/api/health': slowly(8000, health) });
  const read = watch(s.requests.read('/x', async () => 'copy'));
  await pass(3000);
  s.reach.showCopy();
  await settle();
  assert.deepEqual([read.value, s.reach.away, s.reach.offline], ['copy', true, false]);
  assert.equal(s.reach.mayChange(), true);
  await pass(5500);
  assert.deepEqual([s.reach.away, s.told.back], [false, 1]);
  // The server has answered, so a timer of the start that ends only now does nothing.
  s.reach.showCopy();
  assert.equal(s.reach.away, false);
});

test('errors of a proxy and of Margin', async () => {
  const page = (status) => () => new Response('<html>Bad gateway</html>', { status });
  const s = setUp({ '/x': page(502), '/api/health': page(502) });
  assert.equal(await s.requests.read('/x', async () => 'copy'), 'copy');
  assert.deepEqual([s.reach.offline, s.reach.stranger], [true, false]);
  // An error that Margin gives itself is an answer.
  const t = setUp({ '/x': () => Response.json({ error: 'The database is busy.' }, { status: 500 }), '/api/health': broken });
  await assert.rejects(t.requests.read('/x', async () => 'copy'), (e) => e.status === 500 && e.message === 'The database is busy.');
  assert.equal(t.reach.away, false);
  // The login of a proxy does not end the session, and the user hears that it is not only the connection.
  const u = setUp({ '/x': page(401), '/api/health': page(403) });
  assert.equal(await u.requests.read('/x', async () => 'copy'), 'copy');
  assert.deepEqual([u.reach.offline, u.reach.stranger, u.told.ended], [true, true, 0]);
  const v = setUp({ '/x': () => Response.json({ error: 'Sign in again.' }, { status: 401 }) });
  await assert.rejects(v.requests.read('/x'), isSessionError);
  assert.equal(v.told.ended, 1);
});

for (const [name, end] of [['fails', (go, no) => no(new TypeError('Failed to fetch'))], ['gets a 401', (go) => go(Response.json({ error: 'x' }, { status: 401 }))], ['gets an answer', (go) => go(Response.json('note of a'))]])
  test(`a request of an old session ${name} late`, async () => {
    const finish = [];
    const s = setUp({ '/w': () => new Promise((go, no) => finish.push(() => end(go, no))), '/api/health': broken });
    const write = watch(s.requests.change('PATCH', '/w', { note: 'of a' }));
    const read = watch(s.requests.read('/w', async () => 'the copy of b'));
    await settle();
    s.requests.token = 'b';
    assert.equal(finish.length, 2);
    for (const f of finish) f();
    await settle();
    for (const w of [read, write]) assert.ok(w.done && isSessionError(w.error) && w.error instanceof ApiError);
    // Nothing of it reaches the next user: no end of the session, no check, no sync.
    assert.deepEqual([s.told.ended, s.told.changed, s.reach.away, s.log.includes('GET /api/health')], [0, [], false, false]);
  });

test('what happens when the user leaves the field of a note', () => {
  // Only a look at an old draft must not send it over a newer note.
  assert.equal(leaveField('mine', 'mine', 'newer', 'old'), 'nothing');
  assert.equal(leaveField('mine', 'old', 'old', 'old'), 'send');
  assert.equal(leaveField('mine 2', 'mine', 'newer', 'old'), 'keep');
  assert.equal(leaveField('newer', 'mine', 'newer', 'old'), 'forget');
  assert.equal(leaveField('mine 2', 'mine', 'mine', 'old'), 'send', 'the first text arrived in the meantime');
  assert.equal(leaveField('', 'old', 'old', 'old'), 'send');
  assert.equal(isConflict({ text: 'mine', base: 'old' }, 'old'), false);
  assert.equal(isConflict({ text: 'mine', base: 'old' }, 'newer'), true);
  assert.equal(isConflict({ text: 'mine', base: 'old' }, 'mine'), false, 'it arrived');
});

test('what is lost, in words', () => {
  assert.equal(unsaved({}), '');
  assert.equal(unsaved({ notes: 1 }), '1 note');
  assert.equal(unsaved({ notes: 2, places: 1 }), '2 notes and how far you read in 1 document');
  assert.equal(unsaved({ changes: 3, notes: 1 }), '3 changes and 1 note');
  assert.equal(unsaved({ changes: 3, notes: 1, places: 2 }), '3 changes, 1 note and how far you read in 2 documents');
  // The list of what the server refused is only here too.
  assert.equal(unsaved({ problems: 1 }), 'the list of 1 change that could not be saved');
  assert.equal(unsaved({ changes: 3, notes: 1, places: 2, problems: 2 }), '3 changes, 1 note, how far you read in 2 documents and the list of 2 changes that could not be saved');
});

test('a note without its document is lost after the second sync, not the first', () => {
  const seen = new Set();
  assert.deepEqual(orphans(['document:a', 'highlight:h'], seen), []);
  // The highlight was new and is there now. Another one is missing for the first time.
  assert.deepEqual(orphans(['document:a', 'document:b'], seen), ['document:a']);
  assert.deepEqual(orphans([], seen), []);
  assert.deepEqual(orphans(['document:b'], seen), []);
});

test('while changes wait, the copy answers for the library although the server is there', async () => {
  const s = setUp({ '/x': () => Response.json('server'), '/api/health': health });
  const local = async () => 'copy';
  assert.equal(await s.requests.readLibrary('/x', local), 'server');
  s.copy.leads = true;
  assert.equal(await s.requests.readLibrary('/x', local), 'copy');
  // What is not about the library comes from the server.
  assert.equal(await s.requests.read('/x', local), 'server');
  // A text that is not on the device.
  assert.equal(await s.requests.readLibrary('/x', async () => { throw new Error('not here'); }), 'server');
  await assert.rejects(s.requests.readLibrary('/x', async () => { throw new QueryError('bad query'); }), (e) => e.status === 400 && e.message === 'bad query');
  assert.deepEqual(s.log, ['GET /x', 'GET /x', 'GET /x']);
});

test('offline, only a change that can wait goes on', async () => {
  const s = setUp({ '/x': broken, '/api/health': broken });
  assert.equal(s.reach.mayChange(true), true);
  await watch(s.requests.read('/x', async () => 'copy'));
  await settle();
  assert.deepEqual([s.reach.offline, s.reach.mayChange(true), s.told.refused], [true, true, 0]);
  assert.deepEqual([s.reach.mayChange(), s.told.refused], [false, 1]);
  // Changes can wait behind others while the copy is made again.
  s.copy.ready = false;
  assert.equal(s.reach.mayChange(true), true);
  // Without a copy that can keep it, it is refused too.
  s.copy.able = false;
  assert.deepEqual([s.reach.mayChange(true), s.told.refused], [false, 2]);
});
