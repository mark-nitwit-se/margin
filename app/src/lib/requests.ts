import { errorText, isNoAnswer } from './answers.ts';
import { QueryError } from './filter.ts';
import { NEEDS_CONNECTION, type Answerer, type Reach } from './reach.ts';

/**
 * How a request goes to the server: with which session, what its failure says about the connection, and when the copy on this
 * device answers in its place. `api.ts` has the routes, and every path here is one of a route: this file alone knows where the API
 * is on the server. There is nothing of a browser here but `fetch`, which comes from
 * outside, so that `node --test` can run it.
 */

/** Where the API is on the server. */
export const API = '/api/v1';
/** Where it is on a server from before there were versions. A desktop app can be newer than its server. */
export const OLD_API = '/api';

/** What came back from the health check at one of the two addresses. */
export interface Health {
  status: number;
  /** Margin itself said that it is well. */
  margin: boolean;
}

/** True if the server is one from before there were versions: it does not know the new address, and is well at the old one. */
export const isOldServer = (now: Health, before: Health) => now.status === 404 && before.margin;

export class ApiError extends Error {
  /** 0: no answer. */
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** Gives up on a request that does not end. The answer is ignored if it still comes. */
export function withTimeout<T>(request: Promise<T>, ms: number): Promise<T> {
  return new Promise((resolve, reject) => {
    const timer = setTimeout(() => reject(new ApiError(0, 'The server did not answer.')), ms);
    request.then(resolve, reject).finally(() => clearTimeout(timer));
  });
}

/** The app is offline, so nothing was asked and nothing changed. */
export class OfflineError extends ApiError {
  constructor() {
    super(0, NEEDS_CONNECTION);
  }
}

/** The session changed while the request was on its way. Whatever became of it is about a different user, so nobody gets it. */
const OTHER_SESSION = -1;
export const otherSession = () => new ApiError(OTHER_SESSION, 'You signed out.');

/** True for an error that the user does not have to see: the sign-in screen is there already. */
export const isSessionError = (e: unknown) => e instanceof ApiError && (e.status === 401 || e.status === OTHER_SESSION);

const noAnswer = () => new ApiError(0, 'The server did not answer.');

/** Something of a Margin server came back, also when it is an error. */
export const isAnswer = (e: unknown) => e instanceof ApiError && e.status !== 0;

/** After this time without an answer, a check says if the server is still there. */
export const SLOW = 4000;
/** After this, a change that is sent again anyway does not wait for its answer any longer. */
const HANGS = 120_000;

/** A file of which nothing more comes for this long does not come at all. */
const FILE_STOPS = 60_000;

/** How long the background waits for the requests of the user, and how often it looks. */
const QUIET_WITHIN = 5000;
const LOOK_AGAIN = 100;
const LANDS_WITHIN = 3000;

/** What the requests need of the copy on this device. */
export interface CopyState {
  readonly ready: boolean;
  /** Ends when the copy is open or cannot be. */
  readonly soon: Promise<unknown>;
  /** Changes can wait in it, also while it cannot answer. */
  readonly able: boolean;
  /** Changes wait in it that the server does not have, so what the lists show comes from the copy, also online. */
  readonly leads: boolean;
}

interface Received {
  res: Response;
  bytes: Uint8Array<ArrayBuffer>;
}

export class Requests {
  private server = '';
  /** The start of all paths. An old server keeps `OLD_API` until the app starts again or goes to another server. */
  private prefix = API;
  /** The token of the session. Empty when nobody is signed in. */
  token = '';
  /** The server does not know the session any more: it ended, or an admin turned the account off. */
  onSessionEnd = () => {};
  /** After a change by this client. The path says what it was about. */
  onChange = (_path: string) => {};
  private fetcher: Promise<typeof fetch>;
  private reach: Reach;
  private copy: CopyState;
  /** The requests that run now, without those of the sync and of files in the background. */
  private active = 0;
  /** The uploads that run now. */
  private uploads = 0;
  /** The other changes that run now. */
  private changes = 0;

  constructor(fetcher: Promise<typeof fetch>, reach: Reach, copy: CopyState) {
    this.fetcher = fetcher;
    this.reach = reach;
    this.copy = copy;
    reach.hasCopy = () => copy.ready;
    reach.canKeep = () => copy.able;
    reach.busy = () => this.uploads > 0;
    reach.probe = (signal) => this.whoIsThere(signal);
  }

  /** The address of the server. */
  get base(): string {
    return this.server;
  }
  set base(server: string) {
    if (server !== this.server) this.prefix = API;
    this.server = server;
  }

