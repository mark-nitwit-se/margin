import { afterFailure, hasRoom, jobKey, nextGroup, nextTry, NEVER, planFiles, type FileChoice, type FileJob, type FileMark, type FilePlan, type FileRow, type Tried } from './files.ts';
import { ApiError, isSessionError } from './requests.ts';
import { needsAll, planContent, type Keep, type Kept, type PlanRow } from './syncrules.ts';
import type { SyncContent } from './types';

/**
 * Brings the texts that this device keeps, and then their files. `sync.svelte.ts` gives it what it needs of the app, and calls
 * `run` after each round. There is nothing of a browser or of Svelte here, so that `node --test` can run it.
 *
 * What has to be done is in `toPlan` (texts) and `filesDue` (files). Both can grow at any moment, also while it is being done.
 * The rule: nobody forgets work. Who takes something out of them does it to the end, or puts it back.
 */

/** What the screen shows. A state of Svelte in the app. */
export interface FillState {
  /** Texts come just now. */
  filling: boolean;
  /** Files come just now. */
  copying: boolean;
  /** There is no space left for anything. */
  full: boolean;
  /** There is no space for more files. The rows, the texts and the changes that wait still find some. */
  filesFull: boolean;
  /** How many files were given up, until the user asks for a sync or the app starts again. */
  filesFailed: number;
}

export interface FillStore {
  exclusive(what: string, run: () => Promise<void>): Promise<boolean>;
  plan(ids: string[] | null): Promise<{ documents: PlanRow[]; kept: Kept[] }>;
  dropContent(ids: string[]): Promise<void>;
  /** Deletes the texts, and keeps what is known of the files. */
  shorten(ids: string[]): Promise<void>;
  putContent(contents: { content: Omit<SyncContent['documents'][number], 'full_text' | 'file'>; file?: SyncContent['documents'][number]['file']; left?: boolean }[], opened: boolean): Promise<boolean>;
  filePlan(): Promise<{ rows: FileRow[]; marks: FileMark[] }>;
  dropFiles(keys: string[]): Promise<void>;
  putFiles(files: { mark: FileMark; blob: Blob }[]): Promise<void>;
}

export interface FillNeeds {
  /** The open copy, or null while it cannot answer. */
  store(): FillStore | null;
  /** The choice of the device now, also when another tab made it. */
  choice(): FileChoice & { keep: Keep };
  away(): boolean;
  /** Asks if the server is there. True if it is not. */
  isAway(): Promise<boolean>;
  hidden(): boolean;
  /** The document on the screen. */
  reading(): string | null;
  /** `without`: those of `ids` that come without their text. */
  content(ids: string[], without: string[]): Promise<SyncContent>;
  file(doc: string, name: string, signal: AbortSignal): Promise<Blob>;
  estimate(): Promise<{ quota?: number; usage?: number } | null | undefined>;
  isFull(e: unknown): boolean;
  /** Something was stored. */
  stored(): void;
  /** Lets the browser do its own work first. */
  pause(): Promise<void>;
  now(): number;
}

/** How many texts come in one answer. */
const BATCH = 20;
/** After the browser did not store a file. */
const LATER = 300_000;
/** A document that nobody knew enough of gets another look after this time. */
const LOOK_AGAIN = 60_000;

export class Filler {
  /** The documents whose texts the next plan looks at, or all. */
  private toPlan: Set<string> | 'all' = new Set();
  /** The files need a new plan. */
  filesDue = true;
  /** When a file that did not come can be tried again. */
  private filesAt: number | null = null;
  /** Not all files fit, so what the user opens or saves can take the place of others. */
  private tight = false;
  /** The last plan of this tab, with what came since. */
  plan: FilePlan | null = null;
  /** The user asked for a sync, so the files come also while nobody sees the window. */
  private asked = false;
  /** The files that did not come, by `jobKey`. */
  private tried = new Map<string, Tried>();
  private stopFiles = new AbortController();
  /** Increases with a stop, so that a request that still hangs changes nothing here when it ends. */
  private turn = 0;
  private state: FillState;
  private needs: FillNeeds;

  constructor(state: FillState, needs: FillNeeds) {
    this.state = state;
    this.needs = needs;
  }

  /** Everything has to be looked at again. */
  start() {
    this.toPlan = 'all';
    this.filesDue = true;
  }

