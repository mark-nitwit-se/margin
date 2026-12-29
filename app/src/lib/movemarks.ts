import type { Highlight } from './types';
import { textOf, type FlatText, type Span } from './words.ts';

/**
 * Finds the highlights of an article again in a new version of its text, by their words. Pure functions. Offsets are those of `flatText`
 * in `highlight.ts`, and the server stores what comes out of here (`keep` in refetch.rs).
 *
 * - White space does not count: another version can have other line breaks and other blocks.
 * - A highlight that has one place in the new text goes there. If its words are there several times, the text around it says where to
 *   expect it, and the nearest place wins. Those highlights stay in their old order.
 * - A short one, such as "yes", goes only to a place with some of the same text around it. The same few letters somewhere else are likely to be
 *   another sentence, also if the new text has them once.
 * - Two highlights lie over each other only if they did so before.
 * - One without a place is `lost`. The caller must say so, and nothing is moved then.
 */

/** A text, and its images with the address that the stored HTML has. */
export interface MarkedText extends FlatText {
  images: { address: string | null; at: number }[];
}

/** The new place of a highlight, as the server takes it. */
export interface NewPlace {
  id: string;
  /** The range in the old text that this comes from. The server refuses the list if another device has changed it in the meantime. */
  from_start: number;
  from_end: number;
  start_offset: number;
  end_offset: number;
  text: string;
}

export interface Moved {
  places: NewPlace[];
  /** In the order of the text. */
  lost: Highlight[];
}

/** A text without its white space, and where each unit of it is in the text. */
interface Dense {
  text: string;
  at: number[];
  /** The text can be divided before this unit: there is white space, or another block begins. */
  divided: boolean[];
}

function dense({ text, breaks }: FlatText): Dense {
  const out: Dense = { text: '', at: [], divided: [] };
  const parts: string[] = [];
  let [block, last] = [0, 0];
  for (const m of text.matchAll(/\S+/g)) {
    parts.push(m[0]);
    for (let i = m.index; i < m.index + m[0].length; i++) {
      while (breaks[block] <= i) block++;
      out.divided.push(i !== last || (block > 0 && breaks[block - 1] === i));
      out.at.push(i);
      last = i + 1;
    }
  }
  out.text = parts.join('');
  return out;
}

/** The first unit at or after a place in the text. */
function unitAt({ at }: Dense, place: number): number {
  let [low, high] = [0, at.length];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (at[middle] >= place) high = middle;
    else low = middle + 1;
  }
  return low;
}

/** A letter or a digit of a script that has spaces between its words. */
const IN_WORD = /^[^\p{Script=Han}\p{Script=Hiragana}\p{Script=Katakana}\p{Script=Thai}\p{Script=Lao}\p{Script=Khmer}\p{Script=Myanmar}]$/u;
const LETTER = /^[\p{L}\p{N}\p{M}]$/u;
const inWord = (c: string) => LETTER.test(c) && IN_WORD.test(c);

/** This place is inside of a word, such as that before `art` in `part`. */
const cutsWord = (d: Dense, i: number) => i > 0 && i < d.text.length && !d.divided[i] && inWord(d.text[i - 1]) && inWord(d.text[i]);

/** So long is a piece of text that is looked for in both texts, and so far apart are the beginnings of two of them. */
const PIECE = 24;
const APART = 12;

/** A part of the old text that is in the new one too, `shift` units further on. */
type Same = Span & { shift: number };

/** The parts that both texts have, in the order of the old one. Each has a piece in it that the new text has exactly once. */
function common(from: Dense, to: Dense): Same[] {
  const pieces = new Map<string, { old: number; now: number; times: number }>();
  const twice = new Set<string>();
  for (let i = 0; i + PIECE <= from.text.length; i += APART) {
    const piece = from.text.slice(i, i + PIECE);
    if (pieces.has(piece)) twice.add(piece);
    else pieces.set(piece, { old: i, now: 0, times: 0 });
  }
  for (let i = 0; pieces.size && i + PIECE <= to.text.length; i++) {
    const found = pieces.get(to.text.slice(i, i + PIECE));
    if (found) [found.now, found.times] = [i, found.times + 1];
  }
  const out: Same[] = [];
  for (const [piece, { old, now, times }] of pieces) {
    if (times !== 1 || twice.has(piece)) continue;
    const [shift, last] = [now - old, out.at(-1)];
    if (last?.shift === shift && last.end >= old + PIECE) continue;
    let [start, end] = [old, old + PIECE];
    while (start > 0 && start + shift > 0 && from.text[start - 1] === to.text[start + shift - 1]) start--;
    while (end < from.text.length && end + shift < to.text.length && from.text[end] === to.text[end + shift]) end++;
    out.push({ start, end, shift });
  }
  return out;
}

