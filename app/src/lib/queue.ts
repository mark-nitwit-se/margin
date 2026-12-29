import { isConflict, type Draft } from './drafts.ts';
import { fieldsOf } from './filter.ts';
import { byCodePoint, type Library } from './lists.ts';
import type { Doc, Frequency, Highlight, ListParams, Location, Metadata } from './types';

/**
 * The changes that wait on this device until the server is there again: what goes in, what the lists show in the meantime,
 * which requests they become, and what happens with each answer. Pure functions. `copy.ts` keeps the queue in the local copy,
 * and `sync.svelte.ts` says when it is sent. `docs/DECISIONS.md` has the rule for each kind.
 *
 * - An entry has only what the user changed, never a whole row. So a field that another device changed stays.
 * - Every request here is safe to send twice, because an answer can get lost.
 * - Changes of the same thing become one entry, and a change that was taken back leaves none. That stops when an entry is
 *   `tried`: the server can have it, so from then on the last word of the user has to be sent, whatever it is.
 * - The order is that in which the user made the changes, also if one of them comes in late because its own request failed.
 * - Tags are sent as what the user added and removed, so nobody has to know the others.
 * - An entry that was `sent` stays until a sync brought its rows, so that the lists do not go back for a moment.
 */

/** What goes to the server for a new highlight. */
export interface NewHighlight {
  text: string;
  start_offset: number;
  end_offset: number;
  page?: number;
  text_page?: number;
  /** The address of an image. The range is empty then. */
  image?: string;
  note?: string;
  color?: string;
  tags?: string[];
  /** How often the daily review shows it. */
  review?: Frequency;
  feed_text?: boolean;
  content_rev?: number;
}

/**
 * Which text the reader shows, for a change that means nothing in another one. The server refuses an offset and leaves out a reading
 * progress if another text has taken its place since then.
 */
export interface ShownText {
  /** The text of a feed item, and not its full article. */
  feed_text: boolean;
  /** `content_rev` of the document whose text it is. Missing with a server from before it. */
  content_rev?: number;
}

/** The row of a new highlight, from the time when the user made it until the one of the server is here. */
export const rowOfNew = (id: string, docId: string, { text, note, color, tags, start_offset, end_offset, page, text_page, image, review }: NewHighlight, at: string): Highlight => ({
  id,
  doc_id: docId,
  text,
  note: note ?? null,
  color: color ?? 'yellow',
  tags: cleanTags(tags ?? []),
  start_offset,
  end_offset,
  page: page ?? null,
  text_page: text_page ?? null,
  image: image ?? null,
  review: storedReview(review),
  created_at: at,
  updated_at: at,
});

/** Where a highlight of text is, with its words. All of it goes to the server together. */
export interface MarkRange {
  start_offset: number;
  end_offset: number;
  text: string;
  text_page?: number;
}

/** What the user changes in a highlight. `content_rev` goes with the range, as in `ShownText`. */
export interface MarkChange {
  color?: string;
  tags?: string[];
  range?: MarkRange;
  content_rev?: number;
  review?: Frequency;
}

/** A highlight with a change of the user in it. A range without a page of the PDF text takes the page away. */
export const rowOfChanged = (h: Highlight, { range, review, content_rev: _, ...values }: MarkChange, at: string): Highlight => ({
  ...h,
  ...values,
  ...(review && { review: storedReview(review) }),
  ...(range && { text_page: null, ...range }),
  updated_at: at,
});

/** The range that a highlight has now. */
export const markRange = ({ start_offset, end_offset, text, text_page }: Pick<Highlight, 'start_offset' | 'end_offset' | 'text' | 'text_page'>): MarkRange => ({
  start_offset,
  end_offset,
  text,
  ...(text_page != null && { text_page }),
});

export const frequencyOf = (h: Pick<Highlight, 'review'>): Frequency => h.review ?? 'normal';
/**
 * The frequency of a highlight that takes the place of others. "Never" was said about one text, so the new one has it only if all had
 * it. Else the first of the others counts.
 */
export function mergedReview(old: Pick<Highlight, 'review'>[]): Frequency | undefined {
  if (!old.length) return undefined;
  const first = old.find((h) => h.review !== 'never') ?? old[0];
  return first.review ?? undefined;
}
/** As a row has it. */
export const storedReview = (review: Frequency | undefined) => (!review || review === 'normal' ? null : review);

const sameRange = (a: MarkRange, b: MarkRange | undefined) => a.start_offset === b?.start_offset && a.end_offset === b.end_offset;

