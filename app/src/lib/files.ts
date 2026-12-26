/**
 * The rules for the files that this device keeps: the PDFs and the copies of the images of articles. Which ones, in which order they
 * come, and which ones go. Pure functions, without a browser. `local.ts` has their store, and `fill.ts` fetches them.
 *
 * A file belongs to one document, also when two documents have the same one: with the document, its files go, and nobody has to
 * count who else needs them.
 */

import { isSessionError } from './requests.ts';

/** Which files this device keeps, of the documents whose text it keeps. */
export type Files = 'all' | 'images' | 'none';

export interface FileChoice {
  files: Files;
  /** The space for them in bytes. 0: no limit. */
  limit: number;
}

const MB = 1024 * 1024;
/** A larger file is not kept, whatever the limit is. */
export const MAX_FILE = 200 * MB;
/** This much stays free for the rows, the texts and the changes that wait. */
export const RESERVE = 50 * MB;
/** How much goes at a time when something more important than a file finds no space. */
export const FREE_AT_ONCE = 25 * MB;

/** The name of the PDF of a document. An image has its hash as its name, as in its address on the server. */
export const PDF = 'file';

/** A file that a document has on the server. */
export interface DocumentFile {
  name: string;
  /** In bytes, or null if the server does not know it. */
  size: number | null;
  hash: string | null;
}

/** A file that is here, without its content. */
export interface FileMark {
  key: string;
  doc: string;
  name: string;
  size: number;
  /** Null if the reader brought it: an answer with a document does not say the hash of its PDF. */
  hash: string | null;
  /** The `content_rev` of the document for which it came. */
  rev: number;
  /** When the user saved or opened the document. The oldest go first. */
  time: number;
}

/** What the plan needs of a document that is kept for reading offline. */
export interface FileRow {
  id: string;
  content_rev: number;
  files: DocumentFile[];
  /** When the user saved or opened it last. Null: just now nobody knows what this document has, so its files stay as they are. */
  time: number | null;
}

/** A file to fetch, as it will be when it is here. */
export type FileJob = FileMark;

export interface FilePlan {
  /** What is missing, the smallest first. */
  fetch: FileJob[];
  /** The keys of what has to go. */
  remove: string[];
  /** How many files these documents have, how many of them are here, and what those take. */
  total: number;
  have: number;
  bytes: number;
  /** How many do not fit in the limit together with the others. One of a size that nobody knows is in none of these numbers. */
  left: number;
  /** How many are too large by themselves. */
  large: number;
}

export const fileKey = (doc: string, name: string) => `${doc}/${name}`;

/** The files of a document, each one once: an article can show an image twice. */
export function filesOf(images: { hash: string; size?: number }[], file?: { size: number | null; hash?: string | null } | null): DocumentFile[] {
  const files = new Map<string, DocumentFile>(images.map((i) => [i.hash, { name: i.hash, size: i.size ?? null, hash: i.hash }]));
  if (file) files.set(PDF, { name: PDF, size: file.size, hash: file.hash ?? null });
  return [...files.values()];
}

/**
 * If a file that is here is the one that the document has. The number of the content also changes without a new file, and then
 * the hash says that it is the same.
 */
export function isCurrent(mark: Pick<FileMark, 'hash' | 'rev'>, file: Pick<DocumentFile, 'hash'> | undefined, content_rev: number): boolean {
  return mark.rev === content_rev || (!!file?.hash && mark.hash === file.hash);
}

