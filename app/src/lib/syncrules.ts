import type { DocumentFile } from './files';
import { isSummary, SAME_PLACE } from './place.ts';
import type { ShownText } from './queue.ts';
import type { Doc, Highlight, Settings, SyncAnswer, SyncPage } from './types';

/**
 * The rules of the local copy, without a browser: how a sync goes into it, which content it keeps, and what happens to a
 * reading progress from the time without a connection. `local.ts` has the store in IndexedDB, `sync.svelte.ts` the loop. The
 * header of `server/src/sync.rs` has the rules for a client.
 */

/** Changes of the copy. All calls of one `write` count together or not at all. */
export interface Tables {
  /** Removes the documents, highlights, feeds and views. With `all`, also the content and the cursor. The files have
   * a database of their own: the plan after the sync deletes those that do not belong to a document any more. */
  clear(all: boolean): void;
  /** Removes a document with its content and every highlight of it, also when the document is not there. */
  deleteDocument(id: string): void;
  deleteRow(kind: 'highlights' | 'feeds' | 'views', id: string): void;
  putRow(kind: 'documents' | 'highlights' | 'feeds' | 'views', row: { id: string }): void;
  setSettings(settings: Partial<Settings>): void;
  setCursor(upto: number): void;
}

export interface Store {
  /** `upto` of the last sync that came to its end, or null. */
  cursor(): Promise<number | null>;
  /** Throws `Superseded` and changes nothing if `mayWrite` says no at the moment of the write. */
  write(change: (tables: Tables) => void, since: number | null): Promise<void>;
}

/** Another tab went on with the copy, so what this one was about to write is old. */
export class Superseded extends Error {}

/**
 * If a sync that started from `since` may still write. A tab in the background can sleep in the middle of a sync, and another
 * tab does a whole one in the meantime. `holder` is who has the turn now, and `me` who writes. Both are undefined where the
 * browser itself gives the turn.
 */
export function mayWrite(cursor: number | null, since: number | null, holder?: number, me?: number): boolean {
  return cursor === since && holder === me;
}

/** The note in the store that says whose turn it is, where the browser has no locks. */
export interface Lease {
  by: number;
  until: number;
}

const LEASE_TIME = 10_000;

/** The note after a tab asks for the turn, or null if another one has it. */
export function takeLease(now: Lease | undefined, me: number, time: number): Lease | null {
  return !now || now.by === me || now.until < time ? { by: me, until: time + LEASE_TIME } : null;
}

/** The note after its tab asks for more time. Null if it lost the turn: also when nobody has it now, others were there in between. */
export function extendLease(now: Lease | undefined, me: number, time: number): Lease | null {
  return now?.by === me ? { by: me, until: time + LEASE_TIME } : null;
}

/**
 * Puts one page of a sync in the copy. `fresh` is the first page of a sync without `since`. The answer has no deletions then,
 * so what is there from a sync that broke off has to go: a part of it can be deleted by now.
 */
export function applyPage(tables: Tables, page: SyncPage, fresh: boolean) {
  if (fresh) tables.clear(false);
  for (const id of page.deleted.documents ?? []) tables.deleteDocument(id);
  for (const kind of ['highlights', 'feeds', 'views'] as const) {
    for (const id of page.deleted[kind] ?? []) tables.deleteRow(kind, id);
  }
  for (const kind of ['feeds', 'views', 'documents', 'highlights'] as const) for (const row of page[kind]) tables.putRow(kind, row);
  if (page.settings) tables.setSettings(page.settings);
  if (page.next === null) tables.setCursor(page.upto);
}

/** What a sync changed. */
export interface Changed {
  /** The whole library came. */
  everything: boolean;
  /** The documents that came, by their ids, and the highlights. */
  documents: string[];
  highlights: { id: string; doc_id: string }[];
  /** Feeds or views changed or were deleted. */
  other: boolean;
  /** What the server says is deleted. A document that is only missing is not: it can have changed between two pages. */
  deleted: { documents: string[]; highlights: string[] };
}

