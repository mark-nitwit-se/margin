import type { Draft } from './drafts';
import type { Library } from './lists';
import type { Problem, Queued } from './queue';
import { extendLease, mayWrite, Superseded, takeLease, type Kept, type Lease, type OfflineProgress, type PlanRow, type Store, type Tables } from './syncrules';
import type { Doc, Highlight, Settings, StoredImage, User } from './types';

/**
 * The local copy of the library in IndexedDB. This is the only file that touches `indexedDB`. Each user of each server has a
 * database of their own. The copy is the library in plain form, so it is deleted when the user signs out (`deleteLocal`).
 *
 * The stores have no indexes for the lists. A list is made from all rows in memory (`lists.ts`): the times come in several
 * forms, so an index would not have their order, and a query of a view needs every row.
 */

/**
 * Increase this with a change of the stores, and say in `upgrade` how to get there. Without that, the copy starts again. What only
 * this device has stays in any case: see `OWN`.
 *
 * Tried in Chromium on 2026-12-26, with changes, the draft of a note, a problem and reading progress that waited: a build with
 * version 2 opened a database of version 1, and this build then opened the one of version 2. All four were there both times, the
 * rows were gone, and online each change arrived once. In between, the app cannot start without a connection.
 */
const VERSION = 1;
const PREFIX = 'margin:';

export const localName = (server: string, user: string) => `${PREFIX}${server}:${user}`;

/** The text of a document for the reader. */
export interface LocalContent {
  id: string;
  content_rev: number;
  content_html: string;
  images: StoredImage[];
}

/** Single values, by their key. */
interface Meta {
  cursor: number;
  settings: Partial<Settings>;
  user: User;
  /** The time of the last sync that worked. */
  syncedAt: number;
  /** By the id of the document. */
  progress: Record<string, OfflineProgress>;
  /** The browser was asked to keep the storage. */
  asked: boolean;
  /** Notes that the user wrote and the server does not have, by `noteKey`. */
  drafts: Record<string, Draft>;
  /** The changes that wait for the server, in the order in which the user made them. */
  queue: Queued[];
  /** Changes that the server refused, until the user has read of them. */
  problems: Problem[];
}

/**
 * What the server does not have: a new start of the copy must never drop it without a word. A new version of the app that changes
 * how one of these looks has to read the old form too.
 */
const OWN = ['queue', 'drafts', 'problems', 'progress'] as const;

type Own = (typeof OWN)[number];

/**
 * Says outside of the database that something of the user waits in it. If nobody can read the database any more, this is the only
 * way to know if something is lost. It has no text of the user.
 */
const waitsKey = (name: string) => `margin.waits:${name}`;
const isEmpty = (value: unknown) => !Object.keys(value ?? {}).length;

function waitingIn(name: string): string[] {
  try {
    return (localStorage.getItem(waitsKey(name)) ?? '').split(',').filter(Boolean);
  } catch {
    return [];
  }
}

function noteWaiting(name: string, key: string, waits: boolean) {
  if (!(OWN as readonly string[]).includes(key)) return;
  const old = waitingIn(name);
  if (old.includes(key) === waits) return;
  const now = waits ? [...old, key] : old.filter((k) => k !== key);
  try {
    if (now.length) localStorage.setItem(waitsKey(name), now.join(','));
    else localStorage.removeItem(waitsKey(name));
  } catch {
    // Then a damaged database can lose something without a word.
  }
}

/** The key of a draft: the note of a document, or that of a highlight. */
export const noteKey = (kind: 'document' | 'highlight', id: string) => `${kind}:${id}`;

/** Why there is no copy, in words for the user. */
export class NoStorage extends Error {}

const request = <T>(r: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    r.onsuccess = () => resolve(r.result);
    r.onerror = () => reject(r.error);
  });

/** Ends when everything of the transaction is stored. A full disk shows up here only: `error` before `abort` does not say why yet. */
const finished = (tx: IDBTransaction) =>
  new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onabort = () => reject(tx.error ?? new Error('The browser did not store the copy.'));
  });

