import type { Highlight } from './types';

/**
 * The text model of one rendered PDF page.
 *
 * pdf.js renders a text layer: one <span> per text item, and a <br> after an item
 * that ends a line. The page text is the text of every text node in document
 * order, with "\n" for each <br>. Highlights on PDFs store offsets into this text,
 * so the same function builds it for storing a selection and for painting.
 * Painting wraps text in <mark> elements; that splits text nodes but does not
 * change the page text, so offsets stay valid.
 */
export interface PageModel {
  text: string;
  /** Text nodes and line breaks, in document order, with their start offset. */
  segs: { node: Node; start: number; len: number }[];
}

export function pageModel(layer: HTMLElement): PageModel {
  const segs: PageModel['segs'] = [];
  let text = '';
  const walker = document.createTreeWalker(layer, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  while (walker.nextNode()) {
    const node = walker.currentNode;
    if (node.nodeType === Node.TEXT_NODE) {
      const data = (node as Text).data;
      if (!data) continue;
      segs.push({ node, start: text.length, len: data.length });
      text += data;
    } else if ((node as Element).tagName === 'BR') {
      segs.push({ node, start: text.length, len: 1 });
      text += '\n';
    }
  }
  return { text, segs };
}

/** The offset in the page text of a DOM boundary point, which can be anywhere in the document. */
function pointOffset(model: PageModel, node: Node, offset: number): number {
  if (node.nodeType === Node.TEXT_NODE) {
    const seg = model.segs.find((s) => s.node === node);
    if (seg) return seg.start + Math.min(offset, seg.len);
  }
  const point = document.createRange();
  point.setStart(node, offset);
  for (const seg of model.segs) {
    // The first segment that starts at or after the point.
    if (point.comparePoint(seg.node, 0) >= 0) return seg.start;
  }
  return model.text.length;
}

/** Clean text for storing and showing: one space between words, line-end hyphens joined. */
export function cleanText(raw: string): string {
  return raw
    .replace(/-\n(?=\p{Ll})/gu, '-')
    .replace(/\s+/g, ' ')
    .trim();
}

export interface PageAnchor {
  page: number;
  start: number;
  end: number;
  text: string;
}

/**
 * Splits a selection into one anchor per page. `layers` are the rendered text
 * layers by page number; pages that are not rendered are skipped.
 */
export function rangeAnchors(range: Range, layers: Map<number, HTMLElement>): PageAnchor[] {
  const out: PageAnchor[] = [];
  for (const [page, layer] of [...layers].sort((a, b) => a[0] - b[0])) {
    if (!range.intersectsNode(layer)) continue;
    const model = pageModel(layer);
    let start = pointOffset(model, range.startContainer, range.startOffset);
    let end = pointOffset(model, range.endContainer, range.endOffset);
    const raw = model.text.slice(start, end);
    start += raw.length - raw.trimStart().length;
    end -= raw.length - raw.trimEnd().length;
    if (end <= start) continue;
    out.push({ page, start, end, text: cleanText(model.text.slice(start, end)) });
  }
  return out;
}

/** Removes painted marks, so the layer is back to one text node per span. */
export function unpaintLayer(layer: HTMLElement) {
  const marks = layer.querySelectorAll('mark.hl');
  if (!marks.length) return;
  for (const m of marks) m.replaceWith(...m.childNodes);
  layer.normalize();
}

/** Paints the highlights of one page into its text layer. Call it again whenever the list changes. */
export function paintLayer(layer: HTMLElement, highlights: Highlight[]) {
  unpaintLayer(layer);
  if (!highlights.length) return;
  const sorted = [...highlights].sort((a, b) => a.start_offset - b.start_offset);
  for (const { node, start, len } of pageModel(layer).segs) {
    if (node.nodeType !== Node.TEXT_NODE) continue;
    const text = node as Text;
    const end = start + len;
    if (!text.data.trim()) continue;
    const over = sorted.filter((h) => h.start_offset < end && h.end_offset > start);
    if (!over.length) continue;
    const frag = document.createDocumentFragment();
    let cursor = start;
    for (const h of over) {
      const s = Math.max(h.start_offset, cursor);
      const e = Math.min(h.end_offset, end);
      if (e <= s) continue;
      if (s > cursor) frag.append(text.data.slice(cursor - start, s - start));
      const mark = document.createElement('mark');
      mark.dataset.hid = h.id;
      mark.className = `hl hl-${h.color}${h.note ? ' has-note' : ''}`;
      mark.textContent = text.data.slice(s - start, e - start);
      frag.append(mark);
      cursor = e;
    }
    if (cursor < end) frag.append(text.data.slice(cursor - start));
    text.replaceWith(frag);
  }
}