/** Where a part of the old text is likely to be in the new one: with the common part that it is in, or that is nearest. */
function expected(same: Same[], { start, end }: Span): number {
  let best: { shift: number; far: number } | null = null;
  for (const s of same) {
    // Below 0 if it is in there, and the less the more there is around it.
    const far = Math.max(s.start - start, end - s.end);
    if (!best || far < best.far) best = { shift: s.shift, far };
  }
  return start + (best?.shift ?? 0);
}

/** A place in the dense text. `cost` says how far it is from where the highlight is expected. */
type Place = Span & { cost: number };

/** A highlight of text on its way. */
interface Mark {
  h: Highlight;
  old: Span;
  found: Place[];
  place: Place | null;
}

/** The most places that count for one highlight. A single letter can be there thousands of times. */
const MOST = 200;
/**
 * What a place costs that is on the other side of a highlight with only one place, compared to the old text. Not one that is within a
 * `PIECE` of where it is expected: then the text around it says more than the order, which can be another one now.
 */
const OTHER_ORDER = 1000;

/** Below this many letters the words alone do not say that it is the same place, and so many of the letters around them must be the same. */
const SHORT = 12;
const AROUND = 8;

/** The text next to both places is the same: `AROUND` letters, before and after together. Or both are at the same end of their texts. */
function sameAround(from: Dense, to: Dense, old: Span, now: Span): boolean {
  let same = 0;
  for (const [a, b, step] of [[old.start - 1, now.start - 1, -1], [old.end, now.end, 1]]) {
    for (let i = 0; i < AROUND; i++) {
      const [x, y] = [from.text[a + i * step], to.text[b + i * step]];
      if (x === undefined && y === undefined) return true;
      if (x !== y) break;
      same++;
    }
  }
  return same >= AROUND;
}

/** Every place of these words, the nearest first. */
function places(from: Dense, to: Dense, old: Span, words: string, expect: number): Place[] {
  const found: Place[] = [];
  if (!words) return found;
  // An end that was at the edge of a word stays at one.
  const whole = { start: !cutsWord(from, old.start), end: !cutsWord(from, old.end) };
  // One from an import can have another range than its words, and then the text around that says nothing.
  const unsure = words.length < SHORT && from.text.slice(old.start, old.end) === words;
  for (let i = to.text.indexOf(words); i >= 0; i = to.text.indexOf(words, i + 1)) {
    const end = i + words.length;
    if ((whole.start && cutsWord(to, i)) || (whole.end && cutsWord(to, end))) continue;
    if (unsure && !sameAround(from, to, old, { start: i, end })) continue;
    found.push({ start: i, end, cost: Math.abs(i - expect) });
  }
  return found.sort((a, b) => a.cost - b.cost).slice(0, MOST);
}

const overlap = (a: Span, b: Span) => a.start < b.end && b.start < a.end;
/** Two highlights would lie over each other that did not before. */
const collide = (a: Mark, place: Span, b: Mark) => !!b.place && overlap(place, b.place) && !overlap(a.old, b.old);

/** Gives these highlights, which are in order, places in the same order: as many as possible, and as near as possible. */
function inOrder(marks: Mark[]) {
  interface State {
    end: number;
    count: number;
    cost: number;
    before: State | null;
    mark: Mark | null;
    place: Place | null;
  }
  const better = (a: State, b: State) => a.count > b.count || (a.count === b.count && a.cost < b.cost);
  // By their end. Each one is better than all before it, or it would be of no use.
  const states: State[] = [{ end: 0, count: 0, cost: 0, before: null, mark: null, place: null }];
  /** How many of them end here or before. It is never 0, because of the first one. */
  const endingBy = (place: number) => {
    let [low, high] = [0, states.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (states[middle].end <= place) low = middle + 1;
      else high = middle;
    }
    return low;
  };
  for (const mark of marks) {
    // All of them first, so that no state has this highlight twice.
    const next = mark.found.map((place): State => {
      const before = states[endingBy(place.start) - 1];
      return { end: place.end, count: before.count + 1, cost: before.cost + place.cost, before, mark, place };
    });
    for (const s of next) {
      let at = endingBy(s.end);
      if (!better(s, states[at - 1])) continue;
      if (states[at - 1].end === s.end) at--;
      let worse = at;
      while (worse < states.length && !better(states[worse], s)) worse++;
      states.splice(at, worse - at, s);
    }
  }
  for (let s: State | null = states.at(-1)!; s; s = s.before) if (s.mark) s.mark.place = s.place;
}

