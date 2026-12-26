import { flowAt, type Sheet } from './pages.ts';
import type { Gap } from './place';

/** What of an article is at the top of the view, so that it is there again after the layout changed. */
export interface Anchor {
  /** The element, by its number in `anchorsIn`. That stays right when the same article is made again. */
  index: number;
  /** How far the top of the view is below the top of the element, in pixels. Less than 0 if the element begins further down. */
  px: number;
  /** The same as a fraction of the height of the element, for lines that break in a new way. 0 if the element begins further down. */
  into: number;
  /** No image is still to come between the top of the element and the top of the view. Such an image changes `px`. */
  exact: boolean;
}

/** Top and bottom of an element, in pixels from the top of the text. */
export interface Box {
  top: number;
  bottom: number;
}

/** The elements that the place can hang on, in the order of the text. */
export interface Anchors {
  elements: HTMLElement[];
  /** The number of the element that each one is in, or -1. */
  parents: number[];
}

export function anchorsIn(article: HTMLElement): Anchors {
  const elements = [...article.querySelectorAll<HTMLElement>('p, li, blockquote, h1, h2, h3, h4, h5, h6, pre, figure, td, img')];
  const number = new Map(elements.map((el, i) => [el as Element, i]));
  const parents = elements.map((el) => {
    let up = el.parentElement;
    while (up && up !== article && !number.has(up)) up = up.parentElement;
    return (up && number.get(up)) ?? -1;
  });
  return { elements, parents };
}

/** An element that begins this far below the top of the view is not what the user sees there. */
const NEAR = 100;

/**
 * The number of the innermost element at `top`, or `parents.length` below the last one. `from` is the one of the last time, which
 * is near. Where the text at the top is in no element but a larger one, such as text and images in an `li`, it is that one.
 */
export function elementAt(parents: number[], box: (i: number) => Box, top: number, from = 0): number {
  const boxes = new Map<number, Box>();
  const at = (i: number) => boxes.get(i) ?? (boxes.set(i, box(i)), boxes.get(i)!);
  // Without a height it is hidden, or an image that is not there yet.
  const hidden = (i: number) => at(i).bottom <= at(i).top;
  const above = (i: number) => !hidden(i) && at(i).bottom <= top + 1;
  let i = Math.max(0, Math.min(from, parents.length - 1));
  while (i > 0 && !above(i)) i--;
  while (i < parents.length && (above(i) || hidden(i))) i++;
  if (i >= parents.length) return parents.length;
  // Into it, as long as something in it is not above.
  for (let j = i + 1; j < parents.length && isIn(parents, j, i); j++) if (!above(j) && !hidden(j)) i = j;
  if (at(i).top <= top + NEAR) return i;
  for (let up = parents[i]; up >= 0; up = parents[up]) if (at(up).top <= top) return up;
  return i;
}

function isIn(parents: number[], i: number, outer: number): boolean {
  while (i > outer) i = parents[i];
  return i === outer;
}

/** The place of `top` in an element. */
export function anchorAt(index: number, box: Box, top: number, gaps: Gap[]): Anchor {
  const px = top - box.top;
  const [low, high] = px < 0 ? [top, box.top] : [box.top, top];
  return { index, px, into: Math.max(0, px) / Math.max(1, box.bottom - box.top), exact: !gaps.some((g) => g.top >= low && g.top < high) };
}

/**
 * Where the view has to be for that. `lines`: the lines break in a new way, so the same part of the element comes to the top.
 * Else only a height changed, and what is above and below does not matter: the same pixel stays, or it is null if that is not known.
 */
export function topOfAnchor(anchor: Anchor, box: Box, lines: boolean): number | null {
  if (!lines) return anchor.exact ? box.top + anchor.px : null;
  return box.top + (anchor.px < 0 ? anchor.px : anchor.into * (box.bottom - box.top));
}

/** The place of an element in the text, or null if it is not on the page. */
export function boxOf(el: HTMLElement | undefined, view: HTMLElement): Box | null {
  if (!el?.getClientRects().length) return null;
  const zero = view.getBoundingClientRect().top - view.scrollTop;
  const { top, bottom } = el.getBoundingClientRect();
  return { top: top - zero, bottom: bottom - zero };
}

/**
 * The same in a paged layout: positions in the flow (`pages.ts`). `view` shows the columns, and an element can go on in the next ones.
 * Also of a range. What is in a table takes the column of the table, because a wide one scrolls on its own.
 */
export function flowBoxes(elements: (HTMLElement | Range)[], view: HTMLElement, sheet: Sheet): (Box | null)[] {
  const { left, top } = view.getBoundingClientRect();
  const start = left - view.scrollLeft;
  return elements.map((el) => {
    const parts = [...el.getClientRects()].filter((r) => r.height > 0);
    if (!parts.length) return null;
    const table = el instanceof Range ? null : el.closest('table');
    const across = (r: DOMRect) => {
      const at = table && table !== el ? table.getBoundingClientRect() : r;
      return at.left + Math.min(at.width, sheet.width) / 2 - start;
    };
    const [first, last] = [parts[0], parts.at(-1)!];
    return { top: flowAt(across(first), first.top - top, sheet), bottom: flowAt(across(last), last.bottom - top, sheet) };
  });
}

/**
 * The images that are not loaded yet, with the height that they still need: from their `width` and `height`, or else as high as
 * the others in the article are.
 */
export function gapsIn(article: HTMLElement, view: HTMLElement): Gap[] {
  const images = [...article.querySelectorAll('img')];
  const there = (img: HTMLImageElement) => img.complete && !(img.dataset.stored && !img.hasAttribute('src'));
  const waiting = images.filter((img) => !there(img) && !img.classList.contains('missing') && !img.closest('details:not([open])'));
  if (!waiting.length) return [];
  const size = (img: HTMLImageElement) => [Number(img.getAttribute('width')) || 0, Number(img.getAttribute('height')) || 0];
  const shown = images.filter((img) => there(img) && img.naturalWidth && !size(img)[1]).map((img) => img.clientHeight).filter((h) => h > 0);
  const wide = article.clientWidth;
  const usual = shown.length ? shown.reduce((sum, h) => sum + h, 0) / shown.length : wide * 0.6;
  const zero = view.getBoundingClientRect().top - view.scrollTop;
  return waiting.map((img) => {
    const [w, h] = size(img);
    const height = !h ? usual : w > wide ? (h * wide) / w : h;
    const rect = img.getBoundingClientRect();
    return { top: rect.top - zero, missing: Math.max(0, height - rect.height) };
  });
}
