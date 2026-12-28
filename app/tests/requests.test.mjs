import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';
import { carried, isConflict, leaveField, orphans, unsaved } from '../src/lib/drafts.ts';
import { QueryError } from '../src/lib/filter.ts';
import { outcome } from '../src/lib/queue.ts';
import { Reach } from '../src/lib/reach.ts';
import { API, ApiError, isOldServer, isSessionError, OfflineError, OLD_API, Requests } from '../src/lib/requests.ts';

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
    const path = url.replace('http://server/api/v1', '');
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
  const s = setUp({ '/x': broken, '/health': broken });
  const read = watch(s.requests.read('/x', async () => 'copy'));
  await settle();
  assert.equal(read.value, 'copy');
  assert.equal(s.reach.offline, true);
  await assert.rejects(s.requests.change('POST', '/x', {}), OfflineError);
  assert.equal(s.told.refused, 1);
  assert.ok(!s.log.includes('POST /x'));
  // The server comes back: once, and not for each answer after that.
  s.answers['/x'] = () => Response.json('server');
  s.answers['/health'] = health;
  await pass(3000);
  assert.deepEqual([s.reach.offline, s.told.back], [false, 1]);
  assert.equal(await s.requests.read('/x'), 'server');
  assert.equal(s.told.back, 1);
});

test('one request fails, but the server is there', async () => {
  const s = setUp({ '/x': broken, '/health': health });
  await assert.rejects(s.requests.read('/x', async () => 'copy'), (e) => e.status === 0);
  assert.deepEqual([s.reach.away, s.told.back], [false, 0]);
});

for (const delay of [2000, 5000, 9000])
  test(`every answer takes ${delay} ms`, async () => {
    const s = setUp({ '/x': slowly(delay, () => Response.json('server')), '/w': slowly(delay, () => Response.json('done')), '/health': slowly(delay, health) });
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
  const s = setUp({ '/big': () => new Response(body), '/health': hang });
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
  const s = setUp({ '/x': hang, '/w': () => new Promise((go) => (answer = go)), '/health': hang });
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
  const s = setUp({ '/up': slowly(60_000, () => Response.json('done')), '/x': slowly(59_000, () => Response.json('server')), '/health': hang });
  const [up, read] = [watch(s.requests.change('POST', '/up', new FormData())), watch(s.requests.read('/x', async () => 'copy'))];
  await pass(50_000);
  assert.equal(s.reach.away, false);
  await pass(12_000);
  assert.deepEqual([up.value, read.value], ['done', 'server']);
});

test('without a usable copy the app never goes offline', async () => {
  const s = setUp({ '/x': slowly(60_000, () => Response.json('server')), '/bad': broken, '/health': broken }, { ready: false });
  const read = watch(s.requests.read('/x', async () => 'copy'));
  await assert.rejects(s.requests.read('/bad', async () => 'copy'), (e) => e.status === 0);
  await pass(59_000);
  assert.deepEqual([s.reach.away, read.done], [false, false]);
  await pass(2000);
  assert.equal(read.value, 'server');
});

test('the copy shows a slow start, and changes still go out', async () => {
  const s = setUp({ '/x': slowly(8000, () => Response.json('server')), '/w': () => after(100, () => Response.json('done')), '/health': slowly(8000, health) });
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
  const s = setUp({ '/x': page(502), '/health': page(502) });
  assert.equal(await s.requests.read('/x', async () => 'copy'), 'copy');
  assert.deepEqual([s.reach.offline, s.reach.stranger], [true, false]);
  // An error that Margin gives itself is an answer.
  const t = setUp({ '/x': () => Response.json({ error: 'The database is busy.' }, { status: 500 }), '/health': broken });
  await assert.rejects(t.requests.read('/x', async () => 'copy'), (e) => e.status === 500 && e.message === 'The database is busy.');
  assert.equal(t.reach.away, false);
  // The login of a proxy does not end the session, and the user hears that it is not only the connection.
  const u = setUp({ '/x': page(401), '/health': page(403) });
  assert.equal(await u.requests.read('/x', async () => 'copy'), 'copy');
  assert.deepEqual([u.reach.offline, u.reach.stranger, u.told.ended], [true, true, 0]);
  const v = setUp({ '/x': () => Response.json({ error: 'Sign in again.' }, { status: 401 }) });
  await assert.rejects(v.requests.read('/x'), isSessionError);
  assert.equal(v.told.ended, 1);
});

