import { connection } from './connection.svelte';
import { copy, NotHere } from './copy';
import { isAnswer, OfflineError, Requests } from './requests';
import type {
  AccountLink, ApiToken, Counts, Device, Digest, Doc, ExportCounts, ExportKind, Feed, FullText, Highlight, ImportRecord, ImportSummary, Invite, ListParams, Location, NewLink, Person, Role, SavedView, ServerStatus, Settings, SignedIn, SyncAnswer, SyncContent, Tag, User,
} from './types';

export type { ListParams };
export { ApiError, isSessionError, OfflineError } from './requests';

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

/** Only asks, although it is a POST. */
function count(body: unknown) {
  if (connection.offline) throw new OfflineError();
  return req<BulkAnswer>('POST', '/api/documents/bulk', body);
}

async function bulk(select: BulkSelect, action: BulkAction | { count: true }) {
  // The same parameters as in `docs`, so that this is the same list.
  if ('list' in select) select = { list: Object.fromEntries(given({ ...select.list })) };
  const body = { select, action };
  return 'count' in action ? count(body) : change<BulkAnswer>('POST', '/api/documents/bulk', body);
}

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

  counts: () => read<Counts>('/api/counts', copy.counts),
  /** `day` is the date here, such as 2026-01-31: the server does not know the time zone. */
  digest: (day: string) => read<Digest>('/api/digest' + qs({ day })),
  docs: (p: ListParams = {}) => read<Doc[]>('/api/documents' + qs({ ...p }), () => copy.docs(p)),
  /** A document with its text, for the reader. The server notes that it was opened, and the copy keeps the text. */
  async doc(id: string) {
    let local = false;
    const doc = await read<Doc>(`/api/documents/${id}`, () => ((local = true), copy.doc(id)));
    if (!local) {
      copy.loaded(doc);
      requests.onChange(`/api/documents/${id}`);
    }
    return doc;
  },
  save: (url: string, location: string, tags: string[] = []) => change<Doc>('POST', '/api/documents', { url, location, tags }),
  upload: (file: File) => {
    const form = new FormData();
    form.append('file', file);
    return change<Doc>('POST', '/api/documents/upload', form);
  },
  /**
   * `as_found`: the metadata in this patch that is not an edit but what Margin found, for an undo.
   * `feed_text`: the reader shows the text of a feed item, not its full article. The server then ignores a progress that is about the wrong text.
   */
  update: (id: string, patch: Partial<Doc> & { bump?: boolean; feed_text?: boolean; as_found?: string[] }) => change<Doc>('PATCH', `/api/documents/${id}`, patch),
  /** Offline, the copy keeps the progress, and the next sync sends it. */
  async saveProgress(id: string, reading_progress: number, feed_text: boolean) {
    try {
      if (connection.offline) throw new OfflineError();
      await requests.send<Doc>('PATCH', `/api/documents/${id}`, { reading_progress, feed_text });
      copy.progressSaved(id, reading_progress).catch(() => {});
    } catch (e) {
      if (isAnswer(e)) throw e;
      await copy.keepProgress(id, reading_progress, feed_text);
    }
  },
  remove: (id: string, permanent = false) => change<unknown>('DELETE', `/api/documents/${id}` + qs({ permanent: permanent || undefined })),
  restore: (id: string) => change<Doc>('POST', `/api/documents/${id}/restore`),
  retry: (id: string) => change<Doc>('POST', `/api/documents/${id}/retry`),
  /** Asks for the full article of a feed item, if nobody did yet, and says how far that is. `retry` asks again after a failure. */
  fullText: async (id: string, retry = false) => {
    // The reader asks by itself, so there is nothing to tell the user.
    if (connection.offline) throw new OfflineError();
    return requests.send<{ full_text: FullText | null }>('POST', `/api/documents/${id}/full-text` + qs({ retry: retry || undefined }));
  },
  emptyTrash: () => change<unknown>('POST', '/api/trash/empty'),
  bulk: (select: BulkSelect, action: BulkAction) => bulk(select, action),
  /** How many documents a list has. */
  countDocs: async (list: ListParams) => (await bulk({ list }, { count: true })).count,
  bulkMove: (from: string, to: string) => change<unknown>('POST', '/api/documents/bulk-move', { from, to }),
  async fileData(id: string) {
    const { bytes } = await requests.file(`/api/documents/${id}/file`, 'The file is not available.', () => new NotHere('This PDF is not on this device', 'Margin does not keep PDFs for reading offline. It opens when you are online again.'));
    return bytes.buffer;
  },
  /** The stored copy of an image of an article. */
  async image(docId: string, hash: string) {
    const { res, bytes } = await requests.file(`/api/documents/${docId}/images/${hash}`, 'The image is not available.', () => new OfflineError());
    return new Blob([bytes], { type: res.headers.get('Content-Type') ?? '' });
  },
  highlights: (docId: string) => read<Highlight[]>(`/api/documents/${docId}/highlights`, () => copy.highlights(docId)),
  /** The newest 500, also with a tag. */
  allHighlights: (tag?: string) => read<Highlight[]>('/api/highlights' + qs({ tag }), () => copy.allHighlights(tag)),
  /** The tags in use on highlights. */
  highlightTags: () => read<Tag[]>('/api/highlights/tags', copy.highlightTags),
  addHighlight: (
    docId: string,
    h: { text: string; start_offset: number; end_offset: number; page?: number; note?: string; color?: string; tags?: string[]; feed_text?: boolean },
  ) =>
    change<Highlight>('POST', `/api/documents/${docId}/highlights`, h),
  updateHighlight: (id: string, patch: { note?: string; color?: string; tags?: string[] }) =>
    change<Highlight>('PATCH', `/api/highlights/${id}`, patch),
  removeHighlight: (id: string) => change<unknown>('DELETE', `/api/highlights/${id}`),
  tags: () => read<Tag[]>('/api/tags', copy.tags),
  views: () => read<SavedView[]>('/api/views', copy.views),
  createView: (v: Partial<SavedView>) => change<{ id: string; views: SavedView[] }>('POST', '/api/views', v),
  orderViews: (ids: string[]) => change<SavedView[]>('POST', '/api/views/order', { ids }),
  updateView: (id: string, patch: Partial<SavedView>) => change<SavedView[]>('PATCH', `/api/views/${id}`, patch),
  removeView: (id: string) => change<SavedView[]>('DELETE', `/api/views/${id}`),
  feeds: () => read<Feed[]>('/api/feeds', copy.feeds),
  addFeed: (url: string) => change<Feed[]>('POST', '/api/feeds', { url }),
  /** An empty folder name takes the feed out of its folder. */
  updateFeed: (id: string, patch: { folder: string }) => change<Feed[]>('PATCH', `/api/feeds/${id}`, patch),
  renameFolder: (from: string, to: string) => change<Feed[]>('POST', '/api/feeds/rename-folder', { from, to }),
  removeFeed: (id: string) => change<Feed[]>('DELETE', `/api/feeds/${id}`),
  refreshFeeds: () => change<{ added: number }>('POST', '/api/feeds/refresh'),
  markFeedSeen: (only: { feed_id?: string; folder?: string }) => change<unknown>('POST', '/api/feed/mark-seen', only),
  /** `content` is the ZIP file of a Readwise Reader export. The server reads it as it arrives, so it goes last. */
  importFile: (file: File, opts: { location: string; locations: string[]; dryRun: boolean; content?: File | null }) => {
    const form = new FormData();
    form.append('location', opts.location);
    form.append('locations', opts.locations.join(','));
    form.append('dry_run', String(opts.dryRun));
    form.append('file', file);
    if (opts.content && !opts.dryRun) form.append('content', opts.content);
    return change<ImportSummary>('POST', '/api/import', form);
  },
  imports: () => read<ImportRecord[]>('/api/imports'),
  retryImportFailed: (id: number) => change<{ retried: number }>('POST', `/api/imports/${id}/retry-failed`),
  deleteImportFailed: (id: number) => change<{ deleted: number }>('DELETE', `/api/imports/${id}/failed`),
  exports: () => read<ExportCounts>('/api/exports'),
  /** The address of a download. It works once, and only for a minute. Give it to `download` in util.ts at once, and keep it nowhere. */
  exportUrl: async (what: ExportKind) => {
    const server = requests.base;
    return server + (await change<{ url: string }>('POST', '/api/exports', { what })).url;
  },
  /** How many articles have images without copies, and how many wait for their copies already. */
  missingImages: () => read<{ documents: number; running: number }>('/api/images/missing'),
  copyMissingImages: () => change<{ queued: number }>('POST', '/api/images/missing'),
  /** What changed since a number, or everything. The next page needs only `next` of the one before. */
  sync: (from: { since?: number; next?: string }) => requests.whileOnline(req<SyncAnswer>('GET', '/api/sync' + qs(from))),
  /** The content of up to 100 documents. Ask again for the `rest`. It does not count as opening them. */
  syncContent: (ids: string[]) => requests.whileOnline(req<SyncContent>('POST', '/api/sync/content', { ids })),
  /** `local`: the settings come from the copy, so they can be old. */
  async settings() {
    let local = false;
    const settings = await read<Partial<Settings>>('/api/settings', () => ((local = true), copy.settings()));
    return { settings, local };
  },
  saveSettings: (s: Settings) => change<Settings>('PUT', '/api/settings', s),
};
