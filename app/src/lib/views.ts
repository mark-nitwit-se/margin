import { ApiError, isSessionError, withTimeout } from './requests.ts';
import type { SavedView } from './types';

/**
 * The saved views on this device: what the server gave, with what the user did since then on top. An order and a place on Home show at
 * once, and go back if the server refuses them. No browser code, so `node --test` runs it.
 */

/** How long a change waits for its answer. The next one starts after it. */
const TIMEOUT = 30_000;

export interface ViewsShown {
  /** All views of the user, in their order. */
  views: SavedView[];
  /** False until the views have arrived. */
  loaded: boolean;
  /** They come from the copy on this device, which can be without a new one. */
  local: boolean;
  /** Why the last load failed. */
  error: string;
}

export const NO_VIEWS: ViewsShown = { views: [], loaded: false, local: false, error: '' };

/** The requests of `api.ts`. Each change answers with all views. */
export interface ViewsHost {
  get(): Promise<{ rows: SavedView[]; local: boolean }>;
  order(ids: string[]): Promise<SavedView[]>;
  update(id: string, patch: Partial<SavedView>): Promise<SavedView[]>;
  /** The view on the screen. */
  openId(): string | null;
  show(shown: ViewsShown): void;
  /** The views came from a load, so the open one can have another query. */
  arrived(): void;
  error(e: unknown): void;
}

/** The views with those in `ids` first, in that order. The server puts views in order in the same way. */
export function inOrder(views: SavedView[], ids: string[]): SavedView[] {
  const place = (v: SavedView) => (ids.includes(v.id) ? ids.indexOf(v.id) : ids.length);
  return [...views].sort((a, b) => place(a) - place(b));
}

export class Views {
  private readonly host: ViewsHost;
  /** As the server gave them last. Null until the first answer. */
  private saved: SavedView[] | null = null;
  private local = false;
  private failed = '';
  private shown = NO_VIEWS;
  /** An order that the user made and the server has not confirmed yet. */
  private newOrder: string[] | null = null;
  /** By the id of a view: that it comes to Home or leaves it, when the server has not confirmed it yet. */
  private newOnHome = new Map<string, { on: boolean }>();
  /** Ends when the last change has its answer. */
  private changes: Promise<unknown> = Promise.resolve();
  /** Counts the changes with an answer. A list that was asked for before one is older. */
  private seq = 0;
  /** Another number for each user, so that a change that still waits is not sent for the next one. */
  private epoch = 0;

  constructor(host: ViewsHost) {
    this.host = host;
  }

  reset() {
    this.epoch++;
    this.seq++;
    this.newOrder = null;
    this.newOnHome.clear();
    this.changes = Promise.resolve();
    this.take(null, false);
  }

  /** Ends when no change runs any more. */
  settled(): Promise<unknown> {
    return this.changes;
  }

  private take(saved: SavedView[] | null, local: boolean) {
    [this.saved, this.local, this.failed] = [saved, local, ''];
    this.show();
  }

  private show() {
    const views = (this.saved ?? []).map((v) => {
      const change = this.newOnHome.get(v.id);
      return change ? { ...v, on_home: change.on } : v;
    });
    this.shown = { views: this.newOrder ? inOrder(views, this.newOrder) : views, loaded: this.saved !== null, local: this.local, error: this.failed };
    this.host.show(this.shown);
  }

  /** True if the copy on this device answered. */
  async load(): Promise<boolean> {
    const { seq } = this;
    const { rows, local } = await this.host.get().catch((e) => {
      if (seq === this.seq && !isSessionError(e)) {
        this.failed = (e as Error).message;
        this.show();
      }
      throw e;
    });
    // The answer to a change that ended in the meantime is newer, and from the server.
    if (seq !== this.seq) return false;
    // The view on the screen can be so new that the copy does not have it. It stays until the server says something else.
    const id = this.host.openId();
    const open = local && !rows.some((v) => v.id === id) && this.saved?.find((v) => v.id === id);
    this.take(open ? [...rows, open] : rows, local);
    this.host.arrived();
    return local;
  }

  /** Sends one change at a time, so that the last one wins on the server and here. Null means that there is nothing to send. */
  change(send: () => Promise<SavedView[]> | null): Promise<void> {
    const { epoch } = this;
    // The callers stop at this error, and nobody sees it.
    const checkUser = () => {
      if (epoch !== this.epoch) throw new ApiError(401, 'You signed out.');
    };
    const change = this.changes.then(async () => {
      checkUser();
      const request = send();
      if (!request) return;
      const views = await withTimeout(request, TIMEOUT).catch((e) => {
        checkUser();
        throw e;
      });
      checkUser();
      this.seq++;
      this.take(views, false);
    });
    this.changes = change.catch(() => {});
    return change;
  }

  /** What the user sees goes back to what the server has. */
  private refused(e: unknown) {
    this.host.error(e);
    this.load().catch(() => {});
  }

  /** Moves a view to the place before or after another one. */
  async move(id: string, other: string, after: boolean) {
    const old = this.shown.views.map((v) => v.id);
    const ids = old.filter((x) => x !== id);
    const at = ids.indexOf(other);
    // One of the two can be gone, for example deleted on another device.
    if (at < 0 || ids.length === old.length) return;
    ids.splice(after ? at + 1 : at, 0, id);
    if (ids.every((x, i) => x === old[i])) return;
    const turnTo = (order: string[] | null) => {
      this.newOrder = order;
      this.show();
    };
    turnTo(ids);
    try {
      // A newer order has all of this one in it.
      await this.change(() => (this.newOrder === ids ? this.host.order(ids) : null));
      if (this.newOrder === ids) turnTo(null);
    } catch (e) {
      if (this.newOrder !== ids) return;
      turnTo(null);
      this.refused(e);
    }
  }

  /** Puts a view on Home, or takes it away. */
  async putOnHome(id: string, on: boolean) {
    const change = { on };
    this.newOnHome.set(id, change);
    this.show();
    // False after a newer change of the same view, and after the user signed out.
    const isLast = () => this.newOnHome.get(id) === change;
    try {
      await this.change(() => (isLast() ? this.host.update(id, { on_home: on }) : null));
    } catch (e) {
      if (isLast()) this.refused(e);
    } finally {
      if (isLast()) {
        this.newOnHome.delete(id);
        this.show();
      }
    }
  }
}
