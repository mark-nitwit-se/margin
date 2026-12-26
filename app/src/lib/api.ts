import type {
  AccountLink, ApiToken, Counts, Device, Digest, Doc, ExportCounts, ExportKind, Feed, FullText, Highlight, ImportRecord, ImportSummary, Invite, Location, NewLink, Person, Role, SavedView, ServerStatus, Settings, SignedIn, SyncAnswer, SyncContent, Tag, User,
} from './types';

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

let base = '';
/** The token of the session. Empty when nobody is signed in. */
let token = '';
let onSessionEnd = () => {};

export function configure(server: string, sessionToken: string) {
  base = server;
  token = sessionToken;
}

/** Sets what happens when the server does not know the session any more: it ended, or an admin turned the account off. */
export function whenSessionEnds(run: () => void) {
  onSessionEnd = run;
}

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

/** The session changed while the request was on its way. The answer is for a different user, so nobody gets it. */
const OTHER_SESSION = -1;

/** True for an error that the user does not have to see: the sign-in screen is there already. */
export const isSessionError = (e: unknown) => e instanceof ApiError && (e.status === 401 || e.status === OTHER_SESSION);

function headersFor(sent: string): Record<string, string> {
  return sent ? { Authorization: `Bearer ${sent}` } : {};
}

function checkSession(res: Response, sent: string) {
  if (sent !== token) throw new ApiError(OTHER_SESSION, 'You signed out.');
  if (res.status === 401 && sent) onSessionEnd();
}

async function req<T>(method: string, path: string, body?: unknown): Promise<T> {
  const sent = token;
  const headers = headersFor(sent);
  let payload: BodyInit | undefined;
  if (body instanceof FormData) payload = body;
  else if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    payload = JSON.stringify(body);
  }
  let res: Response;
  try {
    res = await (await fetcher)(base + path, { method, headers, body: payload });
  } catch {
    throw new ApiError(0, 'The server did not answer.');
  }
  checkSession(res, sent);
  if (!res.ok) {
    let message = `Request failed (${res.status}).`;
    try {
      message = (await res.json()).error ?? message;
    } catch {}
    throw new ApiError(res.status, message);
  }
  return res.json();
}

type Params = Record<string, string | number | boolean | undefined>;

/** The parameters that have a value. An empty text is the same as none. */
const given = (params: Params) => Object.entries(params).filter(([, v]) => v !== undefined && v !== '');

function qs(params: Params) {
  const p = new URLSearchParams();
  for (const [k, v] of given(params)) p.set(k, String(v));
  const s = p.toString();
  return s ? `?${s}` : '';
}

