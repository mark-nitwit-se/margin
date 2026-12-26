import { connection } from './connection.svelte';
import { copy, NotHere } from './copy';
import { PDF } from './files';
import { NOT_YET, Order, type Flush } from './order';
import { cleanTags, frequencyOf, inScope, metadataProblem, markRange, scopeOfBulk, scopeOfList, storedReview, tagChange, waiting, type Change, type MarkRange, type NewHighlight, type QueueRequest, type Scope } from './queue';
import { ApiError, isAnswer, OfflineError, Requests } from './requests';
import type {
  AccountLink, ApiToken, Counts, Device, Digest, Doc, ExportCounts, ExportKind, Feed, Frequency, FullText, Highlight, ImportRecord, ImportSummary, Invite, ListParams, Location, Metadata, NewLink, PdfText, Person, Review, ReviewItem, Role, SavedView, ServerStatus, Settings, SignedIn, SyncAnswer, SyncContent, Tag, User,
} from './types';

export type { ListParams };
export { ApiError, isAnswer, isSessionError, OfflineError } from './requests';

export const isTauri = '__TAURI_INTERNALS__' in window;

/** True when the page comes from a Margin server itself, not from the desktop app or the Vite dev server. */
export const servedByServer = !isTauri && !import.meta.env.DEV && location.protocol.startsWith('http');

/** The address to suggest on the connect screen: the server that served the page, or the local default. */
export const defaultServer = servedByServer ? location.origin : 'http://127.0.0.1:7878';

/**
 * In the app, requests go through the Rust side. The webview does not let a page
 * from the app's own scheme call a plain http server on a different host.
 */
const fetcher: Promise<typeof fetch> = isTauri
  ? import('@tauri-apps/plugin-http').then((m) => m.fetch as typeof fetch)
  : Promise.resolve((input: RequestInfo | URL, init?: RequestInit) => fetch(input, init));

const requests = new Requests(fetcher, connection, copy);

export function configure(server: string, sessionToken: string) {
  requests.base = server;
  requests.token = sessionToken;
}

/** Sets what happens when the server does not know the session any more. */
export function whenSessionEnds(run: () => void) {
  requests.onSessionEnd = run;
}

/** Sets what happens after a change by this client, so that the copy gets it soon. The path says what it was about. */
export function whenChanged(run: (path: string) => void) {
  requests.onChange = run;
}

const req = requests.plain.bind(requests);
const read = requests.read.bind(requests);
const change = requests.change.bind(requests);
/** For what the waiting changes are part of. */
const readLibrary = requests.readLibrary.bind(requests);

const order = new Order(connection, copy, () => requests.token);
/** A change of a kind that can wait, see `order.ts`. */
const canWait = order.run.bind(order);
/** A change that cannot wait and is about documents that the server chooses, or is for good. What waits and matters for it goes first. */
const after = order.after.bind(order);

/** Sets how the queue is sent when something has to go after it. */
export function whenNeeded(flush: (scope: Scope, how: Flush) => Promise<'sent' | 'stuck' | 'waits'>) {
  order.flush = flush;
}

/** The session ended, so the changes that are on their way end too. */
export const dropChanges = () => order.reset();

/** Ends when no request about this document or highlight is on its way any more. */
export const settled = (id: string) => order.settledFor(id);

type Params = Record<string, string | number | boolean | undefined>;

/** The parameters that have a value. An empty text is the same as none. */
const given = (params: Params) => Object.entries(params).filter(([, v]) => v !== undefined && v !== '');

function qs(params: Params) {
  const p = new URLSearchParams();
  for (const [k, v] of given(params)) p.set(k, String(v));
  const s = p.toString();
  return s ? `?${s}` : '';
}

/** The documents of a bulk action: all of a list, also those after the limit of a page, or these ids for an undo. */
export type BulkSelect = { list: ListParams } | { ids: string[] };

/** `move` to the Feed works with ids only. */
export type BulkAction =
  | { move: Location }
  | { add_tag: string }
  | { remove_tag: string }
  | { seen: boolean }
  | { delete: true }
  | { restore: true };

/** What a bulk action changed. `count` is the number of documents that are different now. */
export interface BulkAnswer {
  count: number;
  /** The ids. After a move: by the location that they had. */
  changed: string[] | Partial<Record<Location, string[]>>;
  /** After a move: those that were not seen before. */
  made_seen?: string[];
}