/** Which files of these documents to fetch and to delete. `open` is the document on the screen: the limit takes nothing from it. */
export function planFiles(rows: FileRow[], marks: FileMark[], choice: FileChoice, open: string | null): FilePlan {
  const here = new Map(marks.map((m) => [m.key, m]));
  const stay = new Set<string>();
  const plan: FilePlan = { fetch: [], remove: [], total: 0, have: 0, bytes: 0, left: 0, large: 0 };
  const limit = choice.limit || Infinity;
  let room = limit;
  const unknown = new Set(rows.filter((r) => r.time === null).map((r) => r.id));
  if (choice.files !== 'none') {
    for (const m of marks) {
      if (!unknown.has(m.doc) || (choice.files === 'images' && m.name === PDF)) continue;
      stay.add(m.key);
      room -= m.size;
    }
  }
  const known = rows.filter((r) => r.time !== null && choice.files !== 'none');
  known.sort((a, b) => Number(b.id === open) - Number(a.id === open) || b.time! - a.time! || (a.id < b.id ? -1 : 1));
  for (const { id, content_rev, files, time } of known) {
    for (const f of files) {
      if (choice.files === 'images' && f.name === PDF) continue;
      plan.total++;
      const key = fileKey(id, f.name);
      const mark = here.get(key);
      const current = !!mark && isCurrent(mark, f, content_rev);
      const size = current ? mark.size : f.size;
      if (!(current && id === open)) {
        if (size !== null && (size > MAX_FILE || size > limit)) {
          plan.large++;
          continue;
        }
        // Without a size, nobody can say if it fits. The server finds it out, and that is new content.
        if (size === null) {
          if (mark) {
            stay.add(key);
            room -= mark.size;
          }
          continue;
        }
        if (size > room) {
          plan.left++;
          continue;
        }
      }
      room -= size!;
      if (current) {
        stay.add(key);
        plan.have++;
        plan.bytes += size!;
      } else {
        // The one from before is better than nothing until the new one takes its place.
        if (mark) stay.add(key);
        plan.fetch.push({ key, doc: id, name: f.name, size: size!, hash: f.hash, rev: content_rev, time: time! });
      }
    }
  }
  // The large ones last, so that they do not hold up the others. The order of the documents stays among files of the same size.
  plan.fetch.sort((a, b) => a.size - b.size);
  plan.remove = marks.filter((m) => !stay.has(m.key)).map((m) => m.key);
  return plan;
}

// ---------------------------------------------------------------- fetching

/** How many files come at the same time, and only as long as they are small together. A large file comes alone. */
const TOGETHER = 4;
const SMALL = 4 * MB;

/** What became of a file that did not come. */
export interface Tried {
  times: number;
  /** Not before this time. Never for one that the server does not have. */
  at: number;
}

/** A new version of a file is another file. */
export const jobKey = (job: Pick<FileJob, 'key' | 'rev'>) => `${job.key}@${job.rev}`;

/** The files that come next, without those that have to wait. Empty if all of them wait. */
export function nextGroup(jobs: FileJob[], tried: ReadonlyMap<string, Tried>, now: number): FileJob[] {
  const group: FileJob[] = [];
  let size = 0;
  for (const job of jobs) {
    if ((tried.get(jobKey(job))?.at ?? 0) > now) continue;
    if (group.length && size + job.size > SMALL) break;
    group.push(job);
    size += job.size;
    if (group.length === TOGETHER) break;
  }
  return group;
}

const FIRST_WAIT = 30_000;
/** So often, and then not again until the user asks for a sync or the app starts again: a large file costs much each time. */
const TRIES = 5;
export const NEVER = Infinity;

/** After a failure. `status` is that of the answer, or 0 if none came. What the server refuses once, it refuses again. */
export function afterFailure(before: Tried | undefined, status: number, now: number): Tried {
  const times = (before?.times ?? 0) + 1;
  const final = times >= TRIES || (status >= 400 && status < 500 && status !== 408 && status !== 429);
  return { times, at: final ? NEVER : now + FIRST_WAIT * 2 ** (times - 1) };
}

/** When the first of these can be tried again, or null if none ever. */
export function nextTry(jobs: FileJob[], tried: ReadonlyMap<string, Tried>): number | null {
  const first = Math.min(...jobs.map((j) => tried.get(jobKey(j))?.at ?? 0));
  return Number.isFinite(first) ? first : null;
}

// ---------------------------------------------------------------- space

/** If a file of this size fits on the device, with room for what counts more. A browser that does not say gets the file. */
export function hasRoom(estimate: { quota?: number; usage?: number } | null | undefined, size: number): boolean {
  return estimate?.quota === undefined || estimate.usage === undefined || estimate.quota - estimate.usage >= size + RESERVE;
}

/** The files that go when the device is full: those of the documents that the user has not touched for the longest time. */
export function toFree(marks: FileMark[], open: string | null, bytes = FREE_AT_ONCE): string[] {
  const keys: string[] = [];
  for (const m of marks.filter((m) => m.doc !== open).sort((a, b) => a.time - b.time)) {
    if (bytes <= 0) break;
    keys.push(m.key);
    bytes -= m.size;
  }
  return keys;
}

const PASSES = 3;

/**
 * Writes something that counts more than a file: a change of the user, a note, the rows of a sync. If the device is full, some
 * files go, and it tries again. `free` gives false when there is none left to delete. A browser can need a moment to give the
 * space back, so `wait` comes in between. After three times it is not the files that take the space, and the rest of them stays.
 */
export async function withRoom<T>(write: () => Promise<T>, isFull: (e: unknown) => boolean, free: () => Promise<boolean>, wait: () => Promise<void>): Promise<T> {
  for (let passes = 0; ; passes++) {
    try {
      return await write();
    } catch (e) {
      if (!isFull(e) || passes === PASSES || !(await free())) throw e;
      await wait();
    }
  }
}