  /** Ends it, and forgets everything of the user. */
  stop() {
    this.turn++;
    this.stopFiles.abort();
    this.toPlan = new Set();
    this.filesDue = true;
    this.filesAt = null;
    this.tight = this.asked = false;
    this.plan = null;
    this.tried.clear();
    Object.assign(this.state, { filling: false, copying: false, full: false, filesFull: false, filesFailed: 0 } satisfies FillState);
  }

  /** A sync brought these documents, also one of another tab: that one can be closed before it has their texts, and until then nobody plans files. `deleted`: others are gone for good, and their files are still here. */
  changed(documents: string[] | 'all', deleted: boolean) {
    this.filesDue ||= this.tight || deleted || documents === 'all';
    if (documents === 'all') this.toPlan = 'all';
    else if (this.toPlan !== 'all') for (const id of documents) this.toPlan.add(id);
  }

  /** The user wants all of it now, also what was given up. The next `run` does it. */
  ask() {
    this.start();
    this.asked = true;
    this.tried.clear();
    this.state.full = this.state.filesFull = false;
    this.state.filesFailed = 0;
  }

  /** The user chose other texts. */
  textsChanged(): Promise<void> {
    this.state.full = false;
    this.toPlan = 'all';
    return this.run();
  }

  /** The user chose other files, or another limit for them. The texts go on. */
  filesChanged(): Promise<void> {
    this.state.filesFull = false;
    this.filesDue = true;
    this.stopFiles.abort();
    return this.run();
  }

  private get textsWait(): boolean {
    return this.toPlan === 'all' || this.toPlan.size > 0;
  }

  /** The texts first, because they say which files there are. Each part does nothing if it runs already: that one sees what is new. */
  async run(): Promise<void> {
    const { turn } = this;
    while (turn === this.turn && (await this.texts()));
    while (turn === this.turn && (await this.files()));
  }

  // -------------------------------------------------------------- texts

  /** Brings the texts of one plan. Gives true if there is another one to do at once. */
  private async texts(): Promise<boolean> {
    const { needs, state } = this;
    const store = needs.store();
    if (!store || !this.textsWait || state.filling || state.full || needs.away()) return false;
    state.filling = true;
    const { turn } = this;
    let mine = false;
    try {
      // If another tab does it, a later round looks again: that tab can be closed before the end.
      mine = await store.exclusive('content', async () => {
        // The lock can come after a stop.
        if (turn !== this.turn) return;
        const plan = this.toPlan;
        this.toPlan = new Set();
        const { keep } = needs.choice();
        let whole = plan === 'all';
        let rows = await store.plan(plan === 'all' ? null : [...plan]);
        if (!whole && needsAll(rows.documents, rows.kept)) {
          whole = true;
          rows = await store.plan(null);
        }
        const { fetch, without, shorten, remove } = planContent(rows.documents, rows.kept, keep, whole);
        const left = new Set(without);
        if (turn !== this.turn) return;
        if (fetch.length + remove.length) this.filesDue = true;
        for (let i = 0; i < remove.length; i += 100) await store.dropContent(remove.slice(i, i + 100));
        // The one on the screen can stay until the next plan.
        const long = shorten.filter((id) => id !== needs.reading());
        if (long.length) await store.shorten(long);
        let ids = fetch;
        while (ids.length && turn === this.turn) {
          // Only what the user chose for the texts counts here. Another plan starts, with what is left.
          if (needs.choice().keep !== keep) {
            this.toPlan = 'all';
            return;
          }
          const batch = ids.slice(0, BATCH);
          const { documents, rest } = await needs.content(batch, batch.filter((id) => left.has(id)));
          await store.putContent(documents.map(({ id, content_rev, replaced_rev, content_html, images, file }) => ({ content: { id, content_rev, replaced_rev, content_html: left.has(id) ? '' : content_html, images }, file, left: left.has(id) })), false);
          if (turn !== this.turn) return;
          needs.stored();
          if (rest.length === batch.length) throw new Error('The server sent no text.');
          ids = [...rest, ...ids.slice(BATCH)];
          await needs.pause();
        }
      });
    } catch (e) {
      if (turn !== this.turn) return false;
      this.toPlan = 'all';
      if (needs.isFull(e)) state.full = true;
      return false;
    } finally {
      if (turn === this.turn) state.filling = false;
    }
    return mine && turn === this.turn && this.textsWait;
  }

  // -------------------------------------------------------------- files

