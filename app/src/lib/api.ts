import { connection } from './connection.svelte';
import { copy, NotHere } from './copy';
import { PDF } from './files';
import { NOT_YET, Order, type Flush } from './order';
import { frequencyOf, inScope, metadataProblem, markRange, rowOfChanged, rowOfNew, scopeOfBulk, scopeOfList, tagChange, waiting, type Change, type MarkChange, type NewHighlight, type QueueRequest, type Scope, type ShownText } from './queue';
import type { NewPlace } from './movemarks';
import { ApiError, isAnswer, OfflineError, Requests } from './requests';
import { shareLink, type SharePreview } from './shares';
import type {
  AccountLink, ApiToken, Counts, Device, Digest, Doc, ExportCounts, ExportKind, Feed, FullText, Highlight, ImportRecord, ImportSummary, Invite, ListParams, Location, LogEntry, Metadata, NewLink, NewVersion, Organized, OrganizeDone, PdfText, Person, Review, ReviewItem, Role, SavedView, ServerStatus, Settings, SignedIn, SyncAnswer, SyncContent, Tag, TokenScope, Topic, User,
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

/** The answer of `readLibrary`, and if it is from the copy on this device. That one can be without what is new on the server. */
async function withSource<T>(path: string, ask: () => Promise<T>): Promise<{ rows: T; local: boolean }> {
  let local = false;
  const rows = await readLibrary<T>(path, async () => {
    const rows = await ask();
    local = true;
    return rows;
  });
  return { rows, local };
}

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
  /** After a move to the Trash or back: how many of them have a public link. */
  shared?: number;
}

async function bulk(select: BulkSelect, action: BulkAction) {
  // The same parameters as in `docs`, so that this is the same list.
  if ('list' in select) select = { list: Object.fromEntries(given({ ...select.list })) };
  return after(scopeOfBulk(select, action), () => change<BulkAnswer>('POST', '/documents/bulk', { select, action }));
}

/** The entries of the log in one answer, as in `organize.rs`. */
export const LOG_ROWS = 200;

/** The `/` in a name is a part of the path. */
const topicPath = (name: string) => `/topics/${name.split('/').map(encodeURIComponent).join('/')}`;

/** The row in this answer, with the changes on top that still wait here. A server from before it gave the row has none: the next sync brings it. */
const withRow = ({ document, ...done }: OrganizeDone): OrganizeDone => ({ ...done, document: document && copy.holds ? copy.withChanges(document) : document });

/** Ends when the user waits for nothing of the server, or after some seconds. What comes in the background waits for this. */
export const whenQuiet = () => requests.whenQuiet();

/** Ends when no change of this client is on its way, or after some seconds. */
export const whenChangesLand = () => requests.whenChangesLand();

