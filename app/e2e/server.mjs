/**
 * What a test needs behind the browser: a database of its own, and the real `margin-server` on a free port with the built app.
 * `remove` takes all of it away again.
 */
import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { once } from 'node:events';
import { mkdtempSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import pg from 'pg';

/** A database server where the tests may make and drop databases with the name `margin_e2e_…`. They touch no other one. */
const POSTGRES = process.env.MARGIN_E2E_POSTGRES_URL ?? 'postgres://margin:margin@127.0.0.1:54329/postgres';
const root = fileURLToPath(new URL('../../', import.meta.url));
const BINARY = join(process.env.CARGO_TARGET_DIR ?? join(root, 'target'), 'debug', 'margin-server');

export const SETUP_TOKEN = 'e2e-setup-token';
/** The first account. The server is gone after the test. */
export const OWNER = { name: 'Eve Example', email: 'eve@example.com', password: 'a password for the tests' };

export const sleep = (ms) => new Promise((go) => setTimeout(go, ms));

/** Asks again until the answer is true, and gives it. `what` is for the error. */
export async function until(what, ask, ms = 30_000) {
  const ends = Date.now() + ms;
  for (;;) {
    const answer = await ask();
    if (answer) return answer;
    if (Date.now() > ends) throw new Error(`waited ${ms / 1000} seconds for this: ${what}`);
    await sleep(50);
  }
}

async function onDatabase(url, run) {
  const client = new pg.Client({ connectionString: url });
  await client.connect().catch((e) => {
    throw new Error(`The tests need PostgreSQL at ${new URL(url).host} (docker compose -f docker-compose.dev.yml up -d --wait): ${e.message}`);
  });
  try {
    return await run(client);
  } finally {
    await client.end();
  }
}

async function freePort() {
  const probe = createServer().listen(0, '127.0.0.1');
  await once(probe, 'listening');
  const { port } = probe.address();
  probe.close();
  await once(probe, 'close');
  return port;
}

// If the tests end in a way that runs no clean-up, the servers must not stay.
const running = new Set();
process.on('exit', () => running.forEach((child) => child.kill('SIGKILL')));

export class Margin {
  log = '';
  #child = null;

  /** A server without an account. */
  static async start() {
    const m = new Margin();
    m.database = `margin_e2e_${randomBytes(6).toString('hex')}`;
    m.data = mkdtempSync(join(tmpdir(), 'margin-e2e-'));
    try {
      await onDatabase(POSTGRES, (db) => db.query(`CREATE DATABASE ${m.database}`));
      m.port = await freePort();
      m.url = `http://localhost:${m.port}`;
      await m.up();
      return m;
    } catch (e) {
      await m.remove();
      throw e;
    }
  }

  get databaseUrl() {
    const url = new URL(POSTGRES);
    url.pathname = `/${this.database}`;
    return url.href;
  }

  /** Starts the server, also again after `down`: with the same library at the same address. */
  async up() {
    // Nothing of the shell may lead to another library.
    const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(MARGIN_|POSTGRES_|DATABASE_URL)/.test(name)));
    const child = spawn(BINARY, [], {
      cwd: this.data,
      env: {
        ...env,
        DATABASE_URL: this.databaseUrl,
        MARGIN_BIND: `127.0.0.1:${this.port}`,
        MARGIN_DATA_DIR: this.data,
        MARGIN_WEB_DIR: join(root, 'app/dist'),
        MARGIN_SETUP_TOKEN: SETUP_TOKEN,
        MARGIN_ALLOW_PRIVATE_FETCH: 'true',
      },
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    this.#child = child;
    running.add(child);
    let problem = '';
    child.on('error', (e) => (problem = e.message));
    child.on('exit', () => running.delete(child));
    for (const stream of [child.stdout, child.stderr]) stream.on('data', (text) => (this.log += text));
    await until('the server answers', async () => {
      if (problem || child.exitCode !== null) throw new Error(`the server did not start: ${problem}\n${this.log}`);
      return fetch(`${this.url}/api/v1/health`).then((r) => r.ok, () => false);
    });
  }

  /** Stops the server. The library stays. */
  async down() {
    const child = this.#child;
    this.#child = null;
    if (!child || child.exitCode !== null || child.signalCode !== null || child.pid === undefined) return;
    const ended = once(child, 'exit');
    child.kill('SIGTERM');
    const late = setTimeout(() => child.kill('SIGKILL'), 10_000);
    await ended;
    clearTimeout(late);
  }

  async remove() {
    await this.down();
    rmSync(this.data, { recursive: true, force: true });
    await onDatabase(POSTGRES, (db) => db.query(`DROP DATABASE IF EXISTS ${this.database} WITH (FORCE)`));
  }

  sql = (text, values) => onDatabase(this.databaseUrl, async (db) => (await db.query(text, values)).rows);

  /** A request with the session of the owner. An error has the status, as those of the app do. */
  async api(method, path, body) {
    const res = await fetch(`${this.url}/api/v1${path}`, {
      method,
      headers: { ...(this.token && { Authorization: `Bearer ${this.token}` }), ...(body !== undefined && { 'Content-Type': 'application/json' }) },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${text}`), { status: res.status });
    return text ? JSON.parse(text) : null;
  }

  /** Makes the first account, and a session for `api`. */
  async setup() {
    this.token = (await this.api('POST', '/setup', { setup_token: SETUP_TOKEN, ...OWNER, device: 'Tests' })).token;
  }

  /** Saves a page through the API, and waits until the server has read it. */
  async save(url, more = {}) {
    const { id } = await this.api('POST', '/documents', { url, ...more });
    return this.ready(id);
  }

  ready = (id) =>
    until(`document ${id} is ready`, async () => {
      const doc = await this.api('GET', `/documents/${id}`);
      if (doc.status === 'failed') throw new Error(`document ${id}: ${doc.error}`);
      return doc.status === 'ready' && doc;
    });
}
