import { SvelteMap } from 'svelte/reactivity';
import { carried, orphans, unsaved, type Draft } from './drafts.ts';
import { fileKey, getFile, isCurrent, PDF, type Content } from './files.ts';
import * as lists from './lists.ts';
import { deleteLocal, deleteOthers, localName, LocalStore, noteKey, type LocalContent } from './local.ts';
import { apply, atOnce, documentOf, enqueue, marksWith, newId, problemOf, record, sameDocument, waiting, without, type Change, type Problem, type Queued, type QueueStore, type Scope, type ShownText } from './queue.ts';
import { afterSave, furthestHere, isBeforeText, keepReading, showReading, type Changed } from './syncrules.ts';
import type { Doc, Highlight, ListParams, User } from './types';

/**
 * The local copy of the user who is signed in: the open store, the answers that it gives when the server cannot, and the
 * changes that wait for the server (`queue.ts`). The loop in `sync.svelte.ts` fills the copy and sends the changes. Only a sync
 * writes rows: the answers are the rows of the last one with the waiting changes on top.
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

const notHere = () => new NotHere('This document is not on this device', 'Open it when you are online again. Settings, Offline says which documents this device keeps.');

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
  /** The changes that wait for the server, and those that it has but no sync brought yet. */
  queue: Queued[] = [];
  /** What the server refused, until the user has read of it. */
  problems: Problem[] = [];
  /** The queue, the problems or the drafts changed here. The other tabs have to hear of it. */
  onQueue = () => {};
  /** The user made a change that waits. */
  onKept = () => {};
  /** Files went from the device, because there was no space for something that counts more. */
  onSqueezed = () => {};
  /** The document on the screen. */
  reading: string | null = null;
  /** The files that this device keeps need a new plan: at once, or with the next round of the sync. */
  onFilesDue = (_soon: boolean) => {};
  /** If the user wants a PDF of this size to stay on this device, and if there is space for it. */
  wantsPdf = (_size: number) => false;
  hasRoom = async (_size: number) => false;
  /** Ends when the copy is open or cannot be, but at the latest after a second. */
  soon: Promise<unknown> = Promise.resolve();
  /** The database of the user, also while it opens. */
  name = '';
  private opening: Promise<void> = Promise.resolve();
  /** The rows of the last sync, and the same with the waiting changes. */
  private synchronized: Promise<lists.Library> | null = null;
  private shown: Promise<lists.Library> | null = null;
  private epoch = 0;
  /** Ends when the copy of the user before is gone. */
  private forgetting: Promise<unknown> = Promise.resolve();
  /**
   * Changes of the queue that the browser could not store, because the device is full. Memory has them. They are put on what is
   * stored with each read, and with the next write that works.
   */
  private behind: ((queue: Queued[]) => Queued[])[] = [];
  /** The notes without a document or a highlight at the last look. */
  private orphans = new Set<string>();
  /** The notes whose end is being told just now. */
  private telling = new Set<string>();
  /** The reading progress of documents that the server is known to have. It can be newer than the row in the copy. */
  private known = new Map<string, number>();

  private get rows() {
    return this.synchronized;
  }
  private set rows(rows) {
    this.synchronized = rows;
    this.shown = null;
  }

  /**
   * Something waits, so every change of these kinds goes behind it, also while the copy cannot answer. What the server has already
   * does not count: it stays in the queue only until a sync brings the rows, which can fail for long.
   */
  get holds(): boolean {
    return !!this.store && waiting(this.queue).length > 0;
  }

  /** Changes can wait here. While the rows come again after a reset, only behind others: then the order counts more. */
  get able(): boolean {
    return !!this.store && (this.ready || this.holds);
  }

  /** Changes wait here, so what the lists show comes from the copy, also when the server is there. */
  get leads(): boolean {
    return this.ready && this.holds;
  }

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
      const { store, lost, inMemory } = await LocalStore.open(name);
      const [cursor, drafts, queue, problems] = await Promise.all([store.cursor(), store.get('drafts'), store.get('queue'), store.get('problems')]);
      if (epoch !== this.epoch) return store.close();
      const mine = [...this.drafts];
      for (const [key, draft] of Object.entries(drafts ?? {})) if (!this.drafts.has(key)) this.drafts.set(key, draft);
      store.onclosed = () => {
        if (this.store !== store) return;
        this.close();
        this.name = name;
        this.problem = 'Another tab removed the copy, or has a newer version of Margin. Reload this page.';
        this.onLost();
      };
      store.onsqueezed = () => this.store === store && this.onSqueezed();
      store.reading = () => this.reading;
      [this.store, this.ready, this.problem] = [store, cursor !== null, ''];
      [this.queue, this.problems] = [queue ?? [], problems ?? []];
      for (const [key, draft] of mine) this.storeDraft(key, draft);
      if (inMemory) await this.addProblem(store, { id: newId(), text: 'The browser could not store the changes that wait. They are only in this tab now, so keep it open until they are sent.' }).catch(() => {});
      if (lost) await this.addProblem(store, { id: newId(), text: 'The copy on this device was damaged and started again. Changes that waited in it are lost.' }).catch(() => {});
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
    [this.queue, this.problems, this.behind] = [[], [], []];
    this.orphans.clear();
    this.telling.clear();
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
      for (const d of fresh.documents) showReading(d, progress?.[d.id]);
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
    this.shown = null;
    this.storeDraft(key, draft);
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
    const [changes, notes, problems] = [waiting(this.queue).length, this.drafts.size, this.problems.length];
    const progress = await this.store?.get('progress').catch(() => null);
    return unsaved({ changes, notes, places: Object.keys(progress ?? {}).length, problems });
  }

  /** Only this one, because another tab can have written another note. */
  private storeDraft(key: string, draft: Draft | null) {
    this.store
      ?.change('drafts', (all) => {
        const { [key]: _, ...others } = all ?? {};
        return draft ? { ...others, [key]: draft } : others;
      })
      .then(() => this.onQueue(), () => {});
  }

  // -------------------------------------------------------------- changes that wait

  /**
   * Keeps a change until the server is there. Gives false if that cannot be: there is no copy, or the document is not in it yet.
   * `at` is when the user made it. `tried`: it was sent, and nobody knows if it arrived.
   */
  async keep(change: Change, { at, tried = false }: { at: string; tried?: boolean }): Promise<boolean> {
    const { store } = this;
    if (!store || !this.able) return false;
    const title = await this.titleOf(store, change);
    // While the rows come again, nobody knows which documents there are. The title comes with them.
    if (title === undefined && this.ready) return false;
    // The parts can be a state of Svelte, which the browser cannot store.
    const plain: Change = JSON.parse(JSON.stringify(change));
    try {
      await this.changeQueue(store, (queue) => enqueue(queue, plain, { id: newId(), at, title: title ?? '', tried }), true);
    } catch (e) {
      throw new Error('This device could not keep the change. There can be too little space on it.');
    }
    this.onKept();
    return true;
  }

  private async titleOf(store: LocalStore, change: Change): Promise<string | undefined> {
    if (change.kind === 'seen') return '';
    const id = documentOf(change);
    return (await store.document(id))?.title ?? this.queue.find((e) => e.title && documentOf(e) === id)?.title;
  }

  /**
   * The server has a change that went past the queue. An older one of the same thing can still be on top of the rows here, so this
   * one has to be too, until a sync brings it.
   */
  async record(change: Change, at: string) {
    const { store } = this;
    if (!store || !this.queue.length) return;
    const title = (await this.titleOf(store, change).catch(() => '')) ?? '';
    const [plain, id]: [Change, string] = [JSON.parse(JSON.stringify(change)), newId()];
    await this.changeQueue(store, (queue) => record(queue, plain, { id, at, title }));
  }

  waitsFor = (change: Change) => waiting(this.queue).some((e) => sameDocument(e, change));

  /** Changes the queue in one step. If the browser cannot store it, memory has it all the same, unless it `must` be stored. */
  private async changeQueue(store: LocalStore, change: (queue: Queued[]) => Queued[], must = false): Promise<Queued[]> {
    // The steps are the same each time, so nothing in them may be random.
    const { behind } = this;
    let queue: Queued[];
    try {
      queue = await store.change('queue', (all) => [...behind, change].reduce((q, step) => step(q), all ?? []));
      if (this.behind === behind) this.behind = [];
    } catch (e) {
      if (must || store.closed) throw e;
      this.behind = [...this.behind, change];
      queue = change(this.queue);
    }
    if (this.store === store) {
      this.queue = queue;
      this.shown = null;
      this.onQueue();
    }
    return queue;
  }

  private async storedQueue(store: LocalStore): Promise<Queued[]> {
    return this.behind.reduce((q, step) => step(q), (await store.get('queue')) ?? []);
  }

  private async addProblem(store: LocalStore, problem: Problem) {
    // One and the same can come twice, if the app stopped before the change was taken out of the queue.
    const add = (all: Problem[]) => [...all.filter((p) => p.id !== problem.id), problem];
    const problems = await store.change('problems', (all) => add(all ?? [])).catch((e) => {
      if (store.closed) throw e;
      // The device is full. Memory is better than nothing.
      return add(this.problems);
    });
    if (this.store !== store) return;
    this.problems = problems;
    this.onQueue();
  }

  /** The user has read these. Others can have come in the meantime. */
  async forgetProblems(ids: Set<string>) {
    const left = (all: Problem[]) => all.filter((p) => !ids.has(p.id));
    this.problems = left(this.problems);
    this.onQueue();
    const { store } = this;
    const problems = await store?.change('problems', (all) => left(all ?? []));
    if (!problems || this.store !== store) return;
    this.problems = problems;
    this.onQueue();
  }

  /** The user does not want to wait for the next try of what failed, of all or of what is in this scope. */
  async tryNow(scope: Scope = {}) {
    if (this.store && this.queue.some((e) => e.failed)) await this.changeQueue(this.store, (queue) => atOnce(queue, scope));
  }

  /** The user gives up one change that does not get through. */
  async giveUp(id: string) {
    const { store } = this;
    if (store) await this.changeQueue(store, (queue) => queue.reduce((q, e) => (e.id === id ? without(q, e) : q), queue));
  }

  /** What the sender needs. */
  sender(store: LocalStore): QueueStore {
    return {
      queue: () => this.storedQueue(store),
      change: (change) => this.changeQueue(store, change),
      refused: async (e, status, message) => {
        // A note for a highlight that was not made has no other place.
        const key = e.kind === 'highlight' ? noteKey('highlight', e.target) : '';
        const title = e.title || ((await this.titleOf(store, e).catch(() => '')) ?? '');
        await this.addProblem(store, problemOf({ ...e, title }, status, message, this.drafts.get(key)?.text));
        this.setDraft(key, null);
      },
    };
  }

  /** A sync brought the rows of these entries, so nothing has to be put on top of them any more. */
  async arrived(store: LocalStore, ids: Set<string>) {
    if (ids.size) await this.changeQueue(store, (queue) => queue.filter((e) => !ids.has(e.id)));
  }

  /** Gives up all that waits: the changes and the notes. What the server has already stays until the next sync. */
  async discard() {
    for (const key of [...this.drafts.keys()]) this.setDraft(key, null);
    if (this.store) await this.changeQueue(this.store, (queue) => queue.filter((e) => e.sent));
  }

  /** Another tab changed the queue, the problems or the drafts. */
  async readAgain() {
    const { store } = this;
    if (!store) return;
    const [queue, problems, drafts] = await Promise.all([this.storedQueue(store), store.get('problems'), store.get('drafts')]);
    if (this.store !== store) return;
    [this.queue, this.problems, this.shown] = [queue, problems ?? [], null];
    for (const key of [...this.drafts.keys()]) if (!drafts?.[key] && !this.sending.has(key)) this.drafts.delete(key);
    for (const [key, draft] of Object.entries(drafts ?? {})) {
      const mine = this.drafts.get(key);
      if (!this.sending.has(key) && (mine?.text !== draft.text || mine.base !== draft.base)) this.drafts.set(key, draft);
    }
  }

  /** The document of each note that waits, by the key of the note. Asked before a sync, which can delete the document. */
  async noteOwners(): Promise<Map<string, { doc: string; title: string }>> {
    const owners = new Map<string, { doc: string; title: string }>();
    if (!this.drafts.size) return owners;
    const { documents, highlights } = await this.library();
    const titles = new Map(documents.map((d) => [d.id, d.title]));
    const add = (key: string, doc: string) => this.drafts.has(key) && owners.set(key, { doc, title: titles.get(doc) ?? '' });
    for (const id of titles.keys()) add(noteKey('document', id), id);
    for (const h of highlights) add(noteKey('highlight', h.id), h.doc_id);
    return owners;
  }

  /** The items of the Feed that nobody opened yet, of one feed or folder or of all. */
  async unseen({ feed_id, folder }: { feed_id?: string; folder?: string }): Promise<string[]> {
    const { documents, feeds } = await this.library();
    const inFolder = new Set(feeds.filter((f) => f.folder === folder).map((f) => f.id));
    return documents.filter((d) => d.location === 'feed' && !d.seen && d.deleted_at === null && (!feed_id || d.feed_id === feed_id) && (!folder || inFolder.has(d.feed_id ?? ''))).map((d) => d.id);
  }

  /** A document of the server with the changes that wait. It has those that were sent already, and maybe newer ones of another device. */
  withChanges = (doc: Doc): Doc => apply({ documents: [doc], highlights: [], feeds: [], views: [] }, waiting(this.queue)).documents[0];

  /** The same for the highlights of a document. */
  marksWithChanges = (docId: string, highlights: Highlight[]): Highlight[] =>
    lists.inTextOrder(apply({ documents: [], highlights, feeds: [], views: [] }, waiting(this.queue)).highlights.filter((h) => h.doc_id === docId));

  /** The same for highlights of any documents, in their order. Those that are deleted here are left out. */
  withMarks = (highlights: Highlight[]): Highlight[] => marksWith(highlights, this.queue);

  /**
   * A document after a change that waits: what the server would answer. `shown` is the one on the screen. It can be newer than the
   * row here, and the row can be missing while the copy is made again.
   */
  async after(shown: Doc, change: Change): Promise<Doc> {
    const row = await this.store?.document(shown.id).catch(() => null);
    if (row && row.rev >= shown.rev) return apply({ documents: [row], highlights: [], feeds: [], views: [] }, this.queue).documents[0];
    const { content_html, images, ...doc } = JSON.parse(JSON.stringify(shown)) as Doc;
    const entry: Queued = { ...change, id: '', at: new Date().toISOString(), title: '' };
    return apply({ documents: [doc as Doc], highlights: [], feeds: [], views: [] }, [entry]).documents[0];
  }

  private get theStore(): LocalStore {
    if (!this.store) throw new Error('This device has no copy of your library.');
    return this.store;
  }

  /** All rows, with the changes and the notes that wait. */
  library(): Promise<lists.Library> {
    if (this.shown) return this.shown;
    const shown = this.withProgress().then((library) => apply(library, this.queue, this.drafts));
    shown.catch(() => this.shown === shown && (this.shown = null));
    this.shown = shown;
    return shown;
  }

  /** The rows of the last sync, with the reading progress from the time without a connection. */
  private withProgress(): Promise<lists.Library> {
    if (this.rows) return this.rows;
    const store = this.theStore;
    const rows = Promise.all([store.library(), store.get('progress')]).then(([library, progress]) => {
      for (const d of library.documents) showReading(d, progress?.[d.id]);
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
  topics = async () => lists.topics(await this.library());
  topicTotals = async () => lists.topicTotals(await this.library());
  summaries = async () => lists.summaries(await this.library());
  /** How many documents match a query. */
  matches = async (query: string) => lists.matches(await this.library(), query);
  highlightTags = async () => lists.highlightTags(await this.library());
  feeds = async () => lists.feeds(await this.library());
  views = async () => lists.views(await this.library());
  allHighlights = async (tag?: string, review?: 'never') => lists.allHighlights(await this.library(), tag, review);
  /** Fresh objects each time, because a screen changes its documents. */
  docs = async (p: ListParams) => lists.listDocs(await this.library(), p).map((d) => ({ ...d }));

  /** Throws `NotHere` if the text is newer than they are, as `doc` does: a reader asks for both, and they must come from one place. */
  highlights = async (docId: string): Promise<Highlight[]> => {
    const { highlights, apart } = await this.forReader(docId);
    if (apart) throw notHere();
    return highlights;
  };

  /**
   * The row of a document, its highlights, and its text if the copy has the current one. `read` is how far the user read that the server
   * does not know yet. `apart`: the highlights are in the text from before a new version, and the text here is that version.
   */
  async forReader(id: string): Promise<{ row: Doc | null; kept: Doc | null; highlights: Highlight[]; read: number; apart: boolean }> {
    const { row: stored, content, highlights: marks, progress } = await this.theStore.forReader(id);
    // The user kept a new version of the article a moment ago, and a sync brings its row and the new places of the highlights. Until then
    // only the server has all of it. The place of the reader is the beginning, as on the server.
    const replaced = !!stored && isBeforeText(stored, content);
    if (replaced) Object.assign(stored, { replaced_rev: content!.replaced_rev, reading_progress: 0, furthest_progress: 0 });
    if (stored) showReading(stored, progress);
    const read = stored ? furthestHere(stored, progress) : 0;
    const shown = apply({ documents: stored ? [stored] : [], highlights: marks, feeds: [], views: [] }, this.queue);
    const row = shown.documents[0] ?? null;
    const highlights = shown.highlights.filter((h) => h.doc_id === id);
    const apart = replaced && highlights.length > 0;
    // The number is that of the text itself: the row can be from before it, and a highlight says which text it is in.
    const kept = row && content && content.content_rev >= row.content_rev && !apart ? { ...row, content_html: content.content_html, images: content.images, content_rev: content.content_rev } : null;
    return { row, kept, highlights: lists.inTextOrder(highlights), read, apart };
  }

  /** The stored copy of an image of a document, null if it has none, and undefined if this device does not know. */
  async imageHash(docId: string, address: string): Promise<string | null | undefined> {
    const content = await this.store?.forReader(docId).then((d) => (d.row && d.content && d.content.content_rev >= d.row.content_rev ? d.content : null), () => null);
    return content ? (content.images.find((i) => i.url === address)?.hash ?? null) : undefined;
  }

  /** A document for the reader. Throws `NotHere` if it has a text that is not here. */
  async doc(id: string): Promise<Doc> {
    const { row, kept } = await this.forReader(id);
    // The reader shows a state in place of the text, and the pages of a PDF come from its file.
    if (row && (row.status !== 'ready' || row.category === 'pdf')) {
      if (row.category === 'pdf') this.opened(kept ?? row);
      if (row.category === 'pdf' && kept) return kept;
      return { ...row, content_html: '', images: [] };
    }
    if (kept) {
      // Opened without a connection counts too, so the text stays when the document goes to the archive.
      this.opened(kept);
      return kept;
    }
    throw notHere();
  }

  /** The content of a file, from this device or from the server. See `getFile`. */
  file(doc: string, name: string, content_rev: number | null, server: ((signal: AbortSignal) => Promise<Content>) | null) {
    const { store } = this;
    return getFile(
      {
        find: async () => (await store?.file(doc, name)) ?? null,
        server,
        // It comes again with the next round of the sync, and a PDF already with this look at it.
        drop: () => store?.dropFiles([fileKey(doc, name)]).then(() => this.onFilesDue(false), () => {}),
        arrived: (content, replace) => this.keepFile(doc, name, content_rev, content, replace),
      },
      content_rev,
    );
  }

  /**
   * Keeps a file that the reader has just fetched: a PDF, so that it does not have to come twice, or with `replace` one that the
   * browser could not read or show.
   */
  keepFile(doc: string, name: string, content_rev: number | null, { bytes, type }: Content, replace: boolean) {
    const { store } = this;
    const size = bytes.byteLength;
    if (!store || !this.ready || (!replace && (name !== PDF || !this.wantsPdf(size)))) return;
    // At once, because the reader gives the bytes away.
    const blob = new Blob([bytes], { type });
    const keep = async () => {
      const old = await store.file(doc, name);
      if (replace) return old && store.putFiles([{ mark: { ...old.mark, size, rev: content_rev ?? old.mark.rev }, blob }]);
      const rev = content_rev ?? -1;
      if (old && isCurrent(old.mark, old.content_rev === rev ? old.file : undefined, rev)) return;
      if (await this.hasRoom(size)) await store.putFiles([{ mark: { key: fileKey(doc, name), doc, name, size, hash: null, rev, time: Date.now() }, blob }]);
    };
    // A device without space for it is no problem here.
    keep().catch(() => {});
  }

  // -------------------------------------------------------------- what goes in

  /** The server gave a document to the reader. */
  loaded(doc: Doc) {
    this.known.set(doc.id, doc.reading_progress);
    this.opened(doc);
  }

  /** Keeps the text of a document that the user opened. */
  private opened(doc: Doc) {
    if (!this.store || !this.ready || doc.deleted_at) return;
    const pdf = doc.category === 'pdf';
    // Its text can be there although its search text is not.
    if (pdf && !doc.content_html) return void this.store.markOpened(doc.id).catch(() => {});
    if ((!pdf && doc.status !== 'ready') || doc.content_html === undefined) return;
    const content: LocalContent = { id: doc.id, content_rev: doc.content_rev, replaced_rev: doc.replaced_rev, content_html: doc.content_html, images: doc.images ?? [] };
    this.store.putContent([pdf ? { content, file: 'known' } : { content }], true).then((files) => files && this.onFilesDue(true), () => {});
  }

  /**
   * A sync brought new rows. `owners` comes from before it, in the tab that did the sync: a note that went with its document is
   * told. Gives how many notes that were.
   */
  synced(changed: Changed, owners?: Map<string, { doc: string; title: string }>): number {
    let lost = 0;
    for (const id of changed.documents) this.known.delete(id);
    const [documents, highlights] = [new Set(changed.deleted.documents), new Set(changed.deleted.highlights)];
    for (const [key, draft] of [...this.drafts]) {
      const id = key.slice(key.indexOf(':') + 1);
      const owner = owners?.get(key);
      if (this.telling.has(key)) continue;
      const gone = key === noteKey('document', id) ? documents.has(id) : highlights.has(id) || documents.has(owner?.doc ?? '');
      // The note of a highlight that still waits is told together with it.
      if (!gone || waiting(this.queue).some((e) => e.kind === 'highlight' && e.target === id)) continue;
      // Nobody can see the note any more.
      // Without an owner, the document came and went between two syncs.
      if (owners && this.store && draft.text) {
        lost++;
        const what = owner ? `"${owner.title}"` : 'its document';
        this.tellNote(this.store, key, `A note could not be saved: ${highlights.has(id) ? `its highlight in ${what}` : what} was deleted on another device.`, draft.text);
      } else this.setDraft(key, null);
    }
    if (changed.everything || changed.documents.length + changed.highlights.length > MANY) this.changed();
    else this.patch(changed);
    return lost;
  }

  /** Tells the user of a note that is lost. The draft goes only when that is stored. */
  private tellNote(store: LocalStore, key: string, text: string, note: string) {
    this.telling.add(key);
    this.addProblem(store, { id: `note:${key}`, text, note }).then(
      () => this.store === store && this.setDraft(key, null),
      () => {},
    ).finally(() => this.telling.delete(key));
  }

  /**
   * The text of a document went into another one, and the document is gone. A note that the server does not have goes with it. False if
   * there is none, or if it cannot go there: then `noteGone` or a sync tells of it.
   */
  carryNote(from: string, to: string): boolean {
    const [old, key] = [noteKey('document', from), noteKey('document', to)];
    const draft = this.drafts.get(old);
    const next = draft && !this.telling.has(old) ? carried(draft, this.drafts.get(key)) : null;
    if (!next) return false;
    this.setDraft(key, next);
    this.setDraft(old, null);
    return true;
  }

  /**
   * The server has no place for this note any more. Keeps its text in the list of problems. A sync can tell of the same note, which is one
   * problem. False if this device has no such list.
   */
  noteGone(key: string, text: string): boolean {
    if (!this.store) return false;
    this.tellNote(this.store, key, `A note could not be saved: its ${key.startsWith('document:') ? 'document' : 'highlight'} is not there any more.`, text);
    return true;
  }

  /** The server refused a note. It stays in its field, and the user hears of it also elsewhere. */
  noteRefused(store: LocalStore, key: string, title: string, note: string, message: string) {
    return this.addProblem(store, { id: `note:${key}`, text: `A note in ${title ? `"${title}"` : 'a document'} was not saved: ${message}`, note });
  }

  /**
   * After a sync: tells of the notes whose document or highlight is not there any more. A sync of the whole library names no
   * deletions, so this is how their end shows. Gives how many that were.
   */
  async lostNotes(store: LocalStore): Promise<number> {
    const drafts = [...this.drafts].filter(([key]) => !this.telling.has(key));
    if (!drafts.length) return 0;
    const ids = (kind: string) => drafts.flatMap(([key]) => (key.startsWith(`${kind}:`) ? [key.slice(kind.length + 1)] : []));
    const { documents, highlights } = await store.rows(ids('document'), ids('highlight'));
    const there = new Set([...documents.map((d) => noteKey('document', d.id)), ...highlights.map((h) => noteKey('highlight', h.id)), ...this.queue.map((e) => noteKey('highlight', e.target))]);
    const gone = orphans(drafts.flatMap(([key]) => (there.has(key) ? [] : [key])), this.orphans);
    for (const key of gone) this.tellNote(store, key, `A note could not be saved: its ${key.startsWith('document:') ? 'document' : 'highlight'} is not there any more.`, this.drafts.get(key)!.text);
    return gone.length;
  }

  /** The server took the progress in this text, and gave `saved`. One from before is of no use, unless it was further than the server knows. */
  async progressSaved(id: string, { feed_text }: ShownText, saved: Doc) {
    this.known.set(id, saved.reading_progress);
    const { store } = this;
    const old = (await store?.get('progress'))?.[id];
    if (!store || !old) return;
    if (!afterSave(old, feed_text, saved)) return this.dropProgress(id);
    await store.change('progress', (all) => {
      const left = all?.[id] && afterSave(all[id], feed_text, saved);
      return left ? { ...all, [id]: left } : (all ?? {});
    });
    this.patch({ documents: [id], highlights: [], deleted: { documents: [], highlights: [] } });
  }

  /** The user set the furthest place to that of `saved`. One that waits is from before that, and would move it again. */
  furthestSet(saved: Doc) {
    this.known.set(saved.id, saved.reading_progress);
    return this.dropProgress(saved.id);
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
  async keepProgress(id: string, progress: number, furthest: number, text: ShownText) {
    const store = this.store;
    const row = this.ready && (await store?.document(id));
    if (!store || !row) return;
    await store.change('progress', (all) => ({ ...all, [id]: keepReading(all?.[id], { progress, furthest, ...text }, this.known.get(id) ?? row.reading_progress) }));
    const shown = this.rows && (await this.rows).documents.find((d) => d.id === id);
    if (shown) showReading(shown, { progress, furthest, ...text, base: 0 });
    this.shown = null;
  }
}

export const copy = new Copy();
