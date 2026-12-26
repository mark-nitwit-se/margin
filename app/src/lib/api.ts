import type { Counts, Doc, Feed, Highlight, ImportRecord, ImportSummary, SavedView, Settings, Tag } from './types';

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
let token = '';

export function configure(server: string, authToken: string) {
  base = server.replace(/\/+$/, '');
  token = authToken;
}

export class ApiError extends Error {
  constructor(public status: number, message: string) {
    super(message);
  }
}

async function req<T>(method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = {};
  if (token) headers['Authorization'] = `Bearer ${token}`;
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
  if (!res.ok) {
    let message = res.status === 401 ? 'The token is not correct.' : `Request failed (${res.status}).`;
    try {
      message = (await res.json()).error ?? message;
    } catch {}
    throw new ApiError(res.status, message);
  }
  return res.json();
}

function qs(params: Record<string, string | number | boolean | undefined>) {
  const p = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined && v !== '') p.set(k, String(v));
  const s = p.toString();
  return s ? `?${s}` : '';
}

export interface ListParams {
  location?: string;
  category?: string;
  tag?: string;
  feed_id?: string;
  seen?: boolean;
  q?: string;
  filter?: string;
  sort?: string;
  limit?: number;
}

export const api = {
  health: () => req<{ name: string; version: string; auth_required: boolean }>('GET', '/api/health'),
  counts: () => req<Counts>('GET', '/api/counts'),
  docs: (p: ListParams = {}) => req<Doc[]>('GET', '/api/documents' + qs({ ...p })),
  doc: (id: string) => req<Doc>('GET', `/api/documents/${id}`),
  save: (url: string, location: string, tags: string[] = []) => req<Doc>('POST', '/api/documents', { url, location, tags }),
  upload: (file: File) => {
    const form = new FormData();
    form.append('file', file);
    return req<Doc>('POST', '/api/documents/upload', form);
  },
  update: (id: string, patch: Partial<Doc> & { bump?: boolean }) => req<Doc>('PATCH', `/api/documents/${id}`, patch),
  remove: (id: string, permanent = false) => req<unknown>('DELETE', `/api/documents/${id}` + qs({ permanent: permanent || undefined })),
  restore: (id: string) => req<Doc>('POST', `/api/documents/${id}/restore`),
  retry: (id: string) => req<Doc>('POST', `/api/documents/${id}/retry`),
  emptyTrash: () => req<unknown>('POST', '/api/trash/empty'),
  bulkMove: (from: string, to: string) => req<unknown>('POST', '/api/documents/bulk-move', { from, to }),
  async fileData(id: string) {
    const res = await (await fetcher)(`${base}/api/documents/${id}/file`, { headers: token ? { Authorization: `Bearer ${token}` } : {} });
    if (!res.ok) throw new ApiError(res.status, 'The file is not available.');
    return res.arrayBuffer();
  },
  highlights: (docId: string) => req<Highlight[]>('GET', `/api/documents/${docId}/highlights`),
  allHighlights: () => req<Highlight[]>('GET', '/api/highlights'),
  addHighlight: (docId: string, h: { text: string; start_offset: number; end_offset: number; page?: number; note?: string }) =>
    req<Highlight>('POST', `/api/documents/${docId}/highlights`, h),
  updateHighlight: (id: string, patch: { note?: string; color?: string; tags?: string[] }) =>
    req<Highlight>('PATCH', `/api/highlights/${id}`, patch),
  removeHighlight: (id: string) => req<unknown>('DELETE', `/api/highlights/${id}`),
  tags: () => req<Tag[]>('GET', '/api/tags'),
  views: () => req<SavedView[]>('GET', '/api/views'),
  createView: (v: Partial<SavedView>) => req<{ id: string; views: SavedView[] }>('POST', '/api/views', v),
  updateView: (id: string, patch: Partial<SavedView>) => req<SavedView[]>('PATCH', `/api/views/${id}`, patch),
  removeView: (id: string) => req<SavedView[]>('DELETE', `/api/views/${id}`),
  feeds: () => req<Feed[]>('GET', '/api/feeds'),
  addFeed: (url: string) => req<Feed[]>('POST', '/api/feeds', { url }),
  removeFeed: (id: string) => req<Feed[]>('DELETE', `/api/feeds/${id}`),
  refreshFeeds: () => req<{ added: number }>('POST', '/api/feeds/refresh'),
  markFeedSeen: (feed_id?: string) => req<unknown>('POST', '/api/feed/mark-seen', { feed_id }),
  importFile: (file: File, opts: { location: string; locations: string[]; dryRun: boolean }) => {
    const form = new FormData();
    form.append('location', opts.location);
    form.append('locations', opts.locations.join(','));
    form.append('dry_run', String(opts.dryRun));
    form.append('file', file);
    return req<ImportSummary>('POST', '/api/import', form);
  },
  imports: () => req<ImportRecord[]>('GET', '/api/imports'),
  retryImportFailed: (id: number) => req<{ retried: number }>('POST', `/api/imports/${id}/retry-failed`),
  deleteImportFailed: (id: number) => req<{ deleted: number }>('DELETE', `/api/imports/${id}/failed`),
  settings: () => req<Partial<Settings>>('GET', '/api/settings'),
  saveSettings: (s: Settings) => req<Settings>('PUT', '/api/settings', s),
};
