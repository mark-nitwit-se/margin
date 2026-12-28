import { byPosition } from './highlight.ts';
import { compileFilter, lower } from './filter.ts';
import type { Counts, Doc, Feed, Highlight, ListParams, SavedView, SyncPage, Tag, Topic } from './types';

/**
 * The lists of the server from the copy on the device, for when there is no connection. Pure functions. Each one gives the
 * same rows in the same order as its route on the server (`lists.rs`, `highlights.rs`, `views.rs`, `subscriptions.rs`): a
 * parameter or a sort that is new there has to come here too, and `tests/compare-lists.mjs` compares the two on a real
 * library. Only the search differs: it does not know the text of the documents, and it has no rank.
 */

export interface Library {
  documents: Doc[];
  highlights: Highlight[];
  feeds: SyncPage['feeds'];
  views: SyncPage['views'];
}

/**
 * The library after a sync that changed a few rows. `fresh` has the new rows, and all feeds and views. The ids in `gone` leave,
 * except those that are in `fresh`. The highlights of a document go with it.
 */
export function patchLibrary(library: Library, fresh: Library, gone: { documents: Iterable<string>; highlights: Iterable<string> }): Library {
  const put = <T extends { id: string }>(old: T[], rows: T[], leaves: (row: T) => boolean) => {
    const byId = new Map(rows.map((row) => [row.id, row]));
    const out: T[] = [];
    for (const row of old) {
      const next = byId.get(row.id);
      if (next) out.push(next);
      else if (!leaves(row)) out.push(row);
      byId.delete(row.id);
    }
    return [...out, ...byId.values()];
  };
  const [documents, highlights] = [new Set(gone.documents), new Set(gone.highlights)];
  for (const d of fresh.documents) documents.delete(d.id);
  return {
    documents: put(library.documents, fresh.documents, (d) => documents.has(d.id)),
    highlights: put(library.highlights, fresh.highlights, (h) => highlights.has(h.id) || documents.has(h.doc_id)),
    feeds: fresh.feeds,
    views: fresh.views,
  };
}

/** The order of `COLLATE "C"`, which is that of the code points. `<` compares UTF-16, where an emoji comes before some letters. */
export function byCodePoint(a: string, b: string): number {
  if (a === b) return 0;
  const [x, y] = [Array.from(a), Array.from(b)];
  for (let i = 0; i < x.length && i < y.length; i++) if (x[i] !== y[i]) return x[i].codePointAt(0)! - y[i].codePointAt(0)!;
  return x.length - y.length;
}

/** A time can come in another form, such as `2026-01-31T00:00:00+00:00` for a feed item, so texts cannot be compared. */
const time = (text: string | null) => (text === null ? null : Date.parse(text));

/** What goes in front has the higher number. Null goes to the end. The next number counts when two are equal. */
type SortKey = (d: Doc) => (number | null)[];

function sortKey(sort: string | undefined, library: Library): SortKey {
  switch (sort) {
    case 'updated':
      return (d) => [time(d.updated_at)];
    case 'oldest':
      return (d) => [-time(d.saved_at)!];
    case 'opened':
      return (d) => [time(d.last_opened_at), time(d.saved_at)];
    case 'continue':
      return (d) => [time(d.last_opened_at)];
    case 'longest':
      return (d) => [d.word_count];
    case 'shortest':
      return (d) => [d.word_count === 0 ? null : -d.word_count];
    case 'highlighted': {
      const newest = new Map<string, number>();
      for (const h of library.highlights) newest.set(h.doc_id, Math.max(newest.get(h.doc_id) ?? -Infinity, time(h.created_at)!));
      return (d) => [newest.get(d.id) ?? null];
    }
    default:
      return (d) => [time(d.saved_at)];
  }
}

function sorted(docs: Doc[], key: SortKey): Doc[] {
  const rows = docs.map((doc) => ({ doc, key: key(doc) }));
  rows.sort((a, b) => {
    for (let i = 0; i < a.key.length; i++) {
      const [x, y] = [a.key[i] ?? -Infinity, b.key[i] ?? -Infinity];
      if (x !== y) return y - x;
    }
    // The id gives documents with the same value a fixed order.
    return byCodePoint(b.doc.id, a.doc.id);
  });
  return rows.map((r) => r.doc);
}