/** The browser has no more space for the copy. */
export const isFull = (e: unknown) => (e as { name?: string } | null)?.name === 'QuotaExceededError';

function upgrade(db: IDBDatabase, tx: IDBTransaction, from: number) {
  // The rows of an older version go, and the next sync brings them again. In `meta`, what only this device has stays.
  for (const name of from > 0 ? Array.from(db.objectStoreNames) : []) if (name !== 'meta') db.deleteObjectStore(name);
  for (const name of ['documents', 'feeds', 'views', 'content', 'kept']) db.createObjectStore(name, { keyPath: 'id' });
  db.createObjectStore('highlights', { keyPath: 'id' }).createIndex('doc_id', 'doc_id');
  if (!db.objectStoreNames.contains('meta')) return void db.createObjectStore('meta');
  const meta = tx.objectStore('meta');
  const keys = meta.getAllKeys();
  keys.onsuccess = () => keys.result.forEach((key) => (OWN as readonly IDBValidKey[]).includes(key) || meta.delete(key));
}

/** Reads what only this device has from a database that this version cannot use. Null if nobody can read it. */
async function rescue(name: string): Promise<Partial<Meta> | null> {
  try {
    const db = await new Promise<IDBDatabase>((resolve, reject) => {
      // Without a version, it opens as it is.
      const opening = indexedDB.open(name);
      opening.onerror = () => reject(opening.error);
      opening.onsuccess = () => resolve(opening.result);
    });
    try {
      const meta = db.transaction('meta').objectStore('meta');
      const values = await Promise.all(OWN.map(async (key) => [key, await request(meta.get(key))]));
      return Object.fromEntries(values.filter(([, value]) => value !== undefined));
    } finally {
      db.close();
    }
  } catch {
    return null;
  }
}

/** Can take for ever: another tab with an older version can hold the database, or the browser says nothing. */
function openDatabase(name: string): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    // In some private windows there is no `indexedDB`, and in others the call fails.
    const opening = indexedDB.open(name, VERSION);
    opening.onupgradeneeded = (e) => upgrade(opening.result, opening.transaction!, e.oldVersion);
    opening.onerror = () => reject(opening.error);
    opening.onsuccess = () => resolve(opening.result);
  });
}

export function deleteLocal(name: string): Promise<void> {
  return new Promise((resolve) => {
    try {
      localStorage.removeItem(waitsKey(name));
    } catch {
      // There is none.
    }
    try {
      const deleting = indexedDB.deleteDatabase(name);
      // `blocked` only means that it waits for another tab to close it.
      deleting.onsuccess = deleting.onerror = () => resolve();
    } catch {
      resolve();
    }
  });
}

/**
 * Deletes the copies of other users and servers. One can be left if the browser was closed during a sign-out. `keep` is asked
 * after the list of the browser came: somebody can have signed in by then, also in another tab.
 */
export async function deleteOthers(keep: (name: string) => boolean) {
  try {
    for (const { name } of await indexedDB.databases()) if (name?.startsWith(PREFIX) && !keep(name)) deleteLocal(name);
  } catch {
    // Not every browser has the list.
  }
}

/** How many rows the plan reads at a time. */
const PLAN_PART = 1000;

export class LocalStore implements Store {
  readonly name: string;
  private db: IDBDatabase;
  /** Set when the database is gone: this tab closed it, or another one deletes it. */
  closed = false;
  onclosed = () => {};
  /** Ends what runs in `exclusive` when the store closes, so that a request that hangs does not keep the turn. */
  private end = () => {};
  private ended = new Promise<never>((_, reject) => (this.end = () => reject(new Error('The copy is closed.'))));
  /** Who this tab is in the notes of `exclusive`, by what it does. Only where the browser has no locks. */
  private holds = new Map<string, number>();

  /** What only this device has and the browser did not store. Then it is here until the tab closes. */
  private memory: Partial<Record<Own, unknown>> = {};

  private constructor(name: string, db: IDBDatabase) {
    this.name = name;
    this.db = db;
    this.ended.catch(() => {});
    const gone = () => {
      if (this.closed) return;
      this.close();
      this.onclosed();
    };
    // Another tab deletes it after a sign-out, or needs a newer version of it.
    db.onversionchange = gone;
    db.onclose = gone;
  }

