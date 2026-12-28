// The queue against the real server: the random sequences of `queue.test.mjs`, sent with real requests. Each request goes to the
// model of that test too, so this also says if the model still is like the server.
import assert from 'node:assert/strict';
import { pull } from '../src/lib/syncrules.ts';
import { plain, randomSequence, Refused, Server, TEXT } from '../tests/queue-model.mjs';
import { test } from './test.mjs';

const SEQUENCES = 50;

/** Puts the rows of a sequence in the library of the owner. */
async function insert(margin, { documents, highlights }) {
  for (const d of documents) {
    await margin.sql(
      `INSERT INTO documents (id, user_id, title, category, location, seen, edited_fields, word_count, content_html, pdf_text, saved_at, updated_at)
       SELECT $1, u.id, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11 FROM users u`,
      [d.id, d.title, d.category, d.location, d.seen, d.edited_fields, d.word_count, `<p>${TEXT}</p>`, d.category === 'pdf' ? 'done' : null, d.saved_at, d.updated_at],
    );
    for (const name of d.tags) await margin.sql('INSERT INTO doc_tags (doc_id, name) VALUES ($1, $2)', [d.id, name]);
  }
  for (const h of highlights) {
    await margin.sql(
      'INSERT INTO highlights (id, doc_id, text, color, tags, start_offset, end_offset, created_at, updated_at) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)',
      [h.id, h.doc_id, h.text, h.color, h.tags, h.start_offset, h.end_offset, h.created_at, h.updated_at],
    );
  }
}

/** The copy of a device, in memory. */
function copy(margin) {
  const rows = { documents: new Map(), highlights: new Map(), feeds: new Map(), views: new Map() };
  let cursor = null;
  const tables = {
    clear: () => Object.values(rows).forEach((table) => table.clear()),
    deleteDocument(id) {
      rows.documents.delete(id);
      for (const h of [...rows.highlights.values()]) if (h.doc_id === id) rows.highlights.delete(h.id);
    },
    deleteRow: (kind, id) => rows[kind].delete(id),
    putRow: (kind, row) => rows[kind].set(row.id, row),
    setSettings() {},
    setCursor: (upto) => (cursor = upto),
  };
  const store = { cursor: async () => cursor, write: async (change) => change(tables) };
  return async () => {
    await pull(store, (from) => margin.api('GET', `/sync?${new URLSearchParams(from)}`));
    return Object.fromEntries(Object.entries(rows).map(([kind, table]) => [kind, [...table.values()]]));
  };
}

/** The fields that the model has. The server has more. */
const like = (row, fields) => Object.fromEntries(Object.keys(fields).map((k) => [k, row[k]]));

test(`what the lists showed offline is what the real server has after the send, in ${SEQUENCES} random sequences`, async ({ margin }) => {
  // About 10 seconds here, and a machine of CI is slower.
  test.setTimeout(180_000);
  const sync = copy(margin);
  let requests = 0;
  // `sendQueue` takes every error of a request for one of the server, so an assertion in there would fail nothing.
  const wrong = [];
  for (let seed = 1; seed <= SEQUENCES; seed++) {
    await randomSequence(seed, async (start) => {
      await insert(margin, start);
      const model = new Server(start);
      const [aDocument, aHighlight] = [start.documents[0], start.highlights[0]];
      return {
        model,
        async handle(r) {
          requests++;
          const says = async (send) => {
            try {
              await send();
              return 200;
            } catch (e) {
              if (!e.status) {
                wrong.push(`seed ${seed}: ${r.method} ${r.path}: ${e.stack}`);
                throw e;
              }
              return e.status;
            }
          };
          let refused;
          const real = await says(() => margin.api(r.method, r.path, r.body).catch((e) => { throw (refused = e); }));
          const modelled = await says(async () => model.handle(r));
          if (modelled !== real) wrong.push(`seed ${seed}: ${r.method} ${r.path} ${JSON.stringify(r.body)}: ${real} from the server (${refused?.message}), ${modelled} from the model`);
          if (refused) throw new Refused(refused.status, refused.message);
        },
        async rows() {
          const all = await sync();
          const rows = {
            ...all,
            documents: all.documents.filter((d) => d.id.startsWith(`${seed}-`)).map((d) => like(d, aDocument)),
            highlights: all.highlights.filter((h) => h.doc_id.startsWith(`${seed}-`)).map((h) => like(h, aHighlight)),
          };
          assert.deepEqual(plain(rows), plain(model.rows()), `seed ${seed}: the server and the model`);
          return rows;
        },
      };
    });
    assert.deepEqual(wrong, []);
  }
  assert.ok(requests > SEQUENCES, 'the sequences sent too little');
});