/** What a reader does with its document after a sync. `row` is that of the copy, `shown` the one on the screen. */
export function afterSync(
  id: string,
  changed: Changed,
  row: Pick<Doc, 'rev' | 'content_rev' | 'status' | 'deleted_at'> | null,
  shown: Pick<Doc, 'rev' | 'content_rev' | 'status' | 'deleted_at'>,
): 'close' | 'load' | 'take' | 'nothing' {
  if (changed.deleted.documents.includes(id)) return 'close';
  if (!row) return 'nothing';
  if (row.deleted_at !== null && shown.deleted_at === null && row.rev > shown.rev) return 'close';
  if (shown.status === 'processing') return 'nothing';
  if (row.content_rev > shown.content_rev || (row.status !== shown.status && row.rev >= shown.rev)) return 'load';
  return row.rev >= shown.rev ? 'take' : 'nothing';
}

/** One sync, with all its pages. After an error, the next one starts again from the same cursor. `onReset`: the copy is empty now. */
export async function pull(store: Store, ask: (from: { since?: number; next?: string }) => Promise<SyncAnswer>, onReset = () => {}): Promise<Changed> {
  let resets = 0;
  for (;;) {
    const since = await store.cursor();
    const documents = new Set<string>();
    const highlights: Changed['highlights'] = [];
    const deleted: Changed['deleted'] = { documents: [], highlights: [] };
    let other = false;
    let next: string | undefined;
    let answer: SyncAnswer;
    do {
      answer = await ask(next !== undefined ? { next } : since === null ? {} : { since });
      if (answer.reset) break;
      const page = answer;
      const fresh = next === undefined && since === null;
      const empty = !page.settings && !Object.keys(page.deleted).length && !page.feeds.length && !page.views.length && !page.documents.length && !page.highlights.length;
      other ||= page.feeds.length + page.views.length > 0 || Object.keys(page.deleted).some((kind) => kind === 'feeds' || kind === 'views');
      // Most of the time there is nothing, and then nothing is written.
      if (!empty || fresh || page.upto !== since) await store.write((tables) => applyPage(tables, page, fresh), since);
      deleted.documents.push(...(page.deleted.documents ?? []));
      deleted.highlights.push(...(page.deleted.highlights ?? []));
      for (const d of page.documents) documents.add(d.id);
      for (const { id, doc_id } of page.highlights) highlights.push({ id, doc_id });
      next = page.next ?? undefined;
    } while (next !== undefined);
    if (!answer.reset) return { everything: since === null, documents: [...documents], highlights, other, deleted };
    // Two in a row mean that something is wrong. The loop waits and tries later.
    if (++resets > 1) throw new Error('The server asked twice to start again.');
    await store.write((tables) => tables.clear(true), since);
    onReset();
  }
}

// ---------------------------------------------------------------- content

/** What is kept for reading offline, a choice of the device. */
export type Keep = 'lists' | 'library' | 'nothing';

/** What the copy has of the content of a document, without the text itself. */
export interface Kept {
  id: string;
  content_rev: number;
  /** The user opened it on this device, so it stays whatever the choice is. */
  opened: boolean;
  /** The length of the text. */
  size: number;
  /** The text of a PDF that is on the server, but has no room here (`PDF_TEXTS`). */
  left?: boolean;
  /**
   * What the document has on the server. `files.ts` says which of them are here. Missing if an app from before there were files
   * stored the text: then it comes again.
   */
  files?: DocumentFile[];
}

/** What the plan needs of a document. */
export type PlanRow = Pick<Doc, 'id' | 'deleted_at' | 'category' | 'location' | 'status' | 'content_rev' | 'saved_at' | 'text_size'>;

/** So many bytes of the texts of PDFs a device keeps. One can be as long as a thousand articles, and must not take their room. */
export const PDF_TEXTS = 100 * 1024 * 1024;

const pdfText = (d: PlanRow) => (d.category === 'pdf' ? (d.text_size ?? 0) : 0);
const isStale = (d: PlanRow, has?: Kept) => (d.status === 'ready' || (d.category === 'pdf' && d.status === 'failed')) && (!has?.files || has.content_rev < d.content_rev);