  /** `lost`: the database was damaged, and something of the user waited in it. `inMemory`: that is only in this tab now. */
  static async open(name: string): Promise<{ store: LocalStore; lost: boolean; inMemory: boolean }> {
    try {
      let db: IDBDatabase;
      let own: Partial<Meta> | null = {};
      let waited = false;
      try {
        db = await openDatabase(name).catch(async (e) => {
          // The browser says this also of a disk that is busy or was full for a moment.
          if (!(e instanceof DOMException) || e.name !== 'UnknownError') throw e;
          await new Promise((go) => setTimeout(go, 500));
          return openDatabase(name);
        });
      } catch (e) {
        // A newer version of the app was here, or it is damaged.
        if (!(e instanceof DOMException) || !['VersionError', 'AbortError', 'UnknownError'].includes(e.name)) throw e;
        own = await rescue(name);
        waited = waitingIn(name).length > 0;
        await deleteLocal(name);
        db = await openDatabase(name);
      }
      const store = new LocalStore(name, db);
      const inMemory = !(await store.putOwn(own ?? {}));
      // The note about it can be missing, or from another time.
      for (const key of OWN) noteWaiting(name, key, !isEmpty(await store.get(key)));
      return { store, lost: !own && waited, inMemory };
    } catch (e) {
      throw new NoStorage('This browser does not let Margin store data. That is so in some private windows.');
    }
  }

  /** Stores what was rescued, all of it or nothing. Gives false if only the memory has it. */
  private async putOwn(own: Partial<Meta>): Promise<boolean> {
    const all = Object.entries(own).filter(([, value]) => !isEmpty(value));
    if (!all.length) return true;
    try {
      const tx = this.db.transaction('meta', 'readwrite');
      for (const [key, value] of all) tx.objectStore('meta').put(value, key);
      await finished(tx);
      for (const [key] of all) noteWaiting(this.name, key, true);
      return true;
    } catch {
      this.memory = Object.fromEntries(all);
      return false;
    }
  }

  close() {
    this.closed = true;
    this.db.close();
    this.end();
  }

  cursor(): Promise<number | null> {
    return this.get('cursor');
  }

  async get<K extends keyof Meta>(key: K): Promise<Meta[K] | null> {
    if (key in this.memory) return this.memory[key as Own] as Meta[K];
    return (await request(this.db.transaction('meta').objectStore('meta').get(key))) ?? null;
  }

  async set<K extends keyof Meta>(key: K, value: Meta[K]) {
    const tx = this.db.transaction('meta', 'readwrite');
    tx.objectStore('meta').put(value, key);
    await finished(tx);
    noteWaiting(this.name, key, !isEmpty(value));
  }

  /** Changes a value in one step, so that two tabs do not overwrite each other. Gives the new value. */
  async change<K extends keyof Meta>(key: K, change: (value: Meta[K] | null) => Meta[K]): Promise<Meta[K]> {
    const tx = this.db.transaction('meta', 'readwrite');
    const meta = tx.objectStore('meta');
    const reading = meta.get(key);
    let next: Meta[K];
    const old = () => (key in this.memory ? (this.memory[key as Own] as Meta[K]) : (reading.result ?? null));
    reading.onsuccess = () => meta.put((next = change(old())), key);
    try {
      await finished(tx);
      delete this.memory[key as Own];
    } catch (e) {
      // The memory has the only one, so it has to have the change too.
      if (!(key in this.memory) || this.closed) throw e;
      this.memory[key as Own] = next = change(old());
    }
    noteWaiting(this.name, key, !isEmpty(next!));
    return next!;
  }

