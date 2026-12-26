import { inScope, nextTime, sameDocument, type Change, type Queued, type Scope } from './queue.ts';
import type { Reach } from './reach.ts';
import { ApiError, OfflineError, otherSession } from './requests.ts';

/**
 * The order of the changes of the user, between those that go to the server at once and those that wait in the queue
 * (`queue.ts`). There is nothing of a browser or of Svelte here, so that `node --test` can run it. The rules:
 *
 * - A change has its place when the user makes it, not when its request ends. A later change of the same document is sent only
 *   after the one before has its answer or is in the queue.
 * - A request that hangs when the connection goes away becomes an entry of the queue at that moment, so what comes next is
 *   newer than it. How the request ends after that changes nothing.
 * - A new highlight goes there already after a second. It is on the screen, so the user can close the window.
 * - While something waits, every change of these kinds waits behind it.
 * - What cannot wait, and depends on documents that the server chooses, first lets those changes go out that matter for it
 *   (`after`).
 */

/** What this needs of the copy (`copy.ts`). */
export interface Keeper {
  /** Changes can wait here. */
  readonly able: boolean;
  /** Something waits. */
  readonly holds: boolean;
  readonly queue: Queued[];
  /** Puts a change in the queue. Gives false if its document is not in the copy, and throws if the device cannot store it. */
  keep(change: Change, when: { at: string; tried?: boolean }): Promise<boolean>;
  /** The server has this one, which went past the queue. It matters only if the queue still has something. */
  record(change: Change, at: string): Promise<void>;
  /** A change of the same document waits. */
  waitsFor(change: Change): boolean;
}

/** Said when a change needs those that wait to go first, and they are not sent yet. */
export const NOT_YET = 'Some changes are not sent yet. Try again in a moment.';

/** The change that has to go first does not get through. The user can look at it, and discard it. */
export class StuckError extends Error {
  constructor() {
    super('A change that does not get through has to go first. Press Show to try it again or to discard it.');
  }
}

/** How the queue is sent when something has to go after it. */
export interface Flush {
  /** Milliseconds. */
  patience: number;
  /** Also tries again what failed a moment ago. Not for something that the app asks by itself: each try counts. */
  retry: boolean;
}

/** So long a new highlight waits for its answer before the device keeps it. */
const SAFE_AFTER = 1000;

/** A request that is on its way. `change` is null if this device cannot say what it is about. */
interface Flight {
  change: Change | null;
  end: Promise<void>;
  stop: AbortController;
}

/** A change, or how to find out what it is. That is asked only when it has to wait. Null if this device cannot say it. */
export type Asked = Change | (() => Promise<Change | null>);

export class Order {
  /**
   * Sends what waits in this scope. Gives `sent` if nothing of it waits any more, `stuck` if one of these does not get through,
   * and else `waits`.
   */
  flush: (scope: Scope, how: Flush) => Promise<'sent' | 'stuck' | 'waits'> = async () => 'sent';
  private flights = new Set<Flight>();
  private reach: Pick<Reach, 'away' | 'offline' | 'mayChange' | 'whenLost'>;
  private copy: Keeper;
  /** The time of the last change. */
  private last = 0;
  /** Increases with each `reset`. */
  private epoch = 0;
  /** Another value for each session. */
  private session: () => string;

  constructor(reach: Pick<Reach, 'away' | 'offline' | 'mayChange' | 'whenLost'>, copy: Keeper, session: () => string) {
    this.session = session;
    this.reach = reach;
    this.copy = copy;
  }

  /** The session ended. Its requests end too, and nobody waits for them. */
  reset() {
    this.epoch++;
    const old = [...this.flights];
    this.flights.clear();
    for (const f of old) f.stop.abort();
  }

  /** The time of a change that the user makes now. */
  time(): string {
    this.last = nextTime(Date.now(), this.last, this.copy.queue);
    return new Date(this.last).toISOString();
  }

  /** Throws when the user is another one by the end of something. */
  private guard() {
    const { epoch } = this;
    const session = this.session();
    return <V>(value: V): V => {
      if (epoch !== this.epoch || session !== this.session()) throw otherSession();
      return value;
    };
  }

  /** Ends when the requests in this scope have ended or are in the queue. */
  async settled(scope: Scope = {}) {
    await Promise.all([...this.flights].filter((f) => !f.change || inScope(f.change, scope)).map((f) => f.end));
  }

  /** The same for the changes of one highlight. */
  async settledFor(highlight: string) {
    await Promise.all([...this.flights].filter((f) => !f.change || f.change.target === highlight).map((f) => f.end));
  }

