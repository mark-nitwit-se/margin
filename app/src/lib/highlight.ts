import type { Highlight } from './types';
import type { FlatText, Span } from './words.ts';

/** The colours that the user can choose. The server takes any text for one, so `Highlight.color` can be another. */
export const COLORS = ['yellow', 'green', 'blue', 'pink'] as const;
export type Color = (typeof COLORS)[number];

/**
 * Highlights are stored as character offsets into the text content of the article.
 * Saved documents are never parsed again, so the offsets stay valid.
 */
export function rangeOffsets(root: HTMLElement, range: Range): { start: number; end: number; text: string } | null {
  if (!root.contains(range.startContainer) || !root.contains(range.endContainer)) return null;
  const pre = document.createRange();
  pre.selectNodeContents(root);
  pre.setEnd(range.startContainer, range.startOffset);
  let start = pre.toString().length;
  const raw = range.toString();
  let end = start + raw.length;
  start += raw.length - raw.trimStart().length;
  end -= raw.length - raw.trimEnd().length;
  if (end <= start) return null;
  return { start, end, text: raw.trim().replace(/\s+/g, ' ') };
}

/** Offsets of a whole block element, for keyboard highlighting. */
export function elementOffsets(root: HTMLElement, el: Element) {
  const range = document.createRange();
  range.selectNodeContents(el);
  return rangeOffsets(root, range);
}

/** The elements whose text stands apart from that around them. */
const BLOCKS = new Set(
  'ADDRESS ARTICLE ASIDE AUDIO BLOCKQUOTE BR CAPTION DD DETAILS DIV DL DT FIGCAPTION FIGURE FOOTER H1 H2 H3 H4 H5 H6 HEADER HR LI MAIN NAV OL P PRE SECTION SUMMARY TABLE TBODY TD TFOOT TH THEAD TR UL VIDEO'.split(' '),
);

/** An article as its text, with the nodes that it comes from. */
export interface Flat extends FlatText {
  pieces: { node: Text; start: number }[];
  /** The images, each with its place in the text. */
  images: { img: HTMLImageElement; at: number }[];
  /** Where the pages of a PDF begin in its text. */
  pages: { page: number; at: number }[];
}

export function flatText(root: Node): Flat {
  const [pieces, images, pages, breaks, parts]: [Flat['pieces'], Flat['images'], Flat['pages'], number[], string[]] = [[], [], [], [], []];
  let at = 0;
  const stop = () => breaks.at(-1) !== at && breaks.push(at);
  const visit = (parent: Node) => {
    for (const node of parent.childNodes) {
      if (node.nodeType === 3) {
        const { data } = node as Text;
        pieces.push({ node: node as Text, start: at });
        parts.push(data);
        at += data.length;
      } else if (node.nodeType === 1) {
        const tag = (node as Element).tagName.toUpperCase();
        if (tag === 'IMG') images.push({ img: node as HTMLImageElement, at });
        const page = (node as HTMLElement).dataset?.page;
        if (page) pages.push({ page: Number(page), at });
        const block = BLOCKS.has(tag);
        if (block) stop();
        visit(node);
        if (block) stop();
      }
    }
  };
  visit(root);
  return { text: parts.join(''), breaks, pieces, images, pages };
}

export const spanOf = (h: Pick<Highlight, 'start_offset' | 'end_offset'>): Span => ({ start: h.start_offset, end: h.end_offset });

/** The address of an image in the stored HTML. `images.ts` can have put a copy in its place. */
export const addressOfImage = (img: HTMLImageElement): string | null => img.dataset.original ?? img.getAttribute('src');

/**
 * The number of the image of a highlight: the first one with its address from its place in the text on, or else the first one with
 * this address. -1 if the article has none.
 */
export function imageIndex(images: { address: string | null; at: number }[], h: Pick<Highlight, 'image' | 'start_offset'>): number {
  const here = images.findIndex((i) => i.address === h.image && i.at >= h.start_offset);
  return here >= 0 ? here : images.findIndex((i) => i.address === h.image);
}

