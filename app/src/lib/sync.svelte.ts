import { api, ApiError, isSessionError, whenChanged, whenChangesLand, whenNeeded, whenQuiet } from './api';
import { connection } from './connection.svelte';
import { copy } from './copy';
import { isConflict } from './drafts';
import { hasRoom, MAX_FILE, PDF, planFiles, type FilePlan, type Files } from './files';
import { Filler } from './fill';
import { isFull, type LocalStore } from './local';
import type { Flush } from './order';
import { Push } from './push';
import { before, canGo, documentOf, nextSend, sendQueue, stuck, waiting, type Problem, type Queued, type Scope } from './queue';
import { syncRound } from './round';
import { INSTEAD, Schedule, type RoundEnd } from './schedule';
import { isNews, progressToSend, pull, Superseded, type Changed, type Keep } from './syncrules';
import type { Highlight, User } from './types';

/**
 * Keeps the local copy current: the rows with `GET /api/sync`, then the texts that this device keeps for reading offline, and
 * then their files (`fill.ts`). The rules are in `syncrules.ts` and `files.ts`. What the user changed without a connection goes out in
 * between: a sync, the changes, and a sync that brings what they became. Only one tab does this at a time, and tells the others.
 */

/** The choice of this device, beside its theme. */
const KEY = 'margin.offline';

export const KEEP: Record<Keep, string> = { lists: 'Inbox, Later and Shortlist', library: 'The whole library', nothing: 'Nothing' };

export const FILES: Record<Files, string> = { all: 'PDFs and images', images: 'Images only', none: 'No files' };

const MB = 1024 ** 2;
const GB = 1024 * MB;
/** The choices for the space of the files, in bytes. The first counts until the user chooses. */
export const LIMITS: [number, string][] = [[250 * MB, '250 MB'], [GB, '1 GB'], [5 * GB, '5 GB'], [0, 'No limit']];

/** Settings does not wait longer than this for the numbers of the files. */
const PLAN_WITHIN = 5000;

/** Lets the browser and the requests of the user go first. Not every browser can say when it has nothing to do. */
const pause = async () => {
  await new Promise<void>((go) => ('requestIdleCallback' in window ? requestIdleCallback(() => go(), { timeout: 1000 }) : setTimeout(go, 50)));
  await whenQuiet();
};

interface Choice {
  keep: Keep;
  files: Files;
  /** The space for files in bytes. 0: no limit. */
  limit: number;
  /** The user removed the copy, so this device does not make one. */
  off: boolean;
}

/** The choice as this device has it, which another tab can have changed. Null if there is none, or the browser does not say. */
function readChoice(): Choice | null {
  try {
    const stored = localStorage.getItem(KEY);
    if (stored === null) return null;
    const { keep, files, limit, off } = JSON.parse(stored);
    return { keep: Object.hasOwn(KEEP, keep) ? keep : 'lists', files: Object.hasOwn(FILES, files) ? files : 'all', limit: LIMITS.some(([bytes]) => bytes === limit) ? limit : LIMITS[0][0], off: off === true };
  } catch {
    return null;
  }
}

/** What Settings shows about the copy. */
export interface Numbers {
  texts: number;
  textBytes: number;
  files: FilePlan | null;
  /** What the browser would still give, if it says so. */
  free: number | null;
  persisted: boolean | null;
}

class Sync {
  /** The time of the last sync that worked. */
  at = $state<number | null>(null);
  running = $state(false);
  filling = $state(false);
  /** Files come to this device just now. */
  copying = $state(false);
  /** There is no space for more files. The rows, the texts and the changes that wait still find some. */
  filesFull = $state(false);
  /** How many files did not come, and are not tried again before the user asks for a sync. */
  filesFailed = $state(0);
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
  private choice = $state.raw<Choice>(readChoice() ?? { keep: 'lists', files: 'all', limit: LIMITS[0][0], off: false });
  /** Tells the app what other clients changed. `lists` is false if the app has it already. */
  onChanged: (changed: Changed, lists: boolean) => void = () => {};
  /** All that waited is gone, so the server answers again in place of the copy. `sent` and `refused` are of this tab. */
  onSent: (sent: number, refused: number) => void = () => {};
  /** A note that waited is on the server. */
  onNote: (kind: 'document' | 'highlight', id: string, note: string) => void = () => {};