function moveText(from: Dense, to: Dense, same: Same[], highlights: Highlight[]): Mark[] {
  const marks = highlights
    .map((h): Mark => {
      const old = { start: unitAt(from, h.start_offset), end: unitAt(from, h.end_offset) };
      return { h, old, found: places(from, to, old, h.text.replace(/\s+/g, ''), expected(same, old)), place: null };
    })
    .sort((a, b) => a.old.start - b.old.start || a.old.end - b.old.end);
  const sure = marks.filter((m) => m.found.length === 1);
  for (const m of sure) if (!sure.some((other) => collide(m, m.found[0], other))) m.place = m.found[0];
  const others = marks.filter((m) => m.found.length > 1);
  const fixed = sure.filter((m) => m.place);
  for (const m of others) {
    m.found = m.found
      .filter((p) => !fixed.some((f) => collide(m, p, f)))
      .map((p) => {
        const other = p.cost > PIECE && fixed.some((f) => !overlap(m.old, f.old) && f.old.start < m.old.start !== f.place!.start < p.start);
        return other ? { ...p, cost: p.cost + OTHER_ORDER } : p;
      })
      .sort((a, b) => a.cost - b.cost);
  }
  inOrder(others.filter((m, i) => !others.slice(0, i).some((before) => overlap(m.old, before.old))));
  // Those that are in another order now, or lay over another one.
  for (const m of others) m.place ??= m.found.find((p) => !marks.some((other) => other !== m && collide(m, p, other))) ?? null;
  return marks;
}

/** An image goes to the one with the same address. Two highlights of one image stay together. */
function moveImages(from: Dense, to: Dense, same: Same[], images: MarkedText['images'], highlights: Highlight[]): Map<Highlight, number> {
  const [out, taken, known] = [new Map<Highlight, number>(), new Set<number>(), new Map<string, number>()];
  for (const h of [...highlights].sort((a, b) => a.start_offset - b.start_offset)) {
    const key = `${h.start_offset} ${h.image}`;
    let place = known.get(key);
    if (place === undefined) {
      const expect = expected(same, { start: unitAt(from, h.start_offset), end: unitAt(from, h.start_offset) });
      const free = images.flatMap(({ address, at }, i) => (address === h.image && !taken.has(i) ? [{ i, far: Math.abs(unitAt(to, at) - expect) }] : []));
      if (!free.length) continue;
      place = free.reduce((a, b) => (b.far < a.far ? b : a)).i;
      taken.add(place);
      known.set(key, place);
    }
    out.set(h, images[place].at);
  }
  return out;
}

export function moveMarks(from: FlatText, to: MarkedText, highlights: readonly Highlight[]): Moved {
  if (!highlights.length) return { places: [], lost: [] };
  const [old, now] = [dense(from), dense(to)];
  const same = common(old, now);
  const at = new Map<Highlight, Span>();
  for (const { h, place } of moveText(old, now, same, highlights.filter((h) => !h.image))) {
    if (place) at.set(h, { start: now.at[place.start], end: now.at[place.end - 1] + 1 });
  }
  for (const [h, place] of moveImages(old, now, same, to.images, highlights.filter((h) => h.image))) at.set(h, { start: place, end: place });
  const places = highlights.flatMap((h): NewPlace[] => {
    const span = at.get(h);
    return span ? [{ id: h.id, from_start: h.start_offset, from_end: h.end_offset, start_offset: span.start, end_offset: span.end, text: h.image ? h.text : textOf(to, span) }] : [];
  });
  return { places, lost: highlights.filter((h) => !at.has(h)).sort((a, b) => a.start_offset - b.start_offset) };
}
