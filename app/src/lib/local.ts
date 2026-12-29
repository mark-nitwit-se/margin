import type { Draft } from './drafts';
import { fileKey, filesOf, toFree, withRoom, type DocumentFile, type FileMark, type FileRow } from './files.ts';
import type { Library } from './lists';
import type { Problem, Queued } from './queue';
import { extendLease, mayWrite, Superseded, takeLease, type Kept, type Lease, type OfflineProgress, type PlanRow, type Store, type Tables } from './syncrules.ts';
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
 * Better: do not increase it. The page comes from the server first, but offline it can be the one before, from the cache of the
 * service worker. The first version of this file deletes the rows of a newer database that it meets. This one opens it as it is,
 * so a newer version has to leave these stores in a form that this one can read, or give what it changes a new name. The files
 * are in a database of their own (`FileStore`) for that reason too.
 *
 * Tried in Chromium on 2026-12-26. The upgrade, with changes, the draft of a note, a problem and reading progress that waited: a
 * build with version 2 opened a database of version 1. All four were there, the rows were gone, and online each change arrived
 * once. In between, the app cannot start without a connection. The way back: this file opened a database of version 2 that has
 * one store more, all rows were there, and the sync went on.
 */
const VERSION = 1;
const PREFIX = 'margin:';

export const localName = (server: string, user: string) => `${PREFIX}${server}:${user}`;

/** The text of a document for the reader. */
export interface LocalContent {
  id: string;
  content_rev: number;
  /** As in the document. Missing in a text from before there was this. */
  replaced_rev?: number | null;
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

/** So long a browser may take to give back the space of a file. */
const FREED = 300;
/** The files can be in a database that does not answer. What counts more waits this long for them to go. */
const FREE_WITHIN = 3000;

/** The browser has no more space for the copy. */
export const isFull = (e: unknown) => (e as { name?: string } | null)?.name === 'QuotaExceededError';

const STORES = ['documents', 'feeds', 'views', 'content', 'kept', 'highlights', 'meta'];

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
      opening.onupgradeneeded = () => opening.transaction!.abort();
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

/** Opens the database of a newer version of the app as it is, if it has what this one needs. Nothing in it is deleted or changed for that. */
function openNewer(name: string): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    // Without a version, it opens as it is.
    const opening = indexedDB.open(name);
    let gone = false;
    opening.onupgradeneeded = () => {
      // Another tab has deleted it by now. This must not leave an empty one.
      gone = true;
      opening.transaction!.abort();
    };
    opening.onerror = () => (gone ? resolve(openVersion(name)) : reject(opening.error));
    opening.onsuccess = () => {
      const db = opening.result;
      if (STORES.every((store) => db.objectStoreNames.contains(store))) return resolve(db);
      db.close();
      reject(new NoStorage('A newer version of Margin made the copy on this device. Reload this page when you are online, to get that version.'));
    };
  });
}

/** Can take for ever: another tab with an older version can hold the database, or the browser says nothing. */
async function openDatabase(name: string): Promise<IDBDatabase> {
  try {
    return await openVersion(name);
  } catch (e) {
    if ((e as Error).name !== 'VersionError') throw e;
    return openNewer(name);
  }
}

function openVersion(name: string): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    // In some private windows there is no `indexedDB`, and in others the call fails.
    const opening = indexedDB.open(name, VERSION);
    opening.onupgradeneeded = (e) => upgrade(opening.result, opening.transaction!, e.oldVersion);
    opening.onerror = () => reject(opening.error);
    opening.onsuccess = () => resolve(opening.result);
  });
}