  /**
   * Brings the files of one plan, and deletes those that do not stay. Gives true if there is another plan to do at once. A file
   * that does not come waits and holds up nothing else.
   */
  private async files(): Promise<boolean> {
    const { needs, state } = this;
    const store = needs.store();
    const due = this.filesDue || (this.filesAt !== null && this.filesAt <= needs.now());
    // Without all texts, nobody knows which files belong to a document. Who brings them comes here after that.
    if (!store || !due || state.copying || state.filling || this.textsWait || needs.away()) return false;
    state.copying = true;
    const { turn } = this;
    const { signal } = (this.stopFiles = new AbortController());
    /** Another plan can start at once, and is not only due. */
    let again = false;
    try {
      const mine = await store.exclusive('files', async () => {
        if (turn !== this.turn) return;
        this.filesDue = false;
        this.filesAt = null;
        const choice = needs.choice();
        const { rows, marks } = await store.filePlan();
        if (turn !== this.turn) return;
        // A sync has emptied the copy in between, here or in another tab. No row means nothing then.
        if (needs.store() !== store) return void (this.filesDue = true);
        const plan = planFiles(rows, marks, choice, needs.reading());
        for (let i = 0; i < plan.remove.length; i += 100) await store.dropFiles(plan.remove.slice(i, i + 100));
        if (turn !== this.turn) return;
        this.plan = plan;
        this.tight = plan.left > 0;
        let jobs = plan.fetch;
        while (jobs.length && !state.filesFull) {
          const now = needs.choice();
          // Another tab can have changed the choice.
          again = this.filesDue || now.files !== choice.files || now.limit !== choice.limit;
          this.filesDue ||= again || needs.away() || (needs.hidden() && !this.asked);
          if (this.filesDue) return;
          const group = nextGroup(jobs, this.tried, needs.now());
          if (!group.length) break;
          if (!hasRoom(await needs.estimate(), group.reduce((n, f) => n + f.size, 0))) {
            state.filesFull = true;
            break;
          }
          const files = (await Promise.all(group.map((job) => this.fetch(job, signal)))).filter((f) => f !== null);
          if (turn !== this.turn) return;
          if (files.length) await store.putFiles(files);
          if (turn !== this.turn) return;
          needs.stored();
          this.plan = { ...this.plan, have: this.plan.have + files.length, bytes: files.reduce((n, f) => n + f.mark.size, this.plan.bytes) };
          const done = new Set(files.map((f) => f.mark.key));
          jobs = jobs.filter((job) => !done.has(job.key));
          await needs.pause();
        }
        if (turn !== this.turn) return;
        again = this.filesDue;
        this.asked = false;
        state.filesFailed = jobs.filter((job) => this.tried.get(jobKey(job))?.at === NEVER).length;
        if (state.filesFull) return;
        const next = nextTry(jobs, this.tried);
        // A row that comes again, or a document whose content nobody has looked at yet.
        const look = rows.some((r) => r.time === null) ? needs.now() + LOOK_AGAIN : Infinity;
        this.filesAt = next === null && look === Infinity ? null : Math.min(next ?? Infinity, look);
      });
      again &&= mine;
    } catch (e) {
      if (turn !== this.turn) return false;
      this.asked = false;
      if (needs.isFull(e)) state.filesFull = true;
      // The browser did not store it.
      this.filesDue = false;
      this.filesAt = needs.now() + LATER;
      return false;
    } finally {
      if (turn === this.turn) state.copying = false;
    }
    return again && turn === this.turn;
  }

  /** One file, or null if it did not come. */
  private async fetch(job: FileJob, signal: AbortSignal): Promise<{ mark: FileJob; blob: Blob } | null> {
    const { turn } = this;
    const failed = (status: number) => void this.tried.set(jobKey(job), afterFailure(this.tried.get(jobKey(job)), status, this.needs.now()));
    try {
      const blob = await this.needs.file(job.doc, job.name, signal);
      if (blob.size === job.size) {
        this.tried.delete(jobKey(job));
        return { mark: job, blob };
      }
      // The same request gives the same again. If it is a newer file, the next sync says so, and that is another job.
      this.tried.set(jobKey(job), { times: 1, at: NEVER });
    } catch (e) {
      if (turn !== this.turn || isSessionError(e)) throw e;
      const status = e instanceof ApiError ? e.status : 0;
      // A connection that is gone, or a new choice, says nothing about the file.
      if (signal.aborted || (status === 0 && (await this.needs.isAway()))) this.filesDue = true;
      else failed(status);
    }
    return null;
  }
}
