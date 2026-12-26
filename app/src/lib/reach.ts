/**
 * Knows if the server can be reached, and is the one place that refuses changes while it cannot. `requests.ts` reports to it
 * what it hears of the server. `navigator.onLine` alone does not say enough: the server can be off, or a hotel network can
 * answer in its place. There is nothing of a browser or of Svelte here, so that `node --test` can run it.
 *
 * There are three states:
 * - The server answers.
 * - Away: a start got no answer yet, and the copy on this device shows the library in the meantime. Changes of a kind that can
 *   wait go in the queue (`order.ts`), and the others go out.
 * - Offline (and away): a request failed and the check after it too, or a check heard nothing for a long time. Changes wait on
 *   this device, or are refused if they are of a kind that cannot wait.
 *
 * A slow server is not one that is gone. So a check that is only late says nothing while bytes of an answer come in or an
 * upload runs, and it waits long. As soon as anything of the server answers, the app is online again (`worked`). An error that
 * Margin itself gives is an answer. That of a proxy in front of it is none (`answers.ts`). Without a usable copy there is
 * nothing to go to, so the app never goes away then: requests take as long as they take, and fail by themselves.
 */

/** What a change says without a connection. */
export const NEEDS_CONNECTION = 'You are offline. This needs a connection.';

/** How long a check waits for its answer. */
export const PATIENCE = 15_000;
/** The waits between two checks while away, in milliseconds. */
const FIRST_WAIT = 2000;
const LAST_WAIT = 30_000;

/** Who answered a check: Margin, something else such as the login page of a proxy, or nobody. */
export type Answerer = 'margin' | 'stranger' | 'nobody';

export interface ReachState {
  /** The copy answers in place of the server. */
  away: boolean;
  offline: boolean;
  /** Something that is not Margin answers. */
  stranger: boolean;
}

export class Reach {
  /** Asks the server if it is there. */
  probe: (signal: AbortSignal) => Promise<Answerer> = async () => 'margin';
  /** The copy on this device can answer. */
  hasCopy = () => false;
  /** Changes can wait on this device. */
  canKeep = () => false;
  /** An upload runs. It takes the whole connection, and nothing says how far it is. */
  busy = () => false;
  /** Tells the user why nothing happened. The app sets it. */
  onRefused = () => {};
  /** The server answers again, after a time away. */
  onBack = () => {};
  private state: ReachState;
  /** Only while a user is signed in. The screens before that show the errors of their requests. */
  private watching = false;
  private answered = false;
  private checking: Promise<boolean> | null = null;
  private lastCheck = 0;
  private lastHeard = 0;
  private wait = FIRST_WAIT;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private waiting = new Set<() => void>();
  private streams = new Set<() => void>();
  private epoch = 0;

  /** `state` is where the three values live. In the app it is a state of Svelte. */
  constructor(state: ReachState) {
    this.state = state;
  }

  get away(): boolean {
    return this.state.away;
  }
  get offline(): boolean {
    return this.state.offline;
  }
  get stranger(): boolean {
    return this.state.stranger;
  }

  start() {
    if (this.watching) return;
    this.watching = true;
    this.answered = false;
  }

  stop() {
    this.watching = false;
    this.epoch++;
    this.checking = null;
    this.waiting.clear();
    this.streams.clear();
    this.stay();
  }

  /** Not away any more, without a word to the app. */
  private stay() {
    clearTimeout(this.timer);
    if (this.away) this.state.away = this.state.offline = this.state.stranger = false;
  }

  /** Asks the server if it is there. Gives true if the copy has to answer. Checks at the same time are one. */
  check(): Promise<boolean> {
    if (!this.watching) return Promise.resolve(false);
    if (this.checking) return this.checking;
    clearTimeout(this.timer);
    const asked = (this.lastCheck = Date.now());
    const { epoch } = this;
    const stop = new AbortController();
    let clock: ReturnType<typeof setTimeout>;
    const late = new Promise<'late'>((done) => (clock = setTimeout(() => (done('late'), stop.abort()), PATIENCE)));
    const check = Promise.race([this.probe(stop.signal).catch(() => 'nobody' as const), late]).then((who) => {
      clearTimeout(clock);
      if (epoch !== this.epoch) return false;
      this.checking = null;
      if (who === 'margin') this.worked();
      else if (who === 'late' && !this.offline && (this.busy() || this.lastHeard > asked)) {
        // Nobody knows. Whoever still waits needs an end some time.
        if (this.away || this.waiting.size) this.timer = setTimeout(() => this.check(), FIRST_WAIT);
      } else this.giveUp(who === 'stranger');
      return this.away;
    });
    this.checking = check;
    return check;
  }

  /** Something needs the connection just now, so do not wait for the next check. */
  nudge() {
    if (!this.away || this.checking || Date.now() - this.lastCheck < 1000) return;
    this.wait = FIRST_WAIT;
    this.check();
  }

  /** A start has waited long enough: the copy shows the library while the app goes on asking. Not if the server has answered by now. */
  showCopy() {
    if (!this.watching || this.answered || this.away || !this.hasCopy()) return;
    this.leave();
    this.check();
  }

  /** The server is not there. */
  private giveUp(stranger: boolean) {
    if (!this.hasCopy()) return this.stay();
    this.state.stranger = stranger;
    this.state.offline = true;
    this.leave();
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.check(), this.wait);
    this.wait = Math.min(LAST_WAIT, this.wait * 2);
  }

  /** Requests that still wait take their answer from the copy. */
  private leave() {
    if (this.away) return;
    this.state.away = true;
    this.wait = FIRST_WAIT;
    for (const tell of [...this.waiting, ...this.streams]) tell();
  }

  /** A part of an answer came, of whatever. */
  heard() {
    this.lastHeard = Date.now();
  }

  /** The server answered. */
  worked() {
    this.answered = true;
    if (!this.away) return;
    this.stay();
    this.onBack();
  }

  /** Runs `tell` if the app goes away before the returned function is called. */
  whenLost(tell: () => void): () => void {
    this.waiting.add(tell);
    return () => this.waiting.delete(tell);
  }

  /** The same for a stream that is open for long. Nobody waits for it, so it is no reason to ask the server if it is there. */
  whenStreamLost(tell: () => void): () => void {
    this.streams.add(tell);
    return () => this.streams.delete(tell);
  }

  /**
   * Every change of the library, the settings or the account asks here first, in `change` of `requests.ts`. What shows a change
   * on the screen before it is sent asks here too. Offline, this tells the user and gives false. `canWait`: the change is of a
   * kind that waits in the copy until the server is there again (`queue.ts`), so it is fine if there is a copy.
   */
  mayChange(canWait = false): boolean {
    if (!this.offline || (canWait && this.canKeep())) return true;
    this.nudge();
    this.onRefused();
    return false;
  }
}
