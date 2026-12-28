/**
 * What the tests of the queue share: rows, the changes of a user, a server in memory, and random sequences of changes. They run
 * against that server in `queue.test.mjs`, and against the real one in `e2e/queue.spec.mjs`, which also compares the two.
 */
import assert from 'node:assert/strict';
import { apply, cleanTags, enqueue, markRange, nextTime, problemOf, sendQueue, storedReview, tagChange } from '../src/lib/queue.ts';

export const AT = '2026-02-01T10:00:00.000Z';
export const MINUTE = 60_000;

export const doc = (id, more) => ({
  id, title: id, author: null, site_name: null, excerpt: null, image_url: null, published_at: null, location: 'inbox', seen: false, note: null, tags: [], edited_fields: [], highlight_count: 0,
  deleted_at: null, feed_id: null, category: 'article', updated_at: '2026-01-01T00:00:00.000Z', saved_at: '2026-01-01T00:00:00.000Z', reading_progress: 0, word_count: 5, ...more,
});
export const mark = (id, doc_id, more) => ({ id, doc_id, text: `text ${id}`, note: null, color: 'yellow', tags: [], start_offset: 0, end_offset: 5, page: null, text_page: null, image: null, review: null, created_at: '2026-01-01T00:00:00.000Z', updated_at: '2026-01-01T00:00:00.000Z', ...more });
export const library = (documents, highlights = []) => ({ documents, highlights, feeds: [], views: [] });

export const move = (target, from, to) => ({ kind: 'move', target, from, to });
export const tag = (target, from, to) => ({ kind: 'tags', target, ...tagChange(from, to) });
export const trash = (target, trashed) => ({ kind: 'trash', target, trashed });
export const seen = (ids, seen) => ({ kind: 'seen', target: '', ids, seen });
export const make = (target, d, more) => ({ kind: 'highlight', target, doc: d, body: { text: 'words', start_offset: 1, end_offset: 6, ...more } });
export const change = (target, d, more) => ({ kind: 'mark', target, doc: d, quote: 'q', add: [], remove: [], ...more });
export const range = (start_offset, end_offset, text = `words ${start_offset}-${end_offset}`) => ({ start_offset, end_offset, text });
export const unmark = (target, d) => ({ kind: 'unmark', target, doc: d });
export const edit = (target, set, values, edited = [], found = []) => ({ kind: 'metadata', target, set, found, before: { values, edited } });

export class Refused extends Error {
  constructor(status, message = 'No.') {
    super(message);
    this.status = status;
  }
}

export const changeTags = (tags, { add_tags = [], remove_tags = [] }) => cleanTags([...tags.filter((t) => !remove_tags.includes(t)), ...add_tags]);

/** The routes that the queue uses, as `documents.rs` and `highlights.rs` do them. */
export class Server {
  constructor(rows) {
    this.documents = new Map(structuredClone(rows.documents).map((d) => [d.id, d]));
    this.highlights = new Map(structuredClone(rows.highlights).map((h) => [h.id, h]));
    this.log = [];
  }
  rows = () => structuredClone(library([...this.documents.values()], [...this.highlights.values()]));
  /** The rules of the server for the place of a highlight. */
  check(d, body) {
    if (d.category === 'pdf' ? body.image : body.text_page) throw new Refused(400);
  }
  handle({ method, path, body }) {
    this.log.push(`${method} ${path}`);
    const [, kind, id, more] = /^\/(documents|highlights)\/([^/]+)(?:\/(\w+))?$/.exec(path);
    if (id === 'bulk') {
      for (const d of body.select.ids.map((x) => this.documents.get(x))) if (d && d.deleted_at === null) d.seen = body.action.seen;
      return;
    }
    const row = this[kind].get(id);
    if (!row) throw new Refused(404, 'not found');
    if (kind === 'highlights') {
      if (method === 'DELETE') {
        this.highlights.delete(id);
        this.documents.get(row.doc_id).highlight_count--;
      } else {
        Object.assign(row, { color: body.color ?? row.color, tags: changeTags(row.tags, body), review: body.review === undefined ? row.review : storedReview(body.review) });
        if (body.start_offset === undefined && body.end_offset === undefined && body.text === undefined) return;
        assert.ok(body.end_offset > body.start_offset && body.text && !row.image);
        this.check(this.documents.get(row.doc_id), body);
        Object.assign(row, { start_offset: body.start_offset, end_offset: body.end_offset, text: body.text, text_page: body.text_page ?? null });
      }
    } else if (method === 'DELETE') row.deleted_at = AT;
    else if (more === 'restore') row.deleted_at = null;
    else if (more === 'highlights') {
      if (body.feed_text && row.replaced) throw new Refused(409);
      if (this.highlights.has(body.id)) return;
      this.check(row, body);
      this.highlights.set(body.id, mark(body.id, id, { text: body.text, note: body.note ?? null, color: body.color ?? 'yellow', tags: cleanTags(body.tags ?? []), start_offset: body.start_offset, end_offset: body.end_offset, page: body.page ?? null, text_page: body.text_page ?? null, image: body.image ?? null, review: storedReview(body.review) }));
      row.highlight_count++;
    } else {
      if (body.location) Object.assign(row, { location: body.location, seen: true });
      row.tags = changeTags(row.tags, body);
      for (const f of ['title', 'author']) {
        if (body[f] === undefined) continue;
        row[f] = body[f].trim() || null;
        row.edited_fields = [...row.edited_fields.filter((x) => x !== f), ...(body.as_found.includes(f) ? [] : [f])];
      }
    }
  }
}

