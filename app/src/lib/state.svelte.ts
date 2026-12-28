import { addressOf, insteadOfGone, type Place } from './address';
import { api, ApiError, configure, defaultServer, dropChanges, isSessionError, isTauri, OfflineError, servedByServer, whenSessionEnds, type BulkAction, type BulkAnswer, type ListParams } from './api';
import { connection, NEEDS_CONNECTION } from './connection.svelte';
import { copy } from './copy';
import { NeedsServer } from './filter';
import { AddressBar } from './history';
import { hideSection, homeSections, moveSection, putViewLast, readLayout, type HomeSection } from './home';
import { readLayoutSetting } from './pages';
import { Modals, type Modal } from './modals';
import { player } from './player.svelte';
import type { MarkRange } from './queue';
import { problemName, undoSays } from './organize';
import { findAction, mainKeySign, readShortcuts, resolveKeys, type ActionId, type Scope } from './shortcuts';
import type { AccountLink, Counts, Digest, Doc, Feed, FeedFolder, Frequency, Highlight, HomeLayout, ImportRecord, Layout, LibraryMode, Location, LogEntry, Metadata, Organized, ReviewItem, SavedView, Settings, Shortcuts, SignedIn, Tag, Topic, User, View, PdfMode } from './types';
import { count } from './drafts';
import { localName } from './local';
import { StuckError } from './order';
import { readRate } from './speech';
import { linkAfter, linksAfter } from './shares';
import { Reloads } from './reload';
import { sync } from './sync.svelte';
import type { Changed } from './syncrules';
import { DailyReview, type ReviewShown } from './review';
import { MAX_TEMPLATE, unixLines } from './template';
import { applyTheme, readTheme } from './theme';
import { closePdfPrint, copyText, documents, parseAccountLink, today } from './util';

const CONN_KEY = 'margin.connection';

/** How long a start waits for the server before it shows the local copy, from the moment that the browser asked for the page. */
const START_TIMEOUT = 3000;
/** The part of it that the server has at least, also when the page itself came late. */
const LEAST_WAIT = 1500;
/** How long a sign-out waits for the server. */
const SIGN_OUT_TIMEOUT = 4000;

/** How many documents a list loads at a time. */
const PAGE = 200;
/** After a key in a field, the user still types for this long. */
const TYPES = 3000;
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
  layout: 'scroll',
  autoHighlight: true,
  speechRate: 1,
  onlineVoices: false,
  afterMove: 'next',
  openPdfs: 'pages',
  pdfHintSeen: false,
  openFolders: [],
  home: { order: [], hidden: [] },
  shortcuts: {},
  dailyReview: true,
  reviewCount: 5,
  notebookTemplate: '',
};

/** How many highlights the daily review can have. The server has the same limits (`review.rs`). */
export const MOST_REVIEWS = 20;
const readReviewCount = (value: unknown) => (typeof value === 'number' && Number.isFinite(value) ? Math.min(MOST_REVIEWS, Math.max(1, Math.trunc(value))) : DEFAULT_SETTINGS.reviewCount);

function readTemplate(value: unknown): string {
  const template = typeof value === 'string' ? unixLines(value) : '';
  return template.length <= MAX_TEMPLATE ? template : '';
}

export interface TopicEditing {
  /** Null for a new one. */
  topic: Topic | null;
  first: 'name' | 'description';
  /** How many topics are inside this one. */
  inside: number;
  /** After the dialog closed. `changed`: the server has something new. `name`: of the topic that was saved. */
  onclose: (changed: boolean, name?: string) => void;
}

/** In a `problem` view: a job looked at the document and found no topic for it. */
export const NO_TOPIC = 'no-topic';
/** The query of a list of what needs a look. */
export const problemQuery = (problem: string) => (problem === NO_TOPIC ? 'organized:true AND topic__exists:false' : `problem:${problem}`);