  private user: User | null = null;
  private server = '';
  private channel: BroadcastChannel | null = null;
  /** When the rounds start. */
  private schedule: Schedule;
  private push: Push;
  /** Increases when the loop stops, so that a request that still hangs changes nothing here when it ends. */
  private turn = 0;
  /** Brings the texts and the files. */
  private filler: Filler;
  private planning: Promise<FilePlan | null> | null = null;
  /** The browser did not store the last choice, so it counts only here. */
  private unsaved = false;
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
    this.filler = new Filler(this, {
      store: () => (copy.ready ? copy.store : null),
      choice: () => this.current(),
      away: () => connection.away,
      isAway: () => connection.check(),
      hidden: () => document.hidden,
      reading: () => copy.reading,
      content: api.syncContent,
      file: api.fetchFile,
      estimate: async () => navigator.storage?.estimate?.().catch(() => null),
      isFull,
      stored: () => void (copy.store && this.askToPersist(copy.store)),
      pause,
      now: Date.now,
    });
    this.schedule = new Schedule({
      now: Date.now,
      round: () => this.round(),
      ready: () => !!copy.store && !!this.user && !connection.away,
      hidden: () => document.hidden,
      hasWork: () => this.hasWork,
      hasOwn: () => this.own.size > 0,
      settled: whenChangesLand,
      nextSend: () => nextSend(copy.queue, Date.now()),
      synced: () => this.at,
      after: () => void this.filler.run(),
    });
    this.push = new Push({
      connect: api.events,
      alone: async (run, signal) => {
        const { store } = copy;
        if (!store) return true;
        if (!navigator.locks) return store.exclusive('push', run);
        await navigator.locks.request(`${store.name}:push`, { signal }, run);
        return true;
      },
      hasLocks: () => !!navigator.locks,
      away: () => connection.away,
      hidden: () => document.hidden,
      onReady: async (rev) => {
        const { turn } = this;
        const cursor = await copy.store?.cursor().catch(() => null);
        // Without a cursor, the first sync runs or comes.
        if (turn === this.turn && typeof cursor === 'number' && cursor !== rev) this.serverChanged();
      },
      onChanged: () => this.serverChanged(),
      onHeard: () => {
        this.schedule.heard(true);
        this.channel?.postMessage({ push: 'heard' });
      },
      onQuiet: () => void connection.check(),
      onLost: () => {
        this.schedule.heard(false);
        this.channel?.postMessage({ push: 'lost' });
      },
    });
    document.addEventListener('visibilitychange', () => this.push.look());
    whenNeeded((scope, how) => this.flush(scope, how));
    whenChanged((path) => {
      const one = /^\/api\/(?:documents\/(?!bulk|upload)([^/?]+)(?:\/highlights)?|highlights\/([^/?]+))$/.exec(path);
      this.own.add(one ? (one[1] ?? one[2]) : true);
      this.schedule.changed();
    });
    const look = () => {
      if (!this.user || document.hidden) return;
      if (connection.away) connection.nudge();
      else this.schedule.look();
    };
    window.addEventListener('focus', look);
    document.addEventListener('visibilitychange', look);
    copy.onQueue = () => {
      this.showQueue();
      this.channel?.postMessage({ queue: true });
      this.schedule.queued();
    };
    copy.onKept = () => this.schedule.kept();
    copy.onProblem = () => this.show();
    copy.onSqueezed = () => (this.filesFull = true);
    copy.onFilesDue = (soon) => {
      this.filler.filesDue = true;
      if (soon) this.filler.run();
    };
    copy.wantsPdf = (size) => {
      const { files, limit } = this.current();
      return files === 'all' && !this.filesFull && size <= MAX_FILE && (!limit || size <= limit);
    };
    copy.hasRoom = async (size) => hasRoom(await navigator.storage?.estimate?.().catch(() => null), size);
    window.addEventListener('storage', (e) => {
      // If this tab has a copy is not for the other one to say: that one closes it.
      if (e.key === KEY) this.choice = { ...this.current(), off: this.choice.off };
    });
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

  get files(): Files {
    return this.choice.files;
  }

  get limit(): number {
    return this.choice.limit;
  }

  /** The choice that counts now. Another tab can have made it. */
  private current(): Choice {
    return (!this.unsaved && readChoice()) || this.choice;
  }

  private choose(change: Partial<Choice>) {
    const choice = (this.choice = { ...this.current(), ...change });
    try {
      localStorage.setItem(KEY, JSON.stringify(choice));
      this.unsaved = false;
    } catch {
      this.unsaved = true;
      // Then it counts until the next start.
    }
  }

  setKeep(keep: Keep) {
    this.choose({ keep });
    this.filler.textsChanged();
  }

  async setFiles(files: Files, limit = this.limit) {
    this.choose({ files, limit });
    // Also without a connection.
    if (files === 'none') await copy.store?.clearFiles().catch(() => {});
    this.filler.filesChanged();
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
    this.filler.start();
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
    this.schedule.start();
    this.push.start();
  }

  /** Stops the loop. The copy itself is deleted by `copy.forget`. */
  stop() {
    this.schedule.stop();
    this.push.stop();
    this.turn++;
    this.running = false;
    this.filler.stop();
    this.user = null;
    this.channel?.close();
    this.channel = null;
    this.at = null;
    this.ready = false;
    this.problem = this.failed = this.trouble = '';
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
    this.choose({ off: true });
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
    this.choose({ off: false });
    if (this.user) await this.start(this.server, this.user);
  }

