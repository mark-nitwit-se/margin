import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';
import { ApiError, isInsecure, move, savePage, serverAddress, signIn, TOO_LARGE } from '../../extension/api.js';
import { checkPage } from '../../extension/browser.js';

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

test('the address of a server as it is typed, and if a password is safe on the way', () => {
  for (const [typed, address, insecure] of [
    ['margin.example.com', 'https://margin.example.com', false],
    ['  https://margin.example.com/  ', 'https://margin.example.com', false],
    ['https://example.com/margin//', 'https://example.com/margin', false],
    ['HTTPS://Example.COM:443/?a=1#b', 'https://example.com', false],
    ['http://example.com', 'http://example.com', true],
    ['http://192.168.1.5:3030/', 'http://192.168.1.5:3030', true],
    // A host and a port, not a scheme.
    ['localhost:7878', 'https://localhost:7878', false],
    ['http://localhost:7878/', 'http://localhost:7878', false],
    ['http://margin.localhost', 'http://margin.localhost', false],
    ['http://127.0.0.1:7878', 'http://127.0.0.1:7878', false],
    ['127.0.0.1', 'https://127.0.0.1', false],
    ['http://[::1]:7878', 'http://[::1]:7878', false],
    ['[::1]', 'https://[::1]', false],
    // Only names that begin or end like this device.
    ['http://localhost.example.com', 'http://localhost.example.com', true],
    ['http://notlocalhost', 'http://notlocalhost', true],
    ['http://127.0.0.1.example.com', 'http://127.0.0.1.example.com', true],
  ]) {
    assert.equal(serverAddress(typed), address, typed);
    assert.equal(isInsecure(address), insecure, address);
  }
  for (const [typed, message] of [
    ['', /not a valid/],
    ['http://', /not a valid/],
    ['two words', /not a valid/],
    ['ftp://example.com', /must start with/],
    ['file:///etc/passwd', /must start with/],
    ['user:pw@example.com', /user name or a password/],
    ['https://user@example.com', /user name or a password/],
  ]) assert.throws(() => serverAddress(typed), message, typed);
});

test('what the extension can save', () => {
  const good = { url: 'https://example.com/a', title: 'A', type: 'text/html', html: '<p>x</p>' };
  for (const page of [good, { ...good, url: 'http://127.0.0.1:1/' }, { ...good, type: 'application/xhtml+xml' }, { ...good, html: '' }]) assert.equal(checkPage(page), page);
  for (const [change, message] of [
    [{ type: 'application/pdf' }, 'This is a PDF. Download it and upload it in Margin.'],
    [{ type: 'image/png', html: null }, 'This is not a web page, so Margin cannot save it.'],
    [{ url: 'file:///Users/me/notes.html' }, 'Margin can only save pages from the web.'],
    [{ url: 'file:///Users/me/a.pdf', type: 'application/pdf' }, 'Margin can only save pages from the web.'],
    [{ url: 'chrome://settings/' }, 'Margin can only save pages from the web.'],
    [{ html: null }, TOO_LARGE],
  ]) assert.throws(() => checkPage({ ...good, ...change }), { message }, JSON.stringify(change));
});