/** The text of a PDF is new, so the plan needs the whole library to know which ones have room. */
export function needsAll(documents: PlanRow[], kept: Kept[]): boolean {
  const have = new Map(kept.map((k) => [k.id, k]));
  return documents.some((d) => pdfText(d) > 0 && d.deleted_at === null && isStale(d, have.get(d.id)));
}

export interface ContentPlan {
  /** Missing or old, the newest documents first. */
  fetch: string[];
  /** Those of `fetch` that come without their text, because there is no room for it. */
  without: string[];
  /** Their text is here and has to go, but not what is known of their files. */
  shorten: string[];
  remove: string[];
}

/** Which content is missing or old, and which has to go. The content of a PDF says also what file there is. That can be open before
 * or without its text being read. `whole`: `documents` are the whole library. Without that, nothing is said about the room for the
 * texts of PDFs. It goes to those in the lists first, then to the archive, and to the newest first. */
export function planContent(documents: PlanRow[], kept: Kept[], keep: Keep, whole = true, room = PDF_TEXTS): ContentPlan {
  const have = new Map(kept.map((k) => [k.id, k]));
  const wanted = documents.filter((d) => {
    if (d.deleted_at !== null) return false;
    if (have.get(d.id)?.opened) return true;
    return d.location !== 'feed' && (keep === 'library' || (keep === 'lists' && d.location !== 'archive'));
  });
  const ids = new Set(wanted.map((d) => d.id));
  wanted.sort((a, b) => Date.parse(b.saved_at) - Date.parse(a.saved_at));
  const outside = new Set<string>();
  if (whole) {
    const later = (d: PlanRow) => Number((d.location === 'archive' || d.location === 'feed') && !have.get(d.id)?.opened);
    for (const d of wanted.filter((d) => pdfText(d) > 0).sort((a, b) => later(a) - later(b))) {
      if (pdfText(d) <= room) room -= pdfText(d);
      else outside.add(d.id);
    }
  }
  const fetch = wanted.filter((d) => isStale(d, have.get(d.id)) || (whole && have.get(d.id)?.left && !outside.has(d.id))).map((d) => d.id);
  const coming = new Set(fetch);
  return {
    fetch,
    without: fetch.filter((id) => outside.has(id)),
    shorten: [...outside].filter((id) => !coming.has(id) && !have.get(id)?.left),
    remove: kept.filter((k) => !ids.has(k.id)).map((k) => k.id),
  };
}

// ---------------------------------------------------------------- reading

/** How far the user read a document without a connection. */
export interface OfflineProgress {
  /** The place of now. Null: the server has it, and only the furthest one waits. */
  progress: number | null;
  /** How far the user read in the same time. It can be less than `progress`. Missing if an app from before there was one stored this. */
  furthest?: number;
  /** What the server had when it was last heard of. */
  base: number;
  /** Both are about the text of the feed, and mean nothing in the full article. */
  feed_text: boolean;
  /** The `content_rev` of the text that both are about. Missing if an app from before it stored this. */
  content_rev?: number;
}

/** What the server and the copy know of the reading of a document. */
type Reading = Pick<Doc, 'reading_progress' | 'furthest_progress'>;

/** How far the user read. A row that was stored before there was a furthest place has only the place of then. */
export const furthestOf = (d: Reading) => d.furthest_progress ?? d.reading_progress;

const furthestWaiting = (p: OfflineProgress) => p.furthest ?? p.progress ?? 0;

/**
 * If a progress from the time without a connection goes to the server, which has `server` now. Not if somebody read further
 * on another device in the meantime: that is newer than what was known here.
 */
export function sendProgress(p: OfflineProgress, server: number): boolean {
  return p.progress !== null && server <= p.base + SAME_PLACE && Math.abs(server - p.progress) > SAME_PLACE;
}

/**
 * What of a progress from the time without a connection goes to the server, or null for nothing. The furthest place goes also
 * when the current one does not: the server keeps the higher one, so it takes nothing from another device. It goes with every
 * current one, because without it the server takes the current one as read.
 */
