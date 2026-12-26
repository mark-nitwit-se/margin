import { canSkip } from './push.ts';

/**
 * When the next round of the sync starts, and what may put it off. `sync.svelte.ts` gives it the round and what it needs of the
 * browser. There is nothing of a browser or of Svelte here, so that `node --test` can run it.
 *
 * A round has a reason (a change of this client, the word of the server that something changed, a failure), or only the time has
 * come. Only the last kind may be left out, and only while nothing that the server told waits for an answer.
 */

/** The next round if nobody says that something changed. While the server tells of changes (`push.ts`), most of these do nothing. */
export const EVERY = 30_000;
/** After a change by this client. */
export const SOON = 1000;
/** After the server says that something changed: more can come at the same time, and the answer to a change of this client. */
export const SETTLES = 200;
/** The shortest time between two rounds because of the server, for example during an import. */
export const APART = 1000;
const LONGEST_APART = 10_000;
/** If the tab with the stream does not sync, another one does after this. */
export const INSTEAD = 2500;
/** Another tab syncs just now. It can have started before the last change here. */
export const BUSY = 3000;
/** After a new change that has to wait, although the last tries failed. */
const SOON_AGAIN = 3000;
const LONGEST_WAIT = 300_000;

/**
 * How a round ended. `busy`: another tab had the turn. `soon`: it has to start again. `over`: the user is gone, or will be. It
 * never throws.
 */
export type RoundEnd = 'done' | 'busy' | 'soon' | 'failed' | 'over';

export interface ScheduleNeeds {
  now(): number;
  round(): Promise<RoundEnd>;
  /** The copy is open and the server is there. */
  ready(): boolean;
  hidden(): boolean;
  /** Something of the user waits that can go to the server. */
  hasWork(): boolean;
  /** This client changed something since its last sync. */
  hasOwn(): boolean;
  /** Ends when no change of this client is on its way. */
  settled(): Promise<void>;
  /** The time for the next try of what waits, if there is any. */
  nextSend(): number | null;
  /** The time of the last sync that worked, in any tab. */
  synced(): number | null;
  /** What runs after a round, and after one that was left out. */
  after(): void;
}

export class Schedule {
  /** How many rounds failed in a row. */
  failures = 0;
  running = false;
  private needs: ScheduleNeeds;
  private on = false;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** When the next round starts. */
  private due = 0;
  /** Only the usual time has come. */
  private idle = false;
  private again = false;
  /** The time came while nobody saw the window. */
  private slept = false;
  /** A round waits for the changes of this client that are on their way. */
  private landing = false;
  /** When the last round started, and how long it took. */
  private last = { began: 0, took: 0 };
  /** When this browser last heard from the stream of changes, in this tab or another. 0: there is none. */
  private heardAt = 0;
  /** When the server last said that something changed. */
  private askedAt = 0;
  /** When the last pull that worked started, in any tab. The clock is the same for all tabs. */
  private pulledAt = 0;
  /** Increases when the loop stops, so that what still runs changes nothing here when it ends. */
  private turn = 0;

  constructor(needs: ScheduleNeeds) {
    this.needs = needs;
  }

  start() {
    this.on = true;
    this.plan(0);
  }

  stop() {
    clearTimeout(this.timer);
    this.turn++;
    this.on = this.running = this.idle = this.again = this.slept = this.landing = false;
    this.failures = this.due = this.heardAt = this.askedAt = this.pulledAt = 0;
    this.last = { began: 0, took: 0 };
  }

  /** No pull that worked started after the server spoke. */
  get asked(): boolean {
    return this.askedAt > this.pulledAt;
  }

  /** Something of the user is new, and goes out or comes back soon. A failure has its own time. */
  changed() {
    if (!this.failures) this.plan(SOON);
  }

  /** The same for what waits in the queue. */
  queued() {
    if (this.needs.hasWork() && !this.failures && !this.running) this.plan(SOON);
  }

  /** The user goes on, so the server can be fine again. */
  kept() {
    if (this.running) this.again = true;
    else if (this.failures && this.due > this.needs.now() + SOON_AGAIN) this.plan(SOON_AGAIN);
  }

