/**
 * The words of a text, for the ends of a highlight that the user moves. Pure functions. Offsets are those of `flatText` in
 * `highlight.ts`: UTF-16 units of the text content of the article.
 */

/** The text of an article, and where its blocks begin and end. The text itself often has nothing there: `<td>a</td><td>b</td>`. */
export interface FlatText {
  text: string;
  /** In order, none twice. */
  breaks: number[];
}

/** The offsets of a highlight. */
export interface Span {
  start: number;
  end: number;
}

export type Side = 'start' | 'end';

/** The first number below `count` for which this is true, or `count`. It must stay true after that. */
function first(count: number, isTrue: (i: number) => boolean): number {
  let [low, high] = [0, count];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (isTrue(middle)) high = middle;
    else low = middle + 1;
  }
  return low;
}

/** The words of a part of the text as people read it: on one line, with one space between two blocks. */
export function textOf({ text, breaks }: FlatText, { start, end }: Span): string {
  let [out, at] = ['', start];
  for (let i = first(breaks.length, (i) => breaks[i] > start); breaks[i] < end; i++) {
    out += `${text.slice(at, breaks[i])} `;
    at = breaks[i];
  }
  return (out + text.slice(at, end)).replace(/\s+/g, ' ').trim();
}

let segmenter: Intl.Segmenter | null | undefined;
/** Knows the words of Thai, Chinese or Japanese too. Null in a browser without it: then only spaces divide words. */
const words = () => (segmenter === undefined ? (segmenter = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity: 'word' }) : null) : segmenter);

/** A bracket or a quotation mark that belongs to the word after it. */
const OPENS = /^[\p{Ps}\p{Pi}]/u;

/** The words in a piece of text, each with the signs that touch it: `(so`, `end.` No word has white space in it. */
export function wordsIn(text: string, split = words()): Span[] {
  if (!split) return [...text.matchAll(/\S+/g)].map((m) => ({ start: m.index, end: m.index + m[0].length }));
  const out: Span[] = [];
  let open: (Span & { word: boolean }) | null = null;
  const close = () => {
    if (open) out.push({ start: open.start, end: open.end });
    open = null;
  };
  for (const { segment, index, isWordLike } of split.segment(text)) {
    if (!segment.trim()) {
      close();
      continue;
    }
    // Two words that touch, as in Japanese.
    if ((open as (Span & { word: boolean }) | null)?.word && (isWordLike || OPENS.test(segment))) close();
    const from: Span & { word: boolean } = open ?? { start: index, end: index, word: false };
    open = { start: from.start, end: index + segment.length, word: from.word || !!isWordLike };
  }
  close();
  return out;
}

let characters: Intl.Segmenter | null | undefined;
const graphemes = () => (characters === undefined ? (characters = typeof Intl.Segmenter === 'function' ? new Intl.Segmenter(undefined, { granularity: 'grapheme' }) : null) : characters);

/** The character around a place, which can be many units: a letter with its accents, or a family of emoji. Without the segmenter, only the two halves of one stay together. */
export function characterAt(text: string, at: number, split = graphemes()): Span {
  if (at <= 0 || at >= text.length) return { start: at, end: at };
  if (split) {
    const found = split.segment(text).containing(at)!;
    return found.index === at ? { start: at, end: at } : { start: found.index, end: found.index + found.segment.length };
  }
  const halves = /[\udc00-\udfff]/.test(text[at]) && /[\ud800-\udbff]/.test(text[at - 1]);
  return halves ? { start: at - 1, end: at + 1 } : { start: at, end: at };
}

/** Finds the words near a place. Only the blocks that are asked for are divided, because an article can be long. */
export class Words {
  private flat: FlatText;
  private edges: number[];
  private known = new Map<number, Span[]>();

  constructor(flat: FlatText) {
    this.flat = flat;
    this.edges = [0, ...flat.breaks.filter((b) => b > 0 && b < flat.text.length), flat.text.length];
  }

  /** The words of a block, by its number. */
  private block(i: number): Span[] {
    let found = this.known.get(i);
    if (!found) {
      const from = this.edges[i];
      found = wordsIn(this.flat.text.slice(from, this.edges[i + 1])).map((w) => ({ start: from + w.start, end: from + w.end }));
      this.known.set(i, found);
    }
    return found;
  }

