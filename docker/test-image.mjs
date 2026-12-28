/**
 * Starts an image with `docker-compose.yml` as a user does, saves a PDF, and brings it back with the backup scripts after it was
 * deleted. It works in a folder of its own with a Compose project of its own, and removes both at the end.
 *
 *   docker build -t margin:ci . && node docker/test-image.mjs margin:ci [port]
 */
import { spawn } from 'node:child_process';
import { once } from 'node:events';
import { randomBytes } from 'node:crypto';
import { cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { smallPdf } from '../app/e2e/site.mjs';

const [image, port = '3939'] = process.argv.slice(2);
if (!image) throw new Error('usage: node docker/test-image.mjs <image> [port]');
const root = fileURLToPath(new URL('../', import.meta.url));
const folder = mkdtempSync(join(tmpdir(), 'margin-image-'));
const secret = () => randomBytes(24).toString('hex');
const setupToken = secret();

// Compose prefers the variables of the shell over those in `.env`. None of them may lead to another installation.
const env = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(MARGIN_|POSTGRES_|COMPOSE_|APP_|DATABASE_URL$|PUID$|PGID$)/.test(name)));
env.COMPOSE_PROJECT_NAME = `margin-image-test-${randomBytes(4).toString('hex')}`;

const project = env.COMPOSE_PROJECT_NAME;
console.log(`The Compose project is ${project}, in ${folder}`);

/** Runs a program in the folder, and gives its exit code. Something else than a number if a signal ended it. */
let child;
async function start(stdio, command, ...args) {
  child = spawn(command, args, { cwd: folder, env, stdio: ['ignore', stdio, stdio] });
  const [code, signal] = await once(child, 'close');
  child = undefined;
  return code ?? signal;
}

// Who stops this still gets the clean-up: the program that runs ends, a request too, and then nothing new begins.
const stopped = new AbortController();
for (const [signal, code] of [['SIGINT', 130], ['SIGTERM', 143]]) {
  process.on(signal, () => {
    if (stopped.signal.aborted) return console.error('It cleans up already.');
    process.exitCode = code;
    stopped.abort(new Error(`stopped by ${signal}`));
    child?.kill('SIGTERM');
  });
}

async function run(command, ...args) {
  stopped.signal.throwIfAborted();
  console.log(`$ ${command.replace(root, '')} ${args.join(' ')}`);
  const code = await start('inherit', command, ...args);
  stopped.signal.throwIfAborted();
  if (code !== 0) throw new Error(`${command} ended with ${code}`);
}

let session;
async function api(method, path, body) {
  const form = body instanceof FormData;
  const res = await fetch(`http://127.0.0.1:${port}/api/v1${path}`, {
    method,
    signal: stopped.signal,
    // A connection that stays open would be one to the server before the restore.
    headers: { Connection: 'close', ...(session && { Authorization: `Bearer ${session}` }), ...(body && !form && { 'Content-Type': 'application/json' }) },
    body: form ? body : body && JSON.stringify(body),
  });
  if (!res.ok) throw Object.assign(new Error(`${method} ${path}: ${res.status} ${await res.text()}`), { status: res.status });
  return res;
}
const json = async (...request) => (await api(...request)).json();

function same(what, is, wanted) {
  if (JSON.stringify(is) !== JSON.stringify(wanted)) throw new Error(`${what}: ${JSON.stringify(is)}, not ${JSON.stringify(wanted)}`);
  console.log(`ok: ${what}`);
}

/** The PDF with its text and a highlight, as the server gives them. */
async function check(what, id, pdf) {
  const doc = await json('GET', `/documents/${id}`);
  const file = Buffer.from(await (await api('GET', `/documents/${id}/file`)).arrayBuffer());
  const highlights = await json('GET', `/documents/${id}/highlights`);
  same(what, [doc.title, doc.content_html.includes('twice a day'), file.equals(pdf), highlights.map((h) => h.text)], ['Tides', true, true, ['The water']]);
}

try {
  cpSync(join(root, 'docker-compose.yml'), join(folder, 'docker-compose.yml'));
  writeFileSync(
    join(folder, '.env'),
    `APP_IMAGE=${image}\nAPP_PORT=127.0.0.1:${port}\nMARGIN_SETUP_TOKEN=${setupToken}\nPOSTGRES_USER=margin\nPOSTGRES_PASSWORD=${secret()}\nPOSTGRES_DB=margin\n`,
    { mode: 0o600 },
  );
  await run('docker', 'compose', 'up', '-d', '--wait', '--no-build', '--pull', 'missing');
  same('the web app', (await (await fetch(`http://127.0.0.1:${port}/`, { signal: stopped.signal })).text()).includes('<div id="app">'), true);

  session = (await json('POST', '/setup', { setup_token: setupToken, email: 'eve@example.com', name: 'Eve', password: secret(), device: 'Tests' })).token;
  const pdf = smallPdf('Tides', ['The water comes in twice a day.']);
  const form = new FormData();
  form.append('file', new Blob([pdf], { type: 'application/pdf' }), 'tides.pdf');
  const { id } = await json('POST', '/documents/upload', form);
  for (let i = 0; (await json('GET', `/documents/${id}`)).pdf_text !== 'done'; i++) {
    if (i === 60) throw new Error('the server did not read the text of the PDF');
    await new Promise((go) => setTimeout(go, 500));
  }
  await api('POST', `/documents/${id}/highlights`, { text: 'The water', start_offset: 0, end_offset: 9, page: 1 });
  await check('the PDF', id, pdf);

  const backups = join(folder, 'backups');
  mkdirSync(backups);
  await run(join(root, 'scripts/backup.sh'), '--project-dir', folder, backups);
  // The document, and the file of it too: the sweep of the server would delete it only later.
  await api('DELETE', `/documents/${id}?permanent=true`);
  await run('docker', 'compose', 'exec', '-T', 'app', 'sh', '-c', 'rm -r /data/blobs && test ! -e /data/blobs');
  same('the document is gone', await api('GET', `/documents/${id}`).catch((e) => e.status), 404);
  await run(join(root, 'scripts/restore.sh'), '--yes', '--project-dir', folder, join(backups, readdirSync(backups)[0]));
  await check('the PDF after the restore', id, pdf);
} catch (e) {
  if (!stopped.signal.aborted) {
    await start('inherit', 'docker', 'compose', 'logs', '--tail', '100');
    process.exitCode = 1;
  }
  console.error(e);
} finally {
  await cleanUp();
}

/** What does not work here is told, but it says nothing about the image, so the result stays as it is. */
async function cleanUp() {
  const step = async (...args) => {
    const code = await start('inherit', 'docker', 'compose', '--progress', 'quiet', ...args);
    if (code !== 0) console.error(`The clean-up is not complete: "docker compose ${args[0]}" ended with ${code}.`);
    return code === 0;
  };
  // First nothing may write there any more.
  await step('stop', '--timeout', '10');
  // On Linux the files belong to the users of the containers, so a container deletes them.
  if (existsSync(join(folder, 'margin-data'))) {
    await step('run', '--rm', '--no-deps', '-T', '--volume', `${folder}:/test`, '--entrypoint', 'sh', 'app', '-c', 'rm -rf /test/margin-data/*');
  }
  if (!(await step('down', '--volumes', '--remove-orphans', '--timeout', '10'))) console.error(`Remove what is left by hand: docker compose -p ${project} down --volumes`);
  try {
    rmSync(folder, { recursive: true, force: true });
  } catch (e) {
    console.error(`The folder ${folder} is still there: ${e.message}`);
  }
}
