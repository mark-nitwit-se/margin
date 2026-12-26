import { api, ApiError, isSessionError, whenChanged } from './api';
import { connection } from './connection.svelte';
import { copy } from './copy';
import { isFull, type LocalContent, type LocalStore } from './local';
import { isNews, planContent, pull, sendProgress, Superseded, type Changed, type Keep } from './syncrules';
import type { User } from './types';

/**
 * Keeps the local copy current: the rows with `GET /api/sync`, and then the texts that this device keeps for reading
 * offline. The rules are in `syncrules.ts`. Only one tab does this at a time, and tells the others.
 */

/** The choice of this device, beside its theme. */
const KEY = 'margin.offline';

export const KEEP: Record<Keep, string> = { lists: 'Inbox, Later and Shortlist', library: 'The whole library', nothing: 'Nothing' };

const EVERY = 30_000;
/** After a change by this client. */
const SOON = 1000;
const LONGEST_WAIT = 300_000;
/** How many texts come in one answer. */
const BATCH = 20;

/** Lets the browser do its own work first. Not every browser can say when it has nothing to do. */
const pause = () => new Promise<void>((go) => ('requestIdleCallback' in window ? requestIdleCallback(() => go(), { timeout: 1000 }) : setTimeout(go, 50)));

interface Choice {
  keep: Keep;
  /** The user removed the copy, so this device does not make one. */
  off: boolean;
}

function readChoice(): Choice {
  try {
    const { keep, off } = JSON.parse(localStorage.getItem(KEY) ?? '{}');
    return { keep: Object.hasOwn(KEEP, keep) ? keep : 'lists', off: off === true };
  } catch {
    return { keep: 'lists', off: false };
  }
}

class Sync {
  /** The time of the last sync that worked. */
  at = $state<number | null>(null);
  running = $state(false);
  filling = $state(false);
  /** There is a copy that can answer. */
  ready = $state(false);
  /** Why there is none. */
  problem = $state('');
  /** The browser has no more space. */
  full = $state(false);
  /** Why the last sync did not work. */
  failed = $state('');
  private choice = $state.raw(readChoice());
  /** Tells the app what other clients changed. `lists` is false if the app has it already. */
  onChanged: (changed: Changed, lists: boolean) => void = () => {};

  private user: User | null = null;
  private server = '';
  private channel: BroadcastChannel | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  private again = false;
  private failures = 0;
  /** The time for a sync came while nobody saw the window. */
  private slept = false;
  /** Increases when the loop stops, so that a request that still hangs changes nothing here when it ends. */
  private turn = 0;
  /** The documents whose texts the next plan looks at, or all. */
  private toPlan: Set<string> | 'all' = new Set();
  /** The app loads its lists just now, so the next sync has nothing new for them. */
  private listsAreNew = false;
  /** The documents and highlights that this client changed since the last sync, or `true` if it changed more than these. */
  private own = new Set<string | true>();

  constructor() {
    whenChanged((path) => {
      const one = /^\/api\/(?:documents\/(?!bulk|upload)([^/?]+)(?:\/highlights)?|highlights\/([^/?]+))$/.exec(path);
      this.own.add(one ? (one[1] ?? one[2]) : true);
      if (!this.failures) this.schedule(SOON);
    });
    const look = () => {
      if (!this.user || document.hidden) return;
      if (connection.away) connection.nudge();
      // The window gets the focus often, so not each time.
      else if (this.slept || (!this.failures && Date.now() - (this.at ?? 0) > 5000)) this.schedule(0);
    };
    window.addEventListener('focus', look);
    document.addEventListener('visibilitychange', look);
    copy.onProblem = () => this.show();
    copy.onLost = () => {
      this.show();
      // After a sign-out in another tab, the answer to this shows the sign-in screen here too.
      if (this.user && !connection.offline) api.me().catch(() => {});
    };
  }

  get keep(): Keep {
    return this.choice.keep;
  }

  get off(): boolean {
    return this.choice.off;
  }

  private choose(choice: Choice) {
    this.choice = choice;
    try {
      localStorage.setItem(KEY, JSON.stringify(choice));
    } catch {
      // Then it counts until the next start.
    }
  }

  setKeep(keep: Keep) {
    this.choose({ ...this.choice, keep });
    this.full = false;
    this.toPlan = 'all';
    this.fill();
  }

  /** Opens the copy of the user who was here last, while the app asks the server. Gives true if it can answer. Can take for ever. */
  async prepare(server: string, user: string): Promise<boolean> {
    if (!this.off) await copy.open(server, user);
    this.show();
    return copy.ready;
  }

