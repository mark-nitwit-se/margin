import type { Highlight } from './types';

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

/** Wraps the text of each highlight in <mark> elements. Call this on freshly set article HTML. */
export function paint(root: HTMLElement, highlights: Highlight[]) {
  if (!highlights.length) return;
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  const nodes: { node: Text; start: number }[] = [];
  let pos = 0;
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    nodes.push({ node, start: pos });
    pos += node.data.length;
  }
  const sorted = [...highlights].sort((a, b) => a.start_offset - b.start_offset);
  for (const { node, start } of nodes) {
    const end = start + node.data.length;
    if (!node.data.trim()) continue;
    const over = sorted.filter((h) => h.start_offset < end && h.end_offset > start);
    if (!over.length) continue;
    const frag = document.createDocumentFragment();
    let cursor = start;
    for (const h of over) {
      const s = Math.max(h.start_offset, cursor);
      const e = Math.min(h.end_offset, end);
      if (e <= s) continue;
      if (s > cursor) frag.append(node.data.slice(cursor - start, s - start));
      const mark = document.createElement('mark');
      mark.dataset.hid = h.id;
      mark.className = `hl hl-${h.color}${h.note ? ' has-note' : ''}`;
      mark.textContent = node.data.slice(s - start, e - start);
      frag.append(mark);
      cursor = e;
    }
    if (cursor < end) frag.append(node.data.slice(cursor - start));
    node.replaceWith(frag);
  }
}

/** Document order: by page (articles have none), then by position in the text. */
export function byPosition(a: Highlight, b: Highlight) {
  return (a.page ?? 0) - (b.page ?? 0) || a.start_offset - b.start_offset;
}

/**
 * A tag as one word with a `#`, which Obsidian reads: spaces and signs that end a tag there become a `-`, one for several of
 * them. Null if only signs are left: `#` alone would be a heading. `markdown_tag` in `server/src/exports.rs` has the same rule,
 * and `server/src/markdown_tags.json` the cases for the tests of both.
 */
export function markdownTag(tag: string): string | null {
  const word = tag.split(/[\s\u0085!-,.:-@[-^`{-~\u2010-\u2027\u2030-\u205e]+/).filter(Boolean).join('-');
  return /[^-_/]/.test(word) ? `#${word}` : null;
}

/**
 * The Notebook of a document as Markdown. The server has the same rule for the export of all highlights:
 * `notebook_markdown` in `server/src/exports.rs`. Change both together.
 */
export function notebookMarkdown(title: string, url: string | null, note: string | null, highlights: Highlight[]): string {
  let out = `# ${title}\n\n`;
  if (url) out += `Source: ${url}\n\n`;
  if (note) out += `${note}\n\n`;
  for (const h of highlights) {
    // The mark goes before every line, or the quote ends at the first line break.
    const lines = `${h.text}${h.page ? ` (p. ${h.page})` : ''}`.replace(/\r\n?/g, '\n').split('\n');
    out += `${lines.map((line) => (line ? `> ${line}` : '>')).join('\n')}\n\n`;
    if (h.note) out += `${h.note}\n\n`;
    const tags = [...new Set(h.tags.map(markdownTag))].filter((t) => t !== null);
    if (tags.length) out += `${tags.join(' ')}\n\n`;
  }
  return out;
}
