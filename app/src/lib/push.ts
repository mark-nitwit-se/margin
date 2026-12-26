import { ApiError, isSessionError } from './requests.ts';

/**
 * Keeps the stream open in which the server says that something in the library changed (`GET /api/events`). It is only a hint to
 * sync now, and without it the sync asks every 30 seconds. `sync.svelte.ts` gives this what it needs. There is nothing of a
 * browser or of Svelte here, so that `node --test` can run it.
 *
 * One tab of a browser has the stream and tells the others. It is open while somebody sees the app and the server is there.
 */

/** A stream says something at least every 25 seconds. After this long it is dead, whatever the connection says. */
export const SILENCE = 60_000;
/** Then somebody asks the server if it is there: nothing else may do that for minutes in a window that nobody uses. */
export const QUIET = 40_000;
/** A window that was only covered for a moment keeps its stream. */
export const HIDDEN_FOR = 60_000;
/** The syncs without a reason while the stream is good, in case that something was missed. */
export const SELDOM = 300_000;
/** An old server has no stream, or it has too many open. */
export const REFUSED_FOR = 600_000;
/** Without locks of the browser (a plain http address), how often a tab asks for the turn. */
export const ASK_AGAIN = 3000;
const FIRST_WAIT = 1000;
const LAST_WAIT = 60_000;
/** A stream that lived this long was fine, so the next one comes soon. */
const FINE = 30_000;

/**
 * How a stream ended. `closed`: the server ended it, or the connection broke. `silent`: it never said a word, for example because
 * a proxy holds it back. A number is the status of an error, and 0 none.
 */
export type End = 'closed' | 'silent' | 'session' | number;

/**
 * How long to wait before the next stream. `failures` is how many in a row did not live long, `silent` how many before this one
 * never said a word, `random` is from 0 to 1.
 */
export function nextWait(end: End, failures: number, silent: number, random: number): number {
  // Once can be a bad moment of the network.
  if ((end === 'silent' && silent > 0) || end === 404 || end === 429) return REFUSED_FOR;
  // Many clients lose the stream at the same moment when the server starts again.
  return Math.min(LAST_WAIT, FIRST_WAIT * 2 ** failures) * (0.5 + random / 2);
}

/** If a sync without a reason can wait. `heard`: when this browser last heard from a stream. */
export const canSkip = (now: number, synced: number | null, heard: number) => now - heard < SILENCE && synced !== null && now - synced < SELDOM;

/** Gives the events in the text of a stream, which comes in pieces of any length. */
export function eventReader(on: (event: string, data: string) => void): (text: string) => void {
  let rest = '';
  return (text) => {
    rest += text;
    for (let end; (end = rest.indexOf('\n\n')) >= 0; rest = rest.slice(end + 2)) {
      const lines = rest.slice(0, end).split('\n');
      const field = (name: string) => lines.find((l) => l.startsWith(`${name}:`))?.slice(name.length + 1).trim() ?? '';
      if (field('event')) on(field('event'), field('data'));
    }
  };
}

export interface PushNeeds {
  /** Opens a stream, gives its text to `heard`, and comes back when it ends. */
  connect(heard: (text: string) => void, signal: AbortSignal): Promise<void>;
  /**
   * Runs `run` when no other tab of this browser does. `signal` ends the wait for that. Without locks it does not wait: it gives
   * false if another tab has the turn.
   */
  alone(run: () => Promise<void>, signal: AbortSignal): Promise<boolean>;
  hasLocks(): boolean;
  away(): boolean;
  hidden(): boolean;
  /** The stream is there, and the last change of the server has this number. */
  onReady(rev: number): void;
  onChanged(): void;
  /** Something came. */
  onHeard(): void;
  /** Nothing came for a while, which should not be. */
  onQuiet(): void;
  /** A stream that was there is not there any more. */
  onLost(): void;
}

export class Push {
  private needs: PushNeeds;
  private wanted = false;
  /** Ends the stream of this tab, or its wait for one. */
  private open: AbortController | null = null;
  private closing: ReturnType<typeof setTimeout> | undefined;
  private failures = 0;
  private silent = 0;
  /** No stream before this time. */
  private notBefore = 0;
  private refused = false;
  /** Ends the wait for the next stream. */
  private wakeUp = () => {};

