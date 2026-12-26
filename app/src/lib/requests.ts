import { errorText, isNoAnswer } from './answers.ts';
import { QueryError } from './filter.ts';
import { NEEDS_CONNECTION, type Answerer, type Reach } from './reach.ts';

/**
 * How a request goes to the server: with which session, what its failure says about the connection, and when the copy on this
 * device answers in its place. `api.ts` has the routes. There is nothing of a browser here but `fetch`, which comes from
 * outside, so that `node --test` can run it.
 */

export class ApiError extends Error {
  /** 0: no answer. */
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

/** The app is offline, so nothing was asked and nothing changed. */
export class OfflineError extends ApiError {
  constructor() {
    super(0, NEEDS_CONNECTION);
  }
}

/** The session changed while the request was on its way. Whatever became of it is about a different user, so nobody gets it. */
const OTHER_SESSION = -1;
const otherSession = () => new ApiError(OTHER_SESSION, 'You signed out.');

/** True for an error that the user does not have to see: the sign-in screen is there already. */
export const isSessionError = (e: unknown) => e instanceof ApiError && (e.status === 401 || e.status === OTHER_SESSION);

const noAnswer = () => new ApiError(0, 'The server did not answer.');

/** Something of a Margin server came back, also when it is an error. */
export const isAnswer = (e: unknown) => e instanceof ApiError && e.status !== 0;

/** After this time without an answer, a check says if the server is still there. */
export const SLOW = 4000;

/** What the requests need of the copy on this device. */
export interface CopyState {
  readonly ready: boolean;
  /** Ends when the copy is open or cannot be. */
  readonly soon: Promise<unknown>;
}

interface Received {
  res: Response;
  bytes: Uint8Array<ArrayBuffer>;
}

export class Requests {
  base = '';
  /** The token of the session. Empty when nobody is signed in. */
  token = '';
  /** The server does not know the session any more: it ended, or an admin turned the account off. */
  onSessionEnd = () => {};
  /** After a change by this client. The path says what it was about. */
  onChange = (_path: string) => {};
  private fetcher: Promise<typeof fetch>;
  private reach: Reach;
  private copy: CopyState;
  /** The uploads that run now. */
  private uploads = 0;

  constructor(fetcher: Promise<typeof fetch>, reach: Reach, copy: CopyState) {
    this.fetcher = fetcher;
    this.reach = reach;
    this.copy = copy;
    reach.hasCopy = () => copy.ready;
    reach.busy = () => this.uploads > 0;
    reach.probe = (signal) => this.whoIsThere(signal);
  }

  private async whoIsThere(signal: AbortSignal): Promise<Answerer> {
    try {
      // A redirect goes to the login page of a proxy. Margin has none here.
      const res = await (await this.fetcher)(`${this.base}/api/health`, { signal, cache: 'no-store', redirect: 'manual' });
      const { name } = (await res.json().catch(() => null)) ?? {};
      if (res.ok && name === 'margin-server') return 'margin';
      return res.status >= 500 ? 'nobody' : 'stranger';
    } catch {
      return 'nobody';
    }
  }

  /** Sends a request and takes the whole answer. Every failure on the way is the same: no answer. */
  private async fetch(path: string, init: RequestInit, sent: string): Promise<Received> {
    let received: Received;
    try {
      const res = await (await this.fetcher)(this.base + path, init);
      received = { res, bytes: await this.receive(res) };
    } catch {
      throw this.lost(sent);
    }
    if (sent !== this.token) throw otherSession();
    const { res, bytes } = received;
    if (res.ok) return received;
    const error = errorText(new TextDecoder().decode(bytes));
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
  async plain<T>(method: string, path: string, body?: unknown): Promise<T> {
    const sent = this.token;
    const headers = this.headers();
    let payload: BodyInit | undefined;
    if (body instanceof FormData) payload = body;
    else if (body !== undefined) {
      headers['Content-Type'] = 'application/json';
      payload = JSON.stringify(body);
    }
    const { bytes } = await this.fetch(path, { method, headers, body: payload }, sent);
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

  /** Changes something. All writes go through here. Offline, nothing is sent, and `mayChange` tells the user. */
  async change<T>(method: string, path: string, body?: unknown): Promise<T> {
    if (!this.reach.mayChange()) throw new OfflineError();
    return this.send(method, path, body);
  }

  /** Sends a change without a word to the user when the app is offline: the caller asked. */
  async send<T>(method: string, path: string, body?: unknown): Promise<T> {
    const sent = this.token;
    const upload = body instanceof FormData;
    if (upload) this.uploads++;
    // What was sent can arrive, so nothing here gives up on it. A check only says early if the connection is gone.
    const slow = upload ? undefined : setTimeout(() => this.reach.check(), SLOW);
    try {
      return await this.plain<T>(method, path, body);
    } catch (e) {
      throw isAnswer(e) ? e : new ApiError(0, 'The server did not answer. The change may have arrived.');
    } finally {
      clearTimeout(slow);
      if (upload) this.uploads--;
      if (sent === this.token) this.onChange(path);
    }
  }

  /** Asks for a file. `missing` is the error when the server does not have it, `offline` the one when the server is not there. */
  async file(path: string, missing: string, offline: () => Error): Promise<Received> {
    if (this.reach.offline) throw offline();
    const sent = this.token;
    try {
      return await this.fetch(path, { headers: this.headers() }, sent);
    } catch (e) {
      if (isAnswer(e)) throw isSessionError(e) ? e : new ApiError((e as ApiError).status, missing);
      await this.reach.check();
      throw sent !== this.token ? otherSession() : this.reach.offline ? offline() : e;
    }
  }
}
