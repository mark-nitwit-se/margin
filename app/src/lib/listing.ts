import { NeedsServer } from './filter.ts';
import { ApiError, isSessionError } from './requests.ts';
import type { Doc, ListParams, SavedView, View } from './types';

/**
 * The list of documents on the screen: which one a view asks for, its pages, and what has the focus when it loads again. No browser
 * code, so `node --test` runs it.
 */

/** How many documents a list loads at a time. */
export const PAGE = 200;
/** The most documents that the server gives in one answer. */
export const MAX_ROWS = 1000;
/** The next page starts this many rows before the end of the list, to see that the list on the server still continues there. */
export const OVERLAP = 10;

// ---------------------------------------------------------------- which list

/** In a `problem` view: a job looked at the document and found no topic for it. */
export const NO_TOPIC = 'no-topic';
/** The query of a list of what needs a look. */
export const problemQuery = (problem: string) => (problem === NO_TOPIC ? 'organized:true AND topic__exists:false' : `problem:${problem}`);

/** A search that has a field, such as `tag:favorite`, is a query in the language of filtered views. */
export function isFilterQuery(q: string): boolean {
  return /(^|[\s(])[a-z_]+:/i.test(q);
}

/** The list that a view shows, or null if it shows none. `splitTab` is the selected tab of a view that is split. */
export function listParams(v: View, views: SavedView[], category: string | undefined, splitTab: string): ListParams | null {
  category ||= undefined;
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
      const view = views.find((x) => x.id === v.id);
      if (!view) return null;
      const p: ListParams = { filter: view.query, sort: view.sort };
      if (view.split === 'location' && splitTab) p.location = splitTab;
      if (view.split === 'seen' && splitTab) p.seen = splitTab === 'seen';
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

/** The same list, whatever part of it. */
export function sameList(a: ListParams | null, b: ListParams | null): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

// ---------------------------------------------------------------- rows

/**
 * What says that a row is another one. Each change on the server moves `rev`, also those that leave `updated_at` as it is: a job, a
 * public link. A change that waits on this device does not, so the fields that such a change can have are here too.
 */
export const rowKey = (d: Doc) =>
  JSON.stringify([
    d.rev, d.updated_at, d.shared_at, d.status, d.error, d.title, d.found_title, d.author, d.site_name, d.excerpt, d.image_url, d.published_at, d.edited_fields,
    d.location, d.seen, d.reading_progress, d.furthest_progress, d.highlight_count, d.note, d.tags, d.deleted_at, d.saved_at, d.word_count, d.summary, d.kind, d.problem, d.topics,
  ]);

/**
 * Keeps the objects of documents that did not change, so that a reload while documents are processing
 * renders only the rows that changed, not the whole list.
 */
export function reuseUnchanged(old: Doc[], fresh: Doc[]): Doc[] {
  const byId = new Map(old.map((d) => [d.id, d]));
  return fresh.map((d) => {
    const o = byId.get(d.id);
    return o && rowKey(o) === rowKey(d) ? o : d;
  });
}

/** The documents without repeats. A list can move between two requests, and then the second answer has a row of the first again. */
export function unique(docs: Doc[]): Doc[] {
  return [...new Map(docs.map((d) => [d.id, d])).values()];
}

/**
 * Where a document of the list is in a newer list. If it left the list: the first row after it that is still there. `place` is where it
 * was, if the old list does not have it any more.
 */
export function placeIn(old: Doc[], fresh: Doc[], id: string, place: number): number {
  const places = new Map(fresh.map((d, i) => [d.id, i]));
  const at = old.findIndex((d) => d.id === id);
  for (const d of old.slice(at < 0 ? place : at)) {
    const i = places.get(d.id);
    if (i !== undefined) return i;
  }
  return fresh.length;
}

/** Asks for one part of a list: `limit` rows from `offset` on. */
type GetRows = (params: ListParams) => Promise<Doc[]>;

/** `count` rows of a list, and whether there are more after them. */
export async function fetchRows(get: GetRows, params: ListParams, offset: number, count: number): Promise<{ docs: Doc[]; more: boolean }> {
  const docs: Doc[] = [];
  // One row more than is asked for says if the list goes on.
  while (docs.length <= count) {
    const limit = Math.min(MAX_ROWS, count + 1 - docs.length);
    const page = await get({ ...params, limit, offset: offset + docs.length });
    docs.push(...page);
    if (page.length < limit) break;
  }
  return { docs: unique(docs.slice(0, count)), more: docs.length > count };
}

// ---------------------------------------------------------------- the list on the screen

/** What the screen shows of it. The app gives an object that Svelte watches. */
export interface ListState {
  docs: Doc[];
  loading: boolean;
  /** The list has more documents than `docs`. */
  more: boolean;
  loadingMore: boolean;
  /** Why the next page did not load. The list waits for the user then. */
  moreError: string;
  /** Increases when `docs` becomes another list, which starts at its top. */
  number: number;
  /** Why the documents of this list did not load. `docs` is empty then. */
  loadError: string;
  /** A problem with the query of the list, shown in the list itself. */
  listError: string;
  /** Only the server can answer the query of this view. */
  needsServer: boolean;
  focusIndex: number;
  /** The open document was opened from `docs`, so it has a next and a previous one. */
  fromList: boolean;
  /** Where the open document was in `docs`, for when it is not in there any more: the row that took its place. */
  place: number;
}

export const emptyList = (): ListState => ({
  docs: [], loading: false, more: false, loadingMore: false, moreError: '', number: 0, loadError: '', listError: '', needsServer: false, focusIndex: 0, fromList: false, place: 0,
});

export interface ListingHost {
  get: GetRows;
  /** The list of the view that is on the screen now, or null if it shows none. */
  params(): ListParams | null;
  /** The document in the reader. */
  openId(): string | null;
  error(e: unknown): void;
}

export class Listing {
  /**
   * Read `s.docs` again for each use, and never keep an array that was assigned to it: Svelte watches the one that it gives back, and
   * a change of the other does not show. The tests have a plain object here, so they cannot find such a mistake.
   */
  private readonly s: ListState;
  private readonly host: ListingHost;
  /** The list that `docs` is a part of. The view can be another one already, while its first documents load. */
  private loaded: ListParams | null = null;
  /** The list that the last load asked for. */
  private asked: ListParams | null = null;
  private seq = 0;
  /** The load of the next page that runs now. */
  private nextPage: Promise<void> | null = null;
  /** The next refresh keeps the focus on its document, not on its place: the reader closed, or another device changed something. */
  private keepsDocument = false;
  /** The open document came from the address. The next load of its list says if it is in there. */
  private findInList = false;

  constructor(state: ListState, host: ListingHost) {
    this.s = state;
    this.host = host;
  }

  /** Forgets the list. What still loads counts for nothing. */
  reset() {
    this.seq++;
    this.nextPage = null;
    this.loaded = this.asked = null;
    this.keepsDocument = this.findInList = false;
    // The number only grows, or the next list could have that of this one.
    Object.assign(this.s, { ...emptyList(), number: this.s.number });
  }

  /** The view asks for the list of the last load. Another device can have changed its query since. */
  get isCurrent(): boolean {
    return sameList(this.asked, this.host.params());
  }

  // -------------------------------------------------------------- what is open

  /** The user goes to another view. */
  left() {
    this.s.fromList = this.findInList = this.keepsDocument = false;
  }

  /** The user opens a document, from this list if it has it. */
  opened(id: string) {
    const { s } = this;
    const i = s.docs.findIndex((d) => d.id === id);
    s.fromList = i >= 0;
    this.findInList = false;
    if (i >= 0) {
      s.focusIndex = s.place = i;
      s.docs[i].seen = true;
    }
  }

  /** A document opens that the user did not choose in this list. `find`: the next load says if it is in there. */
  openedElsewhere(find = false) {
    this.s.fromList = false;
    this.findInList = find;
  }

  /** The reader closed. */
  closed() {
    this.findInList = false;
    this.keepsDocument = true;
  }

  /** The next refresh keeps the focus on its document. */
  keepDocument() {
    this.keepsDocument = true;
  }

  /** The index in the list of the document after (1) or before (-1) the open one. It can be outside the list. */
  neighbourIndex(by: 1 | -1): number {
    const id = this.host.openId();
    const i = this.s.docs.findIndex((d) => d.id === id);
    if (i >= 0) return i + by;
    return by === 1 ? this.s.place : this.s.place - 1;
  }

  // -------------------------------------------------------------- single rows

  /** Replaces a document after the server changed it. */
  patch(doc: Doc) {
    const { docs } = this.s;
    const i = docs.findIndex((d) => d.id === doc.id);
    if (i >= 0) docs[i] = { ...docs[i], ...doc };
  }

  /** Takes a document out of the list. */
  drop(id: string) {
    const { s } = this;
    const i = s.docs.findIndex((d) => d.id === id);
    if (i < 0) return;
    if (id === this.host.openId()) s.place = i;
    else if (i < s.place) s.place--;
    s.docs.splice(i, 1);
    if (i < s.focusIndex) s.focusIndex--;
    s.focusIndex = Math.min(s.focusIndex, Math.max(0, s.docs.length - 1));
  }

  // -------------------------------------------------------------- loading

  /**
   * Loads the list. With `keepFocus` it is the same list again: it keeps as many rows as it had, so that the user stays at
   * the same place in it.
   */
  async load(keepFocus = false) {
    const { s, host } = this;
    const params = host.params();
    const seq = ++this.seq;
    this.asked = params;
    s.listError = s.moreError = s.loadError = '';
    s.needsServer = false;
    s.loadingMore = false;
    this.nextPage = null;
    if (!params) {
      this.clear();
      s.loading = false;
      return;
    }
    // A refresh can overtake the first load of a new list. Then it is that first load.
    const same = keepFocus && sameList(params, this.loaded);
    s.loading = true;
    try {
      const { docs, more } = await fetchRows(host.get, params, 0, same ? Math.max(PAGE, s.docs.length) : PAGE);
      if (seq !== this.seq) return;
      // What is open and what has the focus can have changed since the request.
      const open = s.fromList || this.findInList ? host.openId() : null;
      const focused = s.docs[s.focusIndex];
      let focus = same ? s.focusIndex : 0;
      if (open) {
        const at = same && !this.findInList ? placeIn(s.docs, docs, open, s.place) : docs.findIndex((d) => d.id === open);
        s.fromList = at >= 0;
        if (at >= 0) s.place = focus = at;
      } else if (same && this.keepsDocument && focused) {
        // The rows before it can be gone, for example items of "Unseen" that were read. The focus stays on its document.
        focus = placeIn(s.docs, docs, focused.id, s.place);
      }
      this.keepsDocument = this.findInList = false;
      s.docs = same ? reuseUnchanged(s.docs, docs) : docs;
      s.more = more;
      this.loaded = params;
      if (!same) s.number++;
      s.focusIndex = Math.min(focus, Math.max(0, docs.length - 1));
    } catch (e) {
      if (seq !== this.seq) return;
      if (e instanceof ApiError && e.status === 400) {
        s.listError = e.message;
        this.clear();
      } else if (e instanceof NeedsServer) {
        s.needsServer = true;
        this.clear();
      } else if (sameList(params, this.loaded) || isSessionError(e)) {
        host.error(e);
      } else {
        // The rows of another list must not stay under the name of this one.
        s.loadError = (e as Error).message || 'Something went wrong.';
        this.clear();
      }
    } finally {
      if (seq === this.seq) s.loading = false;
    }
  }

  private clear() {
    this.s.docs = [];
    this.s.more = this.s.fromList = false;
    this.loaded = null;
    this.s.focusIndex = 0;
  }

  /** Loads the next page of the list. After a failure only the user starts it again, with `again`. */
  loadMore(again = false): Promise<void> {
    if (this.nextPage) return this.nextPage;
    const { s } = this;
    const params = this.loaded;
    // The view can change before the load of its list starts, for example while the user types a search.
    if (!params || !sameList(params, this.host.params()) || !s.more || s.loading || (s.moreError && !again)) return Promise.resolve();
    s.moreError = '';
    s.loadingMore = true;
    const { seq } = this;
    const load = this.addRows(params, seq)
      .catch((e) => {
        if (seq === this.seq && !isSessionError(e)) s.moreError = (e as Error).message;
      })
      .finally(() => {
        // A newer load of the list has put its own state here.
        if (seq !== this.seq) return;
        this.nextPage = null;
        s.loadingMore = false;
      });
    this.nextPage = load;
    return load;
  }

  private async addRows(params: ListParams, seq: number) {
    const { s } = this;
    let offset = Math.max(0, s.docs.length - OVERLAP);
    let count = PAGE + OVERLAP;
    let checked = offset === 0;
    for (;;) {
      const { docs, more } = await fetchRows(this.host.get, params, offset, count);
      if (seq !== this.seq) return;
      const known = new Set(s.docs.map((d) => d.id));
      const fresh = docs.filter((d) => !known.has(d.id));
      if (!checked && fresh.length === docs.length) {
        // The list on the server is shorter than here, for example because items of "Unseen" were opened. There can be
        // rows before this page that are not here, so look at all of it.
        [offset, count, checked] = [0, s.docs.length + PAGE, true];
        continue;
      }
      checked = true;
      s.docs.push(...fresh);
      s.more = more;
      // Many new documents at the top can push a whole page of known ones down.
      if (fresh.length || !more) return;
      offset += count;
      count = PAGE;
    }
  }
}
