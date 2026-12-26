// The only place that calls the server. Nothing here needs `chrome.*`.

/** Where the API is on the server, and where it is on one from before there were versions. All paths below start after this. */
const API = '/api/v1';
const OLD_API = '/api';
/** The old servers that this popup has met. */
const old = new Set();

/** The limits of the server, for one page and for the whole request. */
export const MAX_HTML = 10 * 1024 * 1024;
const MAX_BODY = 12 * 1024 * 1024;

export const TOO_LARGE = 'This page is too large. Margin accepts pages up to 10 MB.';

const NOT_MARGIN = 'This is not a Margin server, or its version is too old for this extension.';

export class ApiError extends Error {
  /** `status` is the HTTP status, or 0 when there was no answer. */
  constructor(status, message) {
    super(message);
    this.status = status;
  }
}

/** The address of a server in the form that is stored, without a slash at the end. Throws an error for the user. */
export function serverAddress(typed) {
  let text = typed.trim();
  // `localhost:7878` is a host and a port here, not a scheme. Other schemes are refused below.
  if (!/^[a-z][a-z0-9+.-]*:\/\//i.test(text)) text = `https://${text}`;
  let url;
  try {
    url = new URL(text);
  } catch {
    throw new Error('This is not a valid server address.');
  }
  if (url.protocol !== 'http:' && url.protocol !== 'https:') throw new Error('The server address must start with http:// or https://.');
  if (url.username || url.password) throw new Error('The server address cannot have a user name or a password in it.');
  return url.origin + url.pathname.replace(/\/+$/, '');
}

/** True if a password would go over the network where others can read it. */
export function isInsecure(address) {
  const { protocol, hostname } = new URL(address);
  const local = hostname === 'localhost' || hostname.endsWith('.localhost') || hostname === '[::1]' || /^127(\.\d+){3}$/.test(hostname);
  return protocol === 'http:' && !local;
}

/** True if the server does not know `API`, but is a Margin server at `OLD_API`. The app has the same rule in `requests.ts`. */
async function isOld(server) {
  const look = (api) => fetch(`${server}${api}/health`, { credentials: 'omit', cache: 'no-store', redirect: 'error' });
  if ((await look(API)).status !== 404) return false;
  const res = await look(OLD_API);
  return res.ok && (await res.json().catch(() => null))?.name === 'margin-server';
}

async function call(server, token, method, path, body) {
  const headers = {};
  if (token) headers.Authorization = `Bearer ${token}`;
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  let res;
  try {
    // A redirect could take the password or the page to a different server.
    const ask = (api) => fetch(server + api + path, { method, headers, body, credentials: 'omit', cache: 'no-store', redirect: 'error' });
    res = await ask(old.has(server) ? OLD_API : API);
    // An old server did nothing for such a path, so the request can go there once more.
    if (res.status === 404 && !old.has(server) && (await isOld(server))) {
      old.add(server);
      res = await ask(OLD_API);
    }
  } catch {
    throw new ApiError(0, 'The server did not answer. Check its address and your connection.');
  }
  const answer = await res.json().catch(() => null);
  if (!res.ok) throw new ApiError(res.status, answer?.error ?? `The server gave an error (${res.status}).`);
  if (answer === null) throw new ApiError(res.status, NOT_MARGIN);
  return answer;
}

/** Signs in and returns the token of the session. */
export async function signIn(server, email, password) {
  // The password only goes to something that says it is Margin.
  const status = await call(server, '', 'GET', '/status').catch((e) => {
    throw e.status === 0 || e.status >= 500 ? e : new ApiError(e.status, NOT_MARGIN);
  });
  if (status.name !== 'margin-server') throw new ApiError(0, NOT_MARGIN);
  if (status.setup_required) throw new ApiError(0, 'This server has no accounts yet. Open it in a tab and make the first one.');
  const answer = await call(server, '', 'POST', '/auth/sign-in', JSON.stringify({ email, password, device: 'Chrome extension' }));
  return answer.token;
}

/** Ends the session on the server. */
export const signOut = ({ server, token }) => call(server, token, 'POST', '/auth/sign-out');

/** Sends a page. The answer is the document, with `already_saved` if it was there before. */
export async function savePage({ server, token }, { url, title, html }) {
  const size = (text) => new Blob([text]).size;
  const body = JSON.stringify({ url, title, html });
  if (size(html) > MAX_HTML || size(body) > MAX_BODY) throw new ApiError(0, TOO_LARGE);
  try {
    return await call(server, token, 'POST', '/documents/html', body);
  } catch (e) {
    // A server from before this route.
    throw e.status === 404 || e.status === 405 ? new ApiError(e.status, 'This server is too old for the extension. Update Margin on the server.') : e;
  }
}

export const move = ({ server, token }, id, location) =>
  call(server, token, 'PATCH', `/documents/${encodeURIComponent(id)}`, JSON.stringify({ location }));