function deleteDatabase(name: string): Promise<void> {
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

/** Deletes a copy, with its files. It waits only for the copy itself if `files` is false. */
export async function deleteLocal(name: string, files = true): Promise<void> {
  try {
    localStorage.removeItem(waitsKey(name));
  } catch {
    // There is none.
  }
  const gone = [deleteDatabase(name), deleteDatabase(filesName(name))];
  await (files ? Promise.all(gone) : gone[0]);
}

/**
 * Deletes the copies of other users and servers. One can be left if the browser was closed during a sign-out. `keep` is asked
 * after the list of the browser came: somebody can have signed in by then, also in another tab.
 */
export async function deleteOthers(keep: (name: string) => boolean) {
  try {
    const names = (await indexedDB.databases()).flatMap(({ name }) => (name?.startsWith(PREFIX) ? [name.endsWith(FILES) ? name.slice(0, -FILES.length) : name] : []));
    for (const name of new Set(names)) if (!keep(name)) deleteLocal(name);
  } catch {
    // Not every browser has the list.
  }
}

/** The database of the files of a copy. An older version of the app deletes it at its start, because it does not know the name. */
const filesName = (name: string) => `${name}${FILES}`;
const FILES = ':files';

/**
 * The PDFs and images: `files` has their content, and `marks` what is known of them. They have a database of their own, so that
 * a large one that is being written does not hold up a change of the user or a sync. The price: nothing deletes a file together
 * with its document. A file without a document is one that the next plan deletes (`planFiles`), and a plan comes after each
 * deletion and at each start.
 *
 * All of it can come again from the server, so a problem here is never one of the copy.
 */
class FileStore {
  private name: string;
  private opening: Promise<IDBDatabase> | null = null;
  private closed = false;

  constructor(name: string) {
    this.name = name;
  }

  private open(): Promise<IDBDatabase> {
    if (this.closed) return Promise.reject(new Error('The copy is closed.'));
    if (this.opening) return this.opening;
    const open = () =>
      new Promise<IDBDatabase>((resolve, reject) => {
        const opening = indexedDB.open(this.name, 1);
        opening.onupgradeneeded = () => {
          opening.result.createObjectStore('files');
          opening.result.createObjectStore('marks', { keyPath: 'key' });
        };
        opening.onerror = () => reject(opening.error);
        opening.onsuccess = () => resolve(opening.result);
      });
    const mine = open()
      .catch(async (e) => {
        // The browser says that it does not work also of a disk that is busy for a moment.
        await new Promise((go) => setTimeout(go, 500));
        if (this.closed || isFull(e)) throw e;
        return open().catch(async (e) => {
          if (this.closed) throw e;
          // Damaged, or of a version that nobody knows.
          await deleteDatabase(this.name);
          if (this.closed) throw e;
          return open();
        });
      })
      .then((db) => {
        // Another tab deletes it. The next call makes a new one.
        const gone = () => {
          db.close();
          if (this.opening === mine) this.opening = null;
        };
        db.onversionchange = db.onclose = gone;
        if (this.closed) gone();
        return db;
      });
    this.opening = mine;
    mine.catch(() => this.opening === mine && (this.opening = null));
    return mine;
  }

  close() {
    this.closed = true;
    this.opening?.then((db) => db.close(), () => {});
    this.opening = null;
  }

  async marks(): Promise<FileMark[]> {
    return request((await this.open()).transaction('marks').objectStore('marks').getAll());
  }

  async get(key: string): Promise<{ blob: Blob; mark: FileMark } | null> {
    const tx = (await this.open()).transaction(['files', 'marks']);
    const [blob, mark] = await Promise.all([request(tx.objectStore('files').get(key)), request(tx.objectStore('marks').get(key))]);
    return blob && mark ? { blob, mark } : null;
  }

  private async change(run: (files: IDBObjectStore, marks: IDBObjectStore) => void) {
    const tx = (await this.open()).transaction(['files', 'marks'], 'readwrite');
    run(tx.objectStore('files'), tx.objectStore('marks'));
    await finished(tx);
  }

  put = (files: { mark: FileMark; blob: Blob }[]) =>
    this.change((content, marks) =>
      files.forEach(({ mark, blob }) => {
        content.put(blob, mark.key);
        marks.put(mark);
      }),
    );

  drop = (keys: string[]) => this.change((...stores) => stores.forEach((store) => keys.forEach((key) => store.delete(key))));

  clear = () => this.change((...stores) => stores.forEach((store) => store.clear()));
}

/** How many rows the plan reads at a time. */
const PLAN_PART = 1000;

export class LocalStore implements Store {
  readonly name: string;
  private db: IDBDatabase;
  private files: FileStore;
  /** Set when the database is gone: this tab closed it, or another one deletes it. */
  closed = false;
  onclosed = () => {};
  /** Files went, because there was no space for something that counts more. */
  onsqueezed = () => {};
  /** The document on the screen. Its files are not the ones that go. */
  reading: () => string | null = () => null;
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
    this.files = new FileStore(filesName(name));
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
        if (!(e instanceof DOMException) || !['AbortError', 'UnknownError'].includes(e.name)) throw e;
        // It is damaged.
        own = await rescue(name);
        waited = waitingIn(name).length > 0;
        await deleteLocal(name, false);
        db = await openDatabase(name);
      }
      const store = new LocalStore(name, db);
      const inMemory = !(await store.putOwn(own ?? {}));
      // The note about it can be missing, or from another time.
      for (const key of OWN) noteWaiting(name, key, !isEmpty(await store.get(key)));
      return { store, lost: !own && waited, inMemory };
    } catch (e) {
      if (e instanceof NoStorage) throw e;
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
    this.files.close();
    this.end();
  }

  cursor(): Promise<number | null> {
    return this.get('cursor');
  }

  async get<K extends keyof Meta>(key: K): Promise<Meta[K] | null> {
    if (key in this.memory) return this.memory[key as Own] as Meta[K];
    return (await request(this.db.transaction('meta').objectStore('meta').get(key))) ?? null;
  }

  /** For everything but files, which make room for it. */
  private withRoom<T>(write: () => Promise<T>): Promise<T> {
    const drop = async () => {
      const keys = toFree(await this.files.marks(), this.reading());
      if (keys.length) await this.dropFiles(keys);
      return keys.length > 0;
    };
    const free = async () => {
      const late = new Promise<boolean>((go) => setTimeout(() => go(false), FREE_WITHIN));
      const freed = await Promise.race([drop(), late]).catch(() => false);
      if (freed) this.onsqueezed();
      return freed;
    };
    return withRoom(write, isFull, free, () => new Promise((go) => setTimeout(go, FREED)));
  }

  async set<K extends keyof Meta>(key: K, value: Meta[K]) {
    await this.withRoom(async () => {
      const tx = this.db.transaction('meta', 'readwrite');
      tx.objectStore('meta').put(value, key);
      await finished(tx);
    });
    noteWaiting(this.name, key, !isEmpty(value));
  }

  /** Changes a value in one step, so that two tabs do not overwrite each other. Gives the new value. */
  async change<K extends keyof Meta>(key: K, change: (value: Meta[K] | null) => Meta[K]): Promise<Meta[K]> {
    let stored: Meta[K] | null = null;
    let next: Meta[K];
    const old = () => (key in this.memory ? (this.memory[key as Own] as Meta[K]) : stored);
    try {
      await this.withRoom(async () => {
        const tx = this.db.transaction('meta', 'readwrite');
        const meta = tx.objectStore('meta');
        const reading = meta.get(key);
        reading.onsuccess = () => {
          stored = reading.result ?? null;
          meta.put((next = change(old())), key);
        };
        await finished(tx);
      });
      delete this.memory[key as Own];
    } catch (e) {
      // The memory has the only one, so it has to have the change too.
      if (!(key in this.memory) || this.closed) throw e;
      this.memory[key as Own] = next = change(old());
    }
    noteWaiting(this.name, key, !isEmpty(next!));
    return next!;
  }

  write(change: (tables: Tables) => void, since: number | null): Promise<void> {
    return this.withRoom(() => this.writeOnce(change, since));
  }

  private async writeOnce(change: (tables: Tables) => void, since: number | null) {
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
      for (const { id, deleted_at, category, location, status, content_rev, saved_at, text_size } of part) documents.push({ id, deleted_at, category, location, status, content_rev, saved_at, text_size });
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

  /**
   * Stores texts, and which files their documents have. A text that the user opened before stays one that is always kept. Gives
   * true if a document has other files than before, so that they need a new plan. `known`: the server did not say which file a PDF has,
   * so it stays the one that is known here. If there is none, the next plan of the texts asks. `left`: the server has a text, but there
   * is no room for it here.
   */
  putContent(contents: { content: LocalContent; file?: { size: number | null; hash: string | null } | null | 'known'; left?: boolean }[], opened: boolean): Promise<boolean> {
    return this.withRoom(() => this.putContentOnce(contents.map(({ content, file, left }) => ({ content, left, files: file === 'known' ? null : filesOf(content.images, file) })), opened));
  }

  private async putContentOnce(contents: { content: LocalContent; files: DocumentFile[] | null; left?: boolean }[], opened: boolean) {
    const tx = this.db.transaction(['content', 'kept'], 'readwrite');
    const kept = tx.objectStore('kept');
    let changed = false;
    for (const { content: c, files: told, left } of contents) {
      const reading = kept.get(c.id);
      reading.onsuccess = () => {
        const old: Kept | undefined = reading.result;
        // A new text can come with a new file.
        const files = told ?? (old?.content_rev === c.content_rev ? old.files : undefined);
        // The user opened the document while this was on its way, and the text is here.
        const has = left && old?.content_rev === c.content_rev && old.size > 0;
        // An answer that was slow can be older than what is here.
        if (!has && (!old || old.content_rev <= c.content_rev)) tx.objectStore('content').put(c);
        const now: Pick<Kept, 'content_rev' | 'size' | 'files' | 'left'> =
          old && old.content_rev > c.content_rev ? old : { content_rev: c.content_rev, size: has ? old.size : c.content_html.length, files, ...(left && !has && { left }) };
        const names = (of?: DocumentFile[]) => of?.map((f) => `${f.name} ${f.hash}`).join();
        changed ||= names(now.files) !== names(old?.files ?? []);
        kept.put({ id: c.id, content_rev: now.content_rev, size: now.size, files: now.files, opened: opened || !!old?.opened, ...(now.left && { left: true }) } satisfies Kept);
      };
    }
    await finished(tx);
    return changed;
  }

  async dropContent(ids: string[]) {
    const tx = this.db.transaction(['content', 'kept'], 'readwrite');
    for (const id of ids) for (const name of ['content', 'kept']) tx.objectStore(name).delete(id);
    await finished(tx);
  }

  /** There is no room for the texts of these PDFs any more. */
  async shorten(ids: string[]) {
    const tx = this.db.transaction(['content', 'kept'], 'readwrite');
    for (const id of ids) {
      for (const name of ['content', 'kept'] as const) {
        const store = tx.objectStore(name);
        const reading = store.get(id);
        reading.onsuccess = () => reading.result && store.put(name === 'content' ? { ...reading.result, content_html: '' } : ({ ...reading.result, size: 0, left: true } satisfies Kept));
      }
    }
    await finished(tx);
  }

  /** The user opened a document without a text of its own, a PDF. The next plan finds out what file it has. */
  async markOpened(id: string) {
    const tx = this.db.transaction('kept', 'readwrite');
    const kept = tx.objectStore('kept');
    const reading: IDBRequest<Kept | undefined> = kept.get(id);
    reading.onsuccess = () => reading.result?.opened || kept.put({ ...(reading.result ?? { id, content_rev: -1, size: 0, files: [] }), opened: true } satisfies Kept);
    await finished(tx);
  }

  // -------------------------------------------------------------- files

  /** What the plan of the files needs, of all documents that are kept. In parts, like `plan`. */
  async filePlan(): Promise<{ rows: FileRow[]; marks: FileMark[] }> {
    const [kept, marks] = await Promise.all([this.kept(), this.files.marks()]);
    // One whose content was not looked at yet has files that nobody knows of.
    const some = kept.filter((k) => !k.files || k.files.length || k.content_rev < 0);
    const rows: FileRow[] = [];
    for (let i = 0; i < some.length; i += PLAN_PART) {
      const store = this.db.transaction('documents').objectStore('documents');
      const part = some.slice(i, i + PLAN_PART);
      const documents: (Doc | undefined)[] = await Promise.all(part.map((k) => request(store.get(k.id))));
      part.forEach(({ id, content_rev, files = [] }, n) => {
        const d = documents[n];
        // A row is missing only while the rows come again.
        const time = d && part[n].files && content_rev >= 0 ? Math.max(Date.parse(d.saved_at) || 0, Date.parse(d.last_opened_at ?? '') || 0) : null;
        rows.push({ id, content_rev, files, time });
      });
      await new Promise((go) => setTimeout(go));
    }
    return { rows, marks };
  }

  /** A file with what is known of it, and what its document has on the server. */
  async file(doc: string, name: string) {
    const [found, kept] = await Promise.all([this.files.get(fileKey(doc, name)), request<Kept | undefined>(this.db.transaction('kept').objectStore('kept').get(doc))]);
    return found && { ...found, file: kept?.files?.find((f) => f.name === name), content_rev: kept?.content_rev ?? null };
  }

  /** Stores files. One whose document is not kept any more is left out: that can change while the file is on its way. */
  async putFiles(files: { mark: FileMark; blob: Blob }[]) {
    const kept = this.db.transaction('kept').objectStore('kept');
    const there = await Promise.all(files.map((f) => request(kept.getKey(f.mark.doc))));
    await this.files.put(files.filter((_, i) => there[i] !== undefined));
  }

  dropFiles = (keys: string[]) => this.files.drop(keys);
  clearFiles = () => this.files.clear();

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