  /**
   * A change of a kind that can wait. The server gets it at once if it is there and nothing waits. `answer` is what the server
   * would say. `send` takes a signal that ends the request, for when the queue has the change.
   */
  async run<T>(asked: Asked, send: (signal: AbortSignal) => Promise<T>, answer: () => T | Promise<T>): Promise<T> {
    const at = this.time();
    const { copy, reach } = this;
    const same = this.guard();
    const known = typeof asked === 'function' ? null : asked;
    const find = async () => same(typeof asked === 'function' ? await asked().catch(() => null) : asked);
    // One that nobody knows more about can be about the same document.
    const earlier = copy.able ? [...this.flights].filter((f) => !f.change || !known || sameDocument(f.change, known)).map((f) => f.end) : [];
    let landed = () => {};
    const flight: Flight = { change: known, end: new Promise((go) => (landed = go)), stop: new AbortController() };
    this.flights.add(flight);
    try {
      if (earlier.length) same(await Promise.all(earlier));
      if (copy.able && (reach.away || copy.holds)) {
        const change = await find();
        try {
          if (change && same(await copy.keep(change, { at }))) return await answer();
        } catch (e) {
          same(null);
          // The device is full. The server can take the change, unless an older one of the same document waits.
          if (reach.offline || !change || copy.waitsFor(change)) throw e;
        }
      }
      return await this.direct(find, at, same, flight.stop, send, answer, known?.kind === 'highlight');
    } finally {
      this.flights.delete(flight);
      landed();
    }
  }

  private async direct<T>(find: () => Promise<Change | null>, at: string, same: <V>(value: V) => V, stop: AbortController, send: (signal: AbortSignal) => Promise<T>, answer: () => T | Promise<T>, soon: boolean): Promise<T> {
    const { copy, reach } = this;
    const keep = async () => {
      if (!copy.able) return false;
      const change = await find();
      return !!change && same(await copy.keep(change, { at, tried: true }));
    };
    let done = () => {};
    let clock: ReturnType<typeof setTimeout> | undefined;
    const lost = new Promise<'lost'>((go) => (done = reach.whenLost(() => go('lost'))));
    const slow = new Promise<'slow'>((go) => soon && (clock = setTimeout(() => go('slow'), SAFE_AFTER)));
    const sent = send(stop.signal).then((value) => ({ value }));
    // After `lost`, nobody may be there to hear of its end.
    sent.catch(() => {});
    try {
      let first = await Promise.race([sent, lost, slow]);
      if (first === 'slow') {
        // The queue sends it again. The server makes only one of the two.
        if (await keep().catch(() => false)) {
          stop.abort();
          return await answer();
        }
        first = await Promise.race([sent, lost]);
      }
      if (first !== 'lost') {
        const change = same(copy.queue.length ? await find() : null);
        if (change) await copy.record(change, at).catch(() => {});
        return first.value;
      }
      const kept = await keep().catch(() => false);
      // It is safe now, or it failed. A request that hangs could still arrive much later, after newer changes.
      stop.abort();
      if (!kept) throw same(new ApiError(0, 'The server did not answer. The change may have arrived.'));
      return await answer();
    } catch (e) {
      same(null);
      if (isFinal(e) || stop.signal.aborted || !(await keep())) throw e;
      return await answer();
    } finally {
      clearTimeout(clock);
      done();
    }
  }

  /**
   * For a change that cannot wait. What waits in this scope goes first, because the server chooses the documents by what it
   * knows, and some of this is for good. `must`: without that it does not run. Otherwise it only waits a moment for the others.
   */
  async after<T>(scope: Scope, run: () => Promise<T>, must = true): Promise<T> {
    if (!this.reach.mayChange()) throw new OfflineError();
    const same = this.guard();
    const patience = must ? 20_000 : 4000;
    let clock: ReturnType<typeof setTimeout> | undefined;
    const late = new Promise<'waits'>((go) => (clock = setTimeout(() => go('waits'), patience)));
    const ready = await Promise.race([this.settled(scope).then(() => this.flush(scope, { patience, retry: must })), late]);
    clearTimeout(clock);
    same(null);
    if (ready !== 'sent' && must) throw ready === 'stuck' ? new StuckError() : new Error(NOT_YET);
    return run();
  }
}

/** True for an error that is an answer, or that says that nothing was sent. */
const isFinal = (e: unknown) => !(e instanceof ApiError) || e.status !== 0 || e instanceof OfflineError;
