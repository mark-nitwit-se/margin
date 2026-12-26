import { api, ApiError, configure, defaultServer, isSessionError, servedByServer, whenSessionEnds, type BulkAction, type BulkAnswer, type ListParams } from './api';
import { hideSection, homeSections, moveSection, putViewLast, readLayout, type HomeSection } from './home';
import { findAction, mainKeySign, readShortcuts, resolveKeys, type ActionId, type Scope } from './shortcuts';
import type { AccountLink, Counts, Digest, Doc, Feed, FeedFolder, HomeLayout, ImportRecord, LibraryMode, Location, Metadata, SavedView, Settings, Shortcuts, SignedIn, Tag, User, View } from './types';
import { applyTheme, readTheme } from './theme';
import { documents, parseAccountLink, today } from './util';

const CONN_KEY = 'margin.connection';

/** How many documents a list loads at a time. */
const PAGE = 200;
/** The most documents that the server gives in one answer. */
const MAX_ROWS = 1000;
/** The next page starts this many rows before the end of the list, to see that the list on the server still continues there. */
const OVERLAP = 10;

export const MODES: Record<LibraryMode, { label: string; locations: Location[]; blurb: string }> = {
  triage: { label: 'Triage', locations: ['inbox', 'later', 'archive'], blurb: 'Inbox, then Later, then Archive' },
  shortlist: { label: 'Shortlist', locations: ['later', 'shortlist', 'archive'], blurb: 'Later, then Shortlist, then Archive' },
  classic: { label: 'Classic', locations: ['later', 'archive'], blurb: 'Later, then Archive' },
};

export const LOCATION_LABEL: Record<Location, string> = {
  inbox: 'Inbox',
  later: 'Later',
  shortlist: 'Shortlist',
  archive: 'Archive',
  feed: 'Feed',
};

const DEFAULT_SETTINGS: Settings = {
  theme: 'dark',
  libraryMode: 'triage',
  font: 'serif',
  fontSize: 19,
  lineHeight: 1.7,
  width: 680,
  autoHighlight: true,
  afterMove: 'next',
  openFolders: [],
  home: { order: [], hidden: [] },
  shortcuts: {},
};

/** A search that has a field, such as `tag:favorite`, is a query in the language of filtered views. */
export function isFilterQuery(q: string): boolean {
  return /(^|[\s(])[a-z_]+:/i.test(q);
}

/** The fields of a document that its row shows. */
const rowKey = (d: Doc) =>
  [d.updated_at, d.status, d.title, d.location, d.seen, d.reading_progress, d.highlight_count, d.tags.join(','), d.deleted_at, d.saved_at, d.image_url, d.word_count].join('\u001f');

/**
 * Keeps the objects of documents that did not change, so that a reload while documents are processing
 * renders only the rows that changed, not the whole list.
 */
function reuseUnchanged(old: Doc[], fresh: Doc[]): Doc[] {
  const byId = new Map(old.map((d) => [d.id, d]));
  return fresh.map((d) => {
    const o = byId.get(d.id);
    return o && rowKey(o) === rowKey(d) ? o : d;
  });
}

/** The same list, whatever part of it. */
function sameList(a: ListParams | null, b: ListParams | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/** The documents without repeats. A list can move between two requests, and then the second answer has a row of the first again. */
function unique(docs: Doc[]): Doc[] {
  return [...new Map(docs.map((d) => [d.id, d])).values()];
}

/** The views with those in `ids` first, in that order. The server puts views in order in the same way. */
function inOrder(views: SavedView[], ids: string[]): SavedView[] {
  const place = (v: SavedView) => (ids.includes(v.id) ? ids.indexOf(v.id) : ids.length);
  return [...views].sort((a, b) => place(a) - place(b));
}

/** Gives up on a request that does not end. The answer is ignored if it still comes. */
function withTimeout<T>(request: Promise<T>, ms: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new ApiError(0, 'The server did not answer.')), ms);
    request.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error';
  undo?: () => void;
}

/** One thing that can be undone. Its `run` can run again after an error, also when the server did all or a part of it. */
interface Undo {
  id: number;
  label: string;
  run: () => Promise<void>;
}

/** The same request can work later: there was no answer, or the server or a proxy had a problem. Another refusal stays one. */
const canTryAgain = (e: unknown) => !(e instanceof ApiError) || e.status === 0 || e.status === 408 || e.status === 429 || e.status >= 500;

/** What a bulk action did, in words. */
function bulkDone(action: BulkAction, n: number): string {
  const docs = documents(n);
  if ('move' in action) return `Moved ${docs} to ${LOCATION_LABEL[action.move]}`;
  if ('add_tag' in action) return `Added the tag "${action.add_tag}" to ${docs}`;
  if ('remove_tag' in action) return `Removed the tag "${action.remove_tag}" from ${docs}`;
  if ('seen' in action) return `Marked ${docs} as ${action.seen ? 'seen' : 'unseen'}`;
  return 'delete' in action ? `Moved ${docs} to Trash` : `Restored ${docs}`;
}

/** The document that the reader shows, for changes that start outside the reader. */
export interface OpenReader {
  readonly doc: Doc | null;
  /** Shows the new values of the document. */
  update(doc: Doc): void;
  /** There is text to search. */
  readonly canFind: boolean;
  find(): void;
}

/** What the window shows: the steps before a user is signed in, and then the app. */
export type Screen = 'server' | 'setup' | 'signIn' | 'register' | 'link' | 'app';

class AppState {
  server = $state('');
  screen = $state<Screen>('server');
  /** Who is signed in. */
  user = $state<User | null>(null);
  connecting = $state(false);
  connectError = $state('');
  /** A short message on the sign-in screen, such as why the user is there. */
  notice = $state('');
  registrationOpen = $state(false);
  /** The invitation or reset link that was opened, and what it is for. */
  link = $state<(AccountLink & { token: string }) | null>(null);
  /** The token of the session on `server`. */
  private token = '';