/** `target` is the id of the document or of the highlight. */
export type Change =
  | { kind: 'move'; target: string; to: Location; from: Location }
  | { kind: 'tags'; target: string; add: string[]; remove: string[] }
  /** `found`: the fields that go back to what Margin found, for an undo. `before` is what the user saw. */
  | { kind: 'metadata'; target: string; set: Partial<Metadata>; found: string[]; before: { values: Partial<Metadata>; edited: string[] } }
  | { kind: 'trash'; target: string; trashed: boolean }
  /** There is at most one entry for each value of `seen`. It has all the documents. */
  | { kind: 'seen'; target: ''; ids: string[]; seen: boolean }
  /** `replaces`: the highlights that it was merged from. They are deleted by changes of their own, but only if this one works. */
  | { kind: 'highlight'; target: string; doc: string; body: NewHighlight; replaces?: string[] }
  /**
   * `from`, `fromRange` and `fromReview` are what the user saw. Those of the range and the review are missing in a queue of an older version.
   * `content_rev` is that of the text that `range` is about.
   */
  | { kind: 'mark'; target: string; doc: string; quote: string; color?: string; from?: string; add: string[]; remove: string[]; range?: MarkRange; fromRange?: MarkRange; content_rev?: number; review?: Frequency; fromReview?: Frequency }
  | { kind: 'unmark'; target: string; doc: string };

export type Queued = Change & {
  id: string;
  /** When the user did it. */
  at: string;
  /** The title of the document, for when the document is gone. */
  title: string;
  /** It was sent, and maybe the server has it. */
  tried?: boolean;
  /** The server has it. */
  sent?: boolean;
  /** It did not get through, although the server was there. */
  failed?: Failure;
};

export interface Failure {
  times: number;
  /** When it failed first, and when it is sent again. In milliseconds. */
  since: number;
  again: number;
  /** Something else got through since then, so it is this change and not the server. */
  others?: boolean;
  /** The last error, for the user. */
  why: string;
}

/** A change that did not work, in words, with all that the user needs to do it again. */
export interface Problem {
  id: string;
  text: string;
  quote?: string;
  note?: string;
  /** What the user wanted, as pairs of a name and a value. */
  values?: [string, string][];
}

/** The document that a change is about. None for `seen`, which is about many. */
export const documentOf = (c: Change): string => ('doc' in c ? c.doc : c.target);

/** All documents that a change is about. */
const documentsOf = (c: Change): string[] => (c.kind === 'seen' ? c.ids : [documentOf(c)]);

/** True if two changes are about the same document. */
export function sameDocument(a: Change, b: Change): boolean {
  const [few, many] = [documentsOf(a), documentsOf(b)].sort((x, y) => x.length - y.length);
  const ids = new Set(many);
  return few.some((id) => ids.has(id));
}

export const waiting = (queue: Queued[]) => queue.filter((e) => !e.sent);

/**
 * The time of a change that the user makes now. It decides which of two changes is the newer one, so it always grows, also when
 * the clock of the device is set back. `last` is the one before, in milliseconds.
 */
export const nextTime = (now: number, last: number, queue: Queued[]) => queue.reduce((t, e) => Math.max(t, (Date.parse(e.at) || 0) + 1), Math.max(now, last + 1));

// ---------------------------------------------------------------- what has to go before an action

type Kind = Change['kind'];

/** The changes that an action has to wait for: those of these kinds, about these documents. Without a part, it is all of them. */
export interface Scope {
  kinds?: Kind[];
  ids?: string[];
}

export function inScope(c: Change, { kinds, ids }: Scope): boolean {
  return (!kinds || kinds.includes(c.kind)) && (!ids || documentsOf(c).some((id) => ids.includes(id)));
}

const METADATA_FIELDS = ['title', 'author', 'site', 'excerpt', 'published'];
/** The fields of a filter that no change in the queue touches. */
const FIXED = ['url', 'domain', 'type', 'category', 'status', 'words', 'progress', 'furthest', 'saved', 'import', 'note', 'shared', 'topic', 'kind', 'language', 'problem', 'organized', 'organize_version'];

function kindsOfField(field: string): Kind[] | null {
  if (METADATA_FIELDS.includes(field)) return ['metadata'];
  if (FIXED.includes(field)) return [];
  if (field === 'tag') return ['tags'];
  if (field === 'highlights') return ['highlight', 'unmark'];
  return ['location', 'seen', 'feed'].includes(field) ? ['move', 'seen'] : null;
}

/** The changes that can change which documents a list has. Every parameter of `list_condition` in `lists.rs` is in here. */
export function scopeOfList(p: ListParams): Scope {
  // A document in the Trash is in no list but that one.
  const kinds: Kind[] = ['trash'];
  if (p.location && p.location !== 'trash') kinds.push('move');
  if (p.tag) kinds.push('tags');
  if (p.seen !== undefined) kinds.push('seen', 'move');
  // A search looks in the title, the author and the text.
  if (p.q) kinds.push('metadata');
  if (p.filter) {
    const fields = fieldsOf(p.filter)?.map(kindsOfField) ?? [null];
    // Such as the time of the last change.
    if (fields.includes(null)) return {};
    kinds.push(...fields.flatMap((f) => f ?? []));
  }
  return { kinds };
}

/** The changes that a bulk action would mix with: an older one that is sent after it would win. */
export function scopeOfBulk(select: { list: ListParams } | { ids: string[] }, action: object): Scope {
  const own: Kind[] = 'move' in action || 'seen' in action ? ['move', 'seen'] : 'add_tag' in action || 'remove_tag' in action ? ['tags'] : [];
  if ('ids' in select) return { ids: select.ids, kinds: ['trash', ...own] };
  const { kinds } = scopeOfList(select.list);
  return kinds ? { kinds: [...kinds, ...own] } : {};
}