/** A search that has a field, such as `tag:favorite`, is a query in the language of filtered views. */
export function isFilterQuery(q: string): boolean {
  return /(^|[\s(])[a-z_]+:/i.test(q);
}

/**
 * What says that a row is another one. Each change on the server moves `rev`, also those that leave `updated_at` as it is: a job, a
 * public link. A change that waits on this device does not, so the fields that such a change can have are here too.
 */
const rowKey = (d: Doc) =>
  JSON.stringify([
    d.rev, d.updated_at, d.shared_at, d.status, d.error, d.title, d.found_title, d.author, d.site_name, d.excerpt, d.image_url, d.published_at, d.edited_fields,
    d.location, d.seen, d.reading_progress, d.furthest_progress, d.highlight_count, d.note, d.tags, d.deleted_at, d.saved_at, d.word_count, d.summary, d.kind, d.problem, d.topics,
  ]);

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
export function withTimeout<T>(request: Promise<T>, ms: number): Promise<T> {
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
  /** Another button. */
  action?: { label: string; run: () => void };
}

/** One thing that can be undone. Its `run` can run again after an error, also when the server did all or a part of it. */
interface Undo {
  id: number;
  label: string;
  run: () => Promise<string | void>;
  /** It works without a connection too. */
  canWait: boolean;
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

/** A bulk action also decides if public links work: what to say of them after it. */
function bulkLinks(action: BulkAction, { shared }: BulkAnswer): string {
  return 'delete' in action ? linksAfter('trash', shared) : 'restore' in action ? linksAfter('restore', shared) : '';
}

/** A toast with a second sentence, if there is one. */
const say = (text: string, more: string) => (more ? `${text}.${more}` : text);

/** The document that the reader shows, for changes that start outside the reader. */
export interface OpenReader {
  readonly doc: Doc | null;
  /** Shows the new values of the document. */
  update(doc: Doc): void;
  /** There is text to search. */
  readonly canFind: boolean;
  find(): void;
  /** What `jump` does now, or null if the reader is at the furthest place. */
  readonly jumpLabel: string | null;
  /** Goes to the furthest place that the user read, or back from there. */
  jump(): void;
  /** The furthest place is another one than the place on the screen. */
  readonly canSetFurthest: boolean;
  setFurthest(): void;
  /** The document is an article, so it can have pages. */
  readonly canPage: boolean;
  setLayout(layout: Layout): void;
  /** What the switch between the views of a PDF goes to now, or null if this is no PDF. */
  readonly otherPdfView: PdfMode | null;
  showPdf(view: PdfMode): void;
  /** `file`: the pages of a PDF, which print as they are. */
  readonly canPrint: 'article' | 'file' | null;
  /** `plain`: without highlights and notes. */
  print(plain?: boolean): void;
  /** There is an article to read aloud. `player` says if the device can do it. */
  readonly canListen: boolean;
  /** Starts, pauses or goes on. */
  listen(): void;
  /** Something of the library changed on another device, and the local copy has it now. */
  synced(changed: Changed): void;
  /** The connection is there again. */
  back(): void;
  /** A note that waited on this device is on the server. */
  noteSent(kind: 'document' | 'highlight', id: string, note: string): void;
  /** An undo gave a highlight this range. */
  rangeSet(id: string, range: MarkRange): void;
  /** The daily review gave a highlight other values. */
  markSet(id: string, values: Partial<Highlight>): void;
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
  /** Whose session it is. Without a connection, this says which local copy to open. */
  private userId = '';
  /** Ends the wait of a start for a server that does not answer. */
  private startTimer: ReturnType<typeof setTimeout> | undefined;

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
  /** Only the server can answer the query of this view. */
  needsServer = $state(false);
  /** The next refresh of the list keeps the focus on its document, not on its place: the reader closed, or another device changed something. */
  private justClosed = false;
  focusIndex = $state(0);
  openDocId = $state<string | null>(null);
  /** The open document was opened from `docs`, so it has a next and a previous one. */
  private fromList = $state(false);
  /** The open document came from the address. The next load of its list says if it is in there. */
  private findInList = false;
  /** Where the open document was in `docs`, for when it is not in there any more: the row that took its place. */
  private place = $state(0);

  counts = $state<Counts>({});
  tags = $state<Tag[]>([]);
  /** The tags on highlights. Loaded where they are used. */
  highlightTags = $state<Tag[]>([]);
  /** The topics, by name. Loaded where they are used, null until then. */
  topics = $state.raw<Topic[] | null>(null);
  /** They come from the copy on this device, so there are no descriptions. */
  topicsLocal = $state(false);
  private topicsSeq = 0;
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
  /** They come from the copy on this device, which can be without a new one. */
  viewsLocal = $state(false);
  /** Why the last load of the views failed. */
  viewsError = $state('');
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
  /** The built-in sections of Home that Settings turned off. */
  private readonly offHome = $derived(this.settings.dailyReview ? [] : ['review']);
  /** The sections of Home, and those that are not on it. */
  readonly home = $derived(homeSections(this.settings.home, this.views, this.offHome));
  /** Home shows the controls that move and hide its sections. */
  editingHome = $state(false);
  /** Increases when data changes outside the current list, so that Home reloads. */
  revision = $state(0);
  /** The last Daily Digest, or why there is none. It stays here, so that Home shows it at once when it opens again. */
  digest = $state.raw<Digest | { error: string } | null>(null);
  private digestSeq = 0;
  /** The last daily review, or why there is none. */
  review = $state.raw<ReviewShown | null>(null);
  private readonly reviews = new DailyReview({
    get: api.review,
    done: api.reviewDone,
    setReview: (h, review) => api.updateHighlight(h, { review }),
    today,
    isOffline: (e) => e instanceof OfflineError || connection.away,
    isGone: (e) => e instanceof ApiError && (e.status === 404 || e.status === 400),
    show: (review) => (this.review = review),
    changed: (id, values) => this.reader?.markSet(id, values),
  });
  /** The highlight on the review screen, for when the user comes back from its document or takes a "Never again" back. */
  reviewAt = $state<string | null>(null);
  /** The highlight that the next document opens at. */
  private askedHighlight: string | null = null;
  /** Ends when the last reading progress has its answer. The reader sends one as it closes, and the Daily Digest shows it. */
  progressSave: Promise<unknown> = Promise.resolve();

  /** Past imports, with live progress. Loaded by the Import screen and kept current by the processing poll. */
  imports = $state<ImportRecord[]>([]);
  /** Files that were dropped on the window, for the Import screen to read. */
  importFiles = $state.raw<File[]>([]);

  /** The sidebar is open over the screen. Only the phone layout has this. */
  menuOpen = $state(false);
  /** The dialogs that are on the screen, the top one last. Those of the fields below, and the questions that a screen asks by itself. */
  modals = $state.raw<readonly Modal[]>([]);
  private readonly stack = new Modals({
    show: (open) => (this.modals = open),
    isFree: () => !document.activeElement || document.activeElement === document.body,
  });
  addOpen = $state(false);
  paletteOpen = $state(false);
  helpOpen = $state(false);
  /** The document in the "Edit metadata" dialog. */
  editing = $state.raw<Doc | null>(null);
  /** The document in the "Share highlights" dialog. */
  sharing = $state.raw<Doc | null>(null);
  /** The document in the dialog for its summary, kind and topics. */
  describing = $state.raw<Doc | null>(null);
  /** The document in the dialog with what the job changed. */
  logOf = $state.raw<Doc | null>(null);
  /** The topic in its dialog, or a new one. */
  topicEditing = $state.raw<TopicEditing | null>(null);
  /** The list in the "Bulk actions" dialog, as it was when the dialog opened. */
  bulkList = $state.raw<ListParams | null>(null);
  /** The question before a sign-out that would lose something: what that is, and what happens after a yes. */
  leaving = $state.raw<{ lost: string; go: () => Promise<void> } | null>(null);
  /** The dialog with what the server refused. */
  problemsOpen = $state(false);
  reader = $state.raw<OpenReader | null>(null);
  /** Ends when the last save of metadata has its answer. */
  private metadataSave: Promise<void> = Promise.resolve();
  toasts = $state<Toast[]>([]);

  private undoStack: Undo[] = [];
  private undoId = 0;
  private toastId = 0;
  private settingsTimer: ReturnType<typeof setTimeout> | undefined;
  /**
   * The settings here can be old, because they come from the copy or from before a time without a connection. They are saved as
   * a whole, so what the user changes waits here until those of the server have come.
   */
  private held: Partial<Settings> | null = null;
  /** The user asked for the sign-out that runs now. */
  private signingOut = false;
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
  /** When the user last typed in a field. */
  private typedAt = 0;
  private reloads = new Reloads(() => this.connected && this.refreshQuietly(), () => this.inUse);

  /** The desktop app has no address, no reload and no Back. */
  private readonly bar = isTauri ? null : new AddressBar(window);

  constructor() {
    window.addEventListener('input', () => (this.typedAt = Date.now()), true);
    whenSessionEnds(() => this.sessionEnded());
    connection.onRefused = () => this.sayOffline();
    connection.onBack = () => this.back();
    sync.onChanged = (changed, lists) => {
      if (!this.connected) return;
      this.reader?.synced(changed);
      if (lists) this.reloads.ask();
    };
    sync.onSent = (sent, refused) => {
      if (!this.connected) return;
      this.showServer();
      if (!sent && !refused) return;
      const done = sent ? `${count(sent, 'change')} sent.` : '';
      this.toast([done, refused && `${sent ? refused : count(refused, 'change')} could not be applied.`].filter(Boolean).join(' '), refused ? 'error' : 'info');
    };
    sync.onNote = (kind, id, note) => {
      this.reader?.noteSent(kind, id, note);
      if (kind === 'highlight') this.patchReview(id, { note: note || null });
      if (kind === 'document') this.docs = this.docs.map((d) => (d.id === id ? { ...d, note } : d));
    };
    copy.inUse = (name) => {
      const { server, token, user } = this.stored();
      return !!token && !!user && localName(server ?? '', user) === name;
    };
    // An action without a place for its errors. The user has the message already, or is gone.
    window.addEventListener('unhandledrejection', (e) => (e.reason instanceof OfflineError || isSessionError(e.reason)) && e.preventDefault());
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
      case 'topics':
        return 'Topics';
      case 'topic':
        return v.topic;
      case 'problem':
        return v.problem === NO_TOPIC ? 'No topic' : problemName(v.problem);
      case 'trash':
        return 'Trash';
      case 'feeds':
        return 'Manage feeds';
      case 'views':
        return 'Filtered views';
      case 'highlights':
        return 'Highlights';
      case 'review':
        return 'Daily review';
      case 'import':
        return 'Import';
      case 'settings':
        return 'Settings';
    }
  }

  /** A dialog or the menu is open, so the keys of the screen behind it do nothing. */
  get dialogOpen(): boolean {
    return this.menuOpen || this.modals.length > 0;
  }

  /** Only for `Dialog.svelte`. `from`: what gets the focus back at the end. */
  openModal(modal: Modal, from: HTMLElement | null) {
    this.stack.enter(modal, from);
  }

  closeModal(modal: Modal) {
    this.stack.leave(modal);
  }

  // ------------------------------------------------------------ connection

  async init() {
    const saved = this.stored();
    this.server = saved.server || defaultServer;
    this.token = saved.token || '';
    this.userId = saved.user || '';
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

  /** The session that this browser has now. Another tab can have changed it. */
  private stored(): { server?: string; token?: string; user?: string } {
    try {
      return JSON.parse(localStorage.getItem(CONN_KEY) ?? '{}') ?? {};
    } catch {
      return {};
    }
  }

  private remember() {
    localStorage.setItem(CONN_KEY, JSON.stringify({ server: this.server, token: this.token, user: this.token ? this.userId : undefined }));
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
    if (address !== this.server) {
      if (this.token && this.userId) copy.forget(localName(this.server, this.userId));
      this.token = '';
    }
    this.server = address;
    configure(address, '');
    if (!this.token) copy.tidy();
    else if (this.userId && !linkToken) {
      // The copy opens while the server is asked. It shows the library after a moment, also when the request hangs or the copy
      // itself comes later than that. The app keeps trying.
      connection.start();
      const { epoch } = this;
      const waited = new Promise<void>((go) => (this.startTimer = setTimeout(go, Math.max(LEAST_WAIT, START_TIMEOUT - performance.now()))));
      Promise.all([sync.prepare(address, this.userId), waited]).then(([ready]) => ready && this.connecting && epoch === this.epoch && connection.showCopy());
    }
    try {
      const status = await api.status().catch((e) => {
        // The page of a web app, or an error, is not the answer of a Margin server.
        throw e instanceof ApiError && (e.status === 0 || e.status >= 500) ? e : new Error('This is not a Margin server, or its version is too old for this app.');
      });
      if (status.name !== 'margin-server') throw new Error('This is not a Margin server.');
      this.registrationOpen = status.registration_open;
      if (status.setup_required) {
        this.token = '';
        sync.stop();
        copy.forget();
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
      clearTimeout(this.startTimer);
      if (!this.connected) connection.stop();
      this.connecting = false;
    }
  }

  private async openLink(token: string) {
    this.reset(!!this.token);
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
    const [user, { settings, local }] = await Promise.all([api.me(), api.settings()]);
    clearTimeout(this.startTimer);
    this.user = user;
    this.takeSettings(settings);
    this.held = local ? {} : null;
    this.userId = user.id;
    this.remember();
    connection.start();
    sync.start(this.server, user);
    // Before the screen, so that Home does not load for nothing.
    this.show(this.placeInAddress(), true);
    this.screen = 'app';
    this.writeAddress(true);
    // The server can have answered while the copy was read, and `back` had no screen to load then.
    if (local && !connection.away) this.back();
    else await this.refreshMeta();
  }

  private takeSettings(settings: Partial<Settings>) {
    this.settings = { ...DEFAULT_SETTINGS, ...settings, theme: readTheme(settings.theme), home: readLayout(settings.home), layout: readLayoutSetting(settings.layout), speechRate: readRate(settings.speechRate), onlineVoices: settings.onlineVoices === true, openPdfs: settings.openPdfs === 'text' ? 'text' : 'pages', pdfHintSeen: settings.pdfHintSeen === true, shortcuts: readShortcuts(settings.shortcuts), dailyReview: settings.dailyReview !== false, reviewCount: readReviewCount(settings.reviewCount), notebookTemplate: readTemplate(settings.notebookTemplate) };
    this.savedHome = this.settings.home;
    applyTheme(this.settings.theme);
    if (this.rateHere === null) player.setRate(this.settings.speechRate);
    player.setOnline(this.settings.onlineVoices);
  }

  /** The connection is there again: the server answers in place of the copy. */
  private back() {
    sync.back();
    if (!this.connected) return;
    this.held ??= {};
    this.refreshAccount();
    // Changes that wait go first, and until then the lists stay as the user left them. `sync.onSent` says when.
    if (!copy.leads) this.showServer();
  }

  /** Loads what the server has now in place of what the copy showed. */
  private showServer() {
    this.reader?.back();
    this.refreshAll();
  }

  /** Gets the user and the settings of the server, and saves what the user changed until they came. */
  private async refreshAccount() {
    const { epoch } = this;
    try {
      const [user, { settings, local }] = await Promise.all([api.me(), api.settings()]);
      // The next end of a connection problem tries again.
      if (epoch !== this.epoch || local) return;
      const { held } = this;
      this.held = null;
      this.user = user;
      this.takeSettings(settings);
      const view = this.allowed(this.view);
      if (view !== this.view && !this.openDocId) this.leaveFor(view);
      if (held && Object.keys(held).length) this.updateSettings(held, 0);
      if (this.rateHere !== null) this.setSpeechRate(this.rateHere);
    } catch {
      setTimeout(() => epoch === this.epoch && this.held && !connection.away && this.refreshAccount(), 5000);
    }
  }

  /**
   * Loads what is on the screen again. The focus stays on its document. The list of an open document stays as it is until the
   * reader closes: items of "Unseen" that were just read would leave it, and "Previous" could not go back to them.
   */
  private async refreshAll() {
    this.reloads.done();
    this.revision++;
    this.justClosed = true;
    if (this.openDocId && this.fromList) return this.refreshMeta();
    await Promise.all([this.loadDocs(true), this.refreshMeta(true)]);
    // The list can be from before the job ended, and the counts from after it.
    if (!this.processing && !this.openDocId && this.docs.some((d) => d.status === 'processing')) this.reloads.ask();
  }

  /** The same because of a change elsewhere. Under an open document nothing loads: its end does that, and the sidebar is enough. */
  private refreshQuietly() {
    if (this.openDocId) this.refreshMeta(true);
    else this.refreshAll();
  }

  /** The user types or has something open that new lists could disturb. */
  private get inUse(): boolean {
    return (this.dialogOpen && !this.menuOpen) || this.editingHome || Date.now() - this.typedAt < TYPES;
  }

  /** Starts the app after a sign-in, a setup or a link. Errors of `request` go to the form. */
  async signIn(request: Promise<SignedIn>) {
    const { token } = await request;
    if (this.token) {
      // Someone else was signed in here, and used a link. Their session on this device ends.
      configure(this.server, this.token);
      await this.endSession();
    }
    this.reset();
    this.token = token;
    this.link = null;
    this.notice = '';
    this.remember();
    await this.enter();
  }

  /** Tells the server that the session ends, and waits a few seconds at most. Gives false if the server did not hear of it. */
  private async endSession(): Promise<boolean> {
    try {
      await withTimeout(api.signOut(), SIGN_OUT_TIMEOUT);
      return true;
    } catch (e) {
      // The session can be over already.
      return e instanceof ApiError && e.status === 401;
    }
  }

  /** Does something that ends the session, and asks first if this device has something that the server does not. */
  private async leave(go: () => Promise<void>) {
    const { epoch } = this;
    // The click can have ended an edit just now, so its note is still on its way.
    for (let i = 0; i < 20 && copy.sending.size && !connection.offline; i++) await new Promise((go) => setTimeout(go, 100));
    const lost = await copy.unsaved();
    if (epoch !== this.epoch) return;
    if (lost) this.leaving = { lost, go };
    else await go();
  }

  /** For a button: signs out, after a question if something would be lost. */
  askSignOut() {
    return this.leave(() => this.signOut());
  }

  /** Ends the session on the server and here. Without a connection, only here. */
  async signOut() {
    const { epoch } = this;
    this.signingOut = true;
    try {
      const ended = await this.endSession();
      if (epoch === this.epoch)
        this.sessionEnded(ended ? '' : 'You are signed out on this device, but the server did not answer, so the session is still open there. To end it, sign in again and remove it from the devices in Settings, Account.');
      // The server said that it was over already, and the sign-in screen is there. The user asked for it, so there is nothing to tell.
      else if (ended) this.notice = '';
    } finally {
      this.signingOut = false;
    }
  }

  async changeServer() {
    const go = async () => {
      if (this.connected) await this.signOut();
      else this.notice = '';
      this.connectError = '';
      this.screen = 'server';
    };
    await (this.connected ? this.leave(go) : go());
  }

  private sessionEnded(notice = 'Your session has ended. Sign in again.') {
    // Not if the app never opened: then the address is where the user wants to go after the sign-in.
    if (this.connected) this.bar?.clear();
    // In the meantime somebody can have signed in with another tab. That session stays, and so does its copy.
    const { token } = this.stored();
    const mine = !token || token === this.token;
    // Asked before the copy goes away.
    const lost = this.signingOut ? null : copy.unsaved();
    if (this.reset() && lost) {
      const { epoch } = this;
      lost.then((what) => {
        if (what && epoch === this.epoch && this.notice === notice) this.notice = `${notice} Not saved, and gone from this device: ${what}.`;
      });
    }
    this.token = '';
    configure(this.server, '');
    if (mine) this.remember();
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
   * Gives true if the copy on this device is deleted.
   */
  private reset(keepCopy = false): boolean {
    let deleted = false;
    closePdfPrint();
    player.drop();
    this.rateHere = null;
    sync.stop();
    dropChanges();
    connection.stop();
    clearTimeout(this.startTimer);
    // The next user of this device must not find it.
    if (!keepCopy) {
      const { token } = this.stored();
      const name = this.userId ? localName(this.server, this.userId) : undefined;
      // Another tab can have a newer session of the same user, and that one uses the copy.
      if (name && token !== this.token && copy.inUse(name)) copy.close();
      else {
        copy.forget(name);
        deleted = true;
      }
      this.userId = '';
    }
    clearTimeout(this.settingsTimer);
    this.held = null;
    clearTimeout(this.pollTimer);
    this.pollTimer = undefined;
    this.reloads.stop();
    this.processing = this.feedsPending = 0;
    this.loadSeq++;
    this.viewsSeq++;
    this.epoch++;
    this.undoStack = [];
    this.user = null;
    this.view = { kind: 'home' };
    this.category = this.splitTab = this.listError = '';
    this.docs = [];
    this.loading = this.more = this.loadingMore = this.fromList = this.findInList = false;
    this.moreError = this.loadError = '';
    this.needsServer = false;
    this.nextPage = null;
    this.loaded = this.asked = null;
    this.justClosed = false;
    this.focusIndex = this.place = 0;
    this.openDocId = null;
    this.counts = {};
    this.tags = [];
    this.highlightTags = [];
    this.topics = null;
    this.topicsLocal = false;
    this.topicsSeq++;
    this.findText = '';
    this.feeds = [];
    this.savedViews = null;
    this.viewsLocal = false;
    this.viewsError = '';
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
    this.digest = this.reviewAt = this.askedHighlight = null;
    this.digestSeq++;
    this.reviews.reset();
    this.closeDialogs();
    this.reader = null;
    this.toasts = [];
    return deleted;
  }

  private closeDialogs() {
    this.menuOpen = this.addOpen = this.paletteOpen = this.helpOpen = this.problemsOpen = false;
    this.editing = this.sharing = this.describing = this.logOf = this.topicEditing = this.bulkList = this.leaving = null;
    // The questions of a screen are not in these fields.
    this.stack.closeAll();
  }

  // ------------------------------------------------------------ address

  /** Where the address says to go. Home, if it means nothing here. */
  private placeInAddress(): Place {
    const place = this.bar?.read();
    return place ? { view: this.allowed(place.view), doc: place.doc } : { view: { kind: 'home' }, doc: null };
  }

  /** The view, or another one if the settings do not have it. Settings from the copy can be old, so then every view may show. */
  private allowed(view: View): View {
    if (this.held) return view;
    if (view.kind === 'review' && !this.settings.dailyReview) return { kind: 'home' };
    if (view.kind === 'library' && !this.locations.includes(view.location)) return { kind: 'library', location: this.saveLocation };
    return view;
  }

  /** Puts the place of the app in the address. The effect in `App.svelte` calls it for every change of the place. */
  writeAddress(instead = false) {
    const place = { view: this.view, doc: this.openDocId };
    if (this.connected) this.bar?.write(place, instead);
  }

  /** The user went back or forward in the history of the browser. */
  readAddress() {
    if (!this.bar) return;
    // `openLinkInAddress` takes an invitation.
    if (parseAccountLink(location.href)) return this.bar.forget();
    if (this.bar.arrived() || !this.connected) return;
    // Some fields save when the user leaves them, and need their view for that.
    (document.activeElement as HTMLElement | null)?.blur();
    // They belong to the screen that goes away.
    this.closeDialogs();
    this.show(this.placeInAddress());
    // For an address that means nothing.
    this.writeAddress(true);
  }

  /** Goes to a place without a new entry in the history. */
  private show({ view, doc }: Place, starting = false) {
    const sameList = addressOf(view) === addressOf(this.view);
    if (!sameList) {
      // A start loads the counts by itself.
      if (starting) this.goTo(view);
      else this.navigate(view);
    } else if (this.openDocId && !doc) return this.closeDoc();
    if (!doc || doc === this.openDocId) return;
    const row = sameList && this.docs.find((d) => d.id === doc);
    if (row) return this.open(row);
    this.fromList = false;
    this.findInList = true;
    this.openDocId = doc;
  }

  /** The view on the screen is gone, for example deleted on another device. */
  private leaveFor(view: View) {
    this.navigate(view);
    this.writeAddress(true);
  }

  // ------------------------------------------------------------ data

  /** `withLists`: they load at the same time, so what the counts say is no reason to load them again. */
  async refreshMeta(withLists = false) {
    const { epoch, view } = this;
    try {
      const [counts, tags, { rows: feeds, local }, viewsLocal] = await Promise.all([api.counts(), api.tags(), api.feeds(), this.loadViews()]);
      if (epoch !== this.epoch) return;
      [this.counts, this.tags, this.feeds] = [counts, tags, feeds];
      this.noteProcessing(this.counts, withLists);
      // The folder of the list can be gone, for example after a rename on another device, and so can a feed or a view. An open document stays open.
      // These lists say nothing about a view that opened after the request: it can be newer than they are.
      if (this.openDocId || view !== this.view) return;
      const instead = insteadOfGone(view, { views: this.views, feeds, local: local || viewsLocal });
      if (instead) this.leaveFor(instead);
    } catch (e) {
      if (epoch === this.epoch) this.error(e);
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

  /** Loads the topics. Gives why that failed. */
  async loadTopics(): Promise<string> {
    const seq = ++this.topicsSeq;
    try {
      const { topics, local } = await api.topics();
      // A list with the descriptions is better than a newer one without them.
      if (seq === this.topicsSeq && !(local && this.topics && !this.topicsLocal)) [this.topics, this.topicsLocal] = [topics, local];
    } catch (e) {
      if (seq === this.topicsSeq && !isSessionError(e)) return (e as Error).message;
    }
    return '';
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
  private noteProcessing(counts: Counts, withLists = false) {
    const n = counts.processing ?? 0;
    const feeds = counts.feeds_pending ?? 0;
    const dropped = n < this.processing;
    const feedsDone = feeds < this.feedsPending;
    this.processing = n;
    this.feedsPending = feeds;
    if (dropped && !withLists) this.reloads.ask();
    if (feedsDone) api.feeds().then(({ rows }) => (this.feeds = rows), () => {});
    if ((dropped || feedsDone) && this.view.kind === 'import' && !this.openDocId) this.loadImports();
    // A large backlog, such as an import, is polled less often.
    if ((n > 0 || feeds > 0) && !this.pollTimer) this.pollTimer = setTimeout(() => this.poll(), n > 100 ? 5000 : 2000);
  }

  private async poll() {
    this.pollTimer = undefined;
    if (!this.connected) return;
    const { epoch } = this;
    try {
      const counts = await api.counts();
      this.counts = counts;
      this.noteProcessing(counts);
      // The count can stay the same when one job ends as another document arrives.
      if (this.docs.some((d) => d.status === 'processing')) this.reloads.ask();
    } catch {
      // The server may be restarting. Try again a little later.
      if (epoch === this.epoch && !this.pollTimer) this.pollTimer = setTimeout(() => this.poll(), 5000);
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
      case 'topic':
        return { filter: `topic:${v.topic}`, category };
      case 'problem':
        return { filter: problemQuery(v.problem), category };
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
    this.needsServer = false;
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
      const open = this.fromList || this.findInList ? this.openDocId : null;
      let focus = same ? this.focusIndex : 0;
      if (open) {
        const at = same && !this.findInList ? this.placeIn(docs, open) : docs.findIndex((d) => d.id === open);
        this.fromList = at >= 0;
        if (at >= 0) this.place = focus = at;
      } else if (same && this.justClosed && this.focused) {
        // The rows before it can be gone, for example items of "Unseen" that were read. The focus stays on its document.
        focus = this.placeIn(docs, this.focused.id);
      }
      this.justClosed = this.findInList = false;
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
      } else if (e instanceof NeedsServer) {
        this.needsServer = true;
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
    this.goTo(view);
    this.refreshMeta();
  }

  private goTo(view: View) {
    this.view = view;
    this.openDocId = null;
    this.fromList = this.findInList = this.justClosed = false;
    this.menuOpen = false;
    this.category = '';
    this.splitTab = '';
    this.loadDocs();
  }

  open(doc: Doc) {
    const i = this.docs.findIndex((d) => d.id === doc.id);
    this.fromList = i >= 0;
    this.findInList = false;
    if (i >= 0) {
      this.focusIndex = this.place = i;
      this.docs[i].seen = true;
    }
    this.openDocId = doc.id;
  }

  /** Opens a document at one of its highlights. */
  openAt(h: Pick<Highlight, 'id' | 'doc_id'>) {
    this.askedHighlight = h.id;
    this.fromList = this.findInList = false;
    this.openDocId = h.doc_id;
  }

  /** For the reader as it opens. */
  takeAskedHighlight(): string | null {
    const id = this.askedHighlight;
    this.askedHighlight = null;
    return id;
  }

  closeDoc() {
    this.openDocId = null;
    this.findInList = false;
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
    if (this.saveLocation !== 'inbox') await api.move(doc, this.saveLocation);
    this.toast(`Uploaded "${doc.title}"`);
    this.afterChange();
  }

  private afterChange() {
    // An action of a user who is gone can end only now.
    if (!this.connected) return;
    this.revision++;
    this.loadDocs(true);
    this.refreshMeta();
  }

  /** Gives the document as it is now, or null if it did not work. */
  async move(doc: Doc, to: Location): Promise<Doc | null> {
    const from = doc.location;
    if (from === to) return doc;
    try {
      const updated = await api.move(doc, to);
      const v = this.view;
      const leavesList = (v.kind === 'library' && v.location !== to) || (v.kind === 'feed' && to !== 'feed');
      if (leavesList) this.dropLocal(doc.id);
      else this.patchLocal(updated);
      this.revision++;
      this.refreshMeta();
      const undo = async () => {
        await api.move({ ...updated, location: to }, from);
        this.afterChange();
      };
      this.pushUndo(`Moved to ${LOCATION_LABEL[to]}`, undo, true);
      return updated;
    } catch (e) {
      this.error(e);
      return null;
    }
  }

  /** Gives false if it did not work. */
  async trash(doc: Doc): Promise<boolean> {
    try {
      if (doc.deleted_at) {
        await api.remove(doc.id);
        this.dropLocal(doc.id);
        this.toast('Deleted');
      } else {
        const { shared_at } = this.latest(doc);
        const done = await api.trash(doc.id);
        this.dropLocal(doc.id);
        const label = 'Moved to Trash';
        const undo = async () => {
          const back = await api.restore(doc.id);
          this.afterChange();
          return say(`Undone: ${label}`, linkAfter('restore', !!(back ?? { shared_at }).shared_at, !!back));
        };
        this.pushUndo(label, undo, true, say(label, linkAfter('trash', done ? !!done.shared : !!shared_at, !!done)));
      }
      this.revision++;
      this.refreshMeta();
      return true;
    } catch (e) {
      this.error(e);
      return false;
    }
  }

  async restore(doc: Doc) {
    let back: Doc | null;
    try {
      back = await api.restore(doc.id);
    } catch (e) {
      return this.error(e);
    }
    this.dropLocal(doc.id);
    // The link was dead in the Trash, and nobody should find out later that it is not any more.
    this.toast(say('Restored', linkAfter('restore', !!(back ?? doc).shared_at, !!back)));
    this.refreshMeta();
  }

  async setTags(doc: Doc, tags: string[]) {
    try {
      const updated = await api.setTags(doc, tags);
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
  latest(doc: Doc): Doc {
    return (this.reader?.doc?.id === doc.id ? this.reader.doc : this.docs.find((d) => d.id === doc.id)) ?? doc;
  }

  /** Opens the dialog, after a save that still runs: an edit in the Info panel can have ended just now. */
  async editMetadata(doc: Doc | null | undefined) {
    if (!doc || !connection.mayChange(true)) return;
    const open = this.openDocId;
    await this.metadataSave;
    const now = this.latest(doc);
    if (this.openDocId === open && this.canEditMetadata(now)) this.editing = now;
  }

  /** Saves the metadata that the user changed, one save after the other. The caller shows an error. `asFound`: fields that are no edit but what Margin found. */
  saveMetadata(doc: Doc, changes: Partial<Metadata>, asFound: string[] = []): Promise<void> {
    const save = this.metadataSave.then(() => this.storeMetadata(doc, changes, asFound));
    this.metadataSave = save.catch(() => {});
    return save;
  }

  private async storeMetadata(doc: Doc, changes: Partial<Metadata>, asFound: string[] = []) {
    // A job can have changed the document since the edit began, and the undo must not take that away.
    const before = $state.snapshot(this.latest(doc));
    /** `from`: the values that this replaces. */
    const send = async (set: Partial<Metadata>, found: string[], from: Partial<Metadata>, edited: string[]) => {
      const updated = await api.editMetadata(before, set, found, { values: from, edited });
      this.patchLocal(updated);
      if (this.reader?.doc?.id === doc.id) this.reader.update(updated);
      this.revision++;
    };
    const fields = Object.keys(changes) as (keyof Metadata)[];
    const old: Partial<Metadata> = Object.fromEntries(fields.map((f) => [f, before[f] ?? '']));
    await send(changes, asFound, old, before.edited_fields);
    const found = fields.filter((f) => !before.edited_fields.includes(f));
    this.pushUndo('Metadata saved', () => send(old, found, changes, [...new Set([...before.edited_fields, ...fields])]), true);
  }

  // ------------------------------------------------------------ what a job wrote

  /** A document of the Feed has nothing of this, and one that is processing gets a new text. */
  canDescribe(doc: Doc | null | undefined): doc is Doc {
    return this.canEditMetadata(doc) && doc.location !== 'feed';
  }

  /** Opens the dialog for the summary, the kind and the topics. The server has to take these changes at once. */
  describe(doc: Doc | null | undefined) {
    if (this.canDescribe(doc) && connection.mayChange()) this.describing = this.latest(doc);
  }

  /** Opens the dialog with what the job changed. Only the server has the log. */
  openLog(doc: Doc | null | undefined) {
    if (this.canDescribe(doc) && connection.mayChange()) this.logOf = this.latest(doc);
  }

  /** Saves what the user says of a document. The caller shows an error. */
  async organize(doc: Doc, set: Partial<Organized>) {
    const { epoch } = this;
    const { document } = await api.organize(doc.id, set);
    if (epoch !== this.epoch) return;
    this.showOrganized(document);
    this.toast('Saved');
  }

  /** Takes back one entry of the log, and says what that did. The caller shows an error. */
  async undoOrganized(doc: Doc, entry: LogEntry): Promise<string> {
    const { epoch } = this;
    const { changed, left, document } = await api.organizeUndo(doc.id, entry.id);
    if (epoch === this.epoch) this.showOrganized(document);
    return undoSays(changed, left);
  }

  /** The title from before the job. It is the choice of the user from then on, unless it is longer than a title of a user can be. */
  putTitleBack(doc: Doc, title: string) {
    return this.saveMetadata(doc, { title }, Array.from(title).length > 500 ? ['title'] : []);
  }

  /** Shows the row that the server gave. Nothing here is a guess: without a row, the next sync brings it. */
  private showOrganized(row: Doc | undefined) {
    if (!row) return;
    this.patchLocal(row);
    if (this.reader?.doc?.id === row.id) this.reader.update(row);
    this.revision++;
  }

  /** Removes all that a job wrote. The caller shows an error. */
  async removeOrganized() {
    const { epoch } = this;
    try {
      const { documents: n, topics } = await api.removeOrganized();
      if (epoch === this.epoch) this.toast(`Removed what the job wrote about ${documents(n)}, and ${count(topics, 'topic')}`);
    } finally {
      // Also after an error: the server can have done it, or a part.
      if (epoch === this.epoch) {
        this.topics = null;
        this.afterChange();
      }
    }
  }

  // ------------------------------------------------------------ public links

  /** Opens the dialog for the public link of a document. A link needs the server, so this does nothing offline but say so. */
  openShare(doc: Doc | null | undefined) {
    if (doc && !doc.deleted_at && connection.mayChange()) this.sharing = this.latest(doc);
  }

  /** Makes a link, or a new one in the place of the old. The caller shows it, and an error. */
  async share(doc: Doc): Promise<{ link: string; shared_at: string }> {
    const { link, doc: updated } = await api.share(doc.id);
    this.showShared(updated);
    return { link, shared_at: updated.shared_at! };
  }

  /** Turns the link of a document off. The caller shows an error. */
  async unshare(doc: Doc) {
    this.showShared(await api.unshare(doc.id));
  }

  private showShared(updated: Doc) {
    this.patchLocal(updated);
    if (this.reader?.doc?.id === updated.id) this.reader.update(updated);
    this.revision++;
  }

  /**
   * The screen shows a list of documents. Home does not, and neither does an empty search. True for a search without
   * words to search for, such as `???`: only the server knows what a word is, so it refuses the count and the dialog says why.
   */
  get canBulk(): boolean {
    return !this.openDocId && !this.listError && !this.loadError && !this.needsServer && !!this.listParams();
  }

  /** Opens the dialog for the current list, after a change of its view that still runs: a click on the button ends an edit of the query. */
  async openBulk() {
    if (!connection.mayChange()) return;
    const view = this.view;
    await this.viewChanges;
    if (this.view === view && this.canBulk && !this.dialogOpen) this.bulkList = this.listParams();
  }

  /** Does one thing with every document of a list. The caller shows an error. */
  async runBulk(list: ListParams, action: BulkAction) {
    try {
      const answer = await api.bulk({ list }, action);
      const label = bulkDone(action, answer.count);
      if (answer.count) this.pushUndo(label, () => this.undoBulk(action, answer, label), false, say(label, bulkLinks(action, answer)));
      else this.toast('There was nothing to change');
    } finally {
      // Also after an error: the server can have done it before the connection broke.
      this.afterChange();
    }
  }

  /** Puts back what a bulk action changed, and leaves the documents that were like that already. */
  private async undoBulk(action: BulkAction, { changed, made_seen }: BulkAnswer, label: string): Promise<string | void> {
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
      else {
        const back: BulkAction = 'delete' in action ? { restore: true } : { delete: true };
        return say(`Undone: ${label}`, bulkLinks(back, await api.bulk({ ids }, back)));
      }
    } finally {
      // Also after an error: a part can be done.
      this.afterChange();
    }
  }

  async toggleFavorite(doc: Doc) {
    const has = doc.tags.includes('favorite');
    const updated = await this.setTags(doc, has ? doc.tags.filter((t) => t !== 'favorite') : [...doc.tags, 'favorite']);
    if (updated) this.toast(has ? 'Removed from favorites' : 'Added to favorites');
    return updated;
  }

  async bump(doc: Doc) {
    await api.bump(doc.id);
    this.toast('Moved to the top');
    this.loadDocs();
  }

  async toggleSeen(doc: Doc) {
    try {
      this.patchLocal(await api.setSeen(doc, !doc.seen));
    } catch (e) {
      return this.error(e);
    }
    this.refreshMeta();
  }

  async setLibraryMode(mode: LibraryMode) {
    const old = this.settings.libraryMode;
    if (old === mode || !connection.mayChange()) return;
    const keep = MODES[mode].locations;
    // Documents in a location that the new mode does not have move to the nearest one.
    for (const loc of MODES[old].locations) {
      if (keep.includes(loc)) continue;
      try {
        await api.bulkMove(loc, loc === 'inbox' ? 'later' : keep[0]);
      } catch (e) {
        // The mode stays, so the documents that did not move are still in a list.
        return this.error(e);
      }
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

  /** True if the copy on this device answered. */
  private async loadViews(): Promise<boolean> {
    const seq = this.viewsSeq;
    const { rows, local } = await api.views().catch((e) => {
      if (seq === this.viewsSeq && !isSessionError(e)) this.viewsError = (e as Error).message;
      throw e;
    });
    // The answer to a change that ended in the meantime is newer, and from the server.
    if (seq !== this.viewsSeq) return false;
    // The view on the screen can be so new that the copy does not have it. It stays until the server says something else.
    const { view } = this;
    const open = local && view.kind === 'view' && !rows.some((v) => v.id === view.id) && this.savedViews?.find((v) => v.id === view.id);
    [this.savedViews, this.viewsLocal, this.viewsError] = [open ? [...rows, open] : rows, local, ''];
    // Another device can have changed the query or the sort of the open view.
    if (this.view.kind === 'view' && !sameList(this.asked, this.listParams())) this.loadDocs(true);
    return local;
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
      const views = await withTimeout(request, 30_000).catch((e) => {
        checkUser();
        throw e;
      });
      checkUser();
      this.viewsSeq++;
      [this.savedViews, this.viewsLocal, this.viewsError] = [views, false, ''];
    });
    this.viewChanges = change.catch(() => {});
    return change;
  }

  /** Moves a view to the place before or after another one. */
  async moveView(id: string, other: string, after: boolean) {
    if (!connection.mayChange()) return;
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
      if (this.view.kind === 'view' && this.view.id === id) this.leaveFor({ kind: 'views' });
    } catch (e) {
      this.error(e);
    }
  }

  // ------------------------------------------------------------ sections of Home

  loadReview = () => this.reviews.load();

  /** The window shows again. A review that is on the screen can be that of yesterday. */
  lookAtDay() {
    if (this.settings.dailyReview) this.reviews.lookAtDay();
  }

  /** Shows new values of a highlight in the daily review. */
  patchReview = (id: string, patch: Partial<ReviewItem>) => this.reviews.patch(id, patch);

  /** The user has seen a highlight of the daily review. */
  async reviewDone(h: ReviewItem) {
    if (h.done || !connection.mayChange()) return;
    await this.reviews.done(h).catch((e) => this.error(e));
  }

  /** How often the daily review shows a highlight. */
  frequency = (h: Highlight): Frequency => this.reviews.frequency(h);

  /** Changes it, on the review screen, in the reader and on the Highlights screen. False if that failed. */
  async setFrequency(h: Highlight, to: Frequency): Promise<boolean> {
    const before = this.frequency(h);
    if (to === before) return true;
    if (!connection.mayChange(true)) return false;
    const { epoch } = this;
    try {
      await this.reviews.setFrequency(h, to);
    } catch (e) {
      this.error(e);
      return false;
    }
    // The other steps can be seen where they are made, and so can the way back.
    if (epoch !== this.epoch || to !== 'never') return true;
    this.pushUndo('Taken out of the daily review', async () => {
      this.reviewAt = h.id;
      await this.reviews.setFrequency({ ...h, review: 'never' }, before);
    }, true);
    return true;
  }

  async loadDigest() {
    const seq = ++this.digestSeq;
    // A save that hangs must not hold up the digest.
    await withTimeout(this.progressSave, 3000).catch(() => {});
    if (seq !== this.digestSeq) return;
    const digest = await api.digest(today()).catch((e) => ({ error: (e as Error).message }));
    // The copy has no digest. The one of today does not change, so it stays.
    if ('error' in digest && connection.away && this.digest && 'day' in this.digest && this.digest.day === today()) return;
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
    this.setHome(moveSection(this.settings.home, this.views, section.key, by, this.offHome));
  }

  /** Puts a section on Home, or takes it away. */
  showSection(section: HomeSection, show: boolean) {
    if (section.view) this.showOnHome(section.view, show);
    else this.setHome(hideSection(this.settings.home, this.views, section.key, !show));
  }

  /** Puts a view at the end of Home, or takes it away. */
  async showOnHome({ id }: SavedView, on: boolean) {
    if (!connection.mayChange()) return;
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
    // To look in a folder is no change of the library. Offline, it stays open until the connection is back.
    if (connection.offline) this.settings = { ...this.settings, openFolders: open.includes(name) ? open.filter((n) => n !== name) : [...open, name] };
    else this.saveOpenFolders(open.includes(name) ? open.filter((n) => n !== name) : [...open, name]);
  }

  /** Errors go to the caller. */
  async renameFolder(from: string, to: string) {
    this.feeds = await api.renameFolder(from, to);
    this.saveOpenFolders(this.settings.openFolders.map((n) => (n === from ? to : n)));
  }

  /**
   * Changes settings here, and saves them after a moment without another change. A theme is saved at once: after a reload the
   * theme from the server wins over the one on the device.
   */
  updateSettings(patch: Partial<Settings>, wait = patch.theme ? 0 : 400) {
    if (!connection.mayChange()) return;
    this.settings = { ...this.settings, ...patch };
    if (patch.theme) applyTheme(patch.theme);
    if (this.held) {
      Object.assign(this.held, patch);
      return;
    }
    clearTimeout(this.settingsTimer);
    this.settingsTimer = setTimeout(() => this.saveSettings(), wait);
  }

  /** The speed that the user chose without a connection. Reading aloud works there too, so it counts at once and is saved later. */
  private rateHere: number | null = null;

  setSpeechRate(rate: number) {
    player.setRate(rate);
    this.rateHere = connection.offline ? rate : null;
    if (this.rateHere === null) this.updateSettings({ speechRate: rate });
  }

  setOnlineVoices(on: boolean) {
    this.updateSettings({ onlineVoices: on });
    // Offline, nothing changed.
    player.setOnline(this.settings.onlineVoices);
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

  /** `run` can answer with what to say, if "Undone" is not all. `text` is what the toast says now, if that is more than the label. */
  pushUndo(label: string, run: () => Promise<string | void>, canWait = false, text = label) {
    this.undoStack.push({ id: ++this.undoId, label, run, canWait });
    if (this.undoStack.length > 50) this.undoStack.shift();
    this.toast(text, 'info', () => this.undo());
  }

  async undo() {
    if (this.undoStack.length && !connection.mayChange(this.undoStack.at(-1)!.canWait)) return;
    const last = this.undoStack.pop();
    if (!last) return this.toast('Nothing to undo');
    const epoch = this.epoch;
    try {
      const said = await last.run();
      this.toast(said || `Undone: ${last.label}`);
    } catch (e) {
      if (epoch !== this.epoch || !canTryAgain(e)) return this.error(e);
      // Back in its place: there can be a newer one by now.
      this.undoStack = [...this.undoStack, last].sort((a, b) => a.id - b.id);
      if (e instanceof StuckError) return this.sayStuck(`Not undone: ${last.label}. ${e.message}`);
      this.toast(`Not undone: ${last.label}. ${(e as Error).message}`, 'error', () => this.undo());
    }
  }

  /** Copies a text, and says that. */
  async copyText(text: string, done = 'Copied') {
    if (await copyText(text)) this.toast(done);
    else this.toast('Margin could not copy the text.', 'error');
  }

  toast(text: string, kind: 'info' | 'error' = 'info', undo?: () => void, action?: Toast['action']) {
    const id = ++this.toastId;
    this.toasts = [...this.toasts.slice(-2), { id, text, kind, undo, action }];
    // A toast with a button stays longer: on a phone Undo here is the fastest way to undo.
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), undo || action ? 8000 : kind === 'error' ? 6000 : 3500);
  }

  /** Says it once, not for each key press. */
  private sayOffline() {
    if (!this.toasts.some((t) => t.text === NEEDS_CONNECTION)) this.toast(NEEDS_CONNECTION);
  }

  /** With a button for the list of problems. */
  sayStuck(text: string) {
    this.toast(text, 'error', undefined, { label: 'Show', run: () => this.showProblems() });
  }

  /** Opens the list of what is not sent, on top of a dialog that is open. */
  showProblems() {
    this.problemsOpen = true;
  }

  error(e: unknown) {
    if (isSessionError(e)) return;
    if (e instanceof OfflineError) return this.sayOffline();
    if (e instanceof StuckError) return this.sayStuck(e.message);
    this.toast((e as Error).message || 'Something went wrong.', 'error');
  }
}

export const app = new AppState();