export interface ListParams {
  location?: string;
  category?: string;
  tag?: string;
  feed_id?: string;
  folder?: string;
  seen?: boolean;
  q?: string;
  filter?: string;
  sort?: string;
  limit?: number;
  offset?: number;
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

function bulk(select: BulkSelect, action: BulkAction | { count: true }) {
  // The same parameters as in `docs`, so that this is the same list.
  if ('list' in select) select = { list: Object.fromEntries(given({ ...select.list })) };
  return req<BulkAnswer>('POST', '/api/documents/bulk', { select, action });
}

export const api = {
  status: () => req<ServerStatus>('GET', '/api/status'),
  setup: (b: { setup_token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/setup', b),
  signIn: (b: { email: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/sign-in', b),
  register: (b: { email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/register', b),
  readLink: (linkToken: string) => req<AccountLink>('POST', '/api/auth/link', { token: linkToken }),
  acceptInvite: (b: { token: string; email: string; name: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/accept-invite', b),
  resetPassword: (b: { token: string; password: string; device: string }) => req<SignedIn>('POST', '/api/auth/reset-password', b),
  signOut: () => req<unknown>('POST', '/api/auth/sign-out'),

  me: () => req<User>('GET', '/api/me'),
  rename: (name: string) => req<User>('PATCH', '/api/me', { name }),
  changePassword: (current_password: string, new_password: string) => req<unknown>('POST', '/api/me/password', { current_password, new_password }),
  deleteMe: (password: string) => req<unknown>('POST', '/api/me/delete', { password }),
  devices: () => req<Device[]>('GET', '/api/me/sessions'),
  endDevice: (id: string) => req<unknown>('DELETE', `/api/me/sessions/${id}`),
  endOtherDevices: () => req<{ ended: number }>('POST', '/api/me/sessions/end-others'),
  tokens: () => req<ApiToken[]>('GET', '/api/account/tokens'),
  /** The answer has the token itself, this one time only. */
  createToken: (name: string) => req<ApiToken & { token: string }>('POST', '/api/account/tokens', { name }),
  revokeToken: (id: string) => req<unknown>('DELETE', `/api/account/tokens/${id}`),

  people: () => req<Person[]>('GET', '/api/admin/users'),
  updatePerson: (id: string, patch: { role?: Role; disabled?: boolean }) => req<unknown>('PATCH', `/api/admin/users/${id}`, patch),
  removePerson: (id: string) => req<unknown>('DELETE', `/api/admin/users/${id}`),
  resetLink: (id: string) => req<NewLink>('POST', `/api/admin/users/${id}/reset-link`),
  invites: () => req<Invite[]>('GET', '/api/admin/invites'),
  invite: (email: string, role: Role) => req<NewLink>('POST', '/api/admin/invites', { email, role }),
  removeInvite: (id: string) => req<unknown>('DELETE', `/api/admin/invites/${id}`),
  serverSettings: () => req<{ registration_open: boolean }>('GET', '/api/admin/settings'),
  saveServerSettings: (patch: { registration_open: boolean }) => req<{ registration_open: boolean }>('PATCH', '/api/admin/settings', patch),

  counts: () => req<Counts>('GET', '/api/counts'),
  /** `day` is the date here, such as 2026-01-31: the server does not know the time zone. */
  digest: (day: string) => req<Digest>('GET', '/api/digest' + qs({ day })),
  docs: (p: ListParams = {}) => req<Doc[]>('GET', '/api/documents' + qs({ ...p })),
  doc: (id: string) => req<Doc>('GET', `/api/documents/${id}`),
  save: (url: string, location: string, tags: string[] = []) => req<Doc>('POST', '/api/documents', { url, location, tags }),
  upload: (file: File) => {
    const form = new FormData();
    form.append('file', file);
    return req<Doc>('POST', '/api/documents/upload', form);
  },
  /**
   * `as_found`: the metadata in this patch that is not an edit but what Margin found, for an undo.
   * `feed_text`: the reader shows the text of a feed item, not its full article. The server then ignores a progress that is about the wrong text.
   */
  update: (id: string, patch: Partial<Doc> & { bump?: boolean; feed_text?: boolean; as_found?: string[] }) => req<Doc>('PATCH', `/api/documents/${id}`, patch),
  remove: (id: string, permanent = false) => req<unknown>('DELETE', `/api/documents/${id}` + qs({ permanent: permanent || undefined })),
  restore: (id: string) => req<Doc>('POST', `/api/documents/${id}/restore`),
  retry: (id: string) => req<Doc>('POST', `/api/documents/${id}/retry`),
  /** Asks for the full article of a feed item, if nobody did yet, and says how far that is. `retry` asks again after a failure. */
  fullText: (id: string, retry = false) => req<{ full_text: FullText | null }>('POST', `/api/documents/${id}/full-text` + qs({ retry: retry || undefined })),
  emptyTrash: () => req<unknown>('POST', '/api/trash/empty'),
  bulk: (select: BulkSelect, action: BulkAction) => bulk(select, action),
  /** How many documents a list has. */
  countDocs: async (list: ListParams) => (await bulk({ list }, { count: true })).count,
  bulkMove: (from: string, to: string) => req<unknown>('POST', '/api/documents/bulk-move', { from, to }),
  async fileData(id: string) {
    const sent = token;
    const res = await (await fetcher)(`${base}/api/documents/${id}/file`, { headers: headersFor(sent) });
    checkSession(res, sent);
    if (!res.ok) throw new ApiError(res.status, 'The file is not available.');
    return res.arrayBuffer();
  },
  /** The stored copy of an image of an article. */
  async image(docId: string, hash: string) {
    const sent = token;
    const res = await (await fetcher)(`${base}/api/documents/${docId}/images/${hash}`, { headers: headersFor(sent) });
    checkSession(res, sent);
    if (!res.ok) throw new ApiError(res.status, 'The image is not available.');
    return new Blob([await res.arrayBuffer()], { type: res.headers.get('Content-Type') ?? '' });
  },
  highlights: (docId: string) => req<Highlight[]>('GET', `/api/documents/${docId}/highlights`),
  /** The newest 500, also with a tag. */
  allHighlights: (tag?: string) => req<Highlight[]>('GET', '/api/highlights' + qs({ tag })),
  /** The tags in use on highlights. */
  highlightTags: () => req<Tag[]>('GET', '/api/highlights/tags'),
  addHighlight: (
    docId: string,
    h: { text: string; start_offset: number; end_offset: number; page?: number; note?: string; color?: string; tags?: string[]; feed_text?: boolean },
  ) =>
    req<Highlight>('POST', `/api/documents/${docId}/highlights`, h),
  updateHighlight: (id: string, patch: { note?: string; color?: string; tags?: string[] }) =>
    req<Highlight>('PATCH', `/api/highlights/${id}`, patch),
  removeHighlight: (id: string) => req<unknown>('DELETE', `/api/highlights/${id}`),
  tags: () => req<Tag[]>('GET', '/api/tags'),
  views: () => req<SavedView[]>('GET', '/api/views'),
  createView: (v: Partial<SavedView>) => req<{ id: string; views: SavedView[] }>('POST', '/api/views', v),
  orderViews: (ids: string[]) => req<SavedView[]>('POST', '/api/views/order', { ids }),
  updateView: (id: string, patch: Partial<SavedView>) => req<SavedView[]>('PATCH', `/api/views/${id}`, patch),
  removeView: (id: string) => req<SavedView[]>('DELETE', `/api/views/${id}`),
  feeds: () => req<Feed[]>('GET', '/api/feeds'),
  addFeed: (url: string) => req<Feed[]>('POST', '/api/feeds', { url }),
  /** An empty folder name takes the feed out of its folder. */
  updateFeed: (id: string, patch: { folder: string }) => req<Feed[]>('PATCH', `/api/feeds/${id}`, patch),
  renameFolder: (from: string, to: string) => req<Feed[]>('POST', '/api/feeds/rename-folder', { from, to }),
  removeFeed: (id: string) => req<Feed[]>('DELETE', `/api/feeds/${id}`),
  refreshFeeds: () => req<{ added: number }>('POST', '/api/feeds/refresh'),
  markFeedSeen: (only: { feed_id?: string; folder?: string }) => req<unknown>('POST', '/api/feed/mark-seen', only),
  /** `content` is the ZIP file of a Readwise Reader export. The server reads it as it arrives, so it goes last. */
  importFile: (file: File, opts: { location: string; locations: string[]; dryRun: boolean; content?: File | null }) => {
    const form = new FormData();
    form.append('location', opts.location);
    form.append('locations', opts.locations.join(','));
    form.append('dry_run', String(opts.dryRun));
    form.append('file', file);
    if (opts.content && !opts.dryRun) form.append('content', opts.content);
    return req<ImportSummary>('POST', '/api/import', form);
  },
  imports: () => req<ImportRecord[]>('GET', '/api/imports'),
  retryImportFailed: (id: number) => req<{ retried: number }>('POST', `/api/imports/${id}/retry-failed`),
  deleteImportFailed: (id: number) => req<{ deleted: number }>('DELETE', `/api/imports/${id}/failed`),
  exports: () => req<ExportCounts>('GET', '/api/exports'),
  /** The address of a download. It works once, and only for a minute. Give it to `download` in util.ts at once, and keep it nowhere. */
  exportUrl: async (what: ExportKind) => {
    const server = base;
    return server + (await req<{ url: string }>('POST', '/api/exports', { what })).url;
  },
  /** How many articles have images without copies, and how many wait for their copies already. */
  missingImages: () => req<{ documents: number; running: number }>('GET', '/api/images/missing'),
  copyMissingImages: () => req<{ queued: number }>('POST', '/api/images/missing'),
  /** What changed since a number, or everything. The next page needs only `next` of the one before. */
  sync: (from: { since?: number; next?: string }) => req<SyncAnswer>('GET', '/api/sync' + qs(from)),
  /** The content of up to 100 documents. Ask again for the `rest`. It does not count as opening them. */
  syncContent: (ids: string[]) => req<SyncContent>('POST', '/api/sync/content', { ids }),
  settings: () => req<Partial<Settings>>('GET', '/api/settings'),
  saveSettings: (s: Settings) => req<Settings>('PUT', '/api/settings', s),
};
