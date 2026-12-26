import { frequencyOf, storedReview } from './queue.ts';
import type { Frequency, Highlight, Review, ReviewItem } from './types';

/**
 * The daily review on this device: what the server chose, with what the user did since then on top. A change shows at once, and goes
 * back if the server refuses it. No browser code, so `node --test` runs it.
 */

/** What shows: the review of a day, or why there is none. */
export type ReviewShown = Review | { error: string; offline: boolean };

export interface ReviewHost {
  get(day: string): Promise<Review>;
  done(day: string, id: string): Promise<unknown>;
  /** `h` has the frequency from before the change. */
  setReview(h: Highlight, to: Frequency): Promise<Pick<Highlight, 'updated_at'>>;
  today(): string;
  isOffline(e: unknown): boolean;
  /** The highlight is not in the review of this day any more, so the server knows better what there is. */
  isGone(e: unknown): boolean;
  show(review: ReviewShown | null): void;
  /** A highlight has another frequency now, for the other places that show it. */
  changed(id: string, values: Partial<Highlight>): void;
}

/** The changes of the frequency of one highlight whose requests run. */
interface Changing {
  saved: Frequency;
  wanted: Frequency;
  turn: number;
  running: number;
}

export class DailyReview {
  private readonly host: ReviewHost;
  private review: ReviewShown | null = null;
  /** The day that was asked for last. */
  private day: string | null = null;
  private seq = 0;
  /** Another number for each user, so that the end of an old request touches nothing. */
  private epoch = 0;
  /** Counts what changed here. An answer to an older request can be from before it. */
  private changes = 0;
  /** What the user has seen, by day and id. */
  private readonly seen = new Set<string>();
  private readonly changing = new Map<string, Changing>();

  constructor(host: ReviewHost) {
    this.host = host;
  }

  reset() {
    this.epoch++;
    this.seq++;
    this.day = null;
    this.seen.clear();
    this.changing.clear();
    this.show(null);
  }

  private show(review: ReviewShown | null) {
    this.review = review;
    this.host.show(review);
  }

  async load(): Promise<void> {
    const seq = ++this.seq;
    const day = (this.day = this.host.today());
    for (;;) {
      const { changes } = this;
      try {
        const { items } = await this.host.get(day);
        if (seq !== this.seq) return;
        if (changes !== this.changes) continue;
        for (const h of items) if (h.done && frequencyOf(h) !== 'never') this.seen.add(`${day} ${h.id}`);
        return this.show({ day, items: items.map((h) => this.withChanges(day, h)) });
      } catch (e) {
        if (seq !== this.seq) return;
        const offline = this.host.isOffline(e);
        // Without a connection the one of today stays, as the digest does.
        if (offline && this.review && 'day' in this.review && this.review.day === day) return;
        return this.show({ error: (e as Error).message, offline });
      }
    }
  }

  /** The app was away, and it can be another day by now. */
  async lookAtDay() {
    if (this.day && this.day !== this.host.today()) await this.load();
  }

  private withChanges(day: string, h: ReviewItem): ReviewItem {
    const changing = this.changing.get(h.id);
    const review = changing ? storedReview(changing.wanted) : (h.review ?? null);
    // One that never comes back is done for today.
    return { ...h, review, done: review === 'never' || this.seen.has(`${day} ${h.id}`) };
  }

  /** Shows new values of a highlight. */
  patch(id: string, values: Partial<ReviewItem>) {
    this.changes++;
    const { review } = this;
    if (review && 'items' in review) this.show({ ...review, items: review.items.map((h) => (h.id === id ? this.withChanges(review.day, { ...h, ...values }) : h)) });
  }

  /** The user has seen a highlight. The next one shows at once, and this one comes back if the server does not hear of it. */
  async done(h: ReviewItem) {
    const { review, epoch } = this;
    if (!review || !('day' in review) || h.done) return;
    const { day } = review;
    const key = `${day} ${h.id}`;
    if (this.seen.has(key)) return;
    this.seen.add(key);
    this.patch(h.id, {});
    try {
      await this.host.done(day, h.id);
    } catch (e) {
      if (epoch !== this.epoch) return;
      this.seen.delete(key);
      if (this.host.isGone(e)) return this.load();
      this.patch(h.id, {});
      throw e;
    }
  }

  /** The frequency with the changes that are on their way. */
  frequency(h: Highlight): Frequency {
    return this.changing.get(h.id)?.wanted ?? frequencyOf(h);
  }

  /** False if there was nothing to change. The highlight does not have to be in the review of today. */
  async setFrequency(h: Highlight, to: Frequency): Promise<boolean> {
    const { epoch } = this;
    const from = this.frequency(h);
    if (from === to) return false;
    const c = this.changing.get(h.id) ?? { saved: from, wanted: from, turn: 0, running: 0 };
    this.changing.set(h.id, c);
    const turn = ++c.turn;
    c.running++;
    this.turnTo(h.id, c, to);
    try {
      const { updated_at } = await this.host.setReview({ ...h, review: storedReview(from) }, to);
      if (epoch !== this.epoch) return true;
      c.saved = to;
      // This counts as a change too: an answer that is on its way can be from before it.
      this.patch(h.id, { updated_at });
      return true;
    } catch (e) {
      // A newer change decides what shows.
      if (epoch === this.epoch && turn === c.turn) this.turnTo(h.id, c, c.saved);
      throw e;
    } finally {
      if (!--c.running && this.changing.get(h.id) === c) this.changing.delete(h.id);
    }
  }

  private turnTo(id: string, c: Changing, to: Frequency) {
    c.wanted = to;
    this.patch(id, { review: storedReview(to) });
    this.host.changed(id, { review: storedReview(to) });
  }
}