  /** Starts the loop for the user who is signed in. */
  async start(server: string, user: User) {
    this.user = user;
    this.server = server;
    this.listsAreNew = true;
    this.toPlan = 'all';
    if (this.off) return this.show();
    const { turn } = this;
    await copy.open(server, user.id);
    const store = copy.store;
    if (turn !== this.turn) return;
    this.show();
    if (!store) return;
    // The start and `back` can both come here.
    this.channel?.close();
    this.channel = typeof BroadcastChannel === 'undefined' ? null : new BroadcastChannel(store.name);
    if (this.channel) this.channel.onmessage = (e) => this.heard(e.data);
    try {
      const at = await store.get('syncedAt');
      if (turn !== this.turn) return;
      this.at = at;
      if (!connection.away) await store.set('user', $state.snapshot(user));
    } catch {
      // The sync says what is wrong.
    }
    this.schedule(0);
  }

  /** Stops the loop. The copy itself is deleted by `copy.forget`. */
  stop() {
    clearTimeout(this.timer);
    this.turn++;
    this.running = this.filling = this.slept = false;
    this.toPlan = new Set();
    this.user = null;
    this.channel?.close();
    this.channel = null;
    this.at = null;
    this.ready = this.full = this.again = false;
    this.problem = this.failed = '';
    this.failures = 0;
    this.own.clear();
  }

  private show() {
    this.ready = copy.ready;
    this.problem = this.off ? 'You removed the copy from this device.' : copy.problem;
  }

  /** Deletes the copy, and makes no new one until the user wants it. */
  async remove() {
    this.choose({ ...this.choice, off: true });
    const { user, server } = this;
    const drafts = [...copy.drafts];
    this.stop();
    const gone = copy.forget();
    // The user is still here.
    for (const [key, draft] of drafts) copy.setDraft(key, draft);
    await gone;
    [this.user, this.server] = [user, server];
    this.show();
  }

  async turnOn() {
    this.choose({ ...this.choice, off: false });
    if (this.user) await this.start(this.server, this.user);
  }

  /** The connection is there again. */
  back() {
    this.failures = 0;
    this.listsAreNew = true;
    this.schedule(0);
  }

  /** The user asks for a sync. */
  now() {
    this.failures = 0;
    this.full = false;
    this.toPlan = 'all';
    this.schedule(0);
  }

  private schedule(wait: number) {
    clearTimeout(this.timer);
    if (this.user) this.timer = setTimeout(() => this.round(), wait);
  }

  private async round() {
    const [store, user] = [copy.store, this.user];
    // `online`, the focus and the end of the connection problem start it again.
    this.slept = document.hidden;
    if (!store || !user || connection.away || this.slept) return;
    if (this.running) {
      this.again = true;
      return;
    }
    this.running = true;
    const { turn } = this;
    let wait = EVERY;
    try {
      // Another tab that does it just now can have started before the last change here.
      if (!(await store.exclusive('sync', () => this.sync(store)))) wait = 3000;
      if (turn !== this.turn) return;
      this.failures = 0;
      this.failed = '';
    } catch (e) {
      if (turn !== this.turn || isSessionError(e)) return;
      if (e instanceof Superseded) wait = SOON;
      else {
        if (isFull(e)) this.full = true;
        wait = Math.min(LONGEST_WAIT, 5000 * 2 ** this.failures++);
        this.failed = isFull(e) ? 'There is no space left on this device.' : (e as Error).message;
      }
    } finally {
      if (turn === this.turn) {
        this.running = false;
        this.schedule(this.again && !this.failures ? 0 : wait);
        this.again = false;
      }
    }
    this.fill();
  }

  private async sync(store: LocalStore) {
    const own = this.own;
    this.own = new Set();
    const { turn } = this;
    // Without its last highlight, a document has another count, and the server names only the document.
    for (const id of await store.documentsOf([...own].filter((id) => id !== true))) own.add(id);
    const listsAreNew = this.listsAreNew;
    const wasReady = copy.ready;
    let changed: Changed;
    try {
      changed = await pull(store, api.sync, () => {
        // A part of the library must not look like all of it.
        this.emptied();
        this.channel?.postMessage({ emptied: true });
      });
    } catch (e) {
      for (const id of own) this.own.add(id);
      // A part of the pages can be in.
      copy.changed();
      throw e;
    }
    if (turn !== this.turn) return;
    this.listsAreNew = false;
    const at = Date.now();
    await store.set('syncedAt', at);
    if (turn !== this.turn) return;
    this.at = at;
    copy.ready = this.ready = true;
    const { deleted } = changed;
    if (changed.everything || changed.other || changed.documents.length + changed.highlights.length + deleted.documents.length + deleted.highlights.length) {
      copy.synced(changed);
      if (changed.everything) this.toPlan = 'all';
      else if (this.toPlan !== 'all') for (const id of changed.documents) this.toPlan.add(id);
      this.channel?.postMessage({ at, changed });
      this.tell(changed, own, wasReady && !listsAreNew);
    } else this.channel?.postMessage({ at });
    await this.sendProgress(store);
  }