  private async health(base: string, prefix: string, signal?: AbortSignal | null): Promise<Health> {
    // A redirect goes to the login page of a proxy. Margin has none here.
    const res = await (await this.fetcher)(`${base}${prefix}/health`, { signal, cache: 'no-store', redirect: 'manual' });
    const { name } = (await res.json().catch(() => null)) ?? {};
    return { status: res.status, margin: res.ok && name === 'margin-server' };
  }

  private async whoIsThere(signal: AbortSignal): Promise<Answerer> {
    try {
      const { base, prefix } = this;
      const now = await this.health(base, prefix, signal);
      if (now.margin || (await this.isOld(base, prefix, now, signal))) return 'margin';
      return now.status >= 500 ? 'nobody' : 'stranger';
    } catch {
      return 'nobody';
    }
  }

  /** Looks for an old server at the other address, and remembers it. `now` is the health check at `prefix`. */
  private async isOld(base: string, prefix: string, now: Health, signal?: AbortSignal | null): Promise<boolean> {
    if (prefix === OLD_API) return false;
    if (now.status !== 404 || !isOldServer(now, await this.health(base, OLD_API, signal))) return false;
    if (base === this.server) this.prefix = OLD_API;
    return true;
  }

  /**
   * Sends a request to where the API of this server is. An old server knows no path with a version and does nothing for it, so the
   * request goes there once more. Every other 404 costs one more small request, and nothing else does. If Margin is at neither address,
   * the 404 comes from something in front of it, or from another program, so there was no answer. If Margin is there, its own 404
   * counts and one without its error does not: `isNoAnswer` has that rule.
   */
  private async ask(path: string, init: RequestInit): Promise<Response> {
    const { base, prefix } = this;
    const fetch = await this.fetcher;
    const res = await fetch(base + prefix + path, init);
    if (res.status !== 404 || prefix === OLD_API) return res;
    const now = await this.health(base, prefix, init.signal);
    if (now.margin) return res;
    if (!(await this.isOld(base, prefix, now, init.signal))) throw noAnswer();
    return fetch(base + OLD_API + path, init);
  }

  /** Sends a request and takes the whole answer. */
  private async fetch(path: string, init: RequestInit, sent: string): Promise<Received> {
    // The sync asks in the background.
    const own = !path.startsWith('/sync');
    if (own) this.active++;
    try {
      const { res, body } = await this.exchange(path, init, sent, (res) => this.receive(res));
      return { res, bytes: body };
    } finally {
      if (own) this.active--;
    }
  }

  /** Ends when no request runs for which the user waits, or after some seconds: one can hang. */
  async whenQuiet(): Promise<void> {
    for (let waited = 0; this.active && waited < QUIET_WITHIN; waited += LOOK_AGAIN) await new Promise((go) => setTimeout(go, LOOK_AGAIN));
  }

  /** Ends when no change of this client is on its way, or after some seconds. The server tells of a change before its answer is here. */
  async whenChangesLand(): Promise<void> {
    for (let waited = 0; this.changes && waited < LANDS_WITHIN; waited += LOOK_AGAIN) await new Promise((go) => setTimeout(go, LOOK_AGAIN));
  }

  /** Sends a request, and gives what `take` makes of a good answer. Every failure on the way is the same: no answer. */
  private async exchange<T>(path: string, init: RequestInit, sent: string, take: (res: Response) => Promise<T>): Promise<{ res: Response; body: T }> {
    let res: Response;
    let body: T;
    let problem: Uint8Array | undefined;
    try {
      res = await this.ask(path, init);
      if (res.ok) body = await take(res);
      else problem = await this.receive(res);
    } catch {
      // This side gave up the request, so it says nothing about the connection.
      if (init.signal?.aborted) throw noAnswer();
      throw this.lost(sent);
    }
    if (sent !== this.token) throw otherSession();
    if (!problem) return { res, body: body! };
    const error = errorText(new TextDecoder().decode(problem));
    // An error of a proxy that does not reach the server, or that wants a login of its own, says nothing about Margin.
    if (isNoAnswer(res.status, error)) throw this.lost(sent);
    if (error !== null) this.reach.worked();
    if (res.status === 401 && sent) this.onSessionEnd();
    throw new ApiError(res.status, error ?? `Request failed (${res.status}).`);
  }

  /** The body of an answer. Each part of it says that the connection is there, although slow. */
  private async receive(res: Response): Promise<Uint8Array<ArrayBuffer>> {
    this.reach.heard();
    if (!res.body) return new Uint8Array(await res.arrayBuffer());
    const parts: Uint8Array[] = [];
    const reader = res.body.getReader();
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      this.reach.heard();
      parts.push(value);
    }
    const all = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
    let at = 0;
    for (const p of parts) {
      all.set(p, at);
      at += p.length;
    }
    return all;
  }