/** A queue in memory. `rows` are those of the last sync. */
export class Store {
  problems = [];
  constructor(rows, queue) {
    [this.library, this.entries] = [rows, queue];
  }
  queue = async () => this.entries;
  change = async (f) => (this.entries = f(this.entries));
  refused = async (e, status, message) => this.problems.push(problemOf(e, status, message));
}

/** Numbers that are the same in each run. */
export function random(seed) {
  return (n) => {
    seed = (seed * 1103515245 + 12345) & 0x7fffffff;
    return (seed >> 8) % n;
  };
}

/** Without the times, which are those of the server after the send. */
export const plain = ({ documents, highlights }) => ({
  documents: documents.map(({ updated_at, deleted_at, edited_fields, ...d }) => ({ ...d, trashed: deleted_at !== null, edited: [...edited_fields].sort() })).sort((a, b) => (a.id < b.id ? -1 : 1)),
  highlights: highlights.map(({ created_at, updated_at, ...h }) => h).sort((a, b) => (a.id < b.id ? -1 : 1)),
});

/** The text of the documents in the sequences. A server compares the words of a highlight in a PDF with it. */
export const TEXT = '"words" that a highlight can have';
const words = (start, end) => range(start, end, TEXT.slice(start, end));

/** The documents of a sequence: two PDFs with their text view, and two articles. `a` has two highlights. */
function startOf(seed) {
  const n = random(seed);
  const pick = (list) => list[n(list.length)];
  const [a, b, c, d] = ['a', 'b', 'c', 'd'].map((x) => `${seed}-${x}`);
  const one = (id, more) => doc(id, { location: pick(['inbox', 'feed']), seen: !n(2), tags: n(2) ? ['x'] : [], edited_fields: n(2) ? ['title'] : [], ...more });
  const marked = (i, more) => mark(idOf(seed, i), a, { text: TEXT.slice(0, 5), ...more });
  const rows = library([one(a, { category: 'pdf', highlight_count: 2 }), one(b, { category: 'pdf' }), one(c), one(d)], [marked(0, { tags: ['x'] }), marked(1)]);
  return { rows, n, pick };
}

/** The id of a highlight is a UUID. */
const idOf = (seed, i) => `00000000-0000-4000-8000-${String(seed * 1000 + i).padStart(12, '0')}`;

/**
 * A user makes random changes, which are sent while answers and requests get lost. What the lists showed before the last send is
 * what the server must have after it. `connect` gets the rows from the start, and gives what sends a request (`handle`), what a
 * sync brings (`rows`), and the model, which knows without a request what is in the Trash.
 */