for (const [name, end] of [['fails', (go, no) => no(new TypeError('Failed to fetch'))], ['gets a 401', (go) => go(Response.json({ error: 'x' }, { status: 401 }))], ['gets an answer', (go) => go(Response.json('note of a'))]])
  test(`a request of an old session ${name} late`, async () => {
    const finish = [];
    const s = setUp({ '/w': () => new Promise((go, no) => finish.push(() => end(go, no))), '/health': broken });
    const write = watch(s.requests.change('PATCH', '/w', { note: 'of a' }));
    const read = watch(s.requests.read('/w', async () => 'the copy of b'));
    await settle();
    s.requests.token = 'b';
    assert.equal(finish.length, 2);
    for (const f of finish) f();
    await settle();
    for (const w of [read, write]) assert.ok(w.done && isSessionError(w.error) && w.error instanceof ApiError);
    // Nothing of it reaches the next user: no end of the session, no check, no sync.
    assert.deepEqual([s.told.ended, s.told.changed, s.reach.away, s.log.includes('GET /health')], [0, [], false, false]);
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
  const s = setUp({ '/x': () => Response.json('server'), '/health': health });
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
  const s = setUp({ '/x': broken, '/health': broken });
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

test('a file in the background', async () => {
  const pdf = (type = 'application/pdf') => new Response(new Blob(['%PDF 1']), { headers: { 'Content-Type': type } });
  const get = (s, stop = new AbortController()) => watch(s.requests.blob('/f', 'application/pdf', stop.signal));
  const s = setUp({ '/f': () => pdf(), '/health': health });
  const file = get(s);
  await settle();
  assert.deepEqual([file.value.type, await file.value.text()], ['application/pdf', '%PDF 1']);

  // The login page of a proxy is no file, and an answer of Margin has its status.
  s.answers['/f'] = () => pdf('text/html');
  const page = get(s);
  await settle();
  assert.deepEqual([page.error.status, isSessionError(page.error)], [0, false]);
  s.answers['/f'] = () => Response.json({ error: 'not found' }, { status: 404 });
  const gone = get(s);
  await settle();
  assert.equal(gone.error.status, 404);

  // It ends when nobody wants it any more, and when nothing comes for a minute.
  s.answers['/f'] = hang;
  const stop = new AbortController();
  const stopped = get(s, stop);
  await settle();
  assert.equal(stopped.done, false);
  stop.abort();
  await settle();
  assert.equal(stopped.error.status, 0);
  const silent = get(s);
  await pass(59_000);
  assert.equal(silent.done, false);
  await pass(2000);
  assert.equal(silent.error.status, 0);

  // A slow file that still comes in does not end.
  s.answers['/f'] = () => {
    let n = 0;
    const body = new ReadableStream({ pull: async (to) => (await after(40_000, () => 0), n++ < 3 ? to.enqueue(new Uint8Array([n])) : to.close()) }, { highWaterMark: 0 });
    return new Response(body, { headers: { 'Content-Type': 'application/pdf' } });
  };
  const slow = get(s);
  await pass(170_000);
  assert.equal(slow.value?.size, 3);

  // After a sign-out it belongs to nobody.
  s.answers['/f'] = slowly(1000, pdf);
  const old = get(s);
  await settle();
  s.requests.token = 'b';
  await pass(1000);
  assert.ok(isSessionError(old.error));
  assert.equal(s.reach.offline, false);
});

test('a file in the background when the connection goes', async () => {
  const s = setUp({ '/f': hang, '/x': broken, '/health': broken });
  const file = watch(s.requests.blob('/f', 'image/', new AbortController().signal));
  await settle();
  await s.requests.read('/x', async () => 'copy');
  await settle();
  assert.equal(file.error.status, 0);
  const { length } = s.log;
  await assert.rejects(s.requests.blob('/f', 'image/', new AbortController().signal), (e) => e.status === 0);
  assert.ok(!s.log.slice(length).includes('GET /f'));
});

test('a client that does not listen to its signal holds up no file', async () => {
  const never = () => new Promise(() => {});
  // Once the answer never comes, and once its body does not end.
  for (const answer of [never, () => new Response(new ReadableStream({ pull: never }), { headers: { 'Content-Type': 'image/png' } })]) {
    const s = setUp({ '/f': answer, '/health': health });
    const stop = new AbortController();
    const stopped = watch(s.requests.blob('/f', 'image/', stop.signal));
    await settle();
    assert.equal(stopped.done, false);
    stop.abort();
    await settle();
    assert.equal(stopped.error.status, 0);
    const silent = watch(s.requests.blob('/f', 'image/', new AbortController().signal));
    await pass(61_000);
    assert.equal(silent.error.status, 0);
    assert.equal(s.reach.offline, false);
  }
});

test('the background waits for the requests of the user, but not for ever', async () => {
  const s = setUp({ '/x': slowly(1000, () => Response.json(1)), '/sync/content': hang, '/hangs': hang, '/health': health });
  watch(s.requests.plain('POST', '/sync/content', {}));
  const sync = watch(s.requests.whenQuiet());
  await settle();
  assert.equal(sync.done, true, 'the sync does not wait for itself');
  watch(s.requests.plain('GET', '/x'));
  const quiet = watch(s.requests.whenQuiet());
  for (let i = 0; i < 9; i++) await pass(100);
  assert.equal(quiet.done, false);
  for (let i = 0; i < 3; i++) await pass(100);
  assert.equal(quiet.done, true);
  watch(s.requests.plain('GET', '/hangs'));
  const late = watch(s.requests.whenQuiet());
  for (let i = 0; i < 49; i++) await pass(100);
  assert.equal(late.done, false);
  for (let i = 0; i < 2; i++) await pass(100);
  assert.equal(late.done, true);
});

test('a file that nobody needs any more says nothing about the connection', async () => {
  const s = setUp({ '/f': hang, '/health': health });
  const stop = new AbortController();
  const file = watch(s.requests.file('/f', 'missing', () => new Error('offline'), stop.signal));
  await settle();
  stop.abort();
  await settle();
  assert.deepEqual([file.error.status, s.log], [0, ['GET /f']]);
});

/** A stream that the test writes. */
function streamOf() {
  const s = {};
  const body = new ReadableStream({ start: (c) => Object.assign(s, { say: (text) => c.enqueue(new TextEncoder().encode(text)), end: () => c.close(), fail: () => c.error(new TypeError('network error')) }) });
  s.answer = () => new Response(body, { headers: { 'Content-Type': 'text/event-stream' } });
  return s;
}

test('a stream says nothing about the connection, and nobody waits for it', async () => {
  const stream = streamOf();
  const s = setUp({ '/events': stream.answer, '/health': health, '/up': () => after(120_000, () => Response.json(1)) });
  const heard = [];
  const open = watch(s.requests.events('/events', (text) => heard.push(text), new AbortController().signal));
  await settle();
  stream.say('one');
  await settle();
  stream.say('two');
  await settle();
  assert.deepEqual([heard, open.done], [['one', 'two'], false]);
  const quiet = watch(s.requests.whenQuiet());
  await settle();
  assert.equal(quiet.done, true);
  // One check that nobody answers in time, while an upload runs: there is no second one because of the stream.
  s.answers['/health'] = hang;
  watch(s.requests.change('POST', '/up', new FormData()));
  watch(s.reach.check());
  await pass(60_000);
  assert.equal(s.log.filter((l) => l === 'GET /health').length, 1);
  assert.equal(open.done, false);
  s.answers['/health'] = health;
  // It breaks: no check, no error.
  const n = s.log.length;
  stream.fail();
  await settle();
  assert.deepEqual([open.done, open.error, s.log.length, s.reach.away], [true, undefined, n, false]);
});

test('a stream ends when the app goes offline, and one that does not open asks if the server is there', async () => {
  const s = setUp({ '/events': streamOf().answer, '/x': broken, '/health': broken });
  const open = watch(s.requests.events('/events', () => {}, new AbortController().signal));
  await settle();
  watch(s.requests.read('/x', async () => 'copy'));
  await settle();
  assert.deepEqual([s.reach.offline, open.error?.status], [true, 0]);
  const gone = setUp({ '/events': broken, '/health': broken });
  const failed = watch(gone.requests.events('/events', () => {}, new AbortController().signal));
  await settle();
  assert.deepEqual([failed.error.status, gone.reach.offline, gone.told.refused], [0, true, 0]);
  // The errors of Margin.
  for (const status of [404, 429, 503]) {
    const t = setUp({ '/events': () => Response.json({ error: 'no' }, { status }), '/health': health });
    const w = watch(t.requests.events('/events', () => {}, new AbortController().signal));
    await settle();
    // A 404 can come from an old server, so one more request asks for its version.
    assert.deepEqual([w.error.status, t.log.length, t.reach.away], [status, status === 404 ? 2 : 1, false]);
  }
});

test('the changes of this client land first, but not for ever', async () => {
  const s = setUp({ '/w': slowly(500, () => Response.json(1)), '/hangs': hang, '/up': hang, '/health': health });
  watch(s.requests.change('PATCH', '/w', {}));
  watch(s.requests.change('POST', '/up', new FormData()));
  const landed = watch(s.requests.whenChangesLand());
  for (let i = 0; i < 4; i++) await pass(100);
  assert.equal(landed.done, false);
  for (let i = 0; i < 3; i++) await pass(100);
  assert.equal(landed.done, true);
  watch(s.requests.change('PATCH', '/hangs', {}));
  const late = watch(s.requests.whenChangesLand());
  for (let i = 0; i < 31; i++) await pass(100);
  assert.equal(late.done, true);
});

test('which server is an old one', () => {
  assert.deepEqual([API, OLD_API], ['/api/v1', '/api']);
  const [well, unknown, ill, page] = [{ status: 200, margin: true }, { status: 404, margin: false }, { status: 503, margin: false }, { status: 200, margin: false }];
  assert.equal(isOldServer(unknown, well), true);
  // The two addresses can disagree for a moment, and something else than Margin can be there.
  for (const [now, before] of [[well, well], [well, unknown], [ill, well], [page, well], [unknown, unknown], [unknown, ill], [unknown, page]]) assert.equal(isOldServer(now, before), false);
});

/** Servers by address. `api` has the starts that a server knows; every other path is a 404 of Margin. */
function servers(api) {
  const log = [];
  const fetcher = async (url, init) => {
    const [, server, path] = /^http:\/\/(\w+)(.*)$/.exec(url);
    log.push(`${init?.method ?? 'GET'} ${server}${path}`);
    // The longest one, because /api/v1 starts with /api.
    const start = api[server].toSorted((a, b) => b.length - a.length).find((p) => path.startsWith(`${p}/`) && !(p === OLD_API && path.startsWith(`${API}/`)));
    const route = start && path.slice(start.length);
    if (route === '/health') return health();
    if (route === '/w') return Response.json({ sent: init.body });
    if (route === '/x') return Response.json('server');
    return Response.json({ error: route ? 'not found' : 'This server does not know this request.' }, { status: 404 });
  };
  const reach = new Reach({ away: false, offline: false, stranger: false });
  const requests = new Requests(Promise.resolve(fetcher), reach, { ready: true, able: true, soon: Promise.resolve(), leads: false });
  reach.start();
  return { requests, reach, log: () => log.splice(0) };
}

test('a server from before there were versions', async () => {
  const s = servers({ old: [OLD_API], new: [OLD_API, API] });
  s.requests.base = 'http://old';
  // The first request finds it out, and goes there once more with all that it has.
  assert.deepEqual(await s.requests.change('POST', '/w', { a: 1 }), { sent: '{"a":1}' });
  assert.deepEqual(s.log(), ['POST old/api/v1/w', 'GET old/api/v1/health', 'GET old/api/health', 'POST old/api/w']);
  // After that, nobody asks again, also not for a real 404 and not when the same address is set again.
  s.requests.base = 'http://old';
  assert.equal(await s.requests.read('/x'), 'server');
  await assert.rejects(s.requests.read('/gone'), (e) => e.status === 404 && e.message === 'not found');
  assert.equal(await s.reach.check(), false);
  assert.deepEqual(s.log(), ['GET old/api/x', 'GET old/api/gone', 'GET old/api/health']);
  // Another server starts from the front.
  s.requests.base = 'http://new';
  assert.equal(await s.requests.read('/x'), 'server');
  assert.deepEqual(s.log(), ['GET new/api/v1/x']);
});

test('the check of an old server finds it too, and something that is not Margin stays a stranger', async () => {
  const s = servers({ old: [OLD_API], other: [] });
  s.requests.base = 'http://old';
  assert.equal(await s.reach.check(), false);
  assert.equal(await s.requests.read('/x'), 'server');
  assert.deepEqual(s.log(), ['GET old/api/v1/health', 'GET old/api/health', 'GET old/api/x']);
  s.requests.base = 'http://other';
  assert.equal(await s.reach.check(), true);
  assert.equal(s.reach.stranger, true);
});

test('a 404 that nobody can explain is no answer', async () => {
  // Else a change that waits would count as one of a document that was deleted.
  const s = setUp({ '/x': () => Response.json({ error: 'unknown' }, { status: 404 }), '/health': broken });
  await assert.rejects(s.requests.change('PATCH', '/x', {}), (e) => e.status === 0);
});

test('something that is not there on a server of now is only that', async () => {
  const s = servers({ new: [OLD_API, API] });
  s.requests.base = 'http://new';
  await assert.rejects(s.requests.read('/gone'), (e) => e.status === 404 && e.message === 'not found');
  assert.deepEqual(s.log(), ['GET new/api/v1/gone', 'GET new/api/v1/health']);
});

test('only a 404 of Margin says that something is gone', async () => {
  const bare = () => new Response('404 page not found', { status: 404 });
  const change = async (answer, health) => {
    const s = setUp({ '/x': answer, '/health': health });
    const w = watch(s.requests.sendWhileThere('PATCH', '/x', {}));
    await settle();
    // What it means for a change that waits.
    return [w.error.status, outcome({ kind: 'move' }, w.error.status), outcome({ kind: 'trash', trashed: true }, w.error.status)];
  };
  // A proxy without its server, also when the server is back at the next request.
  assert.deepEqual(await change(bare, bare), [0, 'unclear', 'unclear']);
  assert.deepEqual(await change(bare, health), [0, 'unclear', 'unclear']);
  // Another program that gives its errors as Margin does.
  assert.deepEqual(await change(() => Response.json({ error: 'no' }, { status: 404 }), bare), [0, 'unclear', 'unclear']);
  assert.deepEqual(await change(() => Response.json({ error: 'not found' }, { status: 404 }), health), [404, 'refused', 'done']);
});

test('a note goes along when its document goes into another one', () => {
  const mine = { text: 'mine', base: 'x', refused: true };
  assert.deepEqual(carried(mine), { text: 'mine', base: '' });
  assert.equal(isConflict(carried(mine), ''), false, 'the other document has no note, so it is sent');
  assert.equal(isConflict(carried(mine), 'theirs'), true, 'nothing is replaced without the user');
  assert.equal(isConflict(carried(mine), 'mine'), false);
  assert.equal(carried(mine, { text: 'also unsent', base: '' }), null, 'a draft that is there stays');
  assert.deepEqual(carried(mine, { text: 'mine', base: 'b' }), { text: 'mine', base: 'b' });
  assert.equal(carried({ text: '', base: 'x' }), null, 'an empty note clears nothing there');
});
