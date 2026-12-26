import type { Box } from './anchor';
import type { Layout } from './types';

/**
 * The paged layouts of an article: the sizes of a page, which page a place is on, and what turns one. Without a browser: the
 * reader gives the sizes and the events.
 *
 * The article is laid out in columns beside each other, and the view goes over them sideways. The columns one below the other
 * make one long column, and `flow` is a position in it. Everything about a place (`place.ts`, `anchor.ts`) stays in pixels of the
 * scroll layout, which the reader measures too: so a place means the same text in every layout and on every device.
 */

export const LAYOUTS: Record<Layout, string> = { scroll: 'Scroll', paged: 'Pages', columns: 'Columns' };

/** A layout from the settings. A newer version can have one that is not known here. */
export const readLayoutSetting = (value: unknown): Layout => (value === 'paged' || value === 'columns' ? value : 'scroll');

export const nextLayout = (now: Layout): Layout => (now === 'scroll' ? 'paged' : now === 'paged' ? 'columns' : 'scroll');

// ---------------------------------------------------------------- the sizes of a page

/** Two columns need a view of this width. */
export const TWO_COLUMNS = 900;

/** The sizes of a page in pixels. The view moves by its whole width, so half a `gap` is on each side of it. */
export interface Sheet {
  /** The width of the view, and its height. */
  view: number;
  tall: number;
  columns: 1 | 2;
  /** The width of a column, and the space between two. */
  width: number;
  gap: number;
  /** The height of a column, and the space above it. */
  height: number;
  above: number;
}

/** `line` is the width of the lines in the scroll layout. */
export function sheetOf(layout: Layout, view: { width: number; height: number }, line: number): Sheet {
  const columns = layout === 'columns' && view.width >= TWO_COLUMNS ? 2 : 1;
  const small = view.width < 600;
  const part = view.width / columns;
  const width = Math.max(40, Math.min(line, part - (small ? 36 : columns === 2 ? 56 : 80)));
  const above = small ? 18 : 30;
  return { view: view.width, tall: view.height, columns, width, gap: part - width, height: Math.max(60, Math.floor(view.height - above - (small ? 8 : 14))), above };
}

/** The pages were made for a view of this size. After a change, the browser can move the view before the pages are made again. */
export const fits = (sheet: Sheet, view: { width: number; height: number }) => sheet.view === view.width && sheet.tall === view.height;

/** How much of the flow is on one page. */
export const perPage = (sheet: Sheet) => sheet.columns * sheet.height;

/** The position in the flow of a point: `x` from the left of the first page, `y` from the top of the view. */
export function flowAt(x: number, y: number, sheet: Sheet): number {
  const column = Math.max(0, Math.floor(x / (sheet.view / sheet.columns)));
  return column * sheet.height + Math.min(sheet.height, Math.max(0, y - sheet.above));
}

// ---------------------------------------------------------------- from the flow to the scroll layout, and back

/** The same points of the text in both layouts. Between two of them, the text goes on evenly. */
export interface Lines {
  flow: number[];
  text: number[];
}

/** `flow` and `text` have the elements of the article in both layouts, and `end` is where the text ends. */
export function linesOf(flow: readonly Box[], text: readonly Box[], end: { flow: number; text: number }): Lines {
  const points: [number, number][] = [[0, 0]];
  flow.forEach((box, i) => {
    // Hidden, or an image that is not there yet.
    if (box.bottom <= box.top || text[i].bottom <= text[i].top) return;
    points.push([box.top, text[i].top], [box.bottom, text[i].bottom]);
  });
  points.push([end.flow, end.text]);
  points.sort((a, b) => a[0] - b[0] || a[1] - b[1]);
  const lines: Lines = { flow: [], text: [] };
  let low = 0;
  for (const [x, y] of points) {
    lines.flow.push(x);
    // Cells of a table are beside each other, so their order can differ a little.
    lines.text.push((low = Math.max(low, y)));
  }
  return lines;
}

/** The value at `x` between the points (`xs`, `ys`), which go up. Of several points at `x`, the last one counts. */
export function between(xs: readonly number[], ys: readonly number[], x: number): number {
  let low = 0;
  let high = xs.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (xs[middle] > x) high = middle;
    else low = middle + 1;
  }
  if (low === 0) return ys[0] ?? 0;
  if (low === xs.length) return ys[low - 1];
  const [a, b] = [xs[low - 1], xs[low]];
  return ys[low - 1] + ((x - a) / (b - a)) * (ys[low] - ys[low - 1]);
}

/** How many pages the text has. */
export const pageCount = (end: number, sheet: Sheet) => Math.max(1, Math.ceil((end - 1) / perPage(sheet)));

/** Where each page begins, in pixels of the scroll layout. */
export const pageTops = (pages: number, lines: Lines, sheet: Sheet) => Array.from({ length: pages }, (_, i) => between(lines.flow, lines.text, i * perPage(sheet)));