  view = $state<View>({ kind: 'home' });
  category = $state<string>('');
  docs = $state<Doc[]>([]);
  loading = $state(false);
  /** The list has more documents than `docs`. */
  more = $state(false);
  loadingMore = $state(false);
  /** Why the next page did not load. The list waits for the user then. */
  moreError = $state('');
  /** The load of the next page that runs now. */
  private nextPage: Promise<void> | null = null;
  /** Increases when `docs` becomes another list, which starts at its top. */
  listNumber = $state(0);
  /** The list that `docs` is a part of. The view can be another one already, while its first documents load. */
  private loaded: ListParams | null = null;
  /** The list that the last load asked for. */
  private asked: ListParams | null = null;
  /** Why the documents of this list did not load. `docs` is empty then. */
  loadError = $state('');
  /** The reader closed, and no refresh of the list has come since. */
  private justClosed = false;
  focusIndex = $state(0);
  openDocId = $state<string | null>(null);
  /** The open document was opened from `docs`, so it has a next and a previous one. */
  private fromList = $state(false);
  /** Where the open document was in `docs`, for when it is not in there any more: the row that took its place. */
  private place = $state(0);

  counts = $state<Counts>({});
  tags = $state<Tag[]>([]);
  /** The tags on highlights. Loaded where they are used. */
  highlightTags = $state<Tag[]>([]);
  /** The last text of the find in the reader. */
  findText = '';
  feeds = $state<Feed[]>([]);
  /** The folders by name, each with its feeds in the order of `feeds`. */
  readonly folders = $derived.by(() => {
    const byName = new Map<string, FeedFolder>();
    for (const feed of this.feeds) {
      if (!feed.folder) continue;
      const folder = byName.get(feed.folder) ?? { name: feed.folder, feeds: [], unseen: 0 };
      folder.feeds.push(feed);
      folder.unseen += feed.unseen;
      byName.set(folder.name, folder);
    }
    return [...byName.values()].sort((a, b) => a.name.localeCompare(b.name));
  });
  readonly feedsWithoutFolder = $derived(this.feeds.filter((f) => !f.folder));
  /** The views as the server gave them last. Null until the first answer. */
  private savedViews = $state<SavedView[] | null>(null);
  /** An order that the user made and the server has not confirmed yet. */
  private newOrder = $state.raw<string[] | null>(null);
  /** By the id of a view: that it comes to Home or leaves it, when the server has not confirmed it yet. */
  private newOnHome = $state.raw<Record<string, { on: boolean }>>({});
  /** All views of the user, in their order. */
  readonly views = $derived.by(() => {
    const views = (this.savedViews ?? []).map((v) => (this.newOnHome[v.id] ? { ...v, on_home: this.newOnHome[v.id].on } : v));
    return this.newOrder ? inOrder(views, this.newOrder) : views;
  });
  /** The selected tab of a view that is split by location or by seen state. Empty means all. */
  splitTab = $state('');
  /** A problem with the query of the current list, shown in the list itself. */
  listError = $state('');
  settings = $state<Settings>({ ...DEFAULT_SETTINGS });
  /** The keys of the user for each action. */
  readonly keys = $derived(resolveKeys(this.settings.shortcuts));
  /** The sections of Home, and those that are not on it. */
  readonly home = $derived(homeSections(this.settings.home, this.views));
  /** Home shows the controls that move and hide its sections. */
  editingHome = $state(false);
  /** Increases when data changes outside the current list, so that Home reloads. */
  revision = $state(0);
  /** The last Daily Digest, or why there is none. It stays here, so that Home shows it at once when it opens again. */
  digest = $state.raw<Digest | { error: string } | null>(null);
  private digestSeq = 0;
  /** Ends when the last reading progress has its answer. The reader sends one as it closes, and the Daily Digest shows it. */
  progressSave: Promise<unknown> = Promise.resolve();

  /** Past imports, with live progress. Loaded by the Import screen and kept current by the processing poll. */
  imports = $state<ImportRecord[]>([]);
  /** Files that were dropped on the window, for the Import screen to read. */
  importFiles = $state.raw<File[]>([]);

  /** The sidebar is open over the screen. Only the phone layout has this. */
  menuOpen = $state(false);
  addOpen = $state(false);
  paletteOpen = $state(false);
  helpOpen = $state(false);
  /** The document in the "Edit metadata" dialog. */
  editing = $state.raw<Doc | null>(null);
  /** The list in the "Bulk actions" dialog, as it was when the dialog opened. */
  bulkList = $state.raw<ListParams | null>(null);
  reader = $state.raw<OpenReader | null>(null);
  /** Ends when the last save of metadata has its answer. */
  private metadataSave: Promise<void> = Promise.resolve();
  toasts = $state<Toast[]>([]);

  private undoStack: Undo[] = [];
  private undoId = 0;
  private toastId = 0;
  private settingsTimer: ReturnType<typeof setTimeout> | undefined;
  /** Ends when the last save of the settings has its answer. */
  private settingsSaves: Promise<unknown> = Promise.resolve();
  /** The layout of Home that the server has, to go back to when a save fails. */
  private savedHome = this.settings.home;
  private loadSeq = 0;
  /** Ends when the last change of a view has its answer. */
  private viewChanges: Promise<unknown> = Promise.resolve();
  private viewsSeq = 0;
  /** Increases when the app forgets the user, so that a change of a view that still waits is not sent for the next one. */
  private epoch = 0;
  /** Polls the counts while the server processes documents. */
  private pollTimer: ReturnType<typeof setTimeout> | undefined;
  private processing = 0;
  private feedsPending = 0;

  constructor() {
    whenSessionEnds(() => this.sessionEnded());
  }

  get connected(): boolean {
    return this.screen === 'app';
  }

  get isAdmin(): boolean {
    return this.user?.role === 'admin';
  }

  get locations(): Location[] {
    return MODES[this.settings.libraryMode].locations;
  }

  get saveLocation(): Location {
    return this.locations[0];
  }

  get focused(): Doc | undefined {
    return this.docs[this.focusIndex];
  }

  /** The document that a command is about: the open one, or the focused one of the list. */
  get current(): Doc | null | undefined {
    return this.openDocId ? this.reader?.doc : this.focused;
  }