/** The changes that wait in this scope, and those that have to go before them. */
export function before(queue: Queued[], scope: Scope): Queued[] {
  const all = inOrder(waiting(queue));
  const found = new Set(all.filter((e) => inScope(e, scope)));
  for (const e of [...all].reverse()) if (found.has(e)) for (const other of all.slice(0, all.indexOf(e))) if (needs(e, other)) found.add(other);
  return all.filter((e) => found.has(e));
}

// ---------------------------------------------------------------- tags

/** The tags as the server stores them: `clean_tags` in `db.rs`. */
export function cleanTags(tags: string[]): string[] {
  const clean = tags.map((t) => Array.from(t.trim().toLowerCase()).slice(0, 500).join('')).filter(Boolean);
  return [...new Set(clean)].sort(byCodePoint);
}

/** What the user added and removed, from the tags that they saw. */
export function tagChange(from: string[], to: string[]): { add: string[]; remove: string[] } {
  const [old, now] = [cleanTags(from), cleanTags(to)];
  return { add: now.filter((t) => !old.includes(t)), remove: old.filter((t) => !now.includes(t)) };
}

export const applyTags = (tags: string[], { add, remove }: { add: string[]; remove: string[] }) => cleanTags([...tags.filter((t) => !remove.includes(t)), ...add]);

type TagEntry = { add: string[]; remove: string[] };

/** Two changes of tags as one. `forget`: the server has nothing of the first, so a tag that came and went leaves nothing. */
function joinTags(first: TagEntry, next: TagEntry, forget: boolean): TagEntry {
  const join = (mine: 'add' | 'remove', other: 'add' | 'remove') => [
    ...first[mine].filter((t) => !next[other].includes(t)),
    ...next[mine].filter((t) => !first[mine].includes(t) && !(forget && first[other].includes(t))),
  ];
  return { add: join('add', 'remove'), remove: join('remove', 'add') };
}

// ---------------------------------------------------------------- what goes in

type More = { id: string; at: string; title: string; tried?: boolean; sent?: boolean; failed?: Failure };

/**
 * Adds a change. `tried` says that the server can have it already, because its answer did not come. Such a change can be older
 * than others that wait: `at` is when the user made it. Then those are put on top of it again, so that they win.
 */
export function enqueue(queue: Queued[], change: Change, more: More): Queued[] {
  const isNewer = (e: Queued) => Date.parse(e.at) > Date.parse(more.at) && sameDocument(e, change);
  if (!queue.some(isNewer)) return join(queue, change, more);
  return queue.filter(isNewer).reduce(
    (q, e) => {
      const { id, at, title, tried, sent, failed } = e;
      const next = join(q, e, { id, at, title, tried, ...(sent && { sent }), ...(failed && { failed }) });
      // The older one can arrive after it, so the server has to hear this one again.
      const joined = q.some((x) => x.kind === e.kind && x.target === e.target);
      return joined ? next.map((x) => (x.id === e.id ? { ...x, tried: true, sent: undefined } : x)) : next;
    },
    join(queue.filter((e) => !isNewer(e)), change, more),
  );
}