export function progressToSend(p: OfflineProgress, server: Reading): Partial<Reading> | null {
  const furthest_progress = furthestWaiting(p);
  if (sendProgress(p, server.reading_progress)) return { reading_progress: p.progress!, furthest_progress };
  return furthest_progress > furthestOf(server) ? { furthest_progress } : null;
}

/** The progress that waits after the user read on without a connection. `known` is what the server had, if no place waits yet. */
export function keepReading(old: OfflineProgress | undefined, now: { progress: number; furthest: number } & ShownText, known: number): OfflineProgress {
  const same = old?.feed_text === now.feed_text && old.content_rev === now.content_rev ? old : undefined;
  return { ...now, furthest: Math.max(same ? furthestWaiting(same) : 0, now.furthest), base: same && same.progress !== null ? same.base : known };
}

/** What still waits after the server took a newer place: only a furthest place in the same text that the server does not know. */
export function afterSave(old: OfflineProgress, feed_text: boolean, server: Reading): OfflineProgress | null {
  return old.feed_text === feed_text && furthestWaiting(old) > furthestOf(server) ? { progress: null, furthest: furthestWaiting(old), base: server.reading_progress, feed_text, ...(old.content_rev !== undefined && { content_rev: old.content_rev }) } : null;
}

/** If this is from before a new version took the place of the text of `now`, so that offsets and places of it mean nothing there. */
export const isBeforeText = (old: { content_rev?: number }, now: { replaced_rev?: number | null } | null | undefined) => old.content_rev !== undefined && old.content_rev < (now?.replaced_rev ?? 0);

/** A progress that waits is about the text that the document has now. */
const isAbout = (row: Doc, p: OfflineProgress) => (!p.feed_text || isSummary(row)) && !isBeforeText(p, row);

/** How far the user read here without the server knowing it, or 0. */
export const furthestHere = (row: Doc, p: OfflineProgress | null | undefined) => (p && isAbout(row, p) ? furthestWaiting(p) : 0);

/** Puts a progress that waits on the row of its document. */
export function showReading(row: Doc, p: OfflineProgress | null | undefined) {
  if (!p || !isAbout(row, p)) return;
  row.furthest_progress = Math.max(furthestOf(row), furthestWaiting(p));
  row.reading_progress = p.progress ?? row.reading_progress;
}

/**
 * The highlights of the open document when an answer of the server comes. `touched` are those that the user made, changed or
 * deleted since the request: for these, what is on the screen counts. Gives `shown` itself if nothing is different.
 */
export function mergeHighlights(shown: Highlight[], answer: Highlight[], touched: ReadonlySet<string>): Highlight[] {
  const merged = [...answer.filter((h) => !touched.has(h.id)), ...shown.filter((h) => touched.has(h.id))];
  const text = (list: Highlight[]) => JSON.stringify(list.map((h) => [h.id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset, h.page ?? null]).sort());
  return text(merged) === text(shown) ? shown : merged;
}

/**
 * The document of the reader when an answer of the server comes to an open one. An answer from before the last change here
 * does not undo that change. Its text is taken if it is newer than the one on the screen.
 */
export function mergeDocument(shown: Doc, answer: Doc): Doc {
  if (answer.rev >= shown.rev) return answer;
  if (answer.content_rev <= shown.content_rev && shown.content_html !== undefined) return shown;
  const { content_html, images, content_rev, replaced_rev, status, full_text, pdf_text } = answer;
  return { ...shown, content_html, images, content_rev, replaced_rev, status, full_text, pdf_text };
}

/**
 * If a sync has something for the lists of the app, which show its own changes already. `own` has the documents and the
 * highlights that this client changed, or `true` for a change of more than these.
 */
export function isNews(changed: Changed, own: ReadonlySet<string | true>): boolean {
  if (own.has(true) || changed.everything || changed.other) return true;
  const { documents, highlights, deleted } = changed;
  return [...documents, ...deleted.documents, ...deleted.highlights].some((id) => !own.has(id)) || highlights.some((h) => !own.has(h.id) && !own.has(h.doc_id));
}
