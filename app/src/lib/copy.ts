import { SvelteMap } from 'svelte/reactivity';
import { unsaved, type Draft } from './drafts';
import * as lists from './lists';
import { deleteLocal, deleteOthers, localName, LocalStore, noteKey, type LocalContent } from './local';
import type { Changed } from './syncrules';
import type { Doc, Highlight, ListParams, User } from './types';

/**
 * The local copy of the user who is signed in: the open store, and the answers that it gives when the server cannot. The
 * loop in `sync.svelte.ts` fills it.
 */

/** Something is not in the copy. The message is for the user. */
export class NotHere extends Error {
  readonly title: string;
  constructor(title: string, message: string) {
    super(message);
    this.title = title;
  }
}

/** How long a start waits for the browser to open the copy. Without an answer, the app goes on, and takes the copy when it comes. */
const SOON = 1000;
/** After this time, Settings says that the copy does not open. */
const LATE = 4000;
/** A sync with more changed rows than this makes the next offline answer read all rows again. */
const MANY = 2000;

const after = (ms: number) => new Promise<void>((go) => setTimeout(go, ms));

class Copy {
  store: LocalStore | null = null;
  /** Why this device keeps no copy. */
  problem = '';
  /** A sync came to its end once, so the copy has the whole library. */
  ready = false;
  /** The store closed because another tab deleted it. */
  onLost = () => {};
  /** `problem` changed. */
  onProblem = () => {};
  /** If the copy with this name is that of the session that this browser has now, also from another tab. */
  inUse = (_name: string) => false;
  /** Notes that the server does not have, or did not confirm yet, by `noteKey`. They stay in their fields, also after a restart if there is a copy. */
  readonly drafts = new SvelteMap<string, Draft>();
  /** The texts of the drafts that are on their way just now. */
  readonly sending = new SvelteMap<string, string>();
  /** Ends when the copy is open or cannot be, but at the latest after a second. */
  soon: Promise<unknown> = Promise.resolve();
  /** The database of the user, also while it opens. */
  private name = '';
  private opening: Promise<void> = Promise.resolve();
  private rows: Promise<lists.Library> | null = null;
  private epoch = 0;
  /** Ends when the copy of the user before is gone. */
  private forgetting: Promise<unknown> = Promise.resolve();
  /** The reading progress of documents that the server is known to have. It can be newer than the row in the copy. */
  private known = new Map<string, number>();

  /** Opens the copy of a user. It stays closed if the browser cannot store it, and `problem` says why. */
  open(server: string, user: string): Promise<void> {
    const name = localName(server, user);
    if (this.name === name) return this.opening;
    const mine = this.name === '' ? new Map(this.drafts) : null;
    this.close();
    this.dropDrafts();
    // From the time without a copy, such as after "Remove the copy".
    mine?.forEach((draft, key) => this.drafts.set(key, draft));
    this.name = name;
    this.opening = this.openStore(name);
    this.soon = Promise.race([this.opening, after(SOON)]);
    return this.opening;
  }

  private async openStore(name: string) {
    const epoch = this.epoch;
    const late = setTimeout(() => {
      if (epoch !== this.epoch) return;
      this.problem = 'The browser does not open the copy. Another tab with an older version of Margin can hold it. Close it and reload this page.';
      this.onProblem();
    }, LATE);
    try {
      // A browser that does not finish the deletion must not stop the app.
      await Promise.race([this.forgetting, after(3000)]);
      if (epoch !== this.epoch) return;
      deleteOthers((other) => other === this.name || this.inUse(other));
      const store = await LocalStore.open(name);
      const [cursor, drafts] = await Promise.all([store.cursor(), store.get('drafts')]);
      if (epoch !== this.epoch) return store.close();
      for (const [key, draft] of Object.entries(drafts ?? {})) if (!this.drafts.has(key)) this.drafts.set(key, draft);
      store.onclosed = () => {
        if (this.store !== store) return;
        this.close();
        this.name = name;
        this.problem = 'Another tab removed the copy, or has a newer version of Margin. Reload this page.';
        this.onLost();
      };
      [this.store, this.ready, this.problem] = [store, cursor !== null, ''];
      if (this.drafts.size) this.storeDrafts();
    } catch (e) {
      if (epoch === this.epoch) this.problem = (e as Error).message;
    } finally {
      clearTimeout(late);
    }
  }