  /** The error of a request without an answer. It says nothing to the next user, and nothing about their connection. */
  private lost(sent: string): ApiError {
    if (sent !== this.token) return otherSession();
    this.reach.check();
    return noAnswer();
  }

  private headers(): Record<string, string> {
    return this.token ? { Authorization: `Bearer ${this.token}` } : {};
  }

  /** One request, without a look at the copy. */
  async plain<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const sent = this.token;
    const headers = this.headers();
    let payload: BodyInit | undefined;
    if (body instanceof FormData) payload = body;
    else if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      payload = JSON.stringify(body);
    }
    const { bytes } = await this.fetch(path, { method, headers, body: payload, signal }, sent);
    let answer: T;
    try {
      answer = JSON.parse(new TextDecoder().decode(bytes));
    } catch {
      // A page in the place of the answer.
      this.reach.check();
      throw new Error('This is not an answer of a Margin server.');
    }
    this.reach.worked();
    return answer;
  }

  /** Waits for something that is only read, as long as the server can be there and the copy cannot answer in its place. A slow answer is still an answer. */
  async whileOnline<T>(request: Promise<T>): Promise<T> {
    let done = () => {};
    const slow = setTimeout(() => this.reach.check(), SLOW);
    const lost = new Promise<never>((_, reject) => (done = this.reach.whenLost(() => reject(noAnswer()))));
    try {
      return await Promise.race([request, lost]);
    } finally {
      clearTimeout(slow);
      done();
    }
  }

  /** Reads something. The server answers, or the copy on this device while the server is away, if it has it: `local` is that answer. */
  async read<T>(path: string, local?: () => Promise<T>): Promise<T> {
    const sent = this.token;
    const { reach, copy } = this;
    if (!reach.away || !copy.ready) {
      try {
        return await this.whileOnline(this.plain<T>('GET', path));
      } catch (e) {
        if (isAnswer(e)) throw e;
        // At the start, the copy can open just now.
        if (!copy.ready) await copy.soon;
        if (sent !== this.token) throw otherSession();
        if (!copy.ready || (!reach.away && !(await reach.check()))) throw e;
      }
    } else reach.nudge();
    if (sent !== this.token) throw otherSession();
    if (!local) throw reach.offline ? new OfflineError() : noAnswer();
    try {
      const answer = await local();
      if (sent !== this.token) throw otherSession();
      return answer;
    } catch (e) {
      if (sent !== this.token) throw otherSession();
      // The same as the answer of the server to such a query.
      throw e instanceof QueryError ? new ApiError(400, e.message) : e;
    }
  }

  /**
   * Reads something of the library. While changes wait on this device, only the copy has them, so it answers although the server
   * is there. If it cannot, for example because a text is missing, the server does.
   */
  async readLibrary<T>(path: string, local: () => Promise<T>): Promise<T> {
    if (this.copy.leads && !this.reach.away) {
      const sent = this.token;
      try {
        const answer = await local();
        if (sent !== this.token) throw otherSession();
        return answer;
      } catch (e) {
        if (isSessionError(e)) throw e;
        if (e instanceof QueryError) throw new ApiError(400, e.message);
      }
    }
    return this.read(path, local);
  }

  /** Changes something. All writes go through here. Offline, nothing is sent, and `mayChange` tells the user. */
  async change<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    if (!this.reach.mayChange()) throw new OfflineError();
    return this.send(method, path, body, signal);
  }

  /** Sends a change without a word to the user when the app is offline: the caller asked. `signal` ends the request, when the change waits in the queue. */
  async send<T>(method: string, path: string, body?: unknown, signal?: AbortSignal): Promise<T> {
    const sent = this.token;
    const upload = body instanceof FormData;
    if (upload) this.uploads++;
    else this.changes++;
    // What was sent can arrive, so nothing here gives up on it. A check only says early if the connection is gone.
    const slow = upload ? undefined : setTimeout(() => this.reach.check(), SLOW);
    try {
      return await this.plain<T>(method, path, body, signal);
    } catch (e) {
      throw isAnswer(e) ? e : new ApiError(0, 'The server did not answer. The change may have arrived.');
    } finally {
      clearTimeout(slow);
      if (upload) this.uploads--;
      else this.changes--;
      if (sent === this.token) this.onChange(path);
    }
  }

  /**
   * Like `send`, for something that waits on this device and is sent again. So it ends when the app goes away: a request that hangs
   * would hold up what comes after it, also when the connection is back. If the connection was gone for a moment only, no check
   * saw it, so there is an end in any case. That loses nothing, because the change still waits here.
   */
  async sendWhileThere<T>(method: string, path: string, body?: unknown): Promise<T> {
    if (this.reach.away) throw noAnswer();
    const stop = new AbortController();
    const done = this.reach.whenLost(() => stop.abort());
    const clock = setTimeout(() => stop.abort(), HANGS);
    try {
      return await this.send<T>(method, path, body, stop.signal);
    } finally {
      clearTimeout(clock);
      done();
    }
  }

  /**
   * Fetches a file in the background, for the copy on this device. The browser puts it together away from the page, so a large one
   * does not hold up what the user does. `type` is the start of the media type that it must have: the login page of a proxy is no
   * file. It ends without an answer when the app goes away, when nothing comes any more, and with `signal`.
   */
  async blob(path: string, type: string, signal: AbortSignal): Promise<Blob> {
    if (this.reach.away || signal.aborted) throw noAnswer();
    const sent = this.token;
    const stop = new AbortController();
    const end = () => stop.abort();
    let clock = setTimeout(end, FILE_STOPS);
    const heard = () => {
      this.reach.heard();
      clearTimeout(clock);
      clock = setTimeout(end, FILE_STOPS);
    };
    signal.addEventListener('abort', end);
    const done = this.reach.whenLost(end);
    // Not every client ends a request, or the body of one, with its signal.
    const ended = new Promise<never>((_, reject) => stop.signal.addEventListener('abort', () => reject(noAnswer())));
    try {
      const request = this.exchange(path, { headers: this.headers(), signal: stop.signal, priority: 'low' }, sent, (res) => {
        heard();
        if (!res.body) return res.blob();
        const parts = res.body.pipeThrough(new TransformStream({ transform: (part, to) => (heard(), to.enqueue(part)) }));
        return new Response(parts, { headers: { 'Content-Type': res.headers.get('Content-Type') ?? '' } }).blob();
      });
      const { res, body } = await Promise.race([request, ended]);
      if (!(res.headers.get('Content-Type') ?? '').startsWith(type)) throw this.lost(sent);
      return body;
    } finally {
      clearTimeout(clock);
      signal.removeEventListener('abort', end);
      done();
    }
  }

  /**
   * Reads a stream that stays open, and gives its text to `heard` as it comes. It ends when the server ends it or the connection
   * breaks, which says nothing about the server: the next request does. It also ends when the app goes away, and with `signal`.
   * It is no request that somebody waits for, so it counts nowhere.
   */
  async events(path: string, heard: (text: string) => void, signal: AbortSignal): Promise<void> {
    if (this.reach.away || signal.aborted) throw noAnswer();
    const sent = this.token;
    const stop = new AbortController();
    const end = () => stop.abort();
    signal.addEventListener('abort', end);
    const forget = this.reach.whenStreamLost(end);
    // Not every client ends a request, or the body of one, with its signal.
    const ended = new Promise<never>((_, reject) => stop.signal.addEventListener('abort', () => reject(noAnswer())));
    try {
      const request = this.exchange(path, { headers: this.headers(), signal: stop.signal, cache: 'no-store' }, sent, async (res) => {
        const isStream = (res.headers.get('Content-Type') ?? '').startsWith('text/event-stream');
        const reader = res.body?.getReader();
        const decoder = new TextDecoder();
        try {
          while (isStream && reader) {
            const { done, value } = await reader.read();
            if (done || stop.signal.aborted || sent !== this.token) break;
            heard(decoder.decode(value, { stream: true }));
          }
        } catch {
          // It broke.
        }
        reader?.cancel().catch(() => {});
      });
      await Promise.race([request, ended]);
    } finally {
      signal.removeEventListener('abort', end);
      forget();
    }
  }

  /** Asks for a file. `missing` is the error when the server does not have it, `offline` the one when the server is not there. `signal` ends it. */
  async file(path: string, missing: string, offline: () => Error, signal?: AbortSignal): Promise<Received> {
    if (this.reach.offline) throw offline();
    const sent = this.token;
    try {
      return await this.fetch(path, { headers: this.headers(), signal }, sent);
    } catch (e) {
      if (signal?.aborted) throw e;
      if (isAnswer(e)) throw isSessionError(e) ? e : new ApiError((e as ApiError).status, missing);
      await this.reach.check();
      throw sent !== this.token ? otherSession() : this.reach.offline ? offline() : e;
    }
  }
}
