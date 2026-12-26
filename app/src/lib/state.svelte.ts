import { api, ApiError, configure, defaultServer, servedByServer, type ListParams } from './api';
import type { Counts, Doc, Feed, ImportRecord, LibraryMode, Location, SavedView, Settings, Tag, View } from './types';

const CONN_KEY = 'margin.connection';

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
  libraryMode: 'triage',
  font: 'serif',
  fontSize: 19,
  lineHeight: 1.7,
  width: 680,
  autoHighlight: true,
  afterMove: 'next',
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

interface Toast {
  id: number;
  text: string;
  kind: 'info' | 'error';
  undo?: () => void;
}

class AppState {
  server = $state('');
  token = $state('');
  connected = $state(false);
  connecting = $state(false);
  connectError = $state('');

  view = $state<View>({ kind: 'home' });
  category = $state<string>('');
  docs = $state<Doc[]>([]);
  loading = $state(false);
  focusIndex = $state(0);
  openDocId = $state<string | null>(null);

  counts = $state<Counts>({});
  tags = $state<Tag[]>([]);
  feeds = $state<Feed[]>([]);
  views = $state<SavedView[]>([]);
  /** The selected tab of a view that is split by location or by seen state. Empty means all. */
  splitTab = $state('');
  /** A problem with the query of the current list, shown in the list itself. */
  listError = $state('');
  settings = $state<Settings>({ ...DEFAULT_SETTINGS });
  /** Increases when data changes outside the current list, so that Home reloads. */
  revision = $state(0);

  /** Past imports, with live progress. Loaded by the Import screen and kept current by the processing poll. */
  imports = $state<ImportRecord[]>([]);
  /** A file that was dropped on the window, for the Import screen to read. */
  importFile = $state<File | null>(null);

  addOpen = $state(false);
  paletteOpen = $state(false);
  helpOpen = $state(false);
  toasts = $state<Toast[]>([]);

  private undoStack: { label: string; run: () => Promise<void> }[] = [];
  private toastId = 0;
  private settingsTimer: ReturnType<typeof setTimeout> | undefined;
  private loadSeq = 0;
  /** Polls the counts while the server processes documents. */
  private pollTimer: ReturnType<typeof setTimeout> | undefined;
  private processing = 0;
  private feedsPending = 0;

  get locations(): Location[] {
    return MODES[this.settings.libraryMode].locations;
  }

  get saveLocation(): Location {
    return this.locations[0];
  }

  get focused(): Doc | undefined {
    return this.docs[this.focusIndex];
  }

  // ------------------------------------------------------------ connection

  async init() {
    const saved = localStorage.getItem(CONN_KEY);
    if (saved) {
      const { server, token } = JSON.parse(saved);
      await this.connect(server, token);
    } else if (servedByServer) {
      // The server that served this page is the server to use. If it needs a token, the connect screen asks for it.
      await this.connect(defaultServer, '');
      if (!this.connected) this.connectError = '';
    } else {
      this.server = defaultServer;
    }
  }

  async connect(server: string, token: string) {
    this.connecting = true;
    this.connectError = '';
    this.server = server;
    this.token = token;
    configure(server, token);
    try {
      await api.health();
      const remote = await api.settings();
      this.settings = { ...DEFAULT_SETTINGS, ...remote };
      localStorage.setItem(CONN_KEY, JSON.stringify({ server, token }));
      this.connected = true;
      await this.refreshMeta();
    } catch (e) {
      this.connected = false;
      this.connectError = (e as Error).message;
    } finally {
      this.connecting = false;
    }
  }

  disconnect() {
    localStorage.removeItem(CONN_KEY);
    this.connected = false;
  }

  // ------------------------------------------------------------ data

  async refreshMeta() {
    try {
      [this.counts, this.tags, this.feeds, this.views] = await Promise.all([api.counts(), api.tags(), api.feeds(), api.views()]);
      this.noteProcessing(this.counts);
    } catch (e) {
      this.error(e);
    }
  }

  async loadImports() {
    try {
      this.imports = await api.imports();
    } catch (e) {
      this.error(e);
    }
  }