  async write(change: (tables: Tables) => void, since: number | null) {
    const tx = this.db.transaction(['documents', 'highlights', 'feeds', 'views', 'content', 'kept', 'meta'], 'readwrite');
    const done = finished(tx);
    const store = (name: string) => tx.objectStore(name);
    /** A deletion of the highlights of a document ends after the rows of this write are in. These stay. */
    const highlights = new Set<IDBValidKey>();
    const tables: Tables = {
      clear(all) {
        for (const name of ['documents', 'highlights', 'feeds', 'views']) store(name).clear();
        if (!all) return;
        store('content').clear();
        store('kept').clear();
        store('meta').delete('cursor');
      },
      deleteDocument(id) {
        for (const name of ['documents', 'content', 'kept']) store(name).delete(id);
        const keys = store('highlights').index('doc_id').getAllKeys(id);
        keys.onsuccess = () => keys.result.forEach((key) => highlights.has(key) || store('highlights').delete(key));
      },
      deleteRow: (kind, id) => void store(kind).delete(id),
      putRow(kind, row) {
        if (kind === 'highlights') highlights.add(row.id);
        store(kind).put(row);
      },
      setSettings: (settings) => void store('meta').put(settings, 'settings'),
      setCursor: (upto) => void store('meta').put(upto, 'cursor'),
    };
    let problem: unknown;
    const cursor = store('meta').get('cursor');
    // Requests end in their order, so the cursor is there too.
    const lease: IDBRequest<Lease | undefined> = store('meta').get('lock:sync');
    lease.onsuccess = () => {
      try {
        const me = this.holds.get('sync');
        if (!mayWrite(cursor.result ?? null, since, me === undefined ? undefined : lease.result?.by, me)) throw new Superseded('Another tab brought the copy up to date.');
        change(tables);
      } catch (e) {
        problem = e;
        tx.abort();
      }
    };
    try {
      await done;
    } catch (e) {
      throw problem ?? e;
    }
  }

  /** All rows, from one moment. */
  async library(): Promise<Library> {
    const tx = this.db.transaction(['documents', 'highlights', 'feeds', 'views']);
    const all = (name: string) => request(tx.objectStore(name).getAll());
    const [documents, highlights, feeds, views] = await Promise.all([all('documents'), all('highlights'), all('feeds'), all('views')]);
    return { documents, highlights, feeds, views };
  }

  /** These documents and highlights, and all feeds and views, from one moment. An id that is not there gives nothing. */
  async rows(documents: string[], highlights: string[]): Promise<Library> {
    const tx = this.db.transaction(['documents', 'highlights', 'feeds', 'views']);
    const some = async (name: string, ids: string[]) => (await Promise.all(ids.map((id) => request(tx.objectStore(name).get(id))))).filter((row) => row !== undefined);
    const [d, h, feeds, views] = await Promise.all([some('documents', documents), some('highlights', highlights), request(tx.objectStore('feeds').getAll()), request(tx.objectStore('views').getAll())]);
    return { documents: d, highlights: h, feeds, views };
  }

  /**
   * What the plan of the texts needs, of all documents, or of these. All of a large library at once would hold up the page, so
   * it comes in parts. A row that changes in between comes with the next plan.
   */
  async plan(ids: string[] | null): Promise<{ documents: PlanRow[]; kept: Kept[] }> {
    if (ids) {
      const tx = this.db.transaction(['documents', 'kept']);
      const some = async (name: string) => (await Promise.all(ids.map((id) => request(tx.objectStore(name).get(id))))).filter((row) => row !== undefined);
      const [documents, kept] = await Promise.all([some('documents'), some('kept')]);
      return { documents, kept };
    }
    const kept = await this.kept();
    const documents: PlanRow[] = [];
    let after: IDBKeyRange | undefined;
    for (;;) {
      const part: Doc[] = await request(this.db.transaction('documents').objectStore('documents').getAll(after, PLAN_PART));
      for (const { id, deleted_at, category, location, status, content_rev, saved_at } of part) documents.push({ id, deleted_at, category, location, status, content_rev, saved_at });
      if (part.length < PLAN_PART) return { documents, kept };
      after = IDBKeyRange.lowerBound(part[part.length - 1].id, true);
      await new Promise((go) => setTimeout(go));
    }
  }