function join(queue: Queued[], change: Change, more: More): Queued[] {
  const same = queue.find((e) => e.kind === change.kind && (e.kind === 'seen' ? e.seen === (change as typeof e).seen : e.target === change.target));
  const { tried: _, ...rest } = more;
  const tried = !!more.tried || !!same?.tried;
  /** The server has nothing of the entry before, so this change can take it back. */
  const open = !!same && !tried;
  /** The last change goes to the end, because a highlight has to be there before the ones that it replaces go away. */
  const put = (c: (Change & { tried?: boolean }) | null, others = queue.filter((e) => e !== same)): Queued[] => (c ? [...others, { ...c, ...rest, ...(tried && { tried }) }] : others);

  switch (change.kind) {
    case 'move': {
      const from = same?.kind === 'move' ? same.from : change.from;
      // A move makes a document seen, so "not seen" from before counts no more. If the server can have that, the move has to be
      // sent, also when the user takes it back.
      const unseen = queue.some((e) => e.kind === 'seen' && !e.seen && e.tried && e.ids.includes(change.target));
      const next = open && !unseen && change.to === from ? null : { ...change, from, ...(unseen && { tried: true }) };
      return put(next, withoutSeen(queue.filter((e) => e !== same), [change.target], false));
    }
    case 'tags': {
      const joined = same?.kind === 'tags' ? joinTags(same, change, open) : change;
      return put(joined.add.length + joined.remove.length ? { ...change, add: joined.add, remove: joined.remove } : null);
    }
    case 'metadata': {
      const old = same?.kind === 'metadata' ? same : null;
      const before = { values: { ...change.before.values, ...old?.before.values }, edited: old?.before.edited ?? change.before.edited };
      const set = { ...old?.set, ...change.set };
      let found = [...(old?.found ?? []).filter((f) => !(f in change.set)), ...change.found];
      if (open) {
        for (const f of Object.keys(set) as (keyof Metadata)[]) {
          if (!(f in before.values) || (set[f] ?? '') !== (before.values[f] ?? '') || found.includes(f) === before.edited.includes(f)) continue;
          delete set[f];
          found = found.filter((x) => x !== f);
        }
      }
      return put(Object.keys(set).length ? { ...change, set, found, before } : null);
    }
    case 'trash':
      return put(open && same.kind === 'trash' && same.trashed !== change.trashed ? null : change);
    case 'seen': {
      const opposite = queue.find((e) => e.kind === 'seen' && e.seen !== change.seen);
      const moved = new Set(queue.filter((e) => e.kind === 'move').map((e) => e.target));
      // Seen and not seen again leaves nothing, unless a move makes the document seen.
      const back = opposite?.kind === 'seen' && !opposite.tried ? opposite.ids.filter((id) => change.ids.includes(id) && (change.seen || !moved.has(id))) : [];
      const ids = new Set([...(same?.kind === 'seen' ? same.ids : []), ...change.ids.filter((id) => !back.includes(id))]);
      // The server can have the opposite, so it has to hear this whatever comes next.
      const told = opposite?.kind === 'seen' && opposite.tried && opposite.ids.some((id) => change.ids.includes(id));
      return put(ids.size ? { ...change, ids: [...ids], ...(told && { tried: true }) } : null, withoutSeen(queue.filter((e) => e !== same), change.ids, !change.seen));
    }
    case 'highlight':
      return put(change);
    case 'mark': {
      // It is deleted already, so there is nothing to change any more.
      if (queue.some((e) => e.kind === 'unmark' && e.target === change.target)) return queue;
      const made = queue.find((e) => e.kind === 'highlight' && e.target === change.target);
      if (made?.kind === 'highlight' && !made.tried && !more.tried) {
        const body = { ...made.body, ...(change.color !== undefined && { color: change.color }), tags: applyTags(made.body.tags ?? [], change), ...(change.review !== undefined && { review: change.review }), ...(change.range && { text_page: undefined, ...change.range, ...(change.content_rev !== undefined && { content_rev: change.content_rev }) }) };
        // A new id, because another tab can be about to send the entry as it was.
        return queue.map((e) => (e === made ? { ...made, body, id: more.id } : e));
      }
      const old = same?.kind === 'mark' ? same : null;
      const tags = old ? joinTags(old, change, open) : change;
      const next = { ...change, add: tags.add, remove: tags.remove, color: change.color ?? old?.color, from: old?.from ?? change.from };
      if (open && next.color === next.from) next.color = undefined;
      const range = change.range ?? old?.range;
      const fromRange = old?.fromRange ?? change.fromRange;
      const content_rev = change.range ? change.content_rev : old?.content_rev;
      // The words of the highlight before all of this, so that the user knows which one it is.
      if (old?.range) next.quote = old.quote;
      delete next.range;
      delete next.fromRange;
      delete next.content_rev;
      if (range && !(open && sameRange(range, fromRange))) Object.assign(next, { range, fromRange, ...(content_rev !== undefined && { content_rev }) });
      const review = change.review ?? old?.review;
      const fromReview = old?.fromReview ?? change.fromReview;
      delete next.review;
      delete next.fromReview;
      if (review && !(open && review === fromReview)) Object.assign(next, { review, fromReview });
      return put(next.color !== undefined || next.range || next.review || next.add.length + next.remove.length ? next : null);
    }
    case 'unmark': {
      const made = queue.find((e) => e.kind === 'highlight' && e.target === change.target);
      const others = queue.filter((e) => !((e.kind === 'highlight' || e.kind === 'mark' || e.kind === 'unmark') && e.target === change.target));
      return put(made && !made.tried ? null : change, others);
    }
  }
}

/**
 * Adds a change that the server has already, because it went there past the queue. What is shown comes from the rows of the last
 * sync and the queue, so it must be in one of them.
 */
export function record(queue: Queued[], change: Change, more: More): Queued[] {
  // Together with others that wait it is sent once more, which does no harm.
  const joins = queue.some((e) => !e.sent && e.kind === change.kind && (e.kind === 'seen' || e.target === change.target));
  const next = enqueue(queue, change, { ...more, tried: true });
  return joins ? next : next.map((e) => (e.id === more.id ? { ...e, sent: true } : e));
}

/** Takes documents out of the entry for `seen`. */
function withoutSeen(queue: Queued[], ids: string[], seen: boolean): Queued[] {
  return queue.flatMap((e) => {
    if (e.kind !== 'seen' || e.seen !== seen || !e.ids.some((id) => ids.includes(id))) return [e];
    const left = e.ids.filter((id) => !ids.includes(id));
    return left.length ? [{ ...e, ids: left }] : [];
  });
}