  /** The connection is there again. */
  back() {
    this.led = copy.leads;
    // While changes wait, the lists are still those of the copy.
    this.listsAreNew = !this.led;
    this.schedule.now();
    this.push.wake();
  }

  /** The user asks for a sync. */
  async now() {
    this.filler.ask();
    await copy.tryNow().catch(() => {});
    this.schedule.now();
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
    this.schedule.next();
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

  /** The stream of this tab says that something changed. */
  private serverChanged() {
    this.channel?.postMessage({ push: 'changed', seen: !document.hidden });
    this.schedule.told();
  }

  /** One round, for `schedule`. */
  private async round(): Promise<RoundEnd> {
    const store = copy.store!;
    const { turn } = this;
    this.running = true;
    let end: RoundEnd = 'done';
    try {
      if (!(await store.exclusive('sync', () => this.sync(store)))) end = 'busy';
      if (turn !== this.turn) return 'over';
      if (end === 'done') this.rounds++;
      this.failed = this.trouble = '';
      this.finish();
    } catch (e) {
      if (turn !== this.turn || isSessionError(e)) return 'over';
      if (e instanceof Superseded) end = 'soon';
      else {
        this.rounds++;
        if (isFull(e)) this.full = true;
        this.failed = isFull(e) ? 'There is no space left on this device.' : (e as Error).message;
        if (this.schedule.failures || isFull(e)) this.trouble = this.failed;
        end = 'failed';
      }
      // What waited can be sent all the same. Then the lists come from the server again.
      this.finish();
    } finally {
      if (turn === this.turn) this.running = false;
    }
    return end;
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
    const began = Date.now();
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
    this.schedule.pulled(began);
    copy.ready = this.ready = true;
    const { deleted } = changed;
    const news = changed.everything || changed.other || changed.documents.length + changed.highlights.length + deleted.documents.length + deleted.highlights.length;
    if (news) this.told.refused += copy.synced(changed, owners);
    await copy.arrived(store, sent);
    if (turn !== this.turn) return;
    if (news) {
      this.filler.changed(changed.everything ? 'all' : changed.documents, deleted.documents.length > 0);
      this.channel?.postMessage({ at, began, changed });
      this.tell(changed, own, wasReady && !listsAreNew);
    } else this.channel?.postMessage({ at, began });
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
    this.schedule.queued();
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
  private heard({ at, began, changed, emptied, queue, push, seen }: { at: number; began: number; changed?: Changed; emptied?: boolean; queue?: boolean; push?: 'heard' | 'lost' | 'changed'; seen?: boolean }) {
    if (!copy.store) return;
    if (push) {
      this.schedule.heard(push !== 'lost');
      if (push === 'changed') this.schedule.told(seen ? INSTEAD : 0);
      return;
    }
    if (queue) return void this.heardQueue();
    if (emptied) return this.emptied();
    this.at = at;
    this.schedule.pulledElsewhere(began);
    const wasReady = copy.ready;
    copy.ready = this.ready = true;
    if (!changed) return;
    this.filler.changed(changed.everything ? 'all' : changed.documents, changed.deleted.documents.length > 0);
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
      const body = row && progressToSend(p, row);
      if (body) {
        try {
          await api.sendProgress(id, body, p.feed_text);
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

  // -------------------------------------------------------------- texts and files for reading offline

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

  /** The plan of the files. While they come in, the one that is being done, because a plan reads all rows. Never two at once. */
  private filePlan(store: LocalStore): Promise<FilePlan | null> {
    if (this.copying && this.filler.plan) return Promise.resolve(this.filler.plan);
    const plan = async () => {
      const { rows, marks } = await store.filePlan();
      return planFiles(rows, marks, this.current(), copy.reading);
    };
    // The files can be in a database that does not answer.
    return (this.planning ??= Promise.race([plan(), new Promise<null>((go) => setTimeout(() => go(null), PLAN_WITHIN))])
      .catch(() => null)
      .finally(() => (this.planning = null)));
  }

  /** `files`: false leaves out what takes long. Then the plan is null. */
  async numbers(files = true): Promise<Numbers> {
    const { store } = copy;
    // A PDF counts only if its text is here.
    const texts = ((await store?.kept()) ?? []).filter((k) => k.content_rev >= 0 && (k.size > 0 || !k.files?.some((f) => f.name === PDF)));
    const plan = store && files ? await this.filePlan(store) : null;
    const estimate = await navigator.storage?.estimate?.().catch(() => null);
    const persisted = (await navigator.storage?.persisted?.().catch(() => null)) ?? null;
    const free = estimate?.quota === undefined || estimate.usage === undefined ? null : estimate.quota - estimate.usage;
    return { texts: texts.length, textBytes: texts.reduce((n, k) => n + k.size, 0), files: plan, free, persisted };
  }
}

export const sync = new Sync();
