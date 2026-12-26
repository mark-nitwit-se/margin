import { api, ApiError, isSessionError, whenChanged, whenNeeded } from './api';
import { connection } from './connection.svelte';
import { copy } from './copy';
import { isConflict } from './drafts';
import { isFull, type LocalContent, type LocalStore } from './local';
import type { Flush } from './order';
import { before, canGo, documentOf, nextSend, sendQueue, stuck, waiting, type Problem, type Queued, type Scope } from './queue';
import { syncRound } from './round';
import { isNews, planContent, pull, sendProgress, Superseded, type Changed, type Keep } from './syncrules';
import type { Highlight, User } from './types';

/**
 * Keeps the local copy current: the rows with `GET /api/sync`, and then the texts that this device keeps for reading
 * offline. The rules are in `syncrules.ts`. What the user changed without a connection goes out in between: a sync, the changes,
 * and a sync that brings what they became. Only one tab does this at a time, and tells the others.
 */

/** The choice of this device, beside its theme. */
const KEY = 'margin.offline';

export const KEEP: Record<Keep, string> = { lists: 'Inbox, Later and Shortlist', library: 'The whole library', nothing: 'Nothing' };

const EVERY = 30_000;
/** After a change by this client. */
const SOON = 1000;
/** After a new change that has to wait, although the last tries failed. */
const SOON_AGAIN = 3000;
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
  /** Why the syncs do not work since more than one, although the app is not offline. The lists of the copy are old then, and what waits can wait long. */
  trouble = $state('');
  /** How many changes the server does not have, without the notes (`copy.drafts`). */
  changes = $state(0);
  /** What the server refused, until the user has read of it. */
  problems = $state.raw<Problem[]>([]);
  /** The changes that do not get through although the server is there. */
  stuck = $state.raw<Queued[]>([]);
  private choice = $state.raw(readChoice());
  /** Tells the app what other clients changed. `lists` is false if the app has it already. */
  onChanged: (changed: Changed, lists: boolean) => void = () => {};
  /** All that waited is gone, so the server answers again in place of the copy. `sent` and `refused` are of this tab. */
  onSent: (sent: number, refused: number) => void = () => {};
  /** A note that waited is on the server. */
  onNote: (kind: 'document' | 'highlight', id: string, note: string) => void = () => {};

  private user: User | null = null;
  private server = '';
  private channel: BroadcastChannel | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** When the next round starts. */
  private due = 0;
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
  /** The answers came from the copy because changes waited, and the app has not loaded its lists again since. */
  private led = false;
  /** What this tab sent and what the server refused since the last time that the app heard of it. */
  private told = { sent: 0, refused: 0 };
  /** How many syncs of this tab came to an end, with or without an error. */
  private rounds = 0;

  constructor() {
    whenNeeded((scope, how) => this.flush(scope, how));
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
    copy.onQueue = () => {
      this.showQueue();
      this.channel?.postMessage({ queue: true });
      if (this.hasWork && !this.failures && !this.running) this.schedule(SOON);
    };
    copy.onKept = () => {
      // The user goes on, so the server can be fine again.
      if (this.running) this.again = true;
      else if (this.failures && this.due > Date.now() + SOON_AGAIN) this.schedule(SOON_AGAIN);
    };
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
    this.problem = this.failed = this.trouble = '';
    this.failures = 0;
    this.own.clear();
    this.changes = 0;
    this.problems = [];
    this.stuck = [];
    this.led = false;
    this.told = { sent: 0, refused: 0 };
  }

  /** Something waits that can go to the server. A note that somebody else changed waits for the user. */
  private get hasWork(): boolean {
    return waiting(copy.queue).length > 0 || copy.drafts.size > 0;
  }

  private showQueue() {
    this.changes = waiting(copy.queue).length;
    this.problems = copy.problems;
    this.stuck = stuck(copy.queue);
    this.led ||= copy.leads;
  }

  /** Tells the app when nothing waits any more. */
  private finish() {
    this.showQueue();
    const { sent, refused } = this.told;
    if (copy.leads || !(this.led || sent || refused)) return;
    this.led = false;
    this.told = { sent: 0, refused: 0 };
    this.onSent(sent, refused);
  }

  /** The user gives up what waits. */
  async discard() {
    await copy.discard();
    // Without a connection, the copy still answers.
    this.led = true;
    this.finish();
  }

  private show() {
    this.ready = copy.ready;
    this.problem = this.off ? 'You removed the copy from this device.' : copy.problem;
    this.showQueue();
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
    this.led = copy.leads;
    // While changes wait, the lists are still those of the copy.
    this.listsAreNew = !this.led;
    this.schedule(0);
  }

  /** The user asks for a sync. */
  async now() {
    this.failures = 0;
    this.full = false;
    this.toPlan = 'all';
    await copy.tryNow().catch(() => {});
    this.schedule(0);
  }

  /** Sends the queue now, because something has to go after what is in `scope`. See `Order.flush`. */
  private async flush(scope: Scope, { patience, retry }: Flush): Promise<'sent' | 'stuck' | 'waits'> {
    const left = () => before(copy.queue, scope);
    const result = () => (!left().length ? 'sent' : stuck(left()).length ? 'stuck' : 'waits');
    if (!left().length) return 'sent';
    const { turn } = this;
    const until = Date.now() + patience;
    if (retry) await copy.tryNow(scope).catch(() => {});
    // Nothing of it is sent before its time.
    else if (!canGo(copy.queue, scope, Date.now())) return result();
    if (turn !== this.turn) return 'waits';
    // The one that runs now can be past the queue already.
    const enough = this.rounds + (this.running ? 2 : 1);
    this.failures = 0;
    this.again = this.running;
    if (!this.running) this.schedule(0);
    while (left().length) {
      if (turn !== this.turn) return 'waits';
      if (connection.offline || this.rounds >= enough || Date.now() > until) return result();
      await new Promise((go) => setTimeout(go, 50));
    }
    return 'sent';
  }

  /** The user gives up a change that does not get through. */
  async giveUp(id: string) {
    await copy.giveUp(id);
    this.led = true;
    this.finish();
  }

  private schedule(wait: number) {
    clearTimeout(this.timer);
    this.due = Date.now() + wait;
    if (this.user) this.timer = setTimeout(() => this.round(), wait);
  }

  private async round() {
    const [store, user] = [copy.store, this.user];
    // `online`, the focus and the end of the connection problem start it again.
    this.slept = document.hidden && !this.hasWork;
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
      if (wait === EVERY) this.rounds++;
      this.failures = 0;
      this.failed = this.trouble = '';
      this.finish();
    } catch (e) {
      if (turn !== this.turn || isSessionError(e)) return;
      if (e instanceof Superseded) wait = SOON;
      else {
        this.rounds++;
        if (isFull(e)) this.full = true;
        wait = Math.min(LONGEST_WAIT, 5000 * 2 ** this.failures++);
        this.failed = isFull(e) ? 'There is no space left on this device.' : (e as Error).message;
        if (this.failures > 1 || isFull(e)) this.trouble = this.failed;
      }
      // What waited can be sent all the same. Then the lists come from the server again.
      this.finish();
    } finally {
      if (turn === this.turn) {
        this.running = false;
        // The user can have changed something after the last look at the queue. What failed on its own waits for its time.
        if (wait === EVERY) wait = Math.min(EVERY, nextSend(copy.queue, Date.now()) ?? EVERY);
        this.schedule(!this.again ? wait : this.failures ? Math.min(wait, SOON_AGAIN) : 0);
        this.again = false;
      }
    }
    this.fill();
  }

  private async sync(store: LocalStore) {
    const { turn } = this;
    const mayGo = () => turn === this.turn && !store.closed;
    await syncRound({
      pull: () => this.pullRows(store),
      waits: () => waiting(copy.queue).length > 0,
      send: () => sendQueue(copy.sender(store), { request: (r) => api.sendQueued(r), isThere: async () => !(await connection.check()), mayGo, now: Date.now }),
      notes: () => this.sendNotes(store),
      lostNotes: async () => void (this.told.refused += await copy.lostNotes(store)),
      progress: () => this.sendProgress(store),
      isFull,
      isAway: () => connection.check(),
      mayGo,
      told: (sent, refused) => {
        this.told.sent += sent;
        this.told.refused += refused;
      },
    });
  }

  private async pullRows(store: LocalStore) {
    const own = this.own;
    this.own = new Set();
    const { turn } = this;
    // Without its last highlight, a document has another count, and the server names only the document.
    for (const id of await store.documentsOf([...own].filter((id) => id !== true))) own.add(id);
    const owners = await copy.noteOwners().catch(() => undefined);
    // These have all that the server has by now, so the rows that come have it too.
    const sent = new Set(copy.queue.filter((e) => e.sent).map((e) => e.id));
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
    // Only for the screen after the next start, so a full device does not stop the rest.
    await store.set('syncedAt', at).catch((e) => {
      if (store.closed) throw e;
    });
    if (turn !== this.turn) return;
    this.at = at;
    copy.ready = this.ready = true;
    const { deleted } = changed;
    const news = changed.everything || changed.other || changed.documents.length + changed.highlights.length + deleted.documents.length + deleted.highlights.length;
    if (news) this.told.refused += copy.synced(changed, owners);
    await copy.arrived(store, sent);
    if (turn !== this.turn) return;
    if (news) {
      if (changed.everything) this.toPlan = 'all';
      else if (this.toPlan !== 'all') for (const id of changed.documents) this.toPlan.add(id);
      this.channel?.postMessage({ at, changed });
      this.tell(changed, own, wasReady && !listsAreNew);
    } else this.channel?.postMessage({ at });
  }

  /**
   * Sends the notes that wait. One that somebody else changed in the meantime stays, and its field asks the user. One that does
   * not get through does not hold up the others.
   */
  private async sendNotes(store: LocalStore): Promise<{ sent: number; error?: unknown }> {
    let sent = 0;
    let error: unknown;
    const { turn } = this;
    for (const [key, draft] of [...copy.drafts]) {
      if (turn !== this.turn) break;
      if (copy.sending.has(key) || draft.refused) continue;
      const kind = key.startsWith('highlight:') ? 'highlight' : 'document';
      const id = key.slice(kind.length + 1);
      const rows = kind === 'document' ? (await store.rows([id], [])).documents : (await store.rows([], [id])).highlights;
      if (turn !== this.turn) break;
      // A highlight that was just made comes with the next sync.
      if (!rows.length) continue;
      const stored = rows[0].note ?? '';
      if (draft.text.trim() === stored) copy.setDraft(key, null);
      else if (!isConflict(draft, stored)) {
        copy.sendDraft(key, draft);
        let arrived = false;
        try {
          await api.sendNote(kind, id, draft.text);
          arrived = true;
          sent++;
          // Before the draft goes, or the field would show the old note for a moment.
          this.onNote(kind, id, draft.text.trim());
        } catch (e) {
          if (isSessionError(e)) throw e;
          if (!(e instanceof ApiError) || e.status < 400 || e.status >= 500) {
            error ??= e;
            if (connection.away) break;
            continue;
          }
          // One that is gone goes with the next sync, which says so.
          if (e.status !== 404 && copy.drafts.get(key)?.text === draft.text) {
            copy.setDraft(key, { ...draft, refused: true });
            const title = (await store.document(kind === 'document' ? id : (rows[0] as Highlight).doc_id))?.title ?? '';
            await copy.noteRefused(store, key, title, draft.text, e.message);
            this.told.refused++;
          }
        } finally {
          copy.draftSent(key, draft.text, arrived);
        }
      }
    }
    return { sent, error };
  }

  /** What the other tabs changed in the queue, for the screen of this one. */
  private async heardQueue() {
    const before = copy.queue;
    await copy.readAgain().catch(() => {});
    this.showQueue();
    if (this.hasWork && !this.failures && !this.running) this.schedule(SOON);
    if (this.led && !copy.leads && !connection.away && !this.running) return this.finish();
    const ids = (queue: Queued[]) => new Set(queue.map((e) => e.id));
    const [old, now] = [ids(before), ids(copy.queue)];
    const changed = [...before.filter((e) => !now.has(e.id)), ...copy.queue.filter((e) => !old.has(e.id))];
    if (!changed.length) return;
    const documents = changed.flatMap((e) => (e.kind === 'seen' ? e.ids : [documentOf(e)]));
    this.onChanged({ everything: false, documents, highlights: [], other: false, deleted: { documents: [], highlights: [] } }, true);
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
  private heard({ at, changed, emptied, queue }: { at: number; changed?: Changed; emptied?: boolean; queue?: boolean }) {
    if (!copy.store) return;
    if (queue) return void this.heardQueue();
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
    const { turn } = this;
    let error: unknown;
    for (const [id, p] of Object.entries((await store.get('progress')) ?? {})) {
      const row = await store.document(id);
      if (turn !== this.turn) return;
      if (row && sendProgress(p, row.reading_progress)) {
        try {
          await api.sendProgress(id, p.progress, p.feed_text);
        } catch (e) {
          // The server refuses it, for example because the document is gone. Later it would do so again.
          if (isSessionError(e)) throw e;
          if (!(e instanceof ApiError) || e.status < 400 || e.status >= 500) {
            error ??= e;
            if (connection.away) break;
            continue;
          }
        }
      }
      await copy.dropProgress(id);
    }
    if (error) throw error;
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
