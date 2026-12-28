// The lists of the server and those that the app makes from its copy (`lists.ts`), on a library with what sorts and compares
// badly: equal times, missing values, odd capitals. `compare-lists.mjs` does the same for a real library.
import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { until } from './server.mjs';
import { smallPdf } from './site.mjs';
import { expect, test } from './test.mjs';

const TITLES = ['Zoë and the ÅNGSTRÖM', 'zoë again', 'İstanbul by night', 'ΣΑΣ in the title', 'Straße 100%_done', '\u{1F30A} waves', 'ﬁne print', 'the plain one', 'The Plain One', 'Ünicode'];
const AUTHORS = [null, 'ANN Writer', 'ann writer', 'Élodie', '', 'Σωκράτης'];
const NAMES = ['favorite', '100%_done', 'élan', 'zebra', '\u{1F30A}', 'ﬁ'];
const TOPICS = ['ai', 'ai/agents', 'rust', 'ai-tools'];
const PUBLISHED = [null, '2024-02-29', null, '2026-01-31T10:00:00+02:00', '2020-03-03'];
const LOCATIONS = ['inbox', 'later', 'shortlist', 'archive'];
const day = 86_400_000;

/** An id as the server makes them, and the same in each run. The order of these is not that of the numbers. */
function uuid(n) {
  const hex = createHash('md5').update(String(n)).digest('hex');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-4${hex.slice(13, 16)}-8${hex.slice(17, 20)}-${hex.slice(20)}`;
}

async function seed(margin, site) {
  const [{ id: owner }] = await margin.sql('SELECT id FROM users');
  // Two feeds in folders, and one of them with a real poll of its items.
  await margin.api('POST', '/feeds', { url: `${site.url}/feed.xml`, folder: 'News' });
  await until('the feed has its items', async () => (await margin.api('GET', '/documents?location=feed')).length === 3);
  await margin.sql("INSERT INTO feeds (id, user_id, url, title, folder, created_at) VALUES ('f2', $1, 'https://two.test/feed', 'élan', 'News', now()), ('f3', $1, 'https://three.test/feed', 'Zeta', NULL, now())", [owner]);

  // Many have the same times: the order must come from the ids then.
  const now = Date.now();
  const at = (i, days) => new Date(now - days[i % days.length] * day);
  const ids = [];
  for (let i = 0; i < 36; i++) {
    const [id, feed] = [uuid(i), i % 6 === 5];
    ids.push(id);
    const author = AUTHORS[i % AUTHORS.length];
    await margin.sql(
      `INSERT INTO documents (id, user_id, url, title, author, site_name, excerpt, note, word_count, category, location, feed_id, seen, status, reading_progress, furthest_progress,
         saved_at, updated_at, last_opened_at, deleted_at, summary, kind, language)
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $15, $16, $17, $18, $19, $20, $21, $22)`,
      [
        id, owner, i % 7 ? `https://${['a.example.com', 'EXAMPLE.org', 'b.test'][i % 3]}/${i}` : null, TITLES[i % TITLES.length], author, i % 4 ? 'The Site' : null, i % 5 ? 'A few words' : null,
        i % 9 ? null : 'A note', [0, 300, 300, 1000, 5000][i % 5], feed ? 'rss' : 'article', feed ? 'feed' : LOCATIONS[i % 4], feed ? ['f2', 'f3'][i % 2] : null, i % 2 === 0, i % 11 ? 'ready' : 'failed',
        [0, 0.3, 0.98, 1][i % 4], at(i, [0, 0, 1, 20, 90]), at(i, [0, 2, 2]), i % 3 ? at(i, [1, 1, 40]) : null, i % 8 === 7 ? at(i, [3]) : null, i % 4 ? null : 'What it says', i % 6 ? null : 'how-to', i % 3 ? null : 'en',
      ],
    );
    for (const name of new Set([NAMES[i % 6], NAMES[(i * 5) % 7]].filter(Boolean))) if (i % 4 !== 2) await margin.sql('INSERT INTO doc_tags (doc_id, name) VALUES ($1, $2)', [id, name]);
    // The server reads a date itself. A page can also have words that are none.
    if (i % 5 === 2) await margin.sql("UPDATE documents SET published_at = 'last spring' WHERE id = $1", [id]);
    else if (PUBLISHED[i % 5]) await margin.api('PATCH', `/documents/${id}`, { published_at: PUBLISHED[i % 5] });
  }
  for (const [i, name] of TOPICS.entries()) {
    await margin.api('POST', '/topics', { name, description: 'A topic' });
    for (const id of ids.filter((_, n) => n % (i + 2) === 0)) await margin.sql('INSERT INTO doc_topics (doc_id, user_id, name) VALUES ($1, $2, $3)', [id, owner, name]);
  }
  await margin.sql("UPDATE documents SET updated_at = $1 WHERE id = ANY($2)", [new Date(now - day), ids.filter((_, i) => i % 3 === 0)]);

  // Highlights with the same time and the same place, and of an image.
  for (let i = 0; i < 24; i++) {
    await margin.sql(
      `INSERT INTO highlights (id, doc_id, text, note, color, tags, start_offset, end_offset, page, image, review, created_at, updated_at)
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12)`,
      [
        uuid(100 + i), ids[(i * 5) % 12], `Words ${i}`, i % 3 ? null : 'Mine', ['yellow', 'blue'][i % 2], i % 4 ? [NAMES[i % 6]] : [], 10 * (i % 3),
        i % 6 === 5 ? 10 * (i % 3) : 40, i % 6 === 4 ? 1 : null, i % 6 === 5 ? 'https://a.example.com/i.png' : null, [null, 'often', 'never'][i % 3], at(i, [0, 0, 5]),
      ],
    );
  }

  const form = new FormData();
  form.append('file', new Blob([smallPdf('Tides', ['The water comes in.'])], { type: 'application/pdf' }), 'tides.pdf');
  const res = await fetch(`${margin.url}/api/v1/documents/upload`, { method: 'POST', headers: { Authorization: `Bearer ${margin.token}` }, body: form });
  expect(res.ok).toBe(true);
  await margin.ready((await res.json()).id);

  for (const [i, query] of ['title__contains:zoë', 'title__contains:"i̇stanbul"', 'title__contains:σασ', 'title:"THE PLAIN ONE"', 'author:"Ann Writer"', 'author__contains:É', 'tag__contains:FI', 'topic:ai AND NOT topic:rust', 'language:en OR kind__exists:true', 'has', 'domain:example.org'].entries()) {
    await margin.api('POST', '/views', { name: `View ${i}`, query, sort: ['saved', 'opened', 'shortest', 'highlighted'][i % 4] });
  }
}

test('the lists of the server and of the copy are the same', async ({ margin, site }, info) => {
  await seed(margin, site);
  const file = join(margin.data, 'session');
  writeFileSync(file, margin.token, { mode: 0o600 });
  try {
    const run = spawnSync(process.execPath, [fileURLToPath(new URL('../tests/compare-lists.mjs', import.meta.url))], { env: { ...process.env, MARGIN_URL: margin.url, MARGIN_TOKEN_FILE: file }, encoding: 'utf8' });
    await info.attach('comparison', { body: run.stdout });
    const different = run.stdout.split('\n').filter((line) => line.startsWith('DIFFERENT'));
    expect(`${different.join('\n')}${run.stderr}`).toBe('');
    expect(run.status).toBe(0);
    // The copy answers all of it, except two filters whose fields only the server has (`NeedsServer`).
    expect(Array.from(run.stdout.matchAll(/^server +filter (\S+) /gm), (m) => m[1])).toEqual(['published__gt:2020', 'import__exists:true']);
    expect(run.stdout.match(/^server /gm)).toHaveLength(2);
    // Else it compared nothing.
    expect(run.stdout.match(/^equal .*\((?!0\))/gm).length).toBeGreaterThan(80);
  } finally {
    rmSync(file);
  }
});
