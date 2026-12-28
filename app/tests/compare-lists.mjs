/**
 * Compares the lists of a server with those of the local copy (`src/lib/lists.ts`), for the library of one user. It only reads.
 * `e2e/lists.spec.mjs` runs it on a library that sorts badly. By hand it is for a real one:
 *
 *   MARGIN_URL=http://127.0.0.1:7879 MARGIN_TOKEN_FILE=file-with-a-session-token node tests/compare-lists.mjs
 */
import { readFileSync } from 'node:fs';
import { isDeepStrictEqual } from 'node:util';
import { NeedsServer } from '../src/lib/filter.ts';
import * as lists from '../src/lib/lists.ts';
import { pull } from '../src/lib/syncrules.ts';

const headers = { Authorization: `Bearer ${readFileSync(process.env.MARGIN_TOKEN_FILE, 'utf8').trim()}` };
async function get(path, params = {}) {
  const res = await fetch(`${process.env.MARGIN_URL}/api/v1${path}?${new URLSearchParams(Object.entries(params).filter(([, v]) => v !== undefined))}`, { headers });
  if (!res.ok) throw new Error(`${path}: ${res.status} ${(await res.json()).error}`);
  return res.json();
}

const rows = { documents: new Map(), highlights: new Map(), feeds: new Map(), views: new Map() };
const tables = { clear() {}, deleteDocument() {}, deleteRow() {}, putRow: (kind, row) => rows[kind].set(row.id, row), setSettings() {}, setCursor() {} };
await pull({ cursor: async () => null, write: async (change) => change(tables) }, (from) => get('/sync', from));
const library = Object.fromEntries(Object.entries(rows).map(([kind, map]) => [kind, [...map.values()]]));

let different = 0;
function report(name, server, local) {
  const same = isDeepStrictEqual(server, local);
  if (!same) different++;
  const at = same ? -1 : server.findIndex?.((x, i) => !isDeepStrictEqual(x, local[i]));
  console.log(`${same ? 'equal    ' : 'DIFFERENT'} ${name} (${server.length ?? Object.keys(server).length})${same ? '' : ` at ${at}: ${JSON.stringify(server[at] ?? server)?.slice(0, 200)} / ${JSON.stringify(local[at] ?? local)?.slice(0, 200)}`}`);
}

async function compare(name, params) {
  const server = [];
  for (;;) {
    const page = await get('/documents', { ...params, limit: 1000, offset: server.length });
    server.push(...page.map((d) => d.id));
    if (page.length < 1000) break;
  }
  try {
    const local = [];
    for (let page; (page = lists.listDocs(library, { ...params, limit: 1000, offset: local.length })).length; ) local.push(...page.map((d) => d.id));
    report(name, server, local);
  } catch (e) {
    if (!(e instanceof NeedsServer)) throw e;
    console.log(`server    ${name} (needs a connection)`);
  }
}

const SORTS = ['saved', 'oldest', 'updated', 'opened', 'highlighted', 'shortest', 'longest', 'continue'];
for (const location of ['inbox', 'later', 'shortlist', 'archive', 'feed', 'library', 'trash', undefined]) {
  for (const sort of SORTS) await compare(`${location ?? 'everywhere'}, ${sort}`, { location, sort });
}
for (const category of ['article', 'pdf', 'rss']) await compare(`category ${category}`, { category });
await compare('unseen feed', { location: 'feed', seen: false });
for (const f of library.feeds.slice(0, 5)) await compare(`feed ${f.id}`, { location: 'feed', feed_id: f.id });
for (const folder of new Set(library.feeds.map((f) => f.folder).filter(Boolean))) await compare(`folder ${folder}`, { location: 'feed', folder });
const tags = await get('/tags');
for (const { name } of tags.slice(0, 10)) await compare(`tag ${name}`, { tag: name });
const views = await get('/views');
for (const v of views) {
  await compare(`view ${v.name}: ${v.query}`, { filter: v.query, sort: v.sort });
  await compare(`view ${v.name}, seen`, { filter: v.query, sort: v.sort, seen: true });
}
for (const filter of [
  'author__exists:true', 'NOT author__contains:a', 'domain:example', 'title__contains:the AND NOT tag__exists:true', 'saved__gt:2w', 'saved:2026-01', 'updated__lt:1d', 'opened__exists:false', 'words__gte:1000 OR progress__gt:50%',
  'status:failed', 'highlights__gt:0', 'published__exists:true', 'published__gt:2020', 'import__exists:true',
]) await compare(`filter ${filter}`, { filter });

report('counts', await get('/counts'), { ...(await get('/counts')), ...lists.counts(library) });
report('tags', tags, lists.tags(library));
// The copy knows a topic only from its documents.
report('topics', (await get('/topics')).filter((t) => t.count).map(({ name, count }) => ({ name, count })), lists.topics(library).map(({ name, count }) => ({ name, count })));
report('highlight tags', await get('/highlights/tags'), lists.highlightTags(library));
report('feeds', await get('/feeds'), lists.feeds(library));
report('views', views, lists.views(library));
// Only the server names the copy of an image.
report('highlights', (await get('/highlights')).map(({ image_hash: _, ...h }) => h), lists.allHighlights(library));
console.log(`\n${different} different`);
process.exitCode = different ? 1 : 0;