  /** Closes the copy, and leaves it on the device. */
  close() {
    this.epoch++;
    this.store?.close();
    this.store = null;
    this.name = '';
    this.ready = false;
    this.problem = '';
    this.rows = null;
    this.known.clear();
  }

  /** Deletes the copy of one user from this device, and closes it. Without a name, it is the open one. */
  forget(name = this.name): Promise<unknown> {
    this.close();
    this.dropDrafts();
    if (name) this.forgetting = deleteLocal(name);
    return this.forgetting;
  }

  /** Deletes every copy on this device but the one of the session that the browser has now. */
  tidy() {
    deleteOthers((name) => name === this.name || this.inUse(name));
  }

  /** The rows changed, so the next answer reads them again. */
  changed() {
    this.rows = null;
  }

  /** Puts the new rows of a sync in the library in memory, if it is there. */
  private patch(changed: Pick<Changed, 'documents' | 'highlights' | 'deleted'>) {
    const { store, rows: old } = this;
    if (!old || !store) return;
    const ids = changed.highlights.map((h) => h.id);
    const rows = (async () => {
      const library = await old;
      const [fresh, progress] = await Promise.all([store.rows(changed.documents, ids), store.get('progress')]);
      for (const d of fresh.documents) if (progress?.[d.id]) d.reading_progress = progress[d.id].progress;
      // What came and is not there any more was deleted since.
      return lists.patchLibrary(library, fresh, { documents: [...changed.deleted.documents, ...changed.documents], highlights: [...changed.deleted.highlights, ...ids] });
    })();
    rows.catch(() => this.rows === rows && (this.rows = null));
    this.rows = rows;
  }

  /** Keeps a note that the server does not have, or forgets it. */
  setDraft(key: string, draft: Draft | null) {
    if (draft) this.drafts.set(key, draft);
    else if (!this.drafts.delete(key)) return;
    this.storeDrafts();
  }

  /** A note is about to be sent. It is safe here until the server has it. */
  sendDraft(key: string, draft: Draft) {
    this.sending.set(key, draft.text);
    this.setDraft(key, draft);
  }

  /** The end of that. `stored`: the server has the text. */
  draftSent(key: string, text: string, stored: boolean) {
    if (this.sending.get(key) === text) this.sending.delete(key);
    const draft = this.drafts.get(key);
    if (!stored || !draft) return;
    // The user can have written more in the meantime, and saw this text while doing so.
    this.setDraft(key, draft.text === text ? null : { ...draft, base: text });
  }

  private dropDrafts() {
    this.drafts.clear();
    this.sending.clear();
  }

  /** What only this device has, in words, or nothing. It asks the copy at once, so a call just before `forget` works. */
  async unsaved(): Promise<string> {
    const notes = this.drafts.size;
    const progress = await this.store?.get('progress').catch(() => null);
    return unsaved(notes, Object.keys(progress ?? {}).length);
  }

  private storeDrafts() {
    this.store?.set('drafts', Object.fromEntries(this.drafts)).catch(() => {});
  }

  private get theStore(): LocalStore {
    if (!this.store) throw new Error('This device has no copy of your library.');
    return this.store;
  }

  /** All rows, with the reading progress from the time without a connection. */
  library(): Promise<lists.Library> {
    if (this.rows) return this.rows;
    const store = this.theStore;
    const rows = Promise.all([store.library(), store.get('progress')]).then(([library, progress]) => {
      for (const d of library.documents) if (progress?.[d.id]) d.reading_progress = progress[d.id].progress;
      return library;
    });
    rows.catch(() => this.rows === rows && (this.rows = null));
    this.rows = rows;
    return rows;
  }

  // -------------------------------------------------------------- answers

  async user(): Promise<User> {
    const user = await this.theStore.get('user');
    if (!user) throw new Error('This device has no copy of your library.');
    return user;
  }