function isWebAddress(text: string): boolean {
  if (!/^https?:\/\//i.test(text)) return false;
  try {
    return !!new URL(text);
  } catch {
    return false;
  }
}

/** A day (`2026-01-31`) or a time in RFC 3339, which has an offset. */
function isDate(text: string): boolean {
  const [, day, hour, minute, second] = /^(\d{4}-\d\d-\d\d)(?:[Tt ](\d\d):(\d\d):(\d\d)(?:\.\d+)?(?:[Zz]|[+-]\d\d:\d\d))?$/.exec(text) ?? [];
  if (!day) return false;
  const time = new Date(`${day}T00:00:00Z`);
  // A day that a month does not have becomes one of the next month.
  const exists = !Number.isNaN(time.getTime()) && time.toISOString().startsWith(day);
  return exists && (hour === undefined || (+hour < 24 && +minute < 60 && +second <= 60));
}

/** The names of the metadata for the user, and how many characters each can have. */
const METADATA: Record<keyof Metadata, [string, number]> = {
  title: ['Title', 500],
  author: ['Author', 200],
  site_name: ['Source', 200],
  excerpt: ['Summary from the page', 2000],
  image_url: ['Address of the cover image', 2000],
  published_at: ['Date', 100],
};
/** The same for a value that Margin found, without the address of the cover image. */
const FOUND_MAX = 20_000;

/**
 * Why the server would refuse this metadata, in its own words. The rules are those of `metadata_edits` in `documents.rs`, and
 * `server/src/metadata_cases.json` has the cases for the tests of both.
 */
export function metadataProblem(set: Partial<Metadata>, found: string[] = []): string {
  for (const [field, [name, most]] of Object.entries(METADATA) as [keyof Metadata, [string, number]][]) {
    if (set[field] === undefined) continue;
    const value = set[field].trim();
    if (!value && field === 'title') return 'The title cannot be empty.';
    if (!value) continue;
    const byUser = !found.includes(field);
    const max = byUser || field === 'image_url' ? most : FOUND_MAX;
    if (Array.from(value).length > max) return `The ${name.toLowerCase()} is too long. It can have ${max.toLocaleString('en-US')} characters.`;
    if (field === 'image_url' && !isWebAddress(value)) return 'The address of the cover image must start with http:// or https://.';
    if (field === 'published_at' && byUser && !isDate(value)) return 'This is not a date. Write it as 2026-01-31.';
  }
  return '';
}

// ---------------------------------------------------------------- what the lists show

const later = (a: string, b: string) => (Date.parse(a) > Date.parse(b) ? a : b);

/** The order in which entries are sent: the oldest first, but out of the Trash before all, and into it at the end. The server leaves out documents in the Trash when it marks many as seen. */
export function inOrder(queue: Queued[]): Queued[] {
  const place = (e: Queued) => (e.kind !== 'trash' ? 1 : e.trashed ? 2 : 0);
  return [...queue].sort((a, b) => place(a) - place(b));
}

/** Highlights of any documents with the changes that wait, in their order. Those that are deleted here are left out, and new ones too. */
export function marksWith(highlights: Highlight[], queue: Queued[]): Highlight[] {
  const ids = new Set(highlights.map((h) => h.id));
  return apply({ documents: [], highlights, feeds: [], views: [] }, waiting(queue)).highlights.filter((h) => ids.has(h.id));
}

/**
 * The library with the waiting changes on top. The rows of `library` stay as they are: a row that is different is a new
 * object. A note that waits is there too, if nobody else changed that note. A change of a row that is not here does nothing.
 */
export function apply(library: Library, queue: Queued[], drafts: Iterable<[string, Draft]> = []): Library {
  const [docIds, markIds] = [new Set<string>(), new Set<string>()];
  for (const e of queue) {
    if (e.kind === 'seen') for (const id of e.ids) docIds.add(id);
    else docIds.add(documentOf(e));
    if ('doc' in e) markIds.add(e.target);
  }
  const notes = [...drafts].map(([key, draft]) => ({ highlight: key.startsWith('highlight:'), id: key.slice(key.indexOf(':') + 1), draft }));
  for (const n of notes) (n.highlight ? markIds : docIds).add(n.id);
  if (!docIds.size && !markIds.size) return library;

  const copies = <T extends { id: string }>(rows: T[], ids: Set<string>) => new Map(rows.filter((r) => ids.has(r.id)).map((r) => [r.id, { ...r }]));
  const documents = copies(library.documents, docIds);
  const highlights = copies(library.highlights, markIds);
  const known = new Set(highlights.keys());
  const touch = (d: Doc | undefined, at: string) => d && (d.updated_at = later(d.updated_at, at));

  for (const e of inOrder(queue)) {
    if (e.kind === 'seen') {
      for (const id of e.ids) {
        const d = documents.get(id);
        if (!d || d.seen === e.seen) continue;
        d.seen = e.seen;
        touch(d, e.at);
      }
      continue;
    }
    const d = documents.get(documentOf(e));
    const h = highlights.get(e.target);
    switch (e.kind) {
      case 'move':
        if (d) [d.location, d.seen] = [e.to, true];
        touch(d, e.at);
        break;
      case 'tags':
        if (d) d.tags = applyTags(d.tags, e);
        touch(d, e.at);
        break;
      case 'metadata':
        if (!d) break;
        for (const [f, value] of Object.entries(e.set) as [keyof Metadata, string][]) {
          // Another title is not the one of a job any more.
          if (f === 'title' && d.found_title && value.trim() !== d.title) d.found_title = null;
          // Only the title is never empty.
          d[f] = (value.trim() || null) as string;
          d.edited_fields = [...d.edited_fields.filter((x) => x !== f), ...(e.found.includes(f) ? [] : [f])];
        }
        touch(d, e.at);
        break;
      case 'trash':
        if (d && (d.deleted_at !== null) !== e.trashed) d.deleted_at = e.trashed ? e.at : null;
        break;
      case 'highlight':
        // The row of the server can be here already.
        if (h) break;
        highlights.set(e.target, rowOfNew(e.target, e.doc, e.body, e.at));
        if (d) d.highlight_count++;
        touch(d, e.at);
        break;
      case 'mark':
        if (!h) break;
        if (e.color !== undefined) h.color = e.color;
        h.tags = applyTags(h.tags, e);
        if (e.range) Object.assign(h, { text_page: null, ...e.range });
        if (e.review) h.review = storedReview(e.review);
        h.updated_at = later(h.updated_at, e.at);
        break;
      case 'unmark':
        if (highlights.delete(e.target) && d) d.highlight_count--;
        break;
    }
  }
  for (const { highlight, id, draft } of notes) {
    const row = highlight ? highlights.get(id) : documents.get(id);
    if (row && !isConflict(draft, row.note ?? '')) row.note = draft.text.trim() || null;
  }
  const made = [...highlights.values()].filter((h) => !known.has(h.id));
  return {
    ...library,
    documents: library.documents.map((d) => documents.get(d.id) ?? d),
    highlights: [...library.highlights.flatMap((h) => (known.has(h.id) ? (highlights.get(h.id) ?? []) : h)), ...made],
  };
}

// ---------------------------------------------------------------- sending

export interface QueueRequest {
  method: 'POST' | 'PATCH' | 'DELETE';
  path: string;
  body?: unknown;
}

/** How many documents one request marks as seen. */
const MANY = 1000;

/** The requests of an entry. */
export function requestsOf(e: Queued): QueueRequest[] {
  switch (e.kind) {
    case 'move':
      return [{ method: 'PATCH', path: `/documents/${e.target}`, body: { location: e.to } }];
    case 'tags':
      return [{ method: 'PATCH', path: `/documents/${e.target}`, body: { add_tags: e.add, remove_tags: e.remove } }];
    case 'metadata':
      return [{ method: 'PATCH', path: `/documents/${e.target}`, body: { ...e.set, as_found: e.found } }];
    case 'trash':
      return [e.trashed ? { method: 'DELETE', path: `/documents/${e.target}` } : { method: 'POST', path: `/documents/${e.target}/restore` }];
    case 'seen':
      return Array.from({ length: Math.ceil(e.ids.length / MANY) }, (_, i) => ({
        method: 'POST',
        path: '/documents/bulk',
        body: { select: { ids: e.ids.slice(i * MANY, (i + 1) * MANY) }, action: { seen: e.seen } },
      }));
    case 'highlight':
      return [{ method: 'POST', path: `/documents/${e.doc}/highlights`, body: { ...e.body, id: e.target } }];
    case 'mark':
      return [{ method: 'PATCH', path: `/highlights/${e.target}`, body: { color: e.color, add_tags: e.add, remove_tags: e.remove, ...(e.review && { review: e.review }), ...e.range, ...(e.range && e.content_rev !== undefined && { content_rev: e.content_rev }) } }];
    case 'unmark':
      return [{ method: 'DELETE', path: `/highlights/${e.target}` }];
  }
}

/**
 * What an error means for the entry. `status` 0 is no answer, and an error without a status comes from this device or from an
 * answer that nobody can read.
 * - `done`: the server has what the user wanted.
 * - `stop`: the server is busy or wants a new sign-in, so the others would not get through either.
 * - `unclear`: that depends on whether the server is there. If it is, this counts as `failed`.
 * - `failed`: something is wrong, with this change or with the server. It is tried again, later and later.
 * - `refused`: it would never work.
 */
export function outcome(e: Queued, status: number | undefined): 'done' | 'stop' | 'unclear' | 'failed' | 'refused' {
  if (status === 404 && (e.kind === 'unmark' || (e.kind === 'trash' && e.trashed))) return 'done';
  if (!status) return 'unclear';
  if (status < 400 || status === 401 || status === 408 || status === 429 || status === 503) return 'stop';
  return status >= 500 ? 'failed' : 'refused';
}

const MINUTE = 60_000;
/** A change is given up after so many failures and so much time, if other changes got through in the meantime. */
const GIVE_UP = { times: 5, after: 10 * MINUTE };
/** The same if nothing else got through. Then it is more likely the server, such as one with a full disk. */
const GIVE_UP_ALONE = { times: 20, after: 24 * 60 * MINUTE };
/** So many changes that fail in a row, with none that gets through, are the fault of the server. */
const MOST_IN_A_ROW = 3;

export function givesUp({ times, since, others }: Failure, now: number): boolean {
  const most = others ? GIVE_UP : GIVE_UP_ALONE;
  return times >= most.times && now - since >= most.after;
}

function fail(e: Queued, why: string, now: number): Failure {
  const times = (e.failed?.times ?? 0) + 1;
  return { ...e.failed, times, since: e.failed?.since ?? now, again: now + Math.min(5 * MINUTE, 5000 * 2 ** times), why };
}

const isDue = (e: Queued, now: number) => !e.failed || e.failed.again <= now;

/** The first entry that can be sent now, and those before it that cannot: they failed a moment ago, or need one that did. */
function first(queue: Queued[], now: number): { next?: Queued; held: Queued[] } {
  const held: Queued[] = [];
  for (const e of inOrder(waiting(queue))) {
    if (isDue(e, now) && !held.some((h) => needs(e, h))) return { next: e, held };
    held.push(e);
  }
  return { held };
}

/** In how many milliseconds something can be sent. Null if nothing waits. */
export function nextSend(queue: Queued[], now: number): number | null {
  const { next, held } = first(queue, now);
  if (next) return 0;
  const times = held.flatMap((e) => (isDue(e, now) ? [] : [e.failed!.again - now]));
  return times.length ? Math.min(...times) : null;
}

/** The changes that did not get through more than once, although the server is there. */
export const stuck = (queue: Queued[]) => waiting(queue).filter((e) => (e.failed?.times ?? 0) > 1);

/** The user wants all of it to be sent now, or what something else has to wait for. */
export function atOnce(queue: Queued[], scope: Scope = {}): Queued[] {
  const now = new Set(before(queue, scope));
  return queue.map((e) => (e.failed && now.has(e) ? { ...e, failed: { ...e.failed, again: 0 } } : e));
}

/** Something in this scope waits and can be sent now. */
export const canGo = (queue: Queued[], scope: Scope, now: number) => {
  const first = before(queue, scope);
  return first.length > 0 && nextSend(first, now) === 0;
};

/** True if `e` has to wait until `before` is sent. Most changes of the same document do not depend on each other. */
function needs(e: Queued, before: Queued): boolean {
  if (!sameDocument(e, before)) return false;
  if (e.kind === 'trash' || before.kind === 'trash') return true;
  // Only the highlight itself, and those that it replaces: they go when the new one is there.
  if (before.kind === 'highlight') return (e.kind === 'mark' || e.kind === 'unmark') && (e.target === before.target || !!before.replaces?.includes(e.target));
  // A move makes a document seen.
  return ['move', 'seen'].includes(e.kind) && ['move', 'seen'].includes(before.kind);
}

const PLACES: Record<Location, string> = { inbox: 'Inbox', later: 'Later', shortlist: 'Shortlist', archive: 'Archive', feed: 'Feed' };

/** How the user reads them, also in the menu of a highlight. */
export const FREQUENCIES: Record<Frequency, string> = { normal: 'Normal', often: 'More often', rarely: 'Less often', never: 'Never again' };

const nameOf = (e: Queued) => (e.title ? `"${e.title}"` : 'a document');
const upper = (text: string) => text[0].toUpperCase() + text.slice(1);

/** What the user did, as pairs of a name and a value, so that they can do it again. */
export function valuesOf(e: Queued): [string, string][] {
  const tags = ({ add, remove }: TagEntry): [string, string][] => [
    ...(add.length ? [['Tags added', add.join(', ')] as [string, string]] : []),
    ...(remove.length ? [['Tags removed', remove.join(', ')] as [string, string]] : []),
  ];
  switch (e.kind) {
    case 'move':
      return [['Moved to', PLACES[e.to]]];
    case 'tags':
      return tags(e);
    case 'metadata':
      return (Object.entries(e.set) as [keyof Metadata, string][]).map(([f, value]) => [METADATA[f][0], value.trim() || 'Removed']);
    case 'trash':
      return [[e.trashed ? 'Moved to' : 'Restored from', 'Trash']];
    case 'seen':
      return [[e.seen ? 'Marked as seen' : 'Marked as unseen', `${e.ids.length} ${e.ids.length === 1 ? 'item' : 'items'}`]];
    case 'highlight':
      return [...(e.body.color ? [['Color', e.body.color] as [string, string]] : []), ...tags({ add: e.body.tags ?? [], remove: [] })];
    case 'mark':
      return [...(e.range ? [['New text', e.range.text] as [string, string]] : []), ...(e.color ? [['Color', e.color] as [string, string]] : []), ...(e.review ? [['Daily review', FREQUENCIES[e.review]] as [string, string]] : []), ...tags(e)];
    case 'unmark':
      return [];
  }
}

/** A change that still waits, for the user. */
export function describe(e: Queued): Omit<Problem, 'id'> {
  const quote = e.kind === 'highlight' ? e.body.text : e.kind === 'mark' ? e.quote : undefined;
  const what = { move: 'A move of', tags: 'Tags of', metadata: 'Metadata of', trash: 'A move of', highlight: 'A highlight in', mark: 'A change of a highlight in', unmark: 'The deletion of a highlight in' };
  return { text: e.kind === 'seen' ? 'Items that you marked' : `${what[e.kind]} ${nameOf(e)}`, quote, note: e.kind === 'highlight' ? e.body.note : undefined, values: valuesOf(e) };
}

/** Says what became of a change that the server refused. `note` is a note for a highlight that was lost with it. */
export function problemOf(e: Queued, status: number | undefined, message: string, note?: string): Problem {
  const title = nameOf(e);
  const { id } = e;
  const values = valuesOf(e);
  if (e.kind === 'highlight') {
    const why = status === 404 ? `${title} was deleted on another device.` : status === 409 ? `the text of ${title} changed.` : message;
    return { id, text: `A highlight could not be saved: ${why}`, quote: e.body.text, note: note ?? e.body.note, values };
  }
  if (e.kind === 'mark') return { id, text: status === 404 ? `A highlight that you changed in ${title} was deleted on another device.` : `A highlight in ${title} could not be changed: ${message}`, quote: e.quote, values };
  if (e.kind === 'unmark') return { id, text: `A highlight in ${title} could not be deleted: ${message}` };
  if (e.kind === 'seen') return { id, text: `Items could not be marked as ${e.seen ? 'seen' : 'unseen'}: ${message}`, values };
  return { id, text: status === 404 ? `${upper(title)} was deleted on another device, so your change was not saved.` : `A change of ${title} was not saved: ${message}`, values };
}

/** The queue without a change that will never work, and without what makes no sense without it. */
export function without(queue: Queued[], e: Queued): Queued[] {
  return queue.filter((x) => {
    if (x.id === e.id) return false;
    if (e.kind !== 'highlight' || x.sent) return true;
    // The highlights that it was made of stay, because nothing takes their place.
    return !(x.kind === 'mark' && x.target === e.target) && !(x.kind === 'unmark' && e.replaces?.includes(x.target));
  });
}

/** What the sender needs of the queue. */
export interface QueueStore {
  queue(): Promise<Queued[]>;
  /** Changes the queue in one step, also with other tabs, and gives the new one. */
  change(change: (queue: Queued[]) => Queued[]): Promise<Queued[]>;
  /** The server refused this one, or it was tried for long enough. A note for a highlight that was not made goes with it. */
  refused(e: Queued, status: number | undefined, message: string): Promise<void>;
}

export interface Sending {
  request: (r: QueueRequest) => Promise<unknown>;
  /** Asks if the server is there, after a request without an answer. */
  isThere: () => Promise<boolean>;
  /** False when the user is gone. Asked before each request. */
  mayGo: () => boolean;
  now: () => number;
}

export interface Sent {
  sent: number;
  refused: number;
  /** Why nothing gets through. Changes that failed on their own are not an error: they stay, and `nextSend` says until when. */
  error?: unknown;
}

/** Sends what waits, one entry after the other. Only one tab may run this at a time. */
export async function sendQueue(store: QueueStore, { request, isThere, mayGo, now }: Sending): Promise<Sent> {
  let [sent, refused, inARow] = [0, 0, 0];
  /** `null` takes the entry out. An entry that the user changed in the meantime is another one by now, and stays. */
  const update = (e: Queued, patch: Partial<Queued> | null) => store.change((q) => q.flatMap((x) => (x.id !== e.id ? [x] : patch ? [{ ...x, ...patch } as Queued] : [])));
  for (;;) {
    if (!mayGo()) return { sent, refused };
    const { next: e } = first(await store.queue(), now());
    if (!e) return { sent, refused };
    if (!(await update(e, { tried: true })).some((x) => x.id === e.id)) continue;
    try {
      for (const r of requestsOf(e)) {
        if (!mayGo()) return { sent, refused };
        await request(r);
      }
    } catch (error) {
      const { status, message } = error as { status?: number; message: string };
      let what = outcome(e, status);
      if (what === 'unclear') what = (await isThere()) ? 'failed' : 'stop';
      if (!mayGo() || what === 'stop') return { sent, refused, error };
      const failed = what === 'failed' ? fail(e, message, now()) : undefined;
      if (failed && !givesUp(failed, now())) {
        await update(e, { failed });
        if (++inARow >= MOST_IN_A_ROW) return { sent, refused, error };
        continue;
      }
      if (what !== 'done') {
        // First the words, so that they are not lost if this stops here.
        await store.refused(e, status, message);
        await store.change((q) => without(q, e));
        refused++;
        continue;
      }
    }
    await store.change((q) => q.map((x) => (x.id === e.id ? { ...x, sent: true, failed: undefined } : x.failed && !x.failed.others ? { ...x, failed: { ...x.failed, others: true } } : x)));
    sent++;
    inARow = 0;
  }
}

/** A random UUID. `crypto.randomUUID` is only there with https, and a server at home can have none. */
export function newId(): string {
  const b = crypto.getRandomValues(new Uint8Array(16));
  b[6] = (b[6] & 0x0f) | 0x40;
  b[8] = (b[8] & 0x3f) | 0x80;
  const hex = Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
  return [hex.slice(0, 8), hex.slice(8, 12), hex.slice(12, 16), hex.slice(16, 20), hex.slice(20)].join('-');
}