/** The words of a text: letters and digits, in lower case. */
const words = (text: string) => lower(text).match(/[\p{L}\p{N}]+/gu) ?? [];

/** The words of each row that a search looked at. To find them takes most of its time, and a changed row is a new object. */
const searched = new WeakMap<Doc, { first: string; all: string }>();

function searchText(d: Doc): { first: string; all: string } {
  let text = searched.get(d);
  if (!text) {
    // The sign between two fields keeps words apart that do not follow each other.
    const hay = (fields: (string | null)[]) => fields.map((text) => ` ${words(text ?? '').join(' ')} `).join('|');
    const first = hay([d.title, d.author]);
    text = { first, all: `${first}|${hay([d.site_name, d.excerpt, d.note, ...d.tags, d.summary ?? null, ...(d.topics ?? [])])}` };
    searched.set(d, text);
  }
  return text;
}

/**
 * The search on the device: each word has to be in the title, the author, the site, the excerpt, the note, the
 * tags, the summary or the topics, and the last one can be the start of a word. Words that are joined, as in `read-later`, have to follow each other. The answer
 * is 2 if the title and the author have them all, else 1 or 0. Null if the text has no words: then it leaves nothing out.
 */
function searchTest(q: string): ((d: Doc) => 0 | 1 | 2) | null {
  const groups = q.split(/\s+/).map((group) => words(group).join(' ')).filter(Boolean);
  if (!groups.length) return null;
  const wanted = groups.map((group, i) => (i === groups.length - 1 ? ` ${group}` : ` ${group} `));
  const has = (text: string) => wanted.every((w) => text.includes(w));
  return (d) => {
    const { first, all } = searchText(d);
    return has(first) ? 2 : has(all) ? 1 : 0;
  };
}

/** The documents of a list. Throws `QueryError` or `NeedsServer` for the query of a view. */
export function listDocs(library: Library, p: ListParams, now = Date.now()): Doc[] {
  const tests: ((d: Doc) => boolean)[] = [];
  if (p.location === 'trash') tests.push((d) => d.deleted_at !== null);
  else {
    tests.push((d) => d.deleted_at === null);
    if (p.location === 'library') tests.push((d) => d.location !== 'feed');
    else if (p.location) tests.push((d) => d.location === p.location);
  }
  if (p.category) tests.push((d) => d.category === p.category);
  if (p.tag) tests.push((d) => d.tags.includes(p.tag!));
  if (p.feed_id) tests.push((d) => d.feed_id === p.feed_id);
  if (p.folder) {
    const feeds = new Set(library.feeds.filter((f) => f.folder === p.folder).map((f) => f.id));
    tests.push((d) => d.feed_id !== null && feeds.has(d.feed_id));
  }
  if (p.seen !== undefined) tests.push((d) => d.seen === p.seen);
  if (p.filter?.trim()) tests.push(compileFilter(p.filter, now));
  if (p.sort === 'continue') tests.push((d) => d.last_opened_at !== null && d.reading_progress > 0 && d.reading_progress < 0.98);
  const search = p.q ? searchTest(p.q) : null;
  let key = sortKey(p.sort, library);
  if (search) {
    const found = new Map(library.documents.map((d) => [d.id, search(d)]));
    tests.push((d) => found.get(d.id)! > 0);
    if (!p.sort || p.sort === 'relevance') key = (d) => [found.get(d.id)!, time(d.saved_at)];
  }
  const offset = Math.max(0, p.offset ?? 0);
  const limit = Math.min(1000, Math.max(1, p.limit ?? 200));
  return sorted(library.documents.filter((d) => tests.every((test) => test(d))), key).slice(offset, offset + limit);
}

/** Without what waits in the job queue: the screen would ask again and again, and nothing can change without a connection. */
export function counts(library: Library): Counts {
  const out: Counts = { trash: 0, feed_unseen: 0, processing: 0, feeds_pending: 0 };
  const add = (key: keyof Counts) => (out[key] = (out[key] ?? 0) + 1);
  for (const d of library.documents) {
    if (d.deleted_at !== null) add('trash');
    else {
      add(d.location);
      if (d.location === 'feed' && !d.seen) add('feed_unseen');
    }
  }
  return out;
}