  /** The app shows its own changes already. A new load of the list could take a row away that the user just marked. */
  private tell(changed: Changed, own: Set<string | true>, lists: boolean) {
    this.onChanged(changed, lists && isNews(changed, own));
  }

  private emptied() {
    copy.ready = this.ready = false;
    copy.changed();
  }

  /** Another tab brought the copy up to date. */
  private heard({ at, changed, emptied }: { at: number; changed?: Changed; emptied?: boolean }) {
    if (!copy.store) return;
    if (emptied) return this.emptied();
    this.at = at;
    // So one tab does the regular syncs for all. With a change of its own, this one still has something to fetch.
    if (!this.own.size && !this.running) this.schedule(EVERY);
    const wasReady = copy.ready;
    copy.ready = this.ready = true;
    if (!changed) return;
    copy.synced(changed);
    if (!connection.away) this.tell(changed, this.own, wasReady);
  }

  /** Sends what the user read without a connection. The rows are current just now, so they have the progress of other devices. */
  private async sendProgress(store: LocalStore) {
    for (const [id, p] of Object.entries((await store.get('progress')) ?? {})) {
      const row = await store.document(id);
      if (row && sendProgress(p, row.reading_progress)) {
        try {
          await api.update(id, { reading_progress: p.progress, feed_text: p.feed_text });
        } catch (e) {
          // The server refuses it, for example because the document is gone. Later it would do so again.
          if (!(e instanceof ApiError) || e.status < 400 || e.status >= 500) throw e;
        }
      }
      await copy.dropProgress(id);
    }
  }

  // -------------------------------------------------------------- texts for reading offline

  private async fill() {
    const store = copy.store;
    if (!store || !copy.ready || !(this.toPlan === 'all' || this.toPlan.size) || this.filling || this.full || connection.away) return;
    this.filling = true;
    const { turn } = this;
    try {
      // If another tab does it, a later round looks again: that tab can be closed before the end.
      await store.exclusive('content', async () => {
        const plan = this.toPlan;
        this.toPlan = new Set();
        const { documents, kept } = await store.plan(plan === 'all' ? null : [...plan]);
        const { fetch, remove } = planContent(documents, kept, readChoice().keep);
        for (let i = 0; i < remove.length; i += 100) await store.dropContent(remove.slice(i, i + 100));
        let ids = fetch;
        const choice = this.choice;
        // A newer choice starts again with its own plan.
        while (ids.length && choice === this.choice) {
          const batch = ids.slice(0, BATCH);
          const { documents, rest } = await api.syncContent(batch);
          const contents: LocalContent[] = documents.map((d) => ({ id: d.id, content_rev: d.content_rev, content_html: d.content_html, images: d.images }));
          await store.putContent(contents, false);
          this.askToPersist(store);
          if (rest.length === batch.length) throw new Error('The server sent no text.');
          ids = [...rest, ...ids.slice(BATCH)];
          await pause();
        }
      });
    } catch (e) {
      if (turn !== this.turn) return;
      this.toPlan = 'all';
      if (isFull(e)) this.full = true;
    } finally {
      if (turn === this.turn) this.filling = false;
    }
  }

  /** Asks the browser once not to delete the copy when space gets short. Some browsers decide it by themselves. */
  private async askToPersist(store: LocalStore) {
    try {
      if (!navigator.storage?.persist || (await store.get('asked'))) return;
      await store.set('asked', true);
      await navigator.storage.persist();
    } catch {
      // Then it did not agree.
    }
  }

  /** What Settings shows about the copy. */
  async numbers(): Promise<{ kept: number; bytes: number | null; persisted: boolean | null }> {
    const kept = (await copy.store?.kept()) ?? [];
    const estimate = await navigator.storage?.estimate?.().catch(() => null);
    const persisted = (await navigator.storage?.persisted?.().catch(() => null)) ?? null;
    return { kept: kept.length, bytes: estimate?.usage ?? null, persisted };
  }
}

export const sync = new Sync();
