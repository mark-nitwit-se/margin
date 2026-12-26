import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';
import { ApiError, move, savePage, signIn } from '../../extension/api.js';

/** The requests of the extension. Each test has servers of its own, because the module remembers the old ones. */
const log = [];
let starts = {};
const error = (status, text) => Response.json({ error: text }, { status });

beforeEach(() => {
  log.length = 0;
  globalThis.fetch = async (url, init) => {
    const { origin, pathname } = new URL(url);
    log.push(`${init.method ?? 'GET'} ${pathname}`);
    const start = pathname.startsWith('/api/v1/') ? '/api/v1' : '/api';
    if (!starts[origin].includes(start)) return error(404, 'This server does not know this request.');
    const route = pathname.slice(start.length);
    if (route === '/health') return Response.json({ name: 'margin-server' });
    if (route === '/status') return Response.json({ name: 'margin-server', setup_required: false });
    if (route === '/auth/sign-in') return Response.json({ token: 't' });
    if (route === '/documents/html') return Response.json({ sent: init.body, by: init.headers.Authorization });
    return error(404, 'not found');
  };
});

const page = { url: 'https://example.com', title: 'x', html: '<p>x</p>' };

test('a server of now gets one request', async () => {
  starts = { 'http://new': ['/api', '/api/v1'] };
  assert.equal(await signIn('http://new', 'a@example.com', 'secret'), 't');
  assert.deepEqual(log.splice(0), ['GET /api/v1/status', 'POST /api/v1/auth/sign-in']);
  // Something that is not there is only that.
  await assert.rejects(move({ server: 'http://new', token: 't' }, 'gone', 'later'), (e) => e instanceof ApiError && e.status === 404 && e.message === 'not found');
  assert.deepEqual(log, ['PATCH /api/v1/documents/gone', 'GET /api/v1/health']);
});

test('a server from before there were versions gets the request once more, and is remembered', async () => {
  starts = { 'http://old': ['/api'] };
  const at = { server: 'http://old', token: 't' };
  assert.deepEqual(await savePage(at, page), { sent: JSON.stringify(page), by: 'Bearer t' });
  assert.deepEqual(log.splice(0), ['POST /api/v1/documents/html', 'GET /api/v1/health', 'GET /api/health', 'POST /api/documents/html']);
  await savePage(at, page);
  assert.deepEqual(log, ['POST /api/documents/html']);
});

test('something that is not Margin gets no password', async () => {
  starts = { 'http://other': [] };
  await assert.rejects(signIn('http://other', 'a@example.com', 'secret'), ApiError);
  assert.deepEqual(log, ['GET /api/v1/status', 'GET /api/v1/health', 'GET /api/health']);
});