  settings = async () => (await this.theStore.get('settings')) ?? {};
  counts = async () => lists.counts(await this.library());
  tags = async () => lists.tags(await this.library());
  highlightTags = async () => lists.highlightTags(await this.library());
  feeds = async () => lists.feeds(await this.library());
  views = async () => lists.views(await this.library());
  allHighlights = async (tag?: string) => lists.allHighlights(await this.library(), tag);
  /** Fresh objects each time, because a screen changes its documents. */
  docs = async (p: ListParams) => lists.listDocs(await this.library(), p).map((d) => ({ ...d }));

  highlights = async (docId: string): Promise<Highlight[]> => (await this.forReader(docId)).highlights;

  /** The row of a document, its highlights, and its text if the copy has the current one. */
  async forReader(id: string): Promise<{ row: Doc | null; kept: Doc | null; highlights: Highlight[] }> {
    const { row, content, highlights, progress } = await this.theStore.forReader(id);
    if (row && progress) row.reading_progress = progress.progress;
    const kept = row && content && content.content_rev >= row.content_rev ? { ...row, content_html: content.content_html, images: content.images } : null;
    return { row, kept, highlights: lists.inTextOrder(highlights) };
  }

  /** A document for the reader. Throws `NotHere` if it has a text that is not here. */
  async doc(id: string): Promise<Doc> {
    const { row, kept } = await this.forReader(id);
    // The reader shows a state in place of the text, and a PDF comes from its file.
    if (row && (row.status !== 'ready' || row.category === 'pdf')) return { ...row, content_html: '', images: [] };
    if (kept) {
      // Opened without a connection counts too, so the text stays when the document goes to the archive.
      this.opened(kept);
      return kept;
    }
    throw new NotHere('This document is not on this device', 'Open it when you are online again. Settings, Offline says which documents this device keeps.');
  }

  // -------------------------------------------------------------- what goes in

  /** The server gave a document to the reader. */
  loaded(doc: Doc) {
    this.known.set(doc.id, doc.reading_progress);
    this.opened(doc);
  }

  /** Keeps the text of a document that the user opened. */
  private opened(doc: Doc) {
    if (!this.store || !this.ready || doc.status !== 'ready' || doc.category === 'pdf' || doc.deleted_at || doc.content_html === undefined) return;
    const content: LocalContent = { id: doc.id, content_rev: doc.content_rev, content_html: doc.content_html, images: doc.images ?? [] };
    this.store.putContent([content], true).catch(() => {});
  }

  /** A sync brought new rows. */
  synced(changed: Changed) {
    for (const id of changed.documents) this.known.delete(id);
    // Nobody can see these notes any more.
    for (const id of changed.deleted.documents) this.setDraft(noteKey('document', id), null);
    for (const id of changed.deleted.highlights) this.setDraft(noteKey('highlight', id), null);
    if (changed.everything || changed.documents.length + changed.highlights.length > MANY) this.changed();
    else this.patch(changed);
  }

  /** The server has this progress now, so one from before is of no use. */
  async progressSaved(id: string, progress: number) {
    this.known.set(id, progress);
    await this.dropProgress(id);
  }

  /** Forgets a progress from the time without a connection. */
  async dropProgress(id: string) {
    const store = this.store;
    if (!store || !(await store.get('progress'))?.[id]) return;
    await store.change('progress', (all) => {
      const { [id]: _, ...others } = all ?? {};
      return others;
    });
    // The row has the progress of the server.
    this.patch({ documents: [id], highlights: [], deleted: { documents: [], highlights: [] } });
  }

  /** Keeps a reading progress until the server is there again. */
  async keepProgress(id: string, progress: number, feed_text: boolean) {
    const store = this.store;
    const row = this.ready && (await store?.document(id));
    if (!store || !row) return;
    await store.change('progress', (all) => ({ ...all, [id]: { progress, feed_text, base: all?.[id]?.base ?? this.known.get(id) ?? row.reading_progress } }));
    const shown = this.rows && (await this.rows).documents.find((d) => d.id === id);
    if (shown) shown.reading_progress = progress;
  }
}

export const copy = new Copy();
