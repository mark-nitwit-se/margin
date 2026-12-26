import { unread } from './pages.ts';
import type { Doc } from './types';

/**
 * Where the reader is in a document, and how far the user read. A place is a fraction of the way that the text can scroll.
 * Without a browser: the reader gives the clock and the sizes.
 */

/** Less than this is the same place. */
export const SAME_PLACE = 0.001;

// ---------------------------------------------------------------- how far the user read

/** The user has read a place after this time, in milliseconds. */
export const STAY = 5000;

/** The places that the user scrolled to by hand, the oldest first. A jump by code starts an empty list. */
export type Visits = readonly Visit[];

export interface Visit {
  place: number;
  at: number;
  /** In a paged layout: the place where the next page begins, and 1 for the last page. */
  end?: number;
  /** The same as a position in the text, which an image that comes later does not move: the number of an element, and how far into it. */
  upTo?: number;
}

/** Less than this part of an element is the same line: the rounding of a new layout. */
const SAME_LINE = 0.05;

/** The visit that was on the screen 5 seconds ago, or -1. */
function fiveSecondsAgo(visits: Visits, now: number): number {
  let i = visits.length - 1;
  while (i >= 0 && visits[i].at > now - STAY) i--;
  return i;
}

/** The visits after the user scrolled to `place`. Those that `readUpTo` does not need any more go. */
export function visit(visits: Visits, place: number, now: number, end?: number, upTo?: number): Visits {
  const from = fiveSecondsAgo(visits, now);
  return [...visits.slice(Math.max(0, from)), end === undefined ? { place, at: now } : { place, at: now, end, upTo }];
}

/**
 * How far the user read, or null if that is not known. All that was on the screen in the last 5 seconds must be within one
 * screen (`screen`, as a fraction of the way), and the first place of it counts. So the end of the text, a scroll bar that was
 * dragged and a quick look further on count only if the user stays there.
 */
export function readUpTo(visits: Visits, screen: number, now: number): number | null {
  const from = fiveSecondsAgo(visits, now);
  if (from < 0) return null;
  const places = visits.slice(from).map((v) => v.place);
  const first = Math.min(...places);
  return Math.max(...places) - first <= screen ? first : null;
}

/** The scroll position at the end is not always whole. */
const END = 0.99;

/**
 * The user scrolled to the end, and all that was left of the text after `read` is within one screen. Then the end is read without
 * a wait: few stay 5 seconds at the last lines. A text of less than two screens is read as soon as its end is there. `end` is the place
 * where the text ends: less than 1 for the text of a PDF that was too long (`textplace.ts`).
 */
export function atTheEnd(visits: Visits, read: number, screen: number, end = 1): boolean {
  return (visits.at(-1)?.place ?? 0) >= END * end && read + screen >= end;
}

/** The same for a paged layout, or null: a page that was on the screen for 5 seconds is read up to its end, also the last one. */
export function readPage(visits: Visits, now: number): number | null {
  const page = visits.at(-1);
  return page?.end !== undefined && now - page.at >= STAY ? page.end : null;
}

/**
 * The visits after the pages were made anew, for an image, a font or another width: the page on the screen has another place and
 * end now. If more of the text is on it than before, its 5 seconds start again.
 */
export function renew(visits: Visits, place: number, end: number, upTo: number, now: number): Visits {
  const last = visits.at(-1);
  if (last?.end === undefined) return visits;
  return [...visits.slice(0, -1), { place, at: upTo > (last.upTo ?? upTo) + SAME_LINE ? now : last.at, end, upTo }];
}

// ---------------------------------------------------------------- a look at a highlight

/**
 * The place to save. `glance` is the stored place, if the visit began with a jump to a highlight before the user read anything, else
 * null. Such a visit is a look at something old: it moves the place on, but never back. So a finished document stays finished.
 */
export const placeToSave = (glance: number | null, place: number) => (glance === null ? place : Math.max(glance, place));

// ---------------------------------------------------------------- listening

/** The text as it scrolls: how far it can scroll, the height of the view, and the images that are still to come. */
export interface Way {
  max: number;
  height: number;
  gaps?: Gap[];
  /** From a place in this text to the one that is stored, for the text of a PDF (`textplace.ts`). */
  stored?: (place: number) => number;
  /** The place where this text ends, if that is not the end of the document. */
  end?: number;
}