  /**
   * The ends of the words that this side can go to, by blocks from the one with `at` on. What is outside of `room` is cut off.
   * `seen`: every place that comes later is at least so far away.
   */
  private *places(at: number, side: Side, room: Span): Generator<{ found: number[]; seen: number }> {
    const count = this.edges.length - 1;
    const here = Math.min(count - 1, Math.max(0, first(count, (i) => this.edges[i + 1] >= at)));
    const inBlock = (i: number) =>
      this.block(i).flatMap((w) => {
        const [start, end] = [Math.max(w.start, room.start), Math.min(w.end, room.end)];
        return start < end ? [side === 'start' ? start : end] : [];
      });
    const seen = (by: number) => Math.min(here - by > 0 ? at - this.edges[here - by] : Infinity, here + by + 1 < count ? this.edges[here + by + 1] - at : Infinity);
    yield { found: inBlock(here), seen: seen(0) };
    for (let by = 1; by < count; by++) {
      const near = [here - by, here + by].filter((i) => i >= 0 && i < count && this.edges[i] < room.end && this.edges[i + 1] > room.start);
      if (!near.length) return;
      yield { found: near.flatMap(inBlock), seen: seen(by) };
    }
  }

  /**
   * Where a side goes that the user pulled to `at`: to the nearest edge of a word. `span` is the highlight. At least a part of a word
   * stays in it, and it does not leave `room`.
   */
  nearest(at: number, side: Side, span: Span, room: Span): number {
    const own = side === 'start' ? { start: room.start, end: span.end } : { start: span.start, end: room.end };
    at = Math.min(own.end, Math.max(own.start, at));
    let best: number | null = null;
    for (const { found, seen } of this.places(at, side, own)) {
      for (const p of found) if (best === null || Math.abs(p - at) < Math.abs(best - at)) best = p;
      if (best !== null && Math.abs(best - at) <= seen) break;
    }
    return best ?? span[side];
  }

  /** The side one word further on (`by` 1) or back (-1). It stays where it is if there is none. */
  step(side: Side, by: 1 | -1, span: Span, room: Span): number {
    const own = side === 'start' ? { start: room.start, end: span.end } : { start: span.start, end: room.end };
    for (const { found } of this.places(span[side], side, own)) {
      const there = found.filter((p) => (by > 0 ? p > span[side] : p < span[side]));
      if (there.length) return by > 0 ? Math.min(...there) : Math.max(...there);
    }
    return span[side];
  }

  /** The character that this place is in, as people see it. Between two of them, it is the empty span there. */
  private character(at: number): Span {
    const i = Math.max(0, first(this.edges.length, (i) => this.edges[i] > at) - 1);
    const from = this.edges[i];
    const found = characterAt(this.flat.text.slice(from, this.edges[i + 1] ?? from), at - from);
    return { start: from + found.start, end: from + found.end };
  }

  /** The same place without white space at the edge, for a side that goes by characters. */
  exact(at: number, side: Side, span: Span, room: Span): number {
    const { text } = this.flat;
    if (side === 'start') {
      at = Math.max(room.start, Math.min(at, span.end - 1));
      while (at < span.end - 1 && !text[at].trim()) at++;
      at = Math.max(room.start, this.character(at).start);
    } else {
      at = Math.min(room.end, Math.max(at, span.start + 1));
      while (at > span.start + 1 && !text[at - 1].trim()) at--;
      at = Math.min(room.end, this.character(at).end);
    }
    return at;
  }
}

/**
 * How far a highlight can go: to the next highlight on each side. A new highlight takes in those that it touches, but the change of a
 * range must not delete another one with its note. One that lies over this one already does not count.
 */
export function roomFor(span: Span, others: readonly Span[], length: number): Span {
  const room = { start: 0, end: length };
  for (const o of others) {
    if (o.start >= o.end) continue;
    if (o.end <= span.start) room.start = Math.max(room.start, o.end);
    else if (o.start >= span.end) room.end = Math.min(room.end, o.start);
  }
  return room;
}

/**
 * The range that an undo gives back. `now` is the range after the change. A highlight that was made since then in the part that comes
 * back keeps its place: the range stops there. Null if nothing of the old range can come back.
 */
export function rangeBack({ text }: Pick<FlatText, 'text'>, before: Span, now: Span, others: readonly Span[]): Span | null {
  const stays = { start: Math.max(before.start, now.start), end: Math.min(before.end, now.end) };
  const lies = (o: Span, on: Span) => o.start < o.end && o.start < on.end && o.end > on.start;
  let { start, end } = before;
  if (stays.start >= stays.end) {
    if (others.some((o) => lies(o, before))) return null;
  } else {
    for (const o of others) {
      // One that lies over what stays did so before the undo.
      if (!lies(o, before) || lies(o, stays)) continue;
      if (o.start >= stays.end) end = Math.min(end, o.start);
      else start = Math.max(start, o.end);
    }
    while (end > stays.end && !text[end - 1]?.trim()) end--;
    while (start < stays.start && !text[start]?.trim()) start++;
  }
  return start === now.start && end === now.end ? null : { start, end };
}