/** What a highlighted image is called: its description, or its caption. */
export function imageText(img: HTMLImageElement): string {
  const line = (text: string | null | undefined) => (text ?? '').replace(/\s+/g, ' ').trim();
  const text = line(img.getAttribute('alt')) || line(img.closest('figure')?.querySelector('figcaption')?.textContent) || 'Image';
  return Array.from(text).slice(0, 500).join('');
}

/**
 * The parts of a text node from `start` to `end` that highlights cover, in order. Two devices can make highlights that lie over each
 * other. Then the one that starts later has the common part, or the shorter one, so that an inner one can be seen and clicked.
 */
export function partsOf<H extends Pick<Highlight, 'start_offset' | 'end_offset'>>(start: number, end: number, highlights: readonly H[]): (Span & { h: H })[] {
  const here = highlights.filter((h) => h.start_offset < h.end_offset && h.start_offset < end && h.end_offset > start);
  const cuts = [...new Set(here.flatMap((h) => [Math.max(start, h.start_offset), Math.min(end, h.end_offset)]))].sort((a, b) => a - b);
  const out: (Span & { h: H })[] = [];
  for (let i = 0; i + 1 < cuts.length; i++) {
    const over = here.filter((h) => h.start_offset <= cuts[i] && h.end_offset > cuts[i]);
    if (!over.length) continue;
    const h = over.reduce((a, b) => (b.start_offset - a.start_offset || a.end_offset - b.end_offset) > 0 ? b : a);
    const last = out.at(-1);
    if (last?.h === h && last.end === cuts[i]) last.end = cuts[i + 1];
    else out.push({ start: cuts[i], end: cuts[i + 1], h });
  }
  return out;
}

/**
 * The highlights of text in a part of the text, in order. `page` is that of a PDF in its pages. `touching` also takes those that only
 * touch it, because a new highlight takes their place. The highlight of an image is never one of them: it has no text to join.
 */
export function textMarksIn(highlights: readonly Highlight[], { start, end }: Span, { page = null, touching = false }: { page?: number | null; touching?: boolean } = {}): Highlight[] {
  return highlights
    .filter((h) => !h.image && (h.page ?? null) === page && (touching ? h.start_offset <= end && h.end_offset >= start : h.start_offset < end && h.end_offset > start))
    .sort(byPosition);
}

const markClass = (h: Highlight) => `hl-${h.color}${h.note ? ' has-note' : ''}`;

/** Wraps the text of each highlight in <mark> elements, and marks the highlighted images. Call this on freshly set article HTML. */
export function paint(root: HTMLElement, highlights: Highlight[]) {
  if (!highlights.length) return;
  const { pieces: nodes, images } = flatText(root);
  const addresses = images.map(({ img, at }) => ({ address: addressOfImage(img), at }));
  for (const h of highlights) {
    const img = h.image ? images[imageIndex(addresses, h)]?.img : null;
    // Two devices can both have highlighted it. The first one shows until it is deleted.
    if (!img || img.dataset.hid) continue;
    img.dataset.hid = h.id;
    img.classList.add('hl', ...markClass(h).split(' '));
  }
  const ofText = highlights.filter((h) => !h.image);
  for (const { node, start } of nodes) {
    const end = start + node.data.length;
    if (!node.data.trim()) continue;
    const over = partsOf(start, end, ofText);
    if (!over.length) continue;
    const frag = document.createDocumentFragment();
    let cursor = start;
    for (const { start: s, end: e, h } of over) {
      if (s > cursor) frag.append(node.data.slice(cursor - start, s - start));
      const mark = document.createElement('mark');
      mark.dataset.hid = h.id;
      mark.className = `hl ${markClass(h)}`;
      mark.textContent = node.data.slice(s - start, e - start);
      frag.append(mark);
      cursor = e;
    }
    if (cursor < end) frag.append(node.data.slice(cursor - start));
    node.replaceWith(frag);
  }
}