  /** The name of the screen. */
  get title(): string {
    const v = this.view;
    switch (v.kind) {
      case 'home':
        return 'Home';
      case 'library':
        return LOCATION_LABEL[v.location];
      case 'feed':
        if (v.folder) return v.folder;
        return v.feedId ? (this.feeds.find((f) => f.id === v.feedId)?.title ?? 'Feed') : v.unseenOnly ? 'Unseen' : 'All items';
      case 'tag':
        return `#${v.tag}`;
      case 'search':
        return 'Search';
      case 'view':
        return this.views.find((x) => x.id === v.id)?.name ?? 'View';
      case 'trash':
        return 'Trash';
      case 'feeds':
        return 'Manage feeds';
      case 'views':
        return 'Filtered views';
      case 'highlights':
        return 'Highlights';
      case 'import':
        return 'Import';
      case 'settings':
        return 'Settings';
    }
  }

  /** A dialog or the menu is open, so the keys of the screen behind it do nothing. */
  get dialogOpen(): boolean {
    return this.menuOpen || this.addOpen || this.paletteOpen || this.helpOpen || !!this.editing || !!this.bulkList;
  }

  // ------------------------------------------------------------ connection

  async init() {
    try {
      const saved = JSON.parse(localStorage.getItem(CONN_KEY) ?? '{}');
      this.server = saved.server || defaultServer;
      this.token = saved.token || '';
    } catch {
      this.server = defaultServer;
    }
    // The server that served this page is the server to use. Otherwise a server that is not known yet is a question.
    if (await this.openLinkInAddress()) return;
    if (servedByServer || localStorage.getItem(CONN_KEY)) await this.connect(this.server);
  }

  /** Opens the invitation or reset link that is in the address of the page. */
  async openLinkInAddress(): Promise<boolean> {
    const link = parseAccountLink(location.href);
    if (!link) return false;
    // The token must not stay in the address and the history of the browser.
    history.replaceState(null, '', location.pathname);
    await this.connect(servedByServer ? defaultServer : this.server, link.token);
    return true;
  }

  private remember() {
    localStorage.setItem(CONN_KEY, JSON.stringify({ server: this.server, token: this.token }));
  }