async function bulk(select: BulkSelect, action: BulkAction) {
  // The same parameters as in `docs`, so that this is the same list.
  if ('list' in select) select = { list: Object.fromEntries(given({ ...select.list })) };
  return after(scopeOfBulk(select, action), () => change<BulkAnswer>('POST', '/api/documents/bulk', { select, action }));
}

/** What the server answers to a new highlight. */
export function madeOf(docId: string, id: string, { text, note, color, tags, start_offset, end_offset, page, text_page, image, review }: NewHighlight): Highlight {
  const at = new Date().toISOString();
  return { id, doc_id: docId, text, note: note ?? null, color: color ?? 'yellow', tags: cleanTags(tags ?? []), start_offset, end_offset, page: page ?? null, text_page: text_page ?? null, image: image ?? null, review: storedReview(review), created_at: at, updated_at: at };
}

/** Ends when the user waits for nothing of the server, or after some seconds. What comes in the background waits for this. */
export const whenQuiet = () => requests.whenQuiet();

/** Ends when no change of this client is on its way, or after some seconds. */
export const whenChangesLand = () => requests.whenChangesLand();

export const api = {
  /** Offline, a copy means that somebody is signed in, which is all that the start of the app asks. */
  status: () => read<ServerStatus>('/api/status', async () => ({ name: 'margin-server', version: '', setup_required: false, registration_open: false })),
  setup: (b: { setup_token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/setup', b),
  signIn: (b: { email: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/sign-in', b),
  register: (b: { email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/register', b),
  readLink: (linkToken: string) => req<AccountLink>('POST', '/api/auth/link', { token: linkToken }),
  acceptInvite: (b: { token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/accept-invite', b),
  resetPassword: (b: { token: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/reset-password', b),
  signOut: () => req<unknown>('POST', '/api/auth/sign-out'),

  me: () => read<User>('/api/me', () => copy.user()),
  rename: (name: string) => change<User>('PATCH', '/api/me', { name }),
  changePassword: (current_password: string, new_password: string) => change<unknown>('POST', '/api/me/password', { current_password, new_password }),
  deleteMe: (password: string) => change<unknown>('POST', '/api/me/delete', { password }),
  devices: () => read<Device[]>('/api/me/sessions'),
  endDevice: (id: string) => change<unknown>('DELETE', `/api/me/sessions/${id}`),
  endOtherDevices: () => change<{ ended: number }>('POST', '/api/me/sessions/end-others'),
  tokens: () => read<ApiToken[]>('/api/account/tokens'),
  /** The answer has the token itself, this one time only. */
  createToken: (name: string) => change<ApiToken & { token: string }>('POST', '/api/account/tokens', { name }),
  revokeToken: (id: string) => change<unknown>('DELETE', `/api/account/tokens/${id}`),

  people: () => read<Person[]>('/api/admin/users'),
  updatePerson: (id: string, patch: { role?: Role; disabled?: boolean }) => change<unknown>('PATCH', `/api/admin/users/${id}`, patch),
  removePerson: (id: string) => change<unknown>('DELETE', `/api/admin/users/${id}`),
  resetLink: (id: string) => change<NewLink>('POST', `/api/admin/users/${id}/reset-link`),
  invites: () => read<Invite[]>('/api/admin/invites'),
  invite: (email: string, role: Role) => change<NewLink>('POST', '/api/admin/invites', { email, role }),
  removeInvite: (id: string) => change<unknown>('DELETE', `/api/admin/invites/${id}`),
  serverSettings: () => read<{ registration_open: boolean }>('/api/admin/settings'),
  saveServerSettings: (patch: { registration_open: boolean }) => change<{ registration_open: boolean }>('PATCH', '/api/admin/settings', patch),

  counts: () => readLibrary<Counts>('/api/counts', copy.counts),
  /** `day` is the date here, such as 2026-01-31: the server does not know the time zone. */
  digest: (day: string) => read<Digest>('/api/digest' + qs({ day })),
  /** Only the server chooses, so this needs it. What waits here is on top of the answer. */
  review: async (day: string): Promise<Review> => {
    const review = await read<Review>('/api/review' + qs({ day }));
    const items = copy.withMarks(review.items) as ReviewItem[];
    return { day: review.day, items: items.map((h) => ({ ...h, done: h.done || h.review === 'never' })) };
  },
  /** Safe to send twice, but it cannot wait: a kind of change that an older page does not know would stop there. */
  reviewDone: (day: string, id: string) => change<unknown>('POST', `/api/review/${id}`, { day, action: 'done' }),
  /** The copy does not have the texts for a search, so the server answers one as long as it is there. Then a document that a waiting change takes out of the list can still be in it. */
  docs: async (p: ListParams = {}) => {
    let local = false;
    const docs = await (p.q ? read<Doc[]> : readLibrary<Doc[]>)('/api/documents' + qs({ ...p }), async () => {
      const docs = await copy.docs(p);
      local = true;
      return docs;
    });
    // The rows of the copy have the changes already, and a new highlight must not count twice.
    return copy.holds && !local ? docs.map(copy.withChanges) : docs;
  },
  /** A document with its text, for the reader. The server notes that it was opened, and the copy keeps the text. */
  async doc(id: string) {
    let local = false;
    const doc = await readLibrary<Doc>(`/api/documents/${id}`, async () => {
      const doc = await copy.doc(id);
      local = true;
      return doc;
    });
    if (!local) {
      copy.loaded(doc);
      requests.onChange(`/api/documents/${id}`);
      return copy.holds ? copy.withChanges(doc) : doc;
    }
    // The server does this by itself when it gives the document.
    const mark = !doc.seen && !doc.deleted_at && (connection.offline || copy.leads);
    return mark && (await copy.keep({ kind: 'seen', target: '', ids: [id], seen: true }, { at: order.time() }).catch(() => false)) ? { ...doc, seen: true } : doc;
  },
  /** An address that is there already moves to the top, so what waits goes first if it can. */
  save: (url: string, location: string, tags: string[] = []) => after({ kinds: ['move', 'seen', 'tags', 'trash'] }, () => change<Doc>('POST', '/api/documents', { url, location, tags }), false),
  upload: (file: File) => {
    const form = new FormData();
    form.append('file', file);
    return change<Doc>('POST', '/api/documents/upload', form);
  },
  /** To the top of its list. */
  bump: (id: string) => change<Doc>('PATCH', `/api/documents/${id}`, { bump: true }),
  /** The note waits as a draft, see `copy.drafts`, so the request ends with the connection. */
  sendNote: <K extends 'document' | 'highlight'>(kind: K, id: string, note: string) => requests.sendWhileThere<K extends 'document' ? Doc : Highlight>('PATCH', `/api/${kind}s/${id}`, { note }),
  move: (doc: Doc, to: Location) => {
    const c: Change = { kind: 'move', target: doc.id, to, from: doc.location };
    return canWait(c, (signal) => change<Doc>('PATCH', `/api/documents/${doc.id}`, { location: to }, signal), () => copy.after(doc, c));
  },
  setTags: (doc: Doc, tags: string[]) => {
    const { add, remove } = tagChange(doc.tags, tags);
    const c: Change = { kind: 'tags', target: doc.id, add, remove };
    return canWait(c, (signal) => change<Doc>('PATCH', `/api/documents/${doc.id}`, { add_tags: add, remove_tags: remove }, signal), () => copy.after(doc, c));
  },
  setSeen: (doc: Doc, seen: boolean) => {
    const c: Change = { kind: 'seen', target: '', ids: [doc.id], seen };
    return canWait(c, (signal) => change<Doc>('PATCH', `/api/documents/${doc.id}`, { seen }, signal), () => copy.after(doc, c));
  },
  /** `found`: the fields that are not an edit but go back to what Margin found, for an undo. `before` is what the user saw. */
  editMetadata: (doc: Doc, set: Partial<Metadata>, found: string[], before: { values: Partial<Metadata>; edited: string[] }) => {
    // The change can wait, also when it does not look like it yet, and then nobody else says it before the user is gone.
    const problem = metadataProblem(set, found);
    if (problem) return Promise.reject(new ApiError(400, problem));
    const c: Change = { kind: 'metadata', target: doc.id, set, found, before };
    return canWait(c, (signal) => change<Doc>('PATCH', `/api/documents/${doc.id}`, { ...set, as_found: found }, signal), () => copy.after(doc, c));
  },
  /**
   * Offline, the copy keeps the progress, and the next sync sends it. `furthest` is how far the user read, as far as this call
   * knows: the server keeps the highest one, and 0 changes nothing. `feed_text`: the reader shows the text of a feed item, not its
   * full article. The server then ignores a progress that is about the wrong text.
   */
  async saveProgress(id: string, place: number, furthest: number, feed_text: boolean) {
    try {
      if (connection.offline) throw new OfflineError();
      const saved = await requests.send<Doc>('PATCH', `/api/documents/${id}`, { reading_progress: place, furthest_progress: furthest, feed_text });
      copy.progressSaved(id, feed_text, saved).catch(() => {});
    } catch (e) {
      if (isAnswer(e)) throw e;
      await copy.keepProgress(id, place, furthest, feed_text);
    }
  },
  /** Makes this place the furthest one. It cannot wait: later it could undo what the user read on another device. */
  async setFurthest(id: string, place: number, feed_text: boolean) {
    const saved = await change<Doc>('PATCH', `/api/documents/${id}`, { reading_progress: place, furthest_here: true, feed_text });
    await copy.furthestSet(saved).catch(() => {});
    return saved;
  },
  /** Sends the progress from the time without a connection. */
  sendProgress: (id: string, progress: Partial<Pick<Doc, 'reading_progress' | 'furthest_progress'>>, feed_text: boolean) => requests.sendWhileThere<Doc>('PATCH', `/api/documents/${id}`, { ...progress, feed_text }),
  /** To the Trash. */
  trash: (id: string) => canWait<unknown>({ kind: 'trash', target: id, trashed: true }, (signal) => change('DELETE', `/api/documents/${id}`, undefined, signal), () => null),
  /** For good. This cannot wait: nobody could take it back. */
  remove: (id: string) => after({ ids: [id] }, () => change<unknown>('DELETE', `/api/documents/${id}?permanent=true`)),
  restore: (id: string) => canWait<unknown>({ kind: 'trash', target: id, trashed: false }, (signal) => change('POST', `/api/documents/${id}/restore`, undefined, signal), () => null),
  retry: (id: string) => change<Doc>('POST', `/api/documents/${id}/retry`),
  /** Asks for the full article of a feed item, if nobody did yet, and says how far that is. `retry` asks again after a failure. */
  fullText: async (id: string, retry = false) => {
    // The reader asks by itself, so there is nothing to tell the user.
    if (connection.offline) throw new OfflineError();
    // The server replaces the text only while the document has no highlights, and one can wait here. The reader asks again and again,
    // so this is no reason to try a change that does not get through.
    const mine: Scope = { kinds: ['highlight'], ids: [id] };
    if (waiting(copy.queue).some((e) => inScope(e, mine)) && (await order.flush(mine, { patience: 4000, retry: false })) !== 'sent') throw new Error(NOT_YET);
    return requests.send<{ full_text: FullText | null }>('POST', `/api/documents/${id}/full-text` + qs({ retry: retry || undefined }));
  },
  /** The user waits for the text of this PDF, so its job goes first. `job` says if there is something to wait for. Asking again does no harm. */
  pdfText: async (id: string) => {
    if (connection.offline) throw new OfflineError();
    return requests.send<{ pdf_text: PdfText | null; job: 'waits' | 'no_file' | 'nothing' }>('POST', `/api/documents/${id}/pdf-text`);
  },
  emptyTrash: () => after({ kinds: ['trash'] }, () => change<unknown>('POST', '/api/trash/empty')),
  bulk: (select: BulkSelect, action: BulkAction) => bulk(select, action),
  /** How many documents a list has. It only asks, although it is a POST, so what waits goes first if it can, and else it counts without that. */
  countDocs: async (list: ListParams) => {
    if (connection.offline) throw new OfflineError();
    list = Object.fromEntries(given({ ...list }));
    return (await after(scopeOfList(list), () => requests.whileOnline(req<BulkAnswer>('POST', '/api/documents/bulk', { select: { list }, action: { count: true } })), false)).count;
  },
  bulkMove: (from: string, to: string) => after({ kinds: ['move', 'seen', 'trash'] }, () => change<unknown>('POST', '/api/documents/bulk-move', { from, to })),
  async fileData({ id, content_rev }: Pick<Doc, 'id' | 'content_rev'>): Promise<ArrayBuffer> {
    const missing = () => new NotHere('This PDF is not on this device', 'It needs a connection.');
    const server = async (signal: AbortSignal) => ({ bytes: (await requests.file(`/api/documents/${id}/file`, 'The file is not available.', missing, signal)).bytes.buffer, type: 'application/pdf' });
    const file = await copy.file(id, PDF, connection.offline ? null : content_rev, connection.offline ? null : server);
    if (file === 'missing') throw missing();
    if (file === 'unread') throw new NotHere('This PDF did not open', 'Try again.');
    return file.bytes;
  },
  /** The stored copy of an image of an article. `fresh`: the browser could not show the one on this device, so it comes from the server. */
  async image(docId: string, hash: string, fresh = false) {
    const server = async (signal?: AbortSignal) => {
      const { res, bytes } = await requests.file(`/api/documents/${docId}/images/${hash}`, 'The image is not available.', () => new OfflineError(), signal);
      return { bytes: bytes.buffer, type: res.headers.get('Content-Type') ?? '' };
    };
    let file;
    if (fresh) {
      file = await server();
      copy.keepFile(docId, hash, null, file, true);
    } else file = await copy.file(docId, hash, null, connection.offline ? null : server);
    if (typeof file === 'string') throw new OfflineError();
    return new Blob([file.bytes], { type: file.type });
  },
  /**
   * What shows a highlighted image: its stored copy, or its address if it has none and this device is online. Null if neither is there.
   * `hash` is the copy, null if there is none, and undefined if the caller does not know. Then only what this device has counts, because
   * a request to the original site is wrong if there is a copy.
   */
  async highlightImage(docId: string, address: string, hash: string | null | undefined, fresh = false): Promise<Blob | string | null> {
    if (hash === undefined) hash = await copy.imageHash(docId, address);
    if (hash) return api.image(docId, hash, fresh);
    return hash === null && !fresh && !connection.offline ? address : null;
  },
  async highlights(docId: string) {
    const answer = await readLibrary<Highlight[]>(`/api/documents/${docId}/highlights`, () => copy.highlights(docId));
    return copy.holds ? copy.marksWithChanges(docId, answer) : answer;
  },
  /** The newest 500, also with a tag, or those that are not in the daily review. */
  allHighlights: (tag?: string, review?: 'never') => readLibrary<Highlight[]>('/api/highlights' + qs({ tag, review }), () => copy.allHighlights(tag, review)),
  /** The tags in use on highlights. */
  highlightTags: () => readLibrary<Tag[]>('/api/highlights/tags', copy.highlightTags),
  /**
   * `id` comes from `newId`, so that a second request for the same highlight does not make a second one, and so that the reader can show
   * it before the answer. `replaces`: the highlights that it is merged from, which the caller deletes after this.
   */
  addHighlight: (docId: string, id: string, body: NewHighlight, replaces: string[]) =>
    canWait(
      { kind: 'highlight', target: id, doc: docId, body, replaces },
      (signal) => change<Highlight>('POST', `/api/documents/${docId}/highlights`, { ...body, id }, signal),
      () => madeOf(docId, id, body),
    ),
  /** `h` is the highlight as the user saw it. */
  updateHighlight: (h: Highlight, { range, review, ...patch }: { color?: string; tags?: string[]; range?: MarkRange; review?: Frequency }) => {
    const { add, remove } = patch.tags ? tagChange(h.tags, patch.tags) : { add: [], remove: [] };
    return canWait<Highlight>(
      { kind: 'mark', target: h.id, doc: h.doc_id, quote: h.text, color: patch.color, from: h.color, add, remove, ...(range && { range, fromRange: markRange(h) }), ...(review && { review, fromReview: frequencyOf(h) }) },
      (signal) => change('PATCH', `/api/highlights/${h.id}`, { color: patch.color, add_tags: add, remove_tags: remove, review, ...range }, signal),
      () => ({ ...h, ...patch, ...(review && { review: storedReview(review) }), ...(range && { text_page: null, ...range }), updated_at: new Date().toISOString() }),
    );
  },
  removeHighlight: (h: Highlight) => canWait<unknown>({ kind: 'unmark', target: h.id, doc: h.doc_id }, (signal) => change('DELETE', `/api/highlights/${h.id}`, undefined, signal), () => null),
  /** Sends a change that waited. */
  sendQueued: ({ method, path, body }: QueueRequest) => requests.sendWhileThere<unknown>(method, path, body),
  tags: () => readLibrary<Tag[]>('/api/tags', copy.tags),
  views: () => readLibrary<SavedView[]>('/api/views', copy.views),
  createView: (v: Partial<SavedView>) => change<{ id: string; views: SavedView[] }>('POST', '/api/views', v),
  orderViews: (ids: string[]) => change<SavedView[]>('POST', '/api/views/order', { ids }),
  updateView: (id: string, patch: Partial<SavedView>) => change<SavedView[]>('PATCH', `/api/views/${id}`, patch),
  removeView: (id: string) => change<SavedView[]>('DELETE', `/api/views/${id}`),
  feeds: () => readLibrary<Feed[]>('/api/feeds', copy.feeds),
  addFeed: (url: string) => change<Feed[]>('POST', '/api/feeds', { url }),
  /** An empty folder name takes the feed out of its folder. */
  updateFeed: (id: string, patch: { folder: string }) => change<Feed[]>('PATCH', `/api/feeds/${id}`, patch),
  renameFolder: (from: string, to: string) => change<Feed[]>('POST', '/api/feeds/rename-folder', { from, to }),
  /** The items that are still in the Feed go with it, so a move out of there has to be first. */
  removeFeed: (id: string) => after({ kinds: ['move'] }, () => change<Feed[]>('DELETE', `/api/feeds/${id}`)),
  refreshFeeds: () => change<{ added: number }>('POST', '/api/feeds/refresh'),
  /** Without a connection these are the items that are here now, not those that come until it is back. */
  markFeedSeen(only: { feed_id?: string; folder?: string }) {
    // The copy reads all its rows for this, so only if the change has to wait.
    const find = async (): Promise<Change | null> => (copy.ready ? { kind: 'seen', target: '', ids: await copy.unseen(only), seen: true } : null);
    return canWait<unknown>(find, (signal) => change('POST', '/api/feed/mark-seen', only, signal), () => null);
  },
  /** `content` is the ZIP file of a Readwise Reader export. The server reads it as it arrives, so it goes last. */
  importFile: (file: File, opts: { location: string; locations: string[]; dryRun: boolean; content?: File | null }) => {
    const form = new FormData();
    form.append('location', opts.location);
    form.append('locations', opts.locations.join(','));
    form.append('dry_run', String(opts.dryRun));
    form.append('file', file);
    if (opts.content && !opts.dryRun) form.append('content', opts.content);
    const send = () => change<ImportSummary>('POST', '/api/import', form);
    // Links that are in the library already can change.
    return opts.dryRun ? send() : after({ kinds: ['move', 'seen', 'tags', 'trash'] }, send, false);
  },
  imports: () => read<ImportRecord[]>('/api/imports'),
  retryImportFailed: (id: number) => change<{ retried: number }>('POST', `/api/imports/${id}/retry-failed`),
  /** Not those in the Trash. */
  deleteImportFailed: (id: number) => after({ kinds: ['trash'] }, () => change<{ deleted: number }>('DELETE', `/api/imports/${id}/failed`)),
  exports: () => read<ExportCounts>('/api/exports'),
  /** The address of a download. It works once, and only for a minute. Give it to `download` in util.ts at once, and keep it nowhere. */
  exportUrl: async (what: ExportKind) => {
    const server = requests.base;
    return server + (await after({}, () => change<{ url: string }>('POST', '/api/exports', { what }), false)).url;
  },
  /** How many articles have images without copies, and how many wait for their copies already. */
  missingImages: () => read<{ documents: number; running: number }>('/api/images/missing'),
  copyMissingImages: () => change<{ queued: number }>('POST', '/api/images/missing'),
  /** What changed since a number, or everything. The next page needs only `next` of the one before. */
  sync: (from: { since?: number; next?: string }) => requests.whileOnline(req<SyncAnswer>('GET', '/api/sync' + qs(from))),
  /** The stream that says when something changed. See `push.ts`. */
  events: (heard: (text: string) => void, signal: AbortSignal) => requests.events('/api/events', heard, signal),
  /** A file for the copy on this device: the PDF of a document (`PDF`), or the image with this hash. */
  fetchFile: (doc: string, name: string, signal: AbortSignal) =>
    name === PDF ? requests.blob(`/api/documents/${doc}/file`, 'application/pdf', signal) : requests.blob(`/api/documents/${doc}/images/${name}`, 'image/', signal),
  /** The content of up to 100 documents. Ask again for the `rest`. It does not count as opening them. */
  syncContent: (ids: string[], without_text: string[] = []) => requests.whileOnline(req<SyncContent>('POST', '/api/sync/content', { ids, without_text })),
  /** `local`: the settings come from the copy, so they can be old. */
  async settings() {
    let local = false;
    const settings = await read<Partial<Settings>>('/api/settings', () => ((local = true), copy.settings()));
    return { settings, local };
  },
  saveSettings: (s: Settings) => change<Settings>('PUT', '/api/settings', s),
};