/** The page that has this position of the scroll layout, from 0. A position just before a page is on it: that is only the rounding. */
export function pageAt(top: number, pages: number, lines: Lines, sheet: Sheet): number {
  return Math.min(pages - 1, Math.max(0, Math.floor((between(lines.text, lines.flow, top) + 3) / perPage(sheet))));
}

/** The page that the browser scrolled to by itself: the one that has the middle of the view. */
export const pageAtMiddle = (left: number, pages: number, sheet: Sheet) => Math.min(pages - 1, Math.max(0, Math.floor(left / sheet.view + 0.5)));

// ---------------------------------------------------------------- the end of the text

/** From here on a document is finished: "Continue reading" does not show it any more. */
export const FINISHED = 0.98;

/**
 * The place of a page while the end of the text is not read. The last pages can begin behind the last position of the scroll layout,
 * where the place is 1 already. So it stays below `FINISHED`. In a text of more than 50 pages that would be more than one page
 * back, and there the true place counts: such a text can leave "Continue reading" when its last page is only reached.
 */
export const unread = (place: number, pages: number) => Math.min(pages <= 50 ? FINISHED - 0.001 : 0.999, place);

/**
 * The furthest place is on the last page, or at the end of the one before it, which is the same. The last page can begin behind the
 * last position of the scroll layout, so its place cannot say which of the two it is.
 */
export const reachesLast = (place: number, starts: readonly number[]) => place >= Math.min(0.999, starts.at(-1) ?? 0) - 0.0005;

// ---------------------------------------------------------------- what turns a page

/** The part of the width on each side where a click turns the page. */
const EDGE = 0.15;

/** What a click at `x` does: 1 is the next page, -1 the one before. */
export const edgeAt = (x: number, width: number): -1 | 0 | 1 => (x < width * EDGE ? -1 : x > width * (1 - EDGE) ? 1 : 0);

/** A second click this soon after a turn, in milliseconds, is the other half of a double click. */
const DOUBLE = 250;

/** The clicks at the edge of the text. */
export interface Clicks {
  /** When one turned the page. */
  turned: number;
  /** The clicks that the browser counts together, at one spot, began at the edge. Then none of them selects a word or a paragraph. */
  row: boolean;
}

/** A button of the mouse goes down. `detail` is the number of the click in its row, from the browser. */
export const pressEdge = (clicks: Clicks, detail: number): Clicks => (detail > 1 ? clicks : { ...clicks, row: false });

/** A click at the edge. Each one turns the page, so that steady clicking goes on, but a double click turns one. */
export function clickEdge(clicks: Clicks, now: number): { clicks: Clicks; turns: boolean } {
  const turns = now - clicks.turned >= DOUBLE;
  return { clicks: { turned: turns ? now : clicks.turned, row: true }, turns };
}

/** What a finger did that moved this far in this time, in milliseconds. The text follows the finger, so to the left is the next page. */
export function swipeOf(dx: number, dy: number, time: number): -1 | 0 | 1 {
  if (Math.abs(dx) < 40 || Math.abs(dx) < 1.5 * Math.abs(dy) || time > 800) return 0;
  return dx < 0 ? 1 : -1;
}

/** A wheel that was silent for this long starts a new gesture. */
const SILENCE = 200;
/** This far, in pixels, turns a page: less than one click of a mouse wheel. */
const TURN = 40;

/** One gesture of the wheel. A trackpad sends dozens of events for it, also after the fingers are gone, and they get smaller. */
export interface Wheel {
  at: number;
  sum: number;
  /** When it turned a page, or null. */
  turned: number | null;
  /** The largest step, and the smallest one after it. */
  peak: number;
  low: number;
}

/**
 * One page for each gesture, however long it is. A new push while the last one still runs out is a gesture of its own: its steps
 * are suddenly much larger.
 */
export function wheelTurn(wheel: Wheel | null, delta: number, now: number): { wheel: Wheel; turn: -1 | 0 | 1 } {
  const size = Math.abs(delta);
  const back = !!wheel && delta * wheel.sum < 0 && size > 4;
  const push = !!wheel && wheel.turned !== null && now - wheel.turned > 350 && size >= wheel.low * 2.5 + 12;
  const old = wheel && now - wheel.at <= SILENCE && !back && !push ? wheel : { at: now, sum: 0, turned: null, peak: 0, low: 0 };
  const next: Wheel = { ...old, at: now, sum: old.sum + delta };
  if (size >= old.peak) next.peak = next.low = size;
  else next.low = Math.min(old.low, size);
  if (next.turned !== null || Math.abs(next.sum) < TURN) return { wheel: next, turn: 0 };
  next.turned = now;
  return { wheel: next, turn: next.sum > 0 ? 1 : -1 };
}

/** What the wheel moved, in pixels. The larger direction counts: a trackpad can also push sideways. */
export function wheelPixels(e: Pick<WheelEvent, 'deltaX' | 'deltaY' | 'deltaMode'>): number {
  const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
  // Firefox can count in lines or pages.
  return delta * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? 800 : 1);
}