  /** Opens the Import screen. A file given here goes straight to the review step. */
  openImport(file?: File) {
    this.importFile = file ?? null;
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
        [this.tags, this.views] = await Promise.all([api.tags(), api.views()]);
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
        return { location: 'feed', feed_id: v.feedId, seen: v.unseenOnly ? false : undefined };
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

  async loadDocs(keepFocus = false) {
    const params = this.listParams();
    const seq = ++this.loadSeq;
    this.listError = '';
    if (!params) {
      this.docs = [];
      return;
    }
    this.loading = true;
    try {
      const docs = await api.docs(params);
      if (seq !== this.loadSeq) return;
      this.docs = keepFocus ? reuseUnchanged(this.docs, docs) : docs;
      this.focusIndex = keepFocus ? Math.min(this.focusIndex, Math.max(0, docs.length - 1)) : 0;
    } catch (e) {
      if (seq !== this.loadSeq) return;
      if (e instanceof ApiError && e.status === 400) {
        this.listError = e.message;
        this.docs = [];
      } else this.error(e);
    } finally {
      if (seq === this.loadSeq) this.loading = false;
    }
  }

  navigate(view: View) {
    this.view = view;
    this.openDocId = null;
    this.category = '';
    this.splitTab = '';
    this.loadDocs();
    this.refreshMeta();
  }

  open(doc: Doc) {
    const i = this.docs.findIndex((d) => d.id === doc.id);
    if (i >= 0) {
      this.focusIndex = i;
      this.docs[i].seen = true;
    }
    this.openDocId = doc.id;
  }

  closeDoc() {
    this.openDocId = null;
    this.revision++;
    this.loadDocs(true);
    this.refreshMeta();
  }

  /** Replaces a document in the current list after the server changed it. */
  patchLocal(doc: Doc) {
    const i = this.docs.findIndex((d) => d.id === doc.id);
    if (i >= 0) this.docs[i] = { ...this.docs[i], ...doc };
  }

  private dropLocal(id: string) {
    const i = this.docs.findIndex((d) => d.id === id);
    if (i < 0) return;
    this.docs.splice(i, 1);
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

  async createView(name: string, query: string) {
    try {
      const { id, views } = await api.createView({ name, query });
      this.views = views;
      this.navigate({ kind: 'view', id });
      return true;
    } catch (e) {
      this.error(e);
      return false;
    }
  }

  async updateView(id: string, patch: Partial<SavedView>) {
    try {
      this.views = await api.updateView(id, patch);
      if (patch.split) this.splitTab = '';
      if (patch.query !== undefined || patch.sort || patch.split) this.loadDocs();
      return true;
    } catch (e) {
      this.error(e);
      return false;
    }
  }

  async removeView(id: string) {
    this.views = await api.removeView(id);
    if (this.view.kind === 'view' && this.view.id === id) this.navigate({ kind: 'views' });
  }

  updateSettings(patch: Partial<Settings>) {
    this.settings = { ...this.settings, ...patch };
    clearTimeout(this.settingsTimer);
    this.settingsTimer = setTimeout(() => api.saveSettings($state.snapshot(this.settings)).catch(() => {}), 400);
  }

  // ------------------------------------------------------------ undo and toasts

  private pushUndo(label: string, run: () => Promise<void>) {
    this.undoStack.push({ label, run });
    if (this.undoStack.length > 50) this.undoStack.shift();
    this.toast(label, 'info', () => this.undo());
  }

  async undo() {
    const last = this.undoStack.pop();
    if (!last) return this.toast('Nothing to undo');
    try {
      await last.run();
      this.toast(`Undone: ${last.label}`);
    } catch (e) {
      this.error(e);
    }
  }

  toast(text: string, kind: 'info' | 'error' = 'info', undo?: () => void) {
    const id = ++this.toastId;
    this.toasts = [...this.toasts.slice(-2), { id, text, kind, undo }];
    setTimeout(() => (this.toasts = this.toasts.filter((t) => t.id !== id)), kind === 'error' ? 6000 : 3500);
  }

  error(e: unknown) {
    this.toast((e as Error).message || 'Something went wrong.', 'error');
  }
}

export const app = new AppState();
