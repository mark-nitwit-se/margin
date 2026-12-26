import type { Draft } from './drafts';
import type { Library } from './lists';
import { extendLease, mayWrite, Superseded, takeLease, type Kept, type Lease, type OfflineProgress, type PlanRow, type Store, type Tables } from './syncrules';
import type { Doc, Highlight, Settings, StoredImage, User } from './types';

/**
 * The local copy of the library in IndexedDB. This is the only file that touches `indexedDB`. Each user of each server has a
 * database of their own. The copy is the library in plain form, so it is deleted when the user signs out (`deleteLocal`).
 *
 * The stores have no indexes for the lists. A list is made from all rows in memory (`lists.ts`): the times come in several
 * forms, so an index would not have their order, and a query of a view needs every row.
 */

/** Increase this with a change of the stores, and say in `upgrade` how to get there. Without that, the copy starts again. */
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

function upgrade(db: IDBDatabase, from: number) {
  // There is no older version that could be kept. What is there goes, and the next sync brings it again.
  if (from > 0) for (const name of Array.from(db.objectStoreNames)) db.deleteObjectStore(name);
  for (const name of ['documents', 'feeds', 'views', 'content', 'kept']) db.createObjectStore(name, { keyPath: 'id' });
  db.createObjectStore('highlights', { keyPath: 'id' }).createIndex('doc_id', 'doc_id');
  db.createObjectStore('meta');
}

/** Can take for ever: another tab with an older version can hold the database, or the browser says nothing. */
function openDatabase(name: string): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    // In some private windows there is no `indexedDB`, and in others the call fails.
    const opening = indexedDB.open(name, VERSION);
    opening.onupgradeneeded = (e) => upgrade(opening.result, e.oldVersion);
    opening.onerror = () => reject(opening.error);
    opening.onsuccess = () => resolve(opening.result);
  });
}

export function deleteLocal(name: string): Promise<void> {
  return new Promise((resolve) => {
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

  static async open(name: string): Promise<LocalStore> {
    try {
      let db: IDBDatabase;
      try {
        db = await openDatabase(name);
      } catch (e) {
        // A newer version of the app was here, or it is damaged.
        if (!(e instanceof DOMException) || !['VersionError', 'AbortError', 'UnknownError'].includes(e.name)) throw e;
        await deleteLocal(name);
        db = await openDatabase(name);
      }
      return new LocalStore(name, db);
    } catch (e) {
      throw new NoStorage('This browser does not let Margin store data. That is so in some private windows.');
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
    return (await request(this.db.transaction('meta').objectStore('meta').get(key))) ?? null;
  }

  async set<K extends keyof Meta>(key: K, value: Meta[K]) {
    const tx = this.db.transaction('meta', 'readwrite');
    tx.objectStore('meta').put(value, key);
    await finished(tx);
  }

  /** Changes a value in one step, so that two tabs do not overwrite each other. */
  async change<K extends keyof Meta>(key: K, change: (value: Meta[K] | null) => Meta[K]) {
    const tx = this.db.transaction('meta', 'readwrite');
    const meta = tx.objectStore('meta');
    const reading = meta.get(key);
    reading.onsuccess = () => meta.put(change(reading.result ?? null), key);
    await finished(tx);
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