  /** The window is seen, or the user comes back to it, which happens often. */
  look() {
    if (this.slept || (!this.failures && this.needs.now() - (this.needs.synced() ?? 0) > 5000)) this.plan(0);
  }

  /** The user or the connection wants one now, whatever failed. */
  now() {
    this.failures = 0;
    this.plan(0);
  }

  /** The same, but after the round that runs now. That one can be past what this is about. */
  next() {
    this.failures = 0;
    this.again = this.running;
    if (!this.running) this.plan(0);
  }

  /** The stream of changes gave a sign of life, or is gone. */
  heard(there: boolean) {
    this.heardAt = there ? this.needs.now() : 0;
  }

  /** The server said that something changed. `more`: another tab probably looks before this one has to. */
  told(more = 0) {
    if (!this.on) return;
    // Later than every pull that has started, also within the same millisecond.
    this.askedAt = Math.max(this.needs.now(), this.last.began, this.pulledAt) + 0.5;
    this.idle = false;
    // After a failure, the next try has its own time. One that comes soon anyway is good enough.
    if (this.running || this.landing || this.failures || (this.due > this.needs.now() && this.due <= this.needs.now() + SOON)) return;
    this.plan(this.apart + more, 'told');
  }

  /** The rows of a pull are in the copy. `began` is when it started: it says nothing about what the server told later. */
  pulled(began: number) {
    this.pulledAt = Math.max(this.pulledAt, began);
    // Somebody set the clock back. Without this, every pull would look too early.
    if (this.askedAt > this.needs.now() + 1) this.pulledAt = this.askedAt;
  }

  /** The same from another tab, so that one tab does the regular syncs for all. */
  pulledElsewhere(began: number) {
    this.pulled(began);
    // With a change of its own, or one that the other tab was too early for, this one still has something to fetch.
    if (!this.needs.hasOwn() && !this.running && !this.asked) this.plan(EVERY, 'idle');
  }

  /** The time until the next round because of the server. */
  private get apart(): number {
    const pause = Math.min(LONGEST_APART, Math.max(APART, this.last.took * 5));
    return Math.max(SETTLES, this.last.began + pause - this.needs.now());
  }

  private plan(wait: number, why?: 'idle' | 'told') {
    clearTimeout(this.timer);
    this.due = this.needs.now() + wait;
    this.idle = why === 'idle';
    if (!this.on) return;
    const { turn } = this;
    const timer = setTimeout(async () => {
      // A change of this client must be known as its own before it comes back with the sync.
      if (why === 'told') {
        this.landing = true;
        await this.needs.settled();
        if (turn !== this.turn) return;
        this.landing = false;
      }
      if (timer === this.timer) this.go();
    }, wait);
    this.timer = timer;
  }

  private async go() {
    const { needs, turn } = this;
    // `online`, the focus and the end of the connection problem start it again.
    this.slept = needs.hidden() && !needs.hasWork();
    if (!needs.ready() || this.slept) return;
    if (this.running) {
      this.again = true;
      return;
    }
    if (this.idle && !this.asked && !needs.hasWork() && canSkip(needs.now(), needs.synced(), this.heardAt)) {
      this.plan(EVERY, 'idle');
      return needs.after();
    }
    this.running = true;
    const began = (this.last.began = needs.now());
    const end = await needs.round();
    if (turn !== this.turn) return;
    this.running = false;
    this.last.took = needs.now() - began;
    if (end === 'done' || end === 'busy') this.failures = 0;
    let wait = end === 'busy' ? BUSY : end === 'soon' ? SOON : end === 'failed' ? Math.min(LONGEST_WAIT, 5000 * 2 ** this.failures++) : EVERY;
    // The user can have changed something after the last look at the queue. What failed on its own waits for its time.
    if (wait === EVERY) wait = Math.min(EVERY, needs.nextSend() ?? EVERY);
    if (this.again) this.plan(this.failures ? Math.min(wait, SOON_AGAIN) : 0);
    else if (this.asked && !this.failures && this.apart < wait) this.plan(this.apart, 'told');
    else this.plan(wait, wait === EVERY ? 'idle' : undefined);
    this.again = false;
    if (end !== 'over') needs.after();
  }
}