function countTags(lists: string[][]): Tag[] {
  const used = new Map<string, number>();
  for (const tags of lists) for (const tag of new Set(tags)) used.set(tag, (used.get(tag) ?? 0) + 1);
  return [...used].map(([name, count]) => ({ name, count })).sort((a, b) => byCodePoint(a.name, b.name));
}

export const tags = (library: Library) => countTags(library.documents.filter((d) => d.deleted_at === null).map((d) => d.tags));

/** The topics that a document has. A sync does not bring those without one, nor the descriptions and who made them. */
export const topics = (library: Library): Topic[] =>
  countTags(library.documents.filter((d) => d.deleted_at === null).map((d) => d.topics ?? [])).map((t) => ({ ...t, description: '', made_by: null }));

/** How many documents each part before a `/` has, with all topics inside it. A document with two of them counts once. */
export function topicTotals(library: Library): Map<string, number> {
  const lists = library.documents.filter((d) => d.deleted_at === null).map((d) => (d.topics ?? []).map((t) => t.split('/')[0]));
  return new Map(countTags(lists).map((t) => [t.name, t.count]));
}

/** How many documents match a query. Throws `NeedsServer` if the copy cannot tell. */
export function matches(library: Library, query: string, now = Date.now()): number {
  const test = compileFilter(query, now);
  return library.documents.filter((d) => d.deleted_at === null && test(d)).length;
}

/** How many documents of the library have a summary, and how many there are. */
export function summaries(library: Library): { done: number; all: number } {
  const all = library.documents.filter((d) => d.deleted_at === null && d.location !== 'feed');
  return { done: all.filter((d) => d.summary).length, all: all.length };
}

/** The highlights whose document is here and not in the Trash. A highlight can come before its document. */
function shownHighlights(library: Library): Highlight[] {
  const titles = new Map(library.documents.filter((d) => d.deleted_at === null).map((d) => [d.id, d.title]));
  return library.highlights.filter((h) => titles.has(h.doc_id)).map((h) => ({ ...h, doc_title: titles.get(h.doc_id) }));
}

export const highlightTags = (library: Library) => countTags(shownHighlights(library).map((h) => h.tags));

export function allHighlights(library: Library, tag?: string, review?: 'never'): Highlight[] {
  return shownHighlights(library)
    .filter((h) => (!tag || h.tags.includes(tag)) && (!review || h.review === review))
    .sort((a, b) => time(b.created_at)! - time(a.created_at)! || byCodePoint(a.id, b.id))
    .slice(0, 500);
}

/** The highlights of one document in the order of the text. */
export function inTextOrder(highlights: Highlight[]): Highlight[] {
  return [...highlights].sort(
    (a, b) => byPosition(a, b) || time(a.created_at)! - time(b.created_at)! || byCodePoint(a.id, b.id),
  );
}

export function feeds(library: Library): Feed[] {
  const unseen = new Map<string, number>();
  for (const d of library.documents) {
    if (d.feed_id && d.location === 'feed' && !d.seen && d.deleted_at === null) unseen.set(d.feed_id, (unseen.get(d.feed_id) ?? 0) + 1);
  }
  return [...library.feeds]
    .sort((a, b) => byCodePoint(lower(a.title), lower(b.title)) || time(a.created_at)! - time(b.created_at)! || byCodePoint(a.id, b.id))
    .map(({ created_at: _, ...feed }) => ({ ...feed, unseen: unseen.get(feed.id) ?? 0 }));
}

export function views(library: Library, now = Date.now()): SavedView[] {
  const here = library.documents.filter((d) => d.deleted_at === null);
  const count = (query: string) => {
    try {
      return here.filter(compileFilter(query, now)).length;
    } catch {
      // The server gives no number for a query that is not valid. For one that needs a connection there is none either.
      return null;
    }
  };
  return [...library.views]
    .sort((a, b) => a.position - b.position || time(a.created_at)! - time(b.created_at)! || byCodePoint(a.id, b.id))
    .map(({ position: _, created_at: __, ...view }) => ({ ...view, count: view.show_count ? count(view.query) : null }));
}