  constructor(needs: PushNeeds) {
    this.needs = needs;
  }

  start() {
    this.wanted = true;
    this.look();
  }

  /** The user is gone. */
  stop() {
    this.wanted = this.refused = false;
    this.failures = this.silent = this.notBefore = 0;
    this.close();
  }

  /** Call this when the window was hidden or shown. */
  look() {
    clearTimeout(this.closing);
    this.closing = undefined;
    if (!this.wanted) return;
    if (!this.needs.hidden()) this.begin();
    // Over plain http, a browser has only six connections for all tabs, and a hidden tab may be slow to keep its turn.
    else if (!this.needs.hasLocks()) this.close();
    else if (this.open) this.closing = setTimeout(() => this.close(), HIDDEN_FOR);
  }

  /** The server is there again. */
  wake() {
    if (this.refused) return;
    this.failures = this.notBefore = 0;
    this.wakeUp();
  }

  private close() {
    clearTimeout(this.closing);
    this.closing = undefined;
    this.open?.abort();
    this.open = null;
  }

  private begin() {
    if (this.open) return;
    const { signal } = (this.open = new AbortController());
    this.take(signal);
  }

  /** Waits for the turn, and keeps it until `signal`. */
  private async take(signal: AbortSignal) {
    while (!signal.aborted) {
      // The browser did not give the turn, or the copy closed. The first can be over soon, and the second ends with `stop`.
      await this.needs.alone(() => this.keep(signal), signal).catch(() => false);
      if (!signal.aborted) await this.sleep(ASK_AGAIN, signal);
    }
  }

  /** One stream after the other, until `signal`. */
  private async keep(signal: AbortSignal) {
    while (!signal.aborted) {
      const wait = this.needs.away() ? LAST_WAIT : this.notBefore - Date.now();
      if (wait > 0) {
        await this.sleep(wait, signal);
        continue;
      }
      const began = Date.now();
      const end = await this.stream(signal);
      if (signal.aborted) return;
      // The app forgets the user now, which ends this.
      if (end === 'session') return this.stop();
      if (Date.now() - began >= FINE && end === 'closed') this.failures = 0;
      const next = nextWait(end, this.failures++, this.silent, Math.random());
      this.silent = end === 'silent' ? this.silent + 1 : 0;
      this.refused = next === REFUSED_FOR;
      this.notBefore = Date.now() + next;
    }
  }

  private async stream(signal: AbortSignal): Promise<End> {
    const { needs } = this;
    const stop = new AbortController();
    const end = () => stop.abort();
    signal.addEventListener('abort', end);
    let clock = setTimeout(end, SILENCE);
    let quiet = setTimeout(() => needs.onQuiet(), QUIET);
    let there = false;
    const read = eventReader((event, data) => {
      if (event === 'ready') {
        there = true;
        needs.onReady(Number(data));
      } else if (event === 'changed') needs.onChanged();
    });
    const heard = (text: string) => {
      if (stop.signal.aborted) return;
      clearTimeout(clock);
      clearTimeout(quiet);
      clock = setTimeout(end, SILENCE);
      quiet = setTimeout(() => needs.onQuiet(), QUIET);
      read(text);
      if (there) needs.onHeard();
    };
    try {
      await needs.connect(heard, stop.signal);
      return there ? 'closed' : 'silent';
    } catch (e) {
      if (isSessionError(e)) return 'session';
      if (there) return 'closed';
      // Only the clock ends it without the outside.
      if (stop.signal.aborted && !signal.aborted) return 'silent';
      return e instanceof ApiError ? e.status : 0;
    } finally {
      clearTimeout(clock);
      clearTimeout(quiet);
      signal.removeEventListener('abort', end);
      if (there) needs.onLost();
    }
  }

  private sleep(ms: number, signal: AbortSignal) {
    return new Promise<void>((go) => {
      const done = () => {
        clearTimeout(clock);
        signal.removeEventListener('abort', done);
        this.wakeUp = () => {};
        go();
      };
      const clock = setTimeout(done, ms);
      signal.addEventListener('abort', done);
      this.wakeUp = done;
    });
  }
}