/** The paths are those of the routes. `requests` puts the address of the API in front. */
export const api = {
  /** Offline, a copy means that somebody is signed in, which is all that the start of the app asks. */
  status: () => read<ServerStatus>('/status', async () => ({ name: 'margin-server', version: '', setup_required: false, registration_open: false })),
  setup: (b: { setup_token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/setup', b),
  signIn: (b: { email: string; password: string; device: string }) => req<SignedIn>('POST', '/auth/sign-in', b),
  register: (b: { email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/auth/register', b),
  readLink: (linkToken: string) => req<AccountLink>('POST', '/auth/link', { token: linkToken }),
  acceptInvite: (b: { token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/auth/accept-invite', b),
  resetPassword: (b: { token: string; password: string; device: string }) => req<SignedIn>('POST', '/auth/reset-password', b),
  signOut: () => req<unknown>('POST', '/auth/sign-out'),

  me: () => read<User>('/me', () => copy.user()),
  rename: (name: string) => change<User>('PATCH', '/me', { name }),
  changePassword: (current_password: string, new_password: string) => change<unknown>('POST', '/me/password', { current_password, new_password }),
  deleteMe: (password: string) => change<unknown>('POST', '/me/delete', { password }),
  devices: () => read<Device[]>('/me/sessions'),
  endDevice: (id: string) => change<unknown>('DELETE', `/me/sessions/${id}`),
  endOtherDevices: () => change<{ ended: number }>('POST', '/me/sessions/end-others'),
  tokens: () => read<ApiToken[]>('/account/tokens'),
  /** The answer has the token itself, this one time only. */
  createToken: (name: string, scope: TokenScope) => change<ApiToken & { token: string }>('POST', '/account/tokens', { name, scope }),
  revokeToken: (id: string) => change<unknown>('DELETE', `/account/tokens/${id}`),

  people: () => read<Person[]>('/admin/users'),
  updatePerson: (id: string, patch: { role?: Role; disabled?: boolean }) => change<unknown>('PATCH', `/admin/users/${id}`, patch),
  removePerson: (id: string) => change<unknown>('DELETE', `/admin/users/${id}`),
  resetLink: (id: string) => change<NewLink>('POST', `/admin/users/${id}/reset-link`),
  invites: () => read<Invite[]>('/admin/invites'),
  invite: (email: string, role: Role) => change<NewLink>('POST', '/admin/invites', { email, role }),
  removeInvite: (id: string) => change<unknown>('DELETE', `/admin/invites/${id}`),
  serverSettings: () => read<{ registration_open: boolean }>('/admin/settings'),
  saveServerSettings: (patch: { registration_open: boolean }) => change<{ registration_open: boolean }>('PATCH', '/admin/settings', patch),

  counts: () => readLibrary<Counts>('/counts', copy.counts),
  /** `day` is the date here, such as 2026-01-31: the server does not know the time zone. */
  digest: (day: string) => read<Digest>('/digest' + qs({ day })),
  /** Only the server chooses, so this needs it. What waits here is on top of the answer. */
  review: async (day: string): Promise<Review> => {
    const review = await read<Review>('/review' + qs({ day }));
    const items = copy.withMarks(review.items) as ReviewItem[];
    return { day: review.day, items: items.map((h) => ({ ...h, done: h.done || h.review === 'never' })) };
  },
  /** Safe to send twice, but it cannot wait: a kind of change that an older page does not know would stop there. */
  reviewDone: (day: string, id: string) => change<unknown>('POST', `/review/${id}`, { day, action: 'done' }),
  /** The copy does not have the texts for a search, so the server answers one as long as it is there. Then a document that a waiting change takes out of the list can still be in it. */
  docs: async (p: ListParams = {}) => {
    let local = false;
    const docs = await (p.q ? read<Doc[]> : readLibrary<Doc[]>)('/documents' + qs({ ...p }), async () => {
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
    const doc = await readLibrary<Doc>(`/documents/${id}`, async () => {
      const doc = await copy.doc(id);
      local = true;
      return doc;
    });
    if (!local) {
      copy.loaded(doc);
      requests.onChange(`/documents/${id}`);
      return copy.holds ? copy.withChanges(doc) : doc;
    }
    // The server does this by itself when it gives the document.
    const mark = !doc.seen && !doc.deleted_at && (connection.offline || copy.leads);
    return mark && (await copy.keep({ kind: 'seen', target: '', ids: [id], seen: true }, { at: order.time() }).catch(() => false)) ? { ...doc, seen: true } : doc;
  },
  /** An address that is there already moves to the top, so what waits goes first if it can. */
  save: (url: string, location: string, tags: string[] = []) => after({ kinds: ['move', 'seen', 'tags', 'trash'] }, () => change<Doc>('POST', '/documents', { url, location, tags }), false),
  upload: (file: File) => {
    const form = new FormData();
    form.append('file', file);
    return change<Doc>('POST', '/documents/upload', form);
  },
  /** To the top of its list. */
  bump: (id: string) => change<Doc>('PATCH', `/documents/${id}`, { bump: true }),
  /** The note waits as a draft, see `copy.drafts`, so the request ends with the connection. */
  sendNote: <K extends 'document' | 'highlight'>(kind: K, id: string, note: string) => requests.sendWhileThere<K extends 'document' ? Doc : Highlight>('PATCH', `/${kind}s/${id}`, { note }),
  move: (doc: Doc, to: Location) => {
    const c: Change = { kind: 'move', target: doc.id, to, from: doc.location };
    return canWait(c, (signal) => change<Doc>('PATCH', `/documents/${doc.id}`, { location: to }, signal), () => copy.after(doc, c));
  },
  setTags: (doc: Doc, tags: string[]) => {
    const { add, remove } = tagChange(doc.tags, tags);
    const c: Change = { kind: 'tags', target: doc.id, add, remove };
    return canWait(c, (signal) => change<Doc>('PATCH', `/documents/${doc.id}`, { add_tags: add, remove_tags: remove }, signal), () => copy.after(doc, c));
  },
  setSeen: (doc: Doc, seen: boolean) => {
    const c: Change = { kind: 'seen', target: '', ids: [doc.id], seen };
    return canWait(c, (signal) => change<Doc>('PATCH', `/documents/${doc.id}`, { seen }, signal), () => copy.after(doc, c));
  },
  /** `found`: the fields that are not an edit but go back to what Margin found, for an undo. `before` is what the user saw. */
  editMetadata: (doc: Doc, set: Partial<Metadata>, found: string[], before: { values: Partial<Metadata>; edited: string[] }) => {
    // The change can wait, also when it does not look like it yet, and then nobody else says it before the user is gone.
    const problem = metadataProblem(set, found);
    if (problem) return Promise.reject(new ApiError(400, problem));
    const c: Change = { kind: 'metadata', target: doc.id, set, found, before };
    return canWait(c, (signal) => change<Doc>('PATCH', `/documents/${doc.id}`, { ...set, as_found: found }, signal), () => copy.after(doc, c));
  },
  /**
   * Offline, the copy keeps the progress, and the next sync sends it. `furthest` is how far the user read, as far as this call
   * knows: the server keeps the highest one, and 0 changes nothing. `feed_text`: the reader shows the text of a feed item, not its
   * full article. The server then ignores a progress that is about the wrong text, and so it does with `content_rev`.
   */
  async saveProgress(id: string, place: number, furthest: number, text: ShownText) {
    try {
      if (connection.offline) throw new OfflineError();
      const saved = await requests.send<Doc>('PATCH', `/documents/${id}`, { reading_progress: place, furthest_progress: furthest, ...text });
      copy.progressSaved(id, text, saved).catch(() => {});
    } catch (e) {
      if (isAnswer(e)) throw e;
      await copy.keepProgress(id, place, furthest, text);
    }
  },
  /** Makes this place the furthest one. It cannot wait: later it could undo what the user read on another device. */
  async setFurthest(id: string, place: number, text: ShownText) {
    const saved = await change<Doc>('PATCH', `/documents/${id}`, { reading_progress: place, furthest_here: true, ...text });
    await copy.furthestSet(saved).catch(() => {});
    return saved;
  },
  /** Sends the progress from the time without a connection. */
  sendProgress: (id: string, progress: Partial<Pick<Doc, 'reading_progress' | 'furthest_progress'>>, { feed_text, content_rev }: ShownText) => requests.sendWhileThere<Doc>('PATCH', `/documents/${id}`, { ...progress, feed_text, content_rev }),
  /** To the Trash. */
  /** Null while the change waits on this device. */
  trash: (id: string) => canWait<{ shared?: boolean } | null>({ kind: 'trash', target: id, trashed: true }, (signal) => change('DELETE', `/documents/${id}`, undefined, signal), () => null),
  /** For good. This cannot wait: nobody could take it back. */
  remove: (id: string) => after({ ids: [id] }, () => change<unknown>('DELETE', `/documents/${id}?permanent=true`)),
  restore: (id: string) => canWait<Doc | null>({ kind: 'trash', target: id, trashed: false }, (signal) => change('POST', `/documents/${id}/restore`, undefined, signal), () => null),
  retry: (id: string) => change<Doc>('POST', `/documents/${id}/retry`),
  /** Fetches the page of an article again. The new version waits on the server, and `refetch` of the document says how far it is. */
  fetchAgain: (id: string) => change<Doc>('POST', `/documents/${id}/refetch`),
  /** Only the server has it. */
  newVersion: (id: string) => read<NewVersion>(`/documents/${id}/refetch`),
  /**
   * Puts the new version in the place of the text. `highlights` are all of the document, at their new places, so what waits of them goes
   * first: the server compares the list.
   */
  keepVersion: async (id: string, version: string, highlights: NewPlace[]) => {
    const doc = await after({ kinds: ['highlight', 'mark', 'unmark'], ids: [id] }, () => change<Doc>('POST', `/documents/${id}/refetch/keep`, { version, highlights }));
    copy.loaded(doc);
    return copy.holds ? copy.withChanges(doc) : doc;
  },
  /**
   * Stays with the old text. `version` is the one that the user saw: the server refuses if there is another one now. Without it, a fetch
   * that still runs or that failed goes away.
   */
  dropVersion: (id: string, version?: string) => change<Doc>('DELETE', `/documents/${id}/refetch` + qs({ version })),
  /** Asks for the full article of a feed item, if nobody did yet, and says how far that is. `retry` asks again after a failure. */
  fullText: async (id: string, retry = false) => {
    // The reader asks by itself, so there is nothing to tell the user.
    if (connection.offline) throw new OfflineError();
    // The server replaces the text only while the document has no highlights, and one can wait here. The reader asks again and again,
    // so this is no reason to try a change that does not get through.
    const mine: Scope = { kinds: ['highlight'], ids: [id] };
    if (waiting(copy.queue).some((e) => inScope(e, mine)) && (await order.flush(mine, { patience: 4000, retry: false })) !== 'sent') throw new Error(NOT_YET);
    return requests.send<{ full_text: FullText | null }>('POST', `/documents/${id}/full-text` + qs({ retry: retry || undefined }));
  },
  /** The user waits for the text of this PDF, so its job goes first. `job` says if there is something to wait for. Asking again does no harm. */
  pdfText: async (id: string) => {
    if (connection.offline) throw new OfflineError();
    return requests.send<{ pdf_text: PdfText | null; job: 'waits' | 'no_file' | 'nothing' }>('POST', `/documents/${id}/pdf-text`);
  },
  emptyTrash: () => after({ kinds: ['trash'] }, () => change<unknown>('POST', '/trash/empty')),
  bulk: (select: BulkSelect, action: BulkAction) => bulk(select, action),
  /** How many documents a list has. It only asks, although it is a POST, so what waits goes first if it can, and else it counts without that. */
  countDocs: async (list: ListParams) => {
    if (connection.offline) throw new OfflineError();
    list = Object.fromEntries(given({ ...list }));
    return (await after(scopeOfList(list), () => requests.whileOnline(req<BulkAnswer>('POST', '/documents/bulk', { select: { list }, action: { count: true } })), false)).count;
  },
  bulkMove: (from: string, to: string) => after({ kinds: ['move', 'seen', 'trash'] }, () => change<unknown>('POST', '/documents/bulk-move', { from, to })),
  async fileData({ id, content_rev }: Pick<Doc, 'id' | 'content_rev'>): Promise<ArrayBuffer> {
    const missing = () => new NotHere('This PDF is not on this device', 'It needs a connection.');
    const server = async (signal: AbortSignal) => ({ bytes: (await requests.file(`/documents/${id}/file`, 'The file is not available.', missing, signal)).bytes.buffer, type: 'application/pdf' });
    const file = await copy.file(id, PDF, connection.offline ? null : content_rev, connection.offline ? null : server);
    if (file === 'missing') throw missing();
    if (file === 'unread') throw new NotHere('This PDF did not open', 'Try again.');
    return file.bytes;
  },
  /** The stored copy of an image of an article. `fresh`: the browser could not show the one on this device, so it comes from the server. */
  async image(docId: string, hash: string, fresh = false) {
    const server = async (signal?: AbortSignal) => {
      const { res, bytes } = await requests.file(`/documents/${docId}/images/${hash}`, 'The image is not available.', () => new OfflineError(), signal);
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
    const answer = await readLibrary<Highlight[]>(`/documents/${docId}/highlights`, () => copy.highlights(docId));
    return copy.holds ? copy.marksWithChanges(docId, answer) : answer;
  },
  /** The newest 500, also with a tag, or those that are not in the daily review. */
  allHighlights: (tag?: string, review?: 'never') => readLibrary<Highlight[]>('/highlights' + qs({ tag, review }), () => copy.allHighlights(tag, review)),
  /** The tags in use on highlights. */
  highlightTags: () => readLibrary<Tag[]>('/highlights/tags', copy.highlightTags),
  /**
   * `id` comes from `newId`, so that a second request for the same highlight does not make a second one, and so that the reader can show
   * it before the answer. `replaces`: the highlights that it is merged from, which the caller deletes after this.
   */
  addHighlight: (docId: string, id: string, body: NewHighlight, replaces: string[]) =>
    canWait(
      { kind: 'highlight', target: id, doc: docId, body, replaces },
      (signal) => change<Highlight>('POST', `/documents/${docId}/highlights`, { ...body, id }, signal),
      () => rowOfNew(id, docId, body, new Date().toISOString()),
    ),
  /** `h` is the highlight as the user saw it. */
  updateHighlight: (h: Highlight, set: MarkChange) => {
    const { color, tags, range, review } = set;
    const content_rev = range && set.content_rev;
    const { add, remove } = tags ? tagChange(h.tags, tags) : { add: [], remove: [] };
    return canWait<Highlight>(
      { kind: 'mark', target: h.id, doc: h.doc_id, quote: h.text, color, from: h.color, add, remove, ...(range && { range, fromRange: markRange(h), content_rev }), ...(review && { review, fromReview: frequencyOf(h) }) },
      (signal) => change('PATCH', `/highlights/${h.id}`, { color, add_tags: add, remove_tags: remove, review, ...range, content_rev }, signal),
      () => rowOfChanged(h, set, new Date().toISOString()),
    );
  },
  removeHighlight: (h: Highlight) => canWait<unknown>({ kind: 'unmark', target: h.id, doc: h.doc_id }, (signal) => change('DELETE', `/highlights/${h.id}`, undefined, signal), () => null),
  /** Sends a change that waited. */
  sendQueued: ({ method, path, body }: QueueRequest) => requests.sendWhileThere<unknown>(method, path, body),
  tags: () => readLibrary<Tag[]>('/tags', copy.tags),
  /**
   * The topics of the user. `local`: from the copy, which has only the names that documents have, without descriptions. So the server
   * answers as long as it is there, also while changes wait here: only a document on its way to the Trash can make a count differ.
   */
  topics: async () => {
    let local = false;
    const topics = await read<Topic[]>('/topics', async () => {
      const topics = await copy.topics();
      local = true;
      return topics;
    });
    return { topics, local };
  },
  addTopic: (name: string, description: string) => change<Topic>('POST', '/topics', { name, description }),
  updateTopic: (name: string, patch: { name?: string; description?: string }) => change<Topic>('PATCH', topicPath(name), patch),
  /** Its documents lose it too. */
  removeTopic: (name: string) => change<unknown>('DELETE', topicPath(name)),
  /**
   * How many documents match a query, for a number beside a link. The copy counts if it can, because a screen asks for several at once.
   * Null if nobody can say now.
   */
  countMatches: async (query: string): Promise<number | null> => {
    if (copy.ready) {
      const n = await copy.matches(query).catch(() => null);
      if (n !== null) return n;
    }
    return api.countDocs({ filter: query }).catch(() => null);
  },
  /** What only the copy can count. Null without one. */
  topicTotals: async () => (copy.ready ? copy.topicTotals().catch(() => null) : null),
  summaries: async () => (copy.ready ? copy.summaries().catch(() => null) : null),
  /** What the user says of a document. A job never changes these fields again. */
  organize: async (id: string, set: Partial<Organized>) => withRow(await change<OrganizeDone>('PUT', `/documents/${id}/organize`, set)),
  /** The newest changes that a job and the user made to these fields, up to `LOG_ROWS`. `before`: only those older than this entry. */
  organizeLog: (id: string, before?: number) => read<LogEntry[]>(`/documents/${id}/organize-log` + qs({ before_id: before })),
  /** Gives the fields of one entry the values from before it. An edit of the title that waits goes first, or it would win later. */
  organizeUndo: async (doc: string, entry: number) => withRow(await after({ kinds: ['metadata'], ids: [doc] }, () => change<OrganizeDone>('POST', '/organize/undo', { log_id: entry }))),
  /** Removes all that tokens wrote, in the whole library. */
  removeOrganized: () => after({ kinds: ['metadata'] }, () => change<{ documents: number; topics: number }>('DELETE', '/organize')),
  views: () => withSource<SavedView[]>('/views', copy.views),
  createView: (v: Partial<SavedView>) => change<{ id: string; views: SavedView[] }>('POST', '/views', v),
  orderViews: (ids: string[]) => change<SavedView[]>('POST', '/views/order', { ids }),
  updateView: (id: string, patch: Partial<SavedView>) => change<SavedView[]>('PATCH', `/views/${id}`, patch),
  removeView: (id: string) => change<SavedView[]>('DELETE', `/views/${id}`),
  feeds: () => withSource<Feed[]>('/feeds', copy.feeds),
  addFeed: (url: string) => change<Feed[]>('POST', '/feeds', { url }),
  /** An empty folder name takes the feed out of its folder. */
  updateFeed: (id: string, patch: { folder: string }) => change<Feed[]>('PATCH', `/feeds/${id}`, patch),
  renameFolder: (from: string, to: string) => change<Feed[]>('POST', '/feeds/rename-folder', { from, to }),
  /** The items that are still in the Feed go with it, so a move out of there has to be first. */
  removeFeed: (id: string) => after({ kinds: ['move'] }, () => change<Feed[]>('DELETE', `/feeds/${id}`)),
  refreshFeeds: () => change<{ added: number }>('POST', '/feeds/refresh'),
  /** Without a connection these are the items that are here now, not those that come until it is back. */
  markFeedSeen(only: { feed_id?: string; folder?: string }) {
    // The copy reads all its rows for this, so only if the change has to wait.
    const find = async (): Promise<Change | null> => (copy.ready ? { kind: 'seen', target: '', ids: await copy.unseen(only), seen: true } : null);
    return canWait<unknown>(find, (signal) => change('POST', '/feed/mark-seen', only, signal), () => null);
  },
  /** `content` is the ZIP file of a Readwise Reader export. The server reads it as it arrives, so it goes last. */
  importFile: (file: File, opts: { location: string; locations: string[]; dryRun: boolean; content?: File | null }) => {
    const form = new FormData();
    form.append('location', opts.location);
    form.append('locations', opts.locations.join(','));
    form.append('dry_run', String(opts.dryRun));
    form.append('file', file);
    if (opts.content && !opts.dryRun) form.append('content', opts.content);
    const send = () => change<ImportSummary>('POST', '/import', form);
    // Links that are in the library already can change.
    return opts.dryRun ? send() : after({ kinds: ['move', 'seen', 'tags', 'trash'] }, send, false);
  },
  imports: () => read<ImportRecord[]>('/imports'),
  retryImportFailed: (id: number) => change<{ retried: number }>('POST', `/imports/${id}/retry-failed`),
  /** Not those in the Trash. */
  deleteImportFailed: (id: number) => after({ kinds: ['trash'] }, () => change<{ deleted: number }>('DELETE', `/imports/${id}/failed`)),
  /**
   * Makes the public link of a document. One that is there stops. The server has only its hash, so this is the only answer with
   * the link: show it, and keep it nowhere.
   */
  share: async (id: string) => {
    const server = requests.base;
    const made = await change<{ path: string; document: Doc }>('POST', `/documents/${id}/share`).catch((e) => {
      // The old link is gone then, and nobody has the new one.
      if (e instanceof ApiError && e.status === 0 && !(e instanceof OfflineError)) throw new ApiError(0, 'The server did not answer. A new link may have been made. Make another one.');
      throw e;
    });
    return { link: shareLink(server || location.origin, made.path), doc: copy.holds ? copy.withChanges(made.document) : made.document };
  },
  /** What the public page of a document shows of its title and address, with or without a link. Only the server knows. */
  sharePreview: (id: string) => read<SharePreview>(`/documents/${id}/share`),
  /** Turns the public link of a document off. */
  unshare: async (id: string) => {
    const { document } = await change<{ document: Doc }>('DELETE', `/documents/${id}/share`);
    return copy.holds ? copy.withChanges(document) : document;
  },
  exports: () => read<ExportCounts>('/exports'),
  /** The address of a download. It works once, and only for a minute. Give it to `download` in util.ts at once, and keep it nowhere. */
  exportUrl: async (what: ExportKind) => {
    const server = requests.base;
    // The address in the answer has the start of the API in it already.
    return server + (await after({}, () => change<{ url: string }>('POST', '/exports', { what }), false)).url;
  },
  /** How many articles have images without copies, and how many wait for their copies already. */
  missingImages: () => read<{ documents: number; running: number }>('/images/missing'),
  copyMissingImages: () => change<{ queued: number }>('POST', '/images/missing'),
  /** What changed since a number, or everything. The next page needs only `next` of the one before. */
  sync: (from: { since?: number; next?: string }) => requests.whileOnline(req<SyncAnswer>('GET', '/sync' + qs(from))),
  /** The stream that says when something changed. See `push.ts`. */
  events: (heard: (text: string) => void, signal: AbortSignal) => requests.events('/events', heard, signal),
  /** A file for the copy on this device: the PDF of a document (`PDF`), or the image with this hash. */
  fetchFile: (doc: string, name: string, signal: AbortSignal) =>
    name === PDF ? requests.blob(`/documents/${doc}/file`, 'application/pdf', signal) : requests.blob(`/documents/${doc}/images/${name}`, 'image/', signal),
  /** The content of up to 100 documents. Ask again for the `rest`. It does not count as opening them. */
  syncContent: (ids: string[], without_text: string[] = []) => requests.whileOnline(req<SyncContent>('POST', '/sync/content', { ids, without_text })),
  /** `local`: the settings come from the copy, so they can be old. */
  async settings() {
    let local = false;
    const settings = await read<Partial<Settings>>('/settings', () => ((local = true), copy.settings()));
    return { settings, local };
  },
  saveSettings: (s: Settings) => change<Settings>('PUT', '/settings', s),
};