type Position = Pick<Highlight, 'page' | 'text_page' | 'start_offset'>;

/** The page of a highlight in either view of a PDF, if it is known. */
export const pageOf = (h: Pick<Highlight, 'page' | 'text_page'>) => h.page ?? h.text_page ?? null;

/**
 * Document order: by page (articles have none), then by position in the text. The offsets of a page and of the text of a PDF cannot be
 * compared, so on each page those of the page come first. The server has the same order: `HL_ORDER` in `highlights.rs`.
 */
export function byPosition(a: Position, b: Position) {
  return (pageOf(a) ?? 0) - (pageOf(b) ?? 0) || Number(a.page == null) - Number(b.page == null) || a.start_offset - b.start_offset;
}

/** The page of the PDF that has this offset of its text. */
export const pageOfOffset = ({ pages }: Pick<Flat, 'pages'>, offset: number): number | null => pages.filter((p) => p.at <= offset).at(-1)?.page ?? null;

/**
 * A tag as one word with a `#`, which Obsidian reads: spaces and signs that end a tag there become a `-`, one for several of
 * them. Null if only signs are left: `#` alone would be a heading. `markdown_tag` in `notebook/src/lib.rs` has the same rule,
 * and `notebook/src/markdown_tags.json` the cases for the tests of both.
 */
export function markdownTag(tag: string): string | null {
  const word = tag.split(/[\s\u0085!-,.:-@[-^`{-~\u2010-\u2027\u2030-\u205e]+/).filter(Boolean).join('-');
  return /[^-_/]/.test(word) ? `#${word}` : null;
}

/**
 * An image in Markdown, with the address of the original site. Its description is on one line, and nothing in it or in the address ends
 * the image too early. `markdown_image` in `notebook/src/lib.rs` has the same rule, and `notebook/src/markdown_images.json` the cases for
 * the tests of both.
 */
export function markdownImage(text: string, address: string): string {
  const caption = text.replace(/[\s\u0085]+/g, ' ').trim().replace(/[\\[\]]/g, '\\$&');
  return `![${caption}](${address.replace(/[ ()<>\\]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`)})`;
}

/** The page of a highlight, such as `p. 3`. Empty if it has none. */
export const pageLabel = (h: Pick<Highlight, 'page' | 'text_page'>): string => (pageOf(h) ? `p. ${pageOf(h)}` : '');

/** The words of a highlight, or its image, as a quote with the page. */
export function markdownQuote(h: Pick<Highlight, 'text' | 'image' | 'page' | 'text_page'>): string {
  const page = pageLabel(h);
  // The mark goes before every line, or the quote ends at the first line break.
  const lines = `${h.image ? markdownImage(h.text, h.image) : h.text}${page && ` (${page})`}`.replace(/\r\n?/g, '\n').split('\n');
  return lines.map((line) => (line ? `> ${line}` : '>')).join('\n');
}

/** Tags in one line, such as `#rust #long-read`. */
export const markdownTags = (tags: string[]): string => [...new Set(tags.map(markdownTag))].filter((t) => t !== null).join(' ');

/**
 * The Notebook of a document as Markdown, in the built-in format. `template.ts` has the one for the user's own. The server has the same rule for the export of all highlights:
 * `notebook_markdown` in `notebook/src/lib.rs`. Change both together.
 */
export function notebookMarkdown(title: string, url: string | null, note: string | null, highlights: Pick<Highlight, 'text' | 'note' | 'tags' | 'image' | 'page' | 'text_page'>[]): string {
  let out = `# ${title}\n\n`;
  if (url) out += `Source: ${url}\n\n`;
  if (note) out += `${note}\n\n`;
  for (const h of highlights) {
    out += `${markdownQuote(h)}\n\n`;
    if (h.note) out += `${h.note}\n\n`;
    const tags = markdownTags(h.tags);
    if (tags) out += `${tags}\n\n`;
  }
  return out;
}