  /** The documents of these highlights, as far as they are here. */
  async documentsOf(highlights: string[]): Promise<string[]> {
    const store = this.db.transaction('highlights').objectStore('highlights');
    return (await Promise.all(highlights.map((id) => request<Highlight | undefined>(store.get(id))))).flatMap((h) => (h ? [h.doc_id] : []));
  }

  /** The row of a document, or null. */
  async document(id: string): Promise<Doc | null> {
    return (await request(this.db.transaction('documents').objectStore('documents').get(id))) ?? null;
  }

  /** What the reader needs of one document, from one moment. */
  async forReader(id: string): Promise<{ row: Doc | null; content: LocalContent | null; highlights: Highlight[]; progress: OfflineProgress | null }> {
    const tx = this.db.transaction(['documents', 'content', 'highlights', 'meta']);
    const [row, content, highlights, progress] = await Promise.all([
      request(tx.objectStore('documents').get(id)),
      request(tx.objectStore('content').get(id)),
      request(tx.objectStore('highlights').index('doc_id').getAll(id)),
      request(tx.objectStore('meta').get('progress')),
    ]);
    return { row: row ?? null, content: content ?? null, highlights, progress: progress?.[id] ?? null };
  }

  kept(): Promise<Kept[]> {
    return request(this.db.transaction('kept').objectStore('kept').getAll());
  }

  /** Stores texts. A text that the user opened before stays one that is always kept. */
  async putContent(contents: LocalContent[], opened: boolean) {
    const tx = this.db.transaction(['content', 'kept'], 'readwrite');
    const kept = tx.objectStore('kept');
    for (const c of contents) {
      const reading = kept.get(c.id);
      reading.onsuccess = () => {
        const old: Kept | undefined = reading.result;
        // An answer that was slow can be older than what is here.
        if (!old || old.content_rev <= c.content_rev) tx.objectStore('content').put(c);
        const { content_rev, size } = old && old.content_rev > c.content_rev ? old : { content_rev: c.content_rev, size: c.content_html.length };
        kept.put({ id: c.id, content_rev, size, opened: opened || !!old?.opened } satisfies Kept);
      };
    }
    await finished(tx);
  }

  async dropContent(ids: string[]) {
    const tx = this.db.transaction(['content', 'kept'], 'readwrite');
    for (const id of ids) for (const name of ['content', 'kept']) tx.objectStore(name).delete(id);
    await finished(tx);
  }

  // -------------------------------------------------------------- one tab at a time

  /**
   * Runs something that only one tab may do at a time. Gives false, without running it, if another tab does it just now. Fails
   * when the store closes, also while a request of `run` hangs.
   */
  async exclusive(what: string, run: () => Promise<void>): Promise<boolean> {
    // Only there with https and on localhost.
    if (navigator.locks) {
      return navigator.locks.request(`${this.name}:${what}`, { ifAvailable: true }, async (lock) => {
        if (lock) await Promise.race([run(), this.ended]);
        return !!lock;
      });
    }
    const [key, me] = [`lock:${what}`, Math.random()];
    /** Changes the note in one step. A tab that was closed lets go by itself, after some seconds. */
    const note = (change: (now: Lease | undefined, me: number, time: number) => Lease | null) =>
      new Promise<boolean>((resolve, reject) => {
        const meta = this.db.transaction('meta', 'readwrite').objectStore('meta');
        const reading = meta.get(key);
        reading.onerror = () => reject(reading.error);
        reading.onsuccess = () => {
          const next = change(reading.result, me, Date.now());
          if (next) meta.put(next, key);
          resolve(!!next);
        };
      });
    if (!(await note(takeLease))) return false;
    this.holds.set(what, me);
    const holding = setInterval(() => note(extendLease).catch(() => {}), 4000);
    try {
      await Promise.race([run(), this.ended]);
    } finally {
      clearInterval(holding);
      this.holds.delete(what);
      if (!this.closed) {
        const meta = this.db.transaction('meta', 'readwrite').objectStore('meta');
        const reading = meta.get(key);
        // By now it can be the one of another tab.
        reading.onsuccess = () => reading.result?.by === me && meta.delete(key);
      }
    }
    return true;
  }
}