export async function randomSequence(seed, connect) {
  const { rows, n, pick } = startOf(seed);
  const { handle, rows: sync, model } = await connect(rows);
  const store = new Store(await sync(), []);
  let [made, ids, clock] = [2, 0, Date.parse('2026-03-01T00:00:00Z')];
  const send = (request, there = false) => sendQueue(store, { request, isThere: async () => there, mayGo: () => true, now: () => clock });
  // The clock of the device jumps, also back, and a new start of the app forgets the last time.
  let [time, last] = [Date.parse(AT), 0];
  const act = () => {
    const shown = apply(store.library, store.entries);
    const d = pick(shown.documents);
    const h = shown.highlights.length ? pick(shown.highlights) : null;
    const isPdf = (h) => shown.documents.find((d) => d.id === h.doc_id).category === 'pdf';
    const tags = (from) => (from.includes('x') ? from.filter((t) => t !== 'x') : pick([[...from, 'x'], [...from, 'y'], []]));
    const all = [
      () => move(d.id, d.location, pick(['inbox', 'later', 'archive', 'feed'].filter((l) => l !== d.location))),
      () => tag(d.id, d.tags, tags(d.tags)),
      () => trash(d.id, d.deleted_at === null),
      // The server marks nothing in the Trash. One case is left out: out of the Trash, seen, and into it again, all offline.
      () => d.deleted_at === null && model.documents.get(d.id).deleted_at === null && seen([d.id], !d.seen),
      () => edit(d.id, { title: pick(['T', 'U', d.id]) }, { title: d.title }, d.edited_fields, n(2) ? ['title'] : []),
      () => make(idOf(seed, made++), d.id, { tags: n(2) ? ['x'] : [], ...words(1, 6), ...pick([{}, d.category === 'pdf' ? { text_page: 2 } : { end_offset: 1, image: 'https://a.test/i' }]) }),
      () => h && change(h.id, h.doc_id, { color: pick(['blue', 'yellow']), from: h.color }),
      () => h && { ...change(h.id, h.doc_id), ...tagChange(h.tags, tags(h.tags)) },
      () => h && !h.image && change(h.id, h.doc_id, { range: { ...words(n(3), 5 + n(2)), ...(isPdf(h) && n(2) && { text_page: 1 + n(2) }) }, fromRange: markRange(h) }),
      () => h && !h.image && n(2) && change(h.id, h.doc_id, { range: words(1, 6), fromRange: markRange(h), color: 'pink', from: h.color }),
      () => h && change(h.id, h.doc_id, { review: pick(['often', 'normal', 'never']), fromReview: h.review ?? 'normal' }),
      () => h && unmark(h.id, h.doc_id),
    ];
    const c = pick(all)();
    if (!c) return;
    time += pick([0, 5, 60_000, -7_200_000, 86_400_000]);
    last = nextTime(time, n(5) ? last : 0, store.entries);
    store.entries = enqueue(store.entries, c, { id: `e${++ids}`, at: new Date(last).toISOString(), title: 'Title' });
  };
  // Some changes, a send in which answers and requests get lost, more changes, and so on.
  for (let round = 0; round < 3; round++) {
    for (let i = n(12); i > 0; i--) act();
    const there = !n(2);
    await send(async (r) => {
      const luck = n(10);
      if (luck === 0) throw new Refused(0);
      if (luck === 3) throw new Refused(500);
      await handle(r);
      if (luck === 1) throw new Refused(0);
      if (luck === 2) act();
    }, there);
    clock += n(2) * 6 * MINUTE;
    if (n(2)) {
      // A sync brings the rows, and what was sent before it leaves.
      const sent = new Set(store.entries.filter((e) => e.sent).map((e) => e.id));
      store.library = await sync();
      store.entries = store.entries.filter((e) => !sent.has(e.id));
    }
  }
  const shown = plain(apply(store.library, store.entries));
  clock += 6 * MINUTE;
  const { error } = await send(handle);
  assert.equal(error, undefined, `seed ${seed}: the last send`);
  const after = await sync();
  assert.deepEqual(plain(after), shown, `seed ${seed}`);
  assert.deepEqual(store.problems, []);
  // The entries that were sent change nothing on the new rows.
  assert.deepEqual(plain(apply(after, store.entries)), shown, `seed ${seed}, after the sync`);
}
