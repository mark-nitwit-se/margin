import { rangeOf, registry } from './find';
import type { Flat } from './highlight';
import type { Side, Span } from './words';

/**
 * What the reader needs of the page while the user moves an end of a highlight. The nodes of the article stay as they are until the new
 * range is saved: the CSS Custom Highlight API draws it (`::highlight(range-…)` in `app.css`), and the old marks are hidden. In a browser
 * without the API the old marks stay, and only the handle moves.
 */
const COLORS = ['yellow', 'green', 'blue', 'pink'];

export function showMoving(article: HTMLElement, hid: string, range: Range, color: string) {
  const marks = registry();
  if (!marks) return;
  for (const mark of article.querySelectorAll(`mark[data-hid="${hid}"]`)) mark.classList.add('moving');
  marks.set(`range-${COLORS.includes(color) ? color : COLORS[0]}`, new Highlight(range));
}

export function endMoving(article: HTMLElement | undefined) {
  for (const color of COLORS) registry()?.delete(`range-${color}`);
  for (const mark of article?.querySelectorAll('mark.moving') ?? []) mark.classList.remove('moving');
}

/** The offset of the character at a point of the window. Null if there is no text of the article. */
export function offsetAt(flat: Flat, article: HTMLElement, x: number, y: number): number | null {
  let [node, offset]: [Node | null, number] = [null, 0];
  if (document.caretPositionFromPoint) {
    const caret = document.caretPositionFromPoint(x, y);
    if (caret) [node, offset] = [caret.offsetNode, caret.offset];
  } else {
    const range = document.caretRangeFromPoint(x, y);
    if (range) [node, offset] = [range.startContainer, range.startOffset];
  }
  if (!node || !article.contains(node)) return null;
  const piece = flat.pieces.find((p) => p.node === node);
  if (piece) return piece.start + offset;
  if (node.nodeType !== Node.ELEMENT_NODE) return null;
  const before = document.createRange();
  before.selectNodeContents(article);
  before.setEnd(node, offset);
  return before.toString().length;
}

/** The line at an end of a range, in pixels of the window, and `x` where the range begins or ends in it. Null if it cannot be seen. */
export function lineAt(flat: Flat, span: Span, side: Side): { x: number; top: number; bottom: number } | null {
  // A whole character, which can be two units.
  const { start, end } = span;
  const char = side === 'start' ? { start, end: start + String.fromCodePoint(flat.text.codePointAt(start) ?? 32).length } : { start: end - (/[\udc00-\udfff]/.test(flat.text[end - 1] ?? '') ? 2 : 1), end };
  const range = rangeOf(flat.pieces, char);
  const rects = [...(range?.getClientRects() ?? [])].filter((r) => r.height > 0);
  const rect = rects.at(side === 'start' ? 0 : -1);
  if (!range || !rect) return null;
  const parent = range.startContainer.parentElement;
  const rtl = !!parent && getComputedStyle(parent).direction === 'rtl';
  return { x: (side === 'start') !== rtl ? rect.left : rect.right, top: rect.top, bottom: rect.bottom };
}