  /** Asks a server what it needs, and shows the screen for that. */
  async connect(address: string, linkToken?: string) {
    // An invitation can be pasted in the place of the address. That is the only way to use one in the desktop app.
    const pasted = parseAccountLink(address);
    if (pasted) [address, linkToken] = [pasted.server, pasted.token];
    address = address.trim().replace(/\/+$/, '');
    if (address && !/^https?:\/\//i.test(address)) address = `https://${address}`;
    this.connecting = true;
    this.connectError = '';
    this.notice = '';
    // A session belongs to one server. Its token must not go to a different one.
    if (address !== this.server) this.token = '';
    this.server = address;
    configure(address, '');
    try {
      const status = await api.status().catch((e) => {
        // The page of a web app, or an error, is not the answer of a Margin server.
        throw e instanceof ApiError && (e.status === 0 || e.status >= 500) ? e : new Error('This is not a Margin server, or its version is too old for this app.');
      });
      if (status.name !== 'margin-server') throw new Error('This is not a Margin server.');
      this.registrationOpen = status.registration_open;
      if (status.setup_required) {
        this.token = '';
        this.remember();
        this.screen = 'setup';
        return;
      }
      this.remember();
      if (linkToken) await this.openLink(linkToken);
      else if (this.token) await this.enter();
      else this.screen = 'signIn';
    } catch (e) {
      if (isSessionError(e)) return;
      this.screen = 'server';
      this.connectError = (e as Error).message;
    } finally {
      this.connecting = false;
    }
  }

  private async openLink(token: string) {
    this.reset();
    try {
      this.link = { ...(await api.readLink(token)), token };
      this.screen = 'link';
    } catch (e) {
      // A user who is signed in stays signed in, and only hears about the link.
      if (this.token) await this.enter();
      else this.screen = 'signIn';
      if (this.connected) this.error(e);
      else this.notice = (e as Error).message;
    }
  }

  /** Goes back from the invitation to where the user was. */
  async leaveLink() {
    this.link = null;
    await this.connect(this.server);
  }

  /** Loads the app for the user of the session. */
  private async enter() {
    configure(this.server, this.token);
    const [user, settings] = await Promise.all([api.me(), api.settings()]);
    this.user = user;
    this.settings = { ...DEFAULT_SETTINGS, ...settings, theme: readTheme(settings.theme), home: readLayout(settings.home), shortcuts: readShortcuts(settings.shortcuts) };
    this.savedHome = this.settings.home;
    applyTheme(this.settings.theme);
    this.screen = 'app';
    await this.refreshMeta();
  }

  /** Starts the app after a sign-in, a setup or a link. Errors of `request` go to the form. */
  async signIn(request: Promise<SignedIn>) {
    const { token } = await request;
    if (this.token) {
      // Someone else was signed in here, and used a link. Their session on this device ends.
      configure(this.server, this.token);
      await api.signOut().catch(() => {});
    }
    this.reset();
    this.token = token;
    this.link = null;
    this.notice = '';
    this.remember();
    await this.enter();
  }

  /** Ends the session on the server and here. */
  async signOut() {
    await api.signOut().catch(() => {});
    // The server can say that the session was over already. The result is the same.
    this.sessionEnded('');
  }

  async changeServer() {
    if (this.connected) await this.signOut();
    this.notice = '';
    this.connectError = '';
    this.screen = 'server';
  }

  private sessionEnded(notice = 'Your session has ended. Sign in again.') {
    this.reset();
    this.token = '';
    configure(this.server, '');
    this.remember();
    this.notice = notice;
    this.screen = 'signIn';
    // Registration can have changed since the last look.
    api.status().then((s) => {
      this.registrationOpen = s.registration_open;
      if (s.setup_required) this.screen = 'setup';
    }, () => {});
  }

  /**
   * Forgets everything of the user, so that the next one does not see it, or save it as their own.
   * The theme on the screen stays: it is a choice for this device too, and the sign-in screen has it.
   */
  private reset() {
    clearTimeout(this.settingsTimer);
    clearTimeout(this.pollTimer);
    this.pollTimer = undefined;
    this.processing = this.feedsPending = 0;
    this.loadSeq++;
    this.viewsSeq++;
    this.epoch++;
    this.undoStack = [];
    this.user = null;
    this.view = { kind: 'home' };
    this.category = this.splitTab = this.listError = '';
    this.docs = [];
    this.loading = this.more = this.loadingMore = this.fromList = false;
    this.moreError = this.loadError = '';
    this.nextPage = null;
    this.loaded = this.asked = null;
    this.justClosed = false;
    this.focusIndex = this.place = 0;
    this.openDocId = null;
    this.counts = {};
    this.tags = [];
    this.highlightTags = [];
    this.findText = '';
    this.feeds = [];
    this.savedViews = null;
    this.newOrder = null;
    this.newOnHome = {};
    this.viewChanges = Promise.resolve();
    this.imports = [];
    this.importFiles = [];
    this.settings = { ...DEFAULT_SETTINGS };
    this.savedHome = this.settings.home;
    this.settingsSaves = Promise.resolve();
    this.editingHome = false;
    this.progressSave = Promise.resolve();
    this.digest = null;
    this.digestSeq++;
    this.menuOpen = this.addOpen = this.paletteOpen = this.helpOpen = false;
    this.editing = this.reader = this.bulkList = null;
    this.toasts = [];
  }

  // ------------------------------------------------------------ data

  async refreshMeta() {
    try {
      [this.counts, this.tags, this.feeds] = await Promise.all([api.counts(), api.tags(), api.feeds(), this.loadViews()]);
      this.noteProcessing(this.counts);
      // The folder of the list can be gone, for example after a rename on another device. An open document stays open.
      const v = this.view;
      if (v.kind === 'feed' && v.folder && !this.openDocId && !this.hasFolder(v.folder)) this.navigate({ kind: 'feed', unseenOnly: false });
    } catch (e) {
      this.error(e);
    }
  }

  async loadHighlightTags() {
    // The answer can come after a sign-out, and then it is about another user.
    const epoch = this.epoch;
    try {
      const tags = await api.highlightTags();
      if (epoch === this.epoch) this.highlightTags = tags;
    } catch (e) {
      if (epoch === this.epoch) this.error(e);
    }
  }

  async loadImports() {
    try {
      this.imports = await api.imports();
    } catch (e) {
      this.error(e);
    }
  }

  /** Opens the Import screen. Files given here go straight to the review step. */
  openImport(files: File[] = []) {
    this.importFiles = files;
    if (this.view.kind !== 'import' || this.openDocId) this.navigate({ kind: 'import' });
  }

  // ------------------------------------------------------------ background processing

  /**
   * Keeps the UI current while the server fetches pages, reads PDFs and fetches new feeds. The counts are
   * polled about every 2 seconds, only while there is such work. When the number drops, the list reloads.
   */
  private noteProcessing(counts: Counts): boolean {
    const n = counts.processing ?? 0;
    const feeds = counts.feeds_pending ?? 0;
    const dropped = n < this.processing;
    const feedsDone = feeds < this.feedsPending;
    this.processing = n;
    this.feedsPending = feeds;
    if (dropped) {
      this.revision++;
      this.loadDocs(true);
    }
    if (feedsDone) api.feeds().then((f) => (this.feeds = f), () => {});
    if ((dropped || feedsDone) && this.view.kind === 'import' && !this.openDocId) this.loadImports();
    // A large backlog, such as an import, is polled less often: each poll can reload the list.
    if ((n > 0 || feeds > 0) && !this.pollTimer) this.pollTimer = setTimeout(() => this.poll(), n > 100 ? 5000 : 2000);
    return dropped;
  }

  private async poll() {
    this.pollTimer = undefined;
    if (!this.connected) return;
    try {
      const counts = await api.counts();
      this.counts = counts;
      if (this.noteProcessing(counts)) {
        [this.tags] = await Promise.all([api.tags(), this.loadViews()]);
      } else if (this.docs.some((d) => d.status === 'processing')) {
        // The count can stay the same when one job ends as another document arrives.
        this.loadDocs(true);
      }
    } catch {
      // The server may be restarting. Try again a little later.
      if (!this.pollTimer) this.pollTimer = setTimeout(() => this.poll(), 5000);
    }
  }

  async retry(doc: Doc) {
    try {
      const updated = await api.retry(doc.id);
      this.patchLocal(updated);
      this.toast('Trying again');
      this.refreshMeta();
      return updated;
    } catch (e) {
      this.error(e);
    }
  }

  private listParams(): ListParams | null {
    const v = this.view;
    const category = this.category || undefined;
    switch (v.kind) {
      case 'library':
        return { location: v.location, category };
      case 'feed':
        return { location: 'feed', feed_id: v.feedId, folder: v.folder, seen: v.unseenOnly ? false : undefined };
      case 'tag':
        return { tag: v.tag, category };
      case 'search': {
        const q = v.q.trim();
        if (!q) return null;
        return isFilterQuery(q) ? { filter: q, category } : { q, category };
      }
      case 'view': {
        const view = this.views.find((x) => x.id === v.id);
        if (!view) return null;
        const p: ListParams = { filter: view.query, sort: view.sort };
        if (view.split === 'location' && this.splitTab) p.location = this.splitTab;
        if (view.split === 'seen' && this.splitTab) p.seen = this.splitTab === 'seen';
        return p;
      }
      case 'trash':
        return { location: 'trash' };
      default:
        return null;
    }
  }

  /** `count` rows of a list, and whether there are more after them. */
  private async fetchRows(params: ListParams, offset: number, count: number): Promise<{ docs: Doc[]; more: boolean }> {
    const docs: Doc[] = [];
    // One row more than is asked for says if the list goes on.
    while (docs.length <= count) {
      const limit = Math.min(MAX_ROWS, count + 1 - docs.length);
      const page = await api.docs({ ...params, limit, offset: offset + docs.length });
      docs.push(...page);
      if (page.length < limit) break;
    }
    return { docs: unique(docs.slice(0, count)), more: docs.length > count };
  }

  /**
   * Loads the list. With `keepFocus` it is the same list again: it keeps as many rows as it had, so that the user stays at
   * the same place in it.
   */
  async loadDocs(keepFocus = false) {
    const params = this.listParams();
    const seq = ++this.loadSeq;
    this.asked = params;
    this.listError = this.moreError = this.loadError = '';
    this.loadingMore = false;
    this.nextPage = null;
    if (!params) {
      this.clearList();
      this.loading = false;
      return;
    }
    // A refresh can overtake the first load of a new list. Then it is that first load.
    const same = keepFocus && sameList(params, this.loaded);
    this.loading = true;
    try {
      const { docs, more } = await this.fetchRows(params, 0, same ? Math.max(PAGE, this.docs.length) : PAGE);
      if (seq !== this.loadSeq) return;
      // What is open and what has the focus can have changed since the request.
      const open = this.fromList ? this.openDocId : null;
      let focus = same ? this.focusIndex : 0;
      if (open) {
        focus = same ? this.placeIn(docs, open) : docs.findIndex((d) => d.id === open);
        this.fromList = focus >= 0;
        this.place = focus = Math.max(0, focus);
      } else if (same && this.justClosed && this.focused) {
        // The rows before it can be gone, for example items of "Unseen" that were read. The focus stays on its document.
        focus = this.placeIn(docs, this.focused.id);
      }
      this.justClosed = false;
      this.docs = same ? reuseUnchanged(this.docs, docs) : docs;
      this.more = more;
      this.loaded = params;
      if (!same) this.listNumber++;
      this.focusIndex = Math.min(focus, Math.max(0, docs.length - 1));
    } catch (e) {
      if (seq !== this.loadSeq) return;
      if (e instanceof ApiError && e.status === 400) {
        this.listError = e.message;
        this.clearList();
      } else if (sameList(params, this.loaded) || isSessionError(e)) {
        this.error(e);
      } else {
        // The rows of another list must not stay under the name of this one.
        this.loadError = (e as Error).message || 'Something went wrong.';
        this.clearList();
      }
    } finally {
      if (seq === this.loadSeq) this.loading = false;
    }
  }

  private clearList() {
    this.docs = [];
    this.more = this.fromList = false;
    this.loaded = null;
    this.focusIndex = 0;
  }

  /** Where a document of the list is in a newer list. If it left the list: the first row after it that is still there. */
  private placeIn(fresh: Doc[], open: string): number {
    const places = new Map(fresh.map((d, i) => [d.id, i]));
    const at = this.docs.findIndex((d) => d.id === open);
    for (const d of this.docs.slice(at < 0 ? this.place : at)) {
      const i = places.get(d.id);
      if (i !== undefined) return i;
    }
    return fresh.length;
  }

  /** Loads the next page of the list. After a failure only the user starts it again, with `again`. */
  loadMore(again = false): Promise<void> {
    if (this.nextPage) return this.nextPage;
    const params = this.loaded;
    // The view can change before the load of its list starts, for example while the user types a search.
    if (!params || !sameList(params, this.listParams()) || !this.more || this.loading || (this.moreError && !again)) return Promise.resolve();
    this.moreError = '';
    this.loadingMore = true;
    const seq = this.loadSeq;
    const load = this.addRows(params, seq)
      .catch((e) => {
        if (seq === this.loadSeq && !isSessionError(e)) this.moreError = (e as Error).message;
      })
      .finally(() => {
        // A newer load of the list has put its own state here.
        if (seq !== this.loadSeq) return;
        this.nextPage = null;
        this.loadingMore = false;
      });
    this.nextPage = load;
    return load;
  }

  private async addRows(params: ListParams, seq: number) {
    let offset = Math.max(0, this.docs.length - OVERLAP);
    let count = PAGE + OVERLAP;
    let checked = offset === 0;
    for (;;) {
      const { docs, more } = await this.fetchRows(params, offset, count);
      if (seq !== this.loadSeq) return;
      const known = new Set(this.docs.map((d) => d.id));
      const fresh = docs.filter((d) => !known.has(d.id));
      if (!checked && fresh.length === docs.length) {
        // The list on the server is shorter than here, for example because items of "Unseen" were opened. There can be
        // rows before this page that are not here, so look at all of it.
        [offset, count, checked] = [0, this.docs.length + PAGE, true];
        continue;
      }
      checked = true;
      this.docs.push(...fresh);
      this.more = more;
      // Many new documents at the top can push a whole page of known ones down.
      if (fresh.length || !more) return;
      offset += count;
      count = PAGE;
    }
  }

  navigate(view: View) {
    this.view = view;
    this.openDocId = null;
    this.fromList = this.justClosed = false;
    this.menuOpen = false;
    this.category = '';
    this.splitTab = '';
    this.loadDocs();
    this.refreshMeta();
  }

  open(doc: Doc) {
    const i = this.docs.findIndex((d) => d.id === doc.id);
    this.fromList = i >= 0;
    if (i >= 0) {
      this.focusIndex = this.place = i;
      this.docs[i].seen = true;
    }
    this.openDocId = doc.id;
  }

  closeDoc() {
    this.openDocId = null;
    this.justClosed = true;
    this.revision++;
    this.loadDocs(true);
    this.refreshMeta();
  }

  /** The index in the list of the document after (1) or before (-1) the open one. It can be outside the list. */
  private neighbourIndex(by: 1 | -1): number {
    const i = this.docs.findIndex((d) => d.id === this.openDocId);
    if (i >= 0) return i + by;
    return by === 1 ? this.place : this.place - 1;
  }

  /** The open document has a list, so there can be a next and a previous one. */
  get hasNeighbours(): boolean {
    return !!this.openDocId && this.fromList;
  }

  hasNeighbour(by: 1 | -1): boolean {
    const i = this.neighbourIndex(by);
    return this.hasNeighbours && i >= 0 && (i < this.docs.length || this.more);
  }

  /** The document after or before the open one. Loads the next page of the list if it is there. */
  async neighbour(by: 1 | -1): Promise<Doc | undefined> {
    const open = this.openDocId;
    if (!this.hasNeighbours) return;
    if (this.neighbourIndex(by) >= this.docs.length && this.more) {
      await this.loadMore(true);
      if (this.openDocId !== open) return;
    }
    return this.docs[this.neighbourIndex(by)];
  }

  /** Opens the document after or before the open one, in the order of the list. */
  async openNeighbour(by: 1 | -1) {
    const open = this.openDocId;
    if (!this.hasNeighbours) return this.toast('This document was not opened from a list');
    const doc = await this.neighbour(by);
    if (this.openDocId !== open) return;
    if (doc) this.open(doc);
    else if (this.moreError) this.toast(this.moreError, 'error');
    // A refresh of the list runs just now.
    else if (this.hasNeighbour(by)) this.toast('The list is still loading. Try again.');
    else this.toast(by === 1 ? 'This is the last document of the list' : 'This is the first document of the list');
  }

  /** Replaces a document in the current list after the server changed it. */
  patchLocal(doc: Doc) {
    const i = this.docs.findIndex((d) => d.id === doc.id);
    if (i >= 0) this.docs[i] = { ...this.docs[i], ...doc };
  }

  private dropLocal(id: string) {
    const i = this.docs.findIndex((d) => d.id === id);
    if (i < 0) return;
    if (id === this.openDocId) this.place = i;
    else if (i < this.place) this.place--;
    this.docs.splice(i, 1);
    if (i < this.focusIndex) this.focusIndex--;
    this.focusIndex = Math.min(this.focusIndex, Math.max(0, this.docs.length - 1));
  }

  // ------------------------------------------------------------ actions

  async save(url: string) {
    const doc = await api.save(url, this.saveLocation);
    this.toast(`Saved to ${LOCATION_LABEL[doc.location]}`);
    this.afterChange();
    return doc;
  }

  async upload(file: File) {
    const doc = await api.upload(file);
    if (this.saveLocation !== 'inbox') await api.update(doc.id, { location: this.saveLocation });
    this.toast(`Uploaded "${doc.title}"`);
    this.afterChange();
  }

  private afterChange() {
    this.revision++;
    this.loadDocs(true);
    this.refreshMeta();
  }

  async move(doc: Doc, to: Location) {
    const from = doc.location;
    if (from === to) return;
    try {
      await api.update(doc.id, { location: to });
      const v = this.view;
      const leavesList = (v.kind === 'library' && v.location !== to) || (v.kind === 'feed' && to !== 'feed');
      if (leavesList) this.dropLocal(doc.id);
      else this.patchLocal({ ...doc, location: to });
      this.revision++;
      this.refreshMeta();
      const undo = async () => {
        await api.update(doc.id, { location: from });
        this.afterChange();
      };
      this.pushUndo(`Moved to ${LOCATION_LABEL[to]}`, undo);
    } catch (e) {
      this.error(e);
    }
  }

  async trash(doc: Doc) {
    try {
      if (doc.deleted_at) {
        await api.remove(doc.id, true);
        this.dropLocal(doc.id);
        this.toast('Deleted');
      } else {
        await api.remove(doc.id);
        this.dropLocal(doc.id);
        this.pushUndo('Moved to Trash', async () => {
          await api.restore(doc.id);
          this.afterChange();
        });
      }
      this.revision++;
      this.refreshMeta();
    } catch (e) {
      this.error(e);
    }
  }

  async restore(doc: Doc) {
    await api.restore(doc.id);
    this.dropLocal(doc.id);
    this.toast('Restored');
    this.refreshMeta();
  }

  async setTags(doc: Doc, tags: string[]) {
    try {
      const updated = await api.update(doc.id, { tags });
      this.patchLocal(updated);
      this.tags = await api.tags();
      return updated;
    } catch (e) {
      this.error(e);
    }
  }

  /** The metadata of a document in the Trash stays as it is. So does that of one that is processing: an undo could put its placeholders back. */
  canEditMetadata(doc: Doc | null | undefined): doc is Doc {
    return !!doc && !doc.deleted_at && doc.status !== 'processing';
  }

  /** The last values of a document that are known here. */
  private latest(doc: Doc): Doc {
    return (this.reader?.doc?.id === doc.id ? this.reader.doc : this.docs.find((d) => d.id === doc.id)) ?? doc;
  }

  /** Opens the dialog, after a save that still runs: an edit in the Info panel can have ended just now. */
  async editMetadata(doc: Doc | null | undefined) {
    if (!doc) return;
    const open = this.openDocId;
    await this.metadataSave;
    const now = this.latest(doc);
    if (this.openDocId === open && this.canEditMetadata(now)) this.editing = now;
  }

  /** Saves the metadata that the user changed, one save after the other. The caller shows an error. */
  saveMetadata(doc: Doc, changes: Partial<Metadata>): Promise<void> {
    const save = this.metadataSave.then(() => this.storeMetadata(doc, changes));
    this.metadataSave = save.catch(() => {});
    return save;
  }

  private async storeMetadata(doc: Doc, changes: Partial<Metadata>) {
    // A job can have changed the document since the edit began, and the undo must not take that away.
    const before = $state.snapshot(this.latest(doc));
    const send = async (patch: Partial<Metadata> & { as_found?: string[] }) => {
      const updated = await api.update(doc.id, patch);
      this.patchLocal(updated);
      if (this.reader?.doc?.id === doc.id) this.reader.update(updated);
      this.revision++;
    };
    await send(changes);
    const fields = Object.keys(changes) as (keyof Metadata)[];
    const old = Object.fromEntries(fields.map((f) => [f, before[f] ?? '']));
    this.pushUndo('Metadata saved', () => send({ ...old, as_found: fields.filter((f) => !before.edited_fields.includes(f)) }));
  }

  /**
   * The screen shows a list of documents. Home does not, and neither does an empty search. True for a search without
   * words to search for, such as `???`: only the server knows what a word is, so it refuses the count and the dialog says why.
   */
  get canBulk(): boolean {
    return !this.openDocId && !this.listError && !this.loadError && !!this.listParams();
  }

  /** Opens the dialog for the current list, after a change of its view that still runs: a click on the button ends an edit of the query. */
  async openBulk() {
    const view = this.view;
    await this.viewChanges;
    if (this.view === view && this.canBulk && !this.dialogOpen) this.bulkList = this.listParams();
  }

  /** Does one thing with every document of a list. The caller shows an error. */
  async runBulk(list: ListParams, action: BulkAction) {
    try {
      const answer = await api.bulk({ list }, action);
      if (answer.count) this.pushUndo(bulkDone(action, answer.count), () => this.undoBulk(action, answer));
      else this.toast('There was nothing to change');
    } finally {
      // Also after an error: the server can have done it before the connection broke.
      this.afterChange();
    }
  }

  /** Puts back what a bulk action changed, and leaves the documents that were like that already. */
  private async undoBulk(action: BulkAction, { changed, made_seen }: BulkAnswer) {
    try {
      if ('move' in action) {
        for (const [from, ids] of Object.entries(changed)) await api.bulk({ ids }, { move: from as Location });
        // A move makes a document seen, also the one back.
        if (made_seen?.length) await api.bulk({ ids: made_seen }, { seen: false });
        return;
      }
      const ids = changed as string[];
      if ('add_tag' in action) await api.bulk({ ids }, { remove_tag: action.add_tag });
      else if ('remove_tag' in action) await api.bulk({ ids }, { add_tag: action.remove_tag });
      else if ('seen' in action) await api.bulk({ ids }, { seen: !action.seen });
      else if ('delete' in action) await api.bulk({ ids }, { restore: true });
      else await api.bulk({ ids }, { delete: true });
    } finally {
      // Also after an error: a part can be done.
      this.afterChange();
    }
  }

  async toggleFavorite(doc: Doc) {
    const has = doc.tags.includes('favorite');
    const updated = await this.setTags(doc, has ? doc.tags.filter((t) => t !== 'favorite') : [...doc.tags, 'favorite']);
    this.toast(has ? 'Removed from favorites' : 'Added to favorites');
    return updated;
  }

  async bump(doc: Doc) {
    await api.update(doc.id, { bump: true });
    this.toast('Moved to the top');
    this.loadDocs();
  }

  async toggleSeen(doc: Doc) {
    const updated = await api.update(doc.id, { seen: !doc.seen });
    this.patchLocal(updated);
    this.refreshMeta();
  }

  async setLibraryMode(mode: LibraryMode) {
    const old = this.settings.libraryMode;
    if (old === mode) return;
    const keep = MODES[mode].locations;
    // Documents in a location that the new mode does not have move to the nearest one.
    for (const loc of MODES[old].locations) {
      if (!keep.includes(loc)) await api.bulkMove(loc, loc === 'inbox' ? 'later' : keep[0]);
    }
    this.updateSettings({ libraryMode: mode });
    this.toast(`Library mode: ${MODES[mode].label}`);
    if (this.view.kind === 'library' && !keep.includes(this.view.location)) {
      this.navigate({ kind: 'library', location: keep[0] });
    } else this.afterChange();
  }

  // ------------------------------------------------------------ filtered views

  /** False until the views have arrived. Until then, nothing can say which sections Home has. */
  get viewsLoaded(): boolean {
    return this.savedViews !== null;
  }

  private async loadViews() {
    const seq = this.viewsSeq;
    const views = await api.views();
    // The answer to a change that ended in the meantime is newer.
    if (seq !== this.viewsSeq) return;
    this.savedViews = views;
    // Another device can have changed the query or the sort of the open view.
    if (this.view.kind === 'view' && !sameList(this.asked, this.listParams())) this.loadDocs(true);
  }

  /** Sends one change at a time, so that the last one wins on the server and here. Null means that there is nothing to send. */
  private changeViews(send: () => Promise<SavedView[]> | null): Promise<void> {
    const epoch = this.epoch;
    // The callers stop at this error, and nobody sees it.
    const checkUser = () => {
      if (epoch !== this.epoch) throw new ApiError(401, 'You signed out.');
    };
    const change = this.viewChanges.then(async () => {
      checkUser();
      const request = send();
      if (!request) return;
      const views = await withTimeout(request, 30_000);
      checkUser();
      this.viewsSeq++;
      this.savedViews = views;
    });
    this.viewChanges = change.catch(() => {});
    return change;
  }

  /** Moves a view to the place before or after another one. */
  async moveView(id: string, other: string, after: boolean) {
    const old = this.views.map((v) => v.id);
    const ids = old.filter((x) => x !== id);
    const at = ids.indexOf(other);
    // One of the two can be gone, for example deleted on another device.
    if (at < 0 || ids.length === old.length) return;
    ids.splice(after ? at + 1 : at, 0, id);
    if (ids.every((x, i) => x === old[i])) return;
    this.newOrder = ids;
    try {
      // A newer order has all of this one in it.
      await this.changeViews(() => (this.newOrder === ids ? api.orderViews(ids) : null));
      if (this.newOrder === ids) this.newOrder = null;
    } catch (e) {
      if (this.newOrder !== ids) return;
      this.newOrder = null;
      this.error(e);
      this.loadViews().catch(() => {});
    }
  }

  async createView(name: string, query: string) {
    try {
      let id = '';
      await this.changeViews(async () => {
        const made = await api.createView({ name, query });
        id = made.id;
        return made.views;
      });
      this.navigate({ kind: 'view', id });
      return true;
    } catch (e) {
      this.error(e);
      return false;
    }
  }

  async updateView(id: string, patch: Partial<SavedView>) {
    try {
      await this.changeViews(() => api.updateView(id, patch));
      if (patch.split) this.splitTab = '';
      if (patch.query !== undefined || patch.sort || patch.split) this.loadDocs();
      return true;
    } catch (e) {
      this.error(e);
      return false;
    }
  }

  async removeView(id: string) {
    try {
      await this.changeViews(() => api.removeView(id));
      if (this.view.kind === 'view' && this.view.id === id) this.navigate({ kind: 'views' });
    } catch (e) {
      this.error(e);
    }
  }

  // ------------------------------------------------------------ sections of Home

  async loadDigest() {
    const seq = ++this.digestSeq;
    // A save that hangs must not hold up the digest.
    await withTimeout(this.progressSave, 3000).catch(() => {});
    if (seq !== this.digestSeq) return;
    const digest = await api.digest(today()).catch((e) => ({ error: (e as Error).message }));
    if (seq === this.digestSeq) this.digest = digest;
  }

  /** Opens Home with the controls for its sections. */
  editHome() {
    if (this.view.kind !== 'home' || this.openDocId) this.navigate({ kind: 'home' });
    this.editingHome = true;
  }

  /** Saves a layout at once. The save goes back to the last one that the server has if it fails. */
  private setHome(home: HomeLayout | null) {
    if (home) this.updateSettings({ home }, 0);
  }

  moveSection(section: HomeSection, by: -1 | 1) {
    this.setHome(moveSection(this.settings.home, this.views, section.key, by));
  }

  /** Puts a section on Home, or takes it away. */
  showSection(section: HomeSection, show: boolean) {
    if (section.view) this.showOnHome(section.view, show);
    else this.setHome(hideSection(this.settings.home, this.views, section.key, !show));
  }

  /** Puts a view at the end of Home, or takes it away. */
  async showOnHome({ id }: SavedView, on: boolean) {
    const change = { on };
    this.newOnHome = { ...this.newOnHome, [id]: change };
    if (on) this.setHome(putViewLast(this.settings.home, this.views, id));
    // False after a newer change of the same view, and after the user signed out.
    const isLast = () => this.newOnHome[id] === change;
    try {
      await this.changeViews(() => (isLast() ? api.updateView(id, { on_home: on }) : null));
    } catch (e) {
      if (!isLast()) return;
      this.error(e);
      this.loadViews().catch(() => {});
    } finally {
      if (isLast()) {
        const { [id]: _, ...others } = this.newOnHome;
        this.newOnHome = others;
      }
    }
  }

  /** Shows all built-in sections, in the default order. The views on Home stay there. */
  resetHome() {
    this.setHome({ order: [], hidden: [] });
  }

  // ------------------------------------------------------------ feed folders

  private hasFolder(name: string): boolean {
    return this.folders.some((f) => f.name === name);
  }

  /** Saves which folders are open, without those that are gone: a later folder with the same name starts closed. */
  private saveOpenFolders(names: string[]) {
    const open = [...new Set(names)].filter((n) => this.hasFolder(n));
    if (open.join('\0') !== this.settings.openFolders.join('\0')) this.updateSettings({ openFolders: open });
  }

  /** Takes the feeds that the server gave after a change that can end a folder. */
  setFeeds(feeds: Feed[]) {
    this.feeds = feeds;
    this.saveOpenFolders(this.settings.openFolders);
  }

  toggleFolder(name: string) {
    const open = this.settings.openFolders;
    this.saveOpenFolders(open.includes(name) ? open.filter((n) => n !== name) : [...open, name]);
  }

  /** Errors go to the caller. */
  async renameFolder(from: string, to: string) {
    this.feeds = await api.renameFolder(from, to);
    this.saveOpenFolders(this.settings.openFolders.map((n) => (n === from ? to : n)));
  }

  /** Changes settings here, and saves them after a moment without another change. */
  /** A theme is saved at once: after a reload the theme from the server wins over the one on the device. */
  updateSettings(patch: Partial<Settings>, wait = patch.theme ? 0 : 400) {
    this.settings = { ...this.settings, ...patch };
    if (patch.theme) applyTheme(patch.theme);
    clearTimeout(this.settingsTimer);
    this.settingsTimer = setTimeout(() => this.saveSettings(), wait);
  }

  /** Sends one save at a time, so that the last one wins on the server. */
  private saveSettings() {
    const epoch = this.epoch;
    this.settingsSaves = this.settingsSaves.then(async () => {
      if (epoch !== this.epoch) return;
      const home = this.settings.home;
      try {
        await withTimeout(api.saveSettings($state.snapshot(this.settings)), 30_000);
        if (epoch === this.epoch) this.savedHome = home;
      } catch (e) {
        // A newer layout has a save of its own. For other settings, the next save sends them again.
        if (epoch !== this.epoch || this.settings.home !== home || home === this.savedHome) return;
        this.settings = { ...this.settings, home: this.savedHome };
        this.error(e);
      }
    });
  }

  // ------------------------------------------------------------ shortcuts

  /** The action that a key press means in this scope. The caller checks first that no dialog is open and nobody types. */
  actionFor<S extends Scope>(e: KeyboardEvent, scope: S) {
    return findAction(e, scope, this.keys);
  }

  /** The key of an action as people see it, or nothing. */
  keyOf(id: ActionId): string {
    return mainKeySign(this.keys, id);
  }

  /** A tooltip with the key of the action, if it has one. */
  withKey(text: string, id: ActionId): string {
    const key = this.keyOf(id);
    return key ? `${text} (${key})` : text;
  }

  /** The tooltip of a button that moves a document. */
  moveTitle(to: Location, scope: 'lists' | 'reading'): string {
    const text = `Move to ${LOCATION_LABEL[to]}`;
    return to === 'feed' ? text : this.withKey(text, `${scope}.${to}`);
  }

  setShortcuts(shortcuts: Shortcuts) {
    this.updateSettings({ shortcuts }, 0);
  }

  // ------------------------------------------------------------ undo and toasts

  private pushUndo(label: string, run: () => Promise<void>) {
    this.undoStack.push({ id: ++this.undoId, label, run });
    if (this.undoStack.length > 50) this.undoStack.shift();
    this.toast(label, 'info', () => this.undo());
  }

  async undo() {
    const last = this.undoStack.pop();
    if (!last) return this.toast('Nothing to undo');
    const epoch = this.epoch;
    try {
      await last.run();
      this.toast(`Undone: ${last.label}`);
    } catch (e) {
      if (epoch !== this.epoch || !canTryAgain(e)) return this.error(e);
      // Back in its place: there can be a newer one by now.
      this.undoStack = [...this.undoStack, last].sort((a, b) => a.id - b.id);
      this.toast(`Not undone: ${last.label}. ${(e as Error).message}`, 'error', () => this.undo());
    }
  }

  toast(text: string, kind: 'info' | 'error' = 'info', undo?: () => void) {
    const id = ++this.toastId;
    this.toasts = [...this.toasts.slice(-2), { id, text, kind, undo }];
    // A toast with Undo stays longer: on a phone it is the fastest way to undo.
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), undo ? 8000 : kind === 'error' ? 6000 : 3500);
  }

  error(e: unknown) {
    if (isSessionError(e)) return;
    this.toast((e as Error).message || 'Something went wrong.', 'error');
  }
}

export const app = new AppState();