// ---------------------------------------------------------------- reading

/** The content of a file. */
export interface Content {
  bytes: ArrayBuffer;
  type: string;
}

/** Where the content of a file can come from. */
export interface FileSources {
  /** The one on this device. `file` is what the document has on the server, for its `content_rev`. */
  find(): Promise<{ blob: Blob; mark: FileMark; file: DocumentFile | undefined; content_rev: number | null } | null>;
  /** Null: nobody can ask the server. */
  server: ((signal: AbortSignal) => Promise<Content>) | null;
  /** The browser has lost the content and kept the entry. */
  drop(): void;
  /** The server gave it. `replace`: the browser could not read the one on this device. This has to copy the bytes at once. */
  arrived(content: Content, replace: boolean): void;
}

/** So long the browser may take to find a file before the server is asked too. */
const FIND = 1000;
/** After that, a file that was found gets a second for each so many bytes, so that a download seldom starts for nothing. */
const FAST = 20 * MB;
/** The same without a server. Then there is nobody else, so only a browser that does not answer at all ends it. */
const FIND_ALONE = 10_000;
const SLOW = MB;

const orNull = <T>(work: Promise<T>, ms: number) => {
  let clock: ReturnType<typeof setTimeout>;
  const late = new Promise<null>((go) => (clock = setTimeout(() => go(null), ms)));
  return Promise.race([work, late]).finally(() => clearTimeout(clock));
};

/** What came of a look at this device. `lost`: it has the wrong length. `unreadable`: the browser gave an error, which can be over soon. */
type Local = Content | 'none' | 'lost' | 'unreadable';
const isContent = (local: Local | null): local is Content => typeof local === 'object' && local !== null;

/** Reads the file on this device to its end, because a browser can lose the content of a file and still have its entry. */
function readKept(src: FileSources, content_rev: number | null) {
  const found = src.find().then(
    (f) => (f && (content_rev === null || isCurrent(f.mark, f.content_rev === content_rev ? f.file : undefined, content_rev)) ? f : null),
    () => null,
  );
  const read = async (): Promise<Local> => {
    const f = await found;
    if (!f) return 'none';
    let bytes: ArrayBuffer;
    try {
      bytes = await f.blob.arrayBuffer();
    } catch {
      return 'unreadable';
    }
    if (bytes.byteLength === f.mark.size) return { bytes, type: f.blob.type };
    src.drop();
    return 'lost';
  };
  const end = read();
  /** The end, or null if it takes too long: `find` for the search, and then a second for each `speed` bytes. */
  const within = async (find: number, speed: number) => {
    const f = await orNull(found.then((file) => ({ size: file?.mark.size ?? 0 })), find);
    return f && orNull(end, find + (f.size / speed) * 1000);
  };
  return { found, end, within };
}

/** An answer of Margin about this file. Anything else means that the server is not there. */
const isRefusal = (e: unknown) => {
  const { status = 0 } = (e ?? {}) as { status?: number };
  return status >= 400 && status < 500;
};

/**
 * The content of a file: the one on this device first, because it is there at once. If that takes long, the server is asked
 * beside it, and what ends first counts. `content_rev` is that of the document on the screen: an older file is only good if the
 * server is not there. Null takes what there is, which is right for an image, whose name says what is in it.
 *
 * `missing`: it is not on this device, and there is no server. `unread`: it is here, but the browser does not give it now.
 */
export async function getFile(src: FileSources, content_rev: number | null): Promise<Content | 'missing' | 'unread'> {
  const alone = async () => {
    const local = await readKept(src, null).within(FIND_ALONE, SLOW);
    return isContent(local) ? local : local === null || local === 'unreadable' ? 'unread' : 'missing';
  };
  if (!src.server) return alone();
  const local = readKept(src, content_rev);
  const early = await local.within(FIND, FAST);
  if (isContent(early)) return early;

  let seen: Local | null = early;
  let current = false;
  let over = false;
  local.found.then((f) => (current = !!f));
  const slow = local.end.then((end) => ((seen = end), isContent(end) ? end : new Promise<never>(() => {})));
  const stop = new AbortController();
  const download = src.server(stop.signal).then(
    (content) => {
      // One that is here and only slow stays as it is.
      if (!over && (seen !== null || !current)) src.arrived(content, seen === 'unreadable');
      return content;
    },
    async (e) => {
      if (over || isRefusal(e) || isSessionError(e)) throw e;
      const last = await alone();
      if (last === 'missing') throw e;
      return last;
    },
  );
  try {
    return await Promise.race([download, slow]);
  } finally {
    over = true;
    stop.abort();
  }
}