const storedPlace = (top: number, { max, gaps, stored }: Way) => (stored ? stored(placeOf(top, max, gaps)) : placeOf(top, max, gaps));

/**
 * Listening is reading, whatever the view shows. While a sentence is spoken, its first line (`top`) is the place of the document. Null
 * for a text that is all on one screen: it has no place but its end.
 */
export const spokenPlace = (top: number, way: Way): number | null => (way.max > 0 ? unread(storedPlace(top, way), 1 + way.max / way.height) : null);

/** What was heard in a row since the voice started or the user went to another sentence: where that began, and for how long. */
export interface Run {
  start: number;
  ms: number;
}

/** Where a run begins, with the first line of its first sentence. */
export const runFrom = (top: number, way: Way): Run => ({ start: way.max > 0 ? storedPlace(top, way) : 0, ms: 0 });

/**
 * How far the user read when a sentence was spoken to its end (`bottom`), or null. It is up to there if at least 5 seconds were heard in
 * a row, and nothing was left out before: the run began not further than one screen after the furthest place. A run that began further
 * on is a look ahead. The text goes on below the last position that the view can scroll to, so only the last sentence is the end.
 */
export function heardPlace(run: Run, bottom: number, last: boolean, furthest: number, way: Way, screen = screenOf(way.height, way.max, way.gaps)): number | null {
  if (run.ms < STAY || run.start > furthest + screen) return null;
  return last ? (way.end ?? 1) : way.max > 0 ? Math.min(0.999, storedPlace(bottom, way)) : null;
}

// ---------------------------------------------------------------- the button to the furthest place

/** A jump over less than this is not worth a button: it is about one screen of a long article. */
export const FAR = 0.03;

/**
 * How far away the furthest place must be for its button. In a short text one screen is much more than `FAR`, and the reader is
 * there after it anyway. `screen` is a fraction of the way, or null for a PDF, which has the plain limit.
 */
export const farOf = (screen: number | null) => (screen === null ? FAR : Math.min(0.25, Math.max(FAR, screen * 1.2)));

// ---------------------------------------------------------------- the text of a feed item and its full article

/** The document has the text of the feed, which the server can replace with the full article. */
export const isSummary = (d: Pick<Doc, 'category' | 'full_text'>) => d.category === 'rss' && d.full_text !== 'done';

/**
 * Which place counts when an answer of the server comes to the open document. `moved`: the user scrolled here. `summary`: what
 * is known here is about the text of the feed. `same`: the text and the place on the screen are those of the answer.
 * - `screen`: the text is another one now, so what is on the screen has to be measured again.
 * - `server`: the place of the answer.
 * - `keep`: the one that the reader has.
 */
export function placeAfterAnswer(at: { moved: boolean; summary: boolean; same: boolean }, answer: Pick<Doc, 'category' | 'full_text'>): 'screen' | 'server' | 'keep' {
  if (at.summary && !isSummary(answer)) return at.moved ? 'screen' : 'server';
  return at.moved || at.same ? 'keep' : 'server';
}

// ---------------------------------------------------------------- images without a size

/** An image that is not loaded yet: where it is in the text, and how much higher it will be, in pixels. */
export interface Gap {
  top: number;
  missing: number;
}

const heightOf = (gaps: Gap[]) => gaps.reduce((sum, g) => sum + g.missing, 0);

/** The place of a scroll position, as if all images were there. `max` is how far the text scrolls now. */
export function placeOf(top: number, max: number, gaps: Gap[] = []): number {
  const way = max + heightOf(gaps);
  return way > 0 ? Math.min(1, Math.max(0, (top + heightOf(gaps.filter((g) => g.top < top))) / way)) : 1;
}

/** The height of the view as a fraction of the way. */
export function screenOf(height: number, max: number, gaps: Gap[] = []): number {
  const way = max + heightOf(gaps);
  return way > 0 ? Math.min(1, height / way) : 1;
}

/** The scroll position of a place: the other way round. The gaps are in the order of the text. */
export function topOf(place: number, max: number, gaps: Gap[] = []): number {
  let top = place * (max + heightOf(gaps));
  for (const g of gaps) {
    if (top <= g.top) break;
    // The place is in the image that is not there.
    if (top - g.missing <= g.top) return Math.min(max, g.top);
    top -= g.missing;
  }
  return Math.min(max, top);
}
