import { pageModel } from './pdftext';

/**
 * Find in document. It never changes the article or the text layer of a PDF: highlights are offsets into that text, and
 * their offsets come from its nodes. The matches are ranges, and the CSS Custom Highlight API marks them
 * (`::highlight(find)` and `::highlight(find-current)` in `app.css`). A browser without the API gets a selection.
 */

/** Between two blocks. White space in a query becomes a space, so no query has this, and no match goes over it. */
const STOP = '\n';

/** Marks on a letter: accents, and the points of Hebrew and Arabic. Vowel signs of other scripts are letters of their own. */
const ACCENT = /[\u0300-\u036f\u0591-\u05bd\u05bf\u05c1\u05c2\u05c4\u05c5\u05c7\u064b-\u065f\u0670\u1ab0-\u1aff\u1dc0-\u1dff\u20d0-\u20ff\ufe20-\ufe2f]/g;
/** What nobody sees, such as a soft hyphen or a mark for the direction of the text. */
const INVISIBLE = /^\p{Default_Ignorable_Code_Point}$/u;
const SAME_SIGN: Record<string, string> = { '‘': "'", '’': "'", '‛': "'", ʼ: "'", '“': '"', '”': '"', '„': '"', '‟': '"', '‐': '-', '‑': '-' };

const folded = new Map<string, string>();

/** One character as it is compared: small, without accents. It can be nothing, or more than one character (`ß` is `ss`). */
function fold(char: string): string {
  let out = folded.get(char);
  if (out === undefined) {
    out = foldNew(char);
    folded.set(char, out);
  }
  return out;
}

function foldNew(char: string): string {
  if (/\s/.test(char)) return ' ';
  if (INVISIBLE.test(char)) return '';
  if (SAME_SIGN[char]) return SAME_SIGN[char];
  // A Korean syllable and a Japanese letter stay whole, or a query would find them inside another one.
  if (/[\uac00-\ud7a3\u3040-\u30ff]/.test(char)) return char;
  // To capitals first: `ß` and `ss`, `ς` and `σ`, and `ı` and `i` have the same ones.
  const out = char.normalize('NFKD').replace(ACCENT, '').toUpperCase().toLowerCase();
  // Some signs, such as a single accent, become a space with something on it.
  return /\s/.test(out) ? char : out;
}

/** Reads a text for the find. `done` gives the result. */
export class Folder {
  private parts: string[] = [];
  private last = STOP;
  private starts: number[] = [];
  private ends: number[] = [];

  /** Adds text that starts at `at` in the original. A run of white space is one space, also over two calls. */
  add(source: string, at: number) {
    for (let i = 0; i < source.length; ) {
      const char = String.fromCodePoint(source.codePointAt(i)!);
      const from = at + i;
      i += char.length;
      const out = fold(char);
      if (!out || (out === ' ' && this.last === ' ')) {
        // An accent that is a character of its own belongs to the letter before it.
        if (this.last !== STOP) this.ends[this.ends.length - 1] = at + i;
      } else if (out !== ' ' || this.last !== STOP) this.push(out, from, at + i);
    }
  }

  /** A space that is not in the original text, such as a line break. */
  space(at: number) {
    if (this.last !== ' ' && this.last !== STOP) this.push(' ', at, at);
  }

  /** The end of a block. */
  stop(at: number) {
    if (this.last !== STOP) this.push(STOP, at, at);
  }

  private push(out: string, from: number, to: number) {
    this.parts.push(out);
    for (let i = 0; i < out.length; i++) {
      this.starts.push(from);
      this.ends.push(to);
    }
    this.last = out;
  }

  done(): FoldedText {
    // The ends never go down, so the last one is the largest number.
    const Offsets = (this.ends.at(-1) ?? 0) < 0x10000 ? Uint16Array : Uint32Array;
    return new FoldedText(this.parts.join(''), Offsets.from(this.starts), Offsets.from(this.ends));
  }
}

/** A text as it is compared, and for each of its characters which part of the original text it comes from. */
export class FoldedText {
  readonly text: string;
  private starts: Uint16Array | Uint32Array;
  private ends: Uint16Array | Uint32Array;

  constructor(text: string, starts: Uint16Array | Uint32Array, ends: Uint16Array | Uint32Array) {
    this.text = text;
    this.starts = starts;
    this.ends = ends;
  }

  /** Where the query is in the original text. The query is folded already (`foldQuery`). */
  matches(query: string): Match[] {
    const found: Match[] = [];
    if (!query) return found;
    const { text } = this;
    let end = -1;
    for (let i = text.indexOf(query); i >= 0; i = text.indexOf(query, i + query.length)) {
      const start = this.starts[i];
      // The second half of one character, such as the second `s` of `ß`.
      if (start < end) continue;
      end = this.ends[i + query.length - 1];
      found.push({ start, end });
    }
    return found;
  }
}

/** Offsets in the original text. */
export interface Match {
  start: number;
  end: number;
}

/** Nothing for a query without something to look for, such as spaces. A space at its end counts. */
export function foldQuery(query: string): string {
  const text = new Folder();
  text.add(query, 0);
  return text.done().text;
}

/** The text nodes of a text, with their places in it. */
export type Piece = { node: Text; start: number };

/** The range of a match. Null if its nodes are not there. */
export function rangeOf(pieces: Piece[], { start, end }: Match): Range | null {
  // The first piece that ends after the start, and the last one that starts before the end.
  const first = pieces[firstIndex(pieces.length, (i) => pieces[i].start + pieces[i].node.data.length > start)];
  const last = pieces[firstIndex(pieces.length, (i) => pieces[i].start >= end) - 1];
  if (!first || !last || first.start > last.start) return null;
  const range = document.createRange();
  range.setStart(first.node, Math.max(0, start - first.start));
  range.setEnd(last.node, Math.min(last.node.data.length, end - last.start));
  return range;
}

/** The first number below `count` for which this is true, or `count`. It must stay true after that. */
export function firstIndex(count: number, isTrue: (i: number) => boolean): number {
  let low = 0;
  let high = count;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (isTrue(middle)) high = middle;
    else low = middle + 1;
  }
  return low;
}

// ---------------------------------------------------------------- marks

/** Null in a browser without the API. */
export const registry = () => (typeof Highlight === 'undefined' ? null : (CSS.highlights ?? null));

/** Marks all matches, in place of those from before. */
function markAll(ranges: Range[]) {
  const marks = registry();
  if (!marks) return;
  const all = new Highlight();
  for (const range of ranges) all.add(range);
  marks.set('find', all);
}

/** Marks the current match, over the mark that all matches have. */
function markCurrent(range: Range | null) {
  const marks = registry();
  if (!marks) return;
  const now = new Highlight();
  if (range) now.add(range);
  now.priority = 1;
  marks.set('find-current', now);
}

function clearMarks() {
  registry()?.delete('find');
  registry()?.delete('find-current');
  dropSelection();
}

/** The selection that shows the current match in a browser without the API. Null when the user selected something after it. */
let selected: StaticRange | null = null;

function select(range: Range) {
  const selection = getSelection();
  selection?.removeAllRanges();
  selection?.addRange(range);
  selected = new StaticRange(range);
}

/** The find made this selection, not the user, so it is not a text to highlight. Ask at each change of the selection. */
export function isFindSelection(selection: Selection | null): boolean {
  if (!selected) return false;
  const now = selection?.rangeCount ? selection.getRangeAt(0) : null;
  const same =
    now?.startContainer === selected.startContainer && now.startOffset === selected.startOffset && now.endContainer === selected.endContainer && now.endOffset === selected.endOffset;
  if (!same) selected = null;
  return same;
}

function dropSelection() {
  if (isFindSelection(getSelection())) getSelection()?.removeAllRanges();
  selected = null;
}

/** Scrolls to a range if it is not well in view. Not smooth, so that the next search knows where the reader is. */
function reveal(range: Range, scroller: HTMLElement) {
  // A wide table or code block scrolls on its own.
  for (let el = range.startContainer.parentElement; el && el !== scroller; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth && /auto|scroll/.test(getComputedStyle(el).overflowX)) intoViewSideways(range, el);
  }
  intoViewSideways(range, scroller);
  const place = range.getBoundingClientRect();
  const view = scroller.getBoundingClientRect();
  if (place.top < view.top + 40 || place.bottom > view.bottom - 40) scroller.scrollTop += place.top - view.top - view.height * 0.35;
  if (!registry()) select(range);
}

function intoViewSideways(range: Range, scroller: HTMLElement) {
  const place = range.getBoundingClientRect();
  const view = scroller.getBoundingClientRect();
  if (place.left < view.left || place.right > view.right) scroller.scrollLeft += place.left - view.left - view.width * 0.3;
}

/** The first match that ends below the top of the view, or the number of matches. */
function firstInView(pieces: Piece[], matches: Match[], scroller: HTMLElement): number {
  const top = scroller.getBoundingClientRect().top;
  return firstIndex(matches.length, (i) => (rangeOf(pieces, matches[i])?.getBoundingClientRect().bottom ?? 0) > top);
}

/** The view of an article in a paged layout, for the find. */
export interface Pages {
  /** The page on the screen. */
  now(): number;
  /** The page where a range begins. */
  of(range: Range): number;
  turnTo(page: number): void;
}

/** The first match on this page or after it, or the number of matches. */
function firstOnPage(pieces: Piece[], matches: Match[], pages: Pages): number {
  const now = pages.now();
  return firstIndex(matches.length, (i) => {
    const range = rangeOf(pieces, matches[i]);
    return !!range && pages.of(range) >= now;
  });
}

/** Shows the page of a range. A wide or long table scrolls on its own. */
function revealPage(range: Range, pages: Pages, root: HTMLElement) {
  const page = pages.of(range);
  if (page !== pages.now()) pages.turnTo(page);
  for (let el = range.startContainer.parentElement; el && el !== root; el = el.parentElement) {
    if (el.scrollWidth > el.clientWidth && /auto|scroll/.test(getComputedStyle(el).overflowX)) intoViewSideways(range, el);
    if (el.scrollHeight > el.clientHeight && /auto|scroll/.test(getComputedStyle(el).overflowY)) {
      const [place, view] = [range.getBoundingClientRect(), el.getBoundingClientRect()];
      if (place.top < view.top || place.bottom > view.bottom) el.scrollTop += place.top - view.top - view.height * 0.35;
    }
  }
  if (!registry()) select(range);
}

// ---------------------------------------------------------------- finders

export interface FindState {
  /** The current match, from 0. -1 if there is none, or if its number is not known yet. */
  index: number;
  total: number;
  /** False while pages of a PDF are still read, so there can be more matches. */
  done: boolean;
  /** The PDF has no text at all. */
  noText: boolean;
}

export const NOTHING: FindState = { index: -1, total: 0, done: true, noText: false };

/** The find of one open document. */
export interface Finder {
  /** Marks all matches. With `go` it also goes to the first one from here on. */
  search(query: string, go: boolean): void;
  /** Goes to the next match (1) or the one before (-1). */
  step(by: 1 | -1): void;
  /** The text or its nodes were made again. This does not scroll. */
  refresh(): void;
  /** Removes the marks. The finder can be used again. */
  close(): void;
  /** Closes it for good, and forgets the text. */
  free(): void;
}

/** The limit for the marks in an article. With more matches than this, those around the current one are marked. */
const MAX_MARKS = 20_000;
/** With that many matches, the marks move on when the current match has fewer marked ones than this before or after it. */
const MARKS_AHEAD = 2_000;

interface Article {
  /** All of the text, also what cannot be seen. The offsets are in it. */
  source: string;
  text: FoldedText;
  /** The text nodes that can be seen. */
  pieces: Piece[];
}

/** The text of an article that can be seen, with a stop between blocks. */
function readArticle(root: HTMLElement): Article {
  const text = new Folder();
  const pieces: Piece[] = [];
  let at = 0;
  const visit = (parent: Element, visible: boolean) => {
    // Only the summary of closed details can be seen.
    const closed = parent.tagName === 'DETAILS' && !(parent as HTMLDetailsElement).open;
    const summary = closed ? parent.querySelector(':scope > summary') : null;
    for (const node of parent.childNodes) {
      if (node.nodeType !== Node.TEXT_NODE && node.nodeType !== Node.ELEMENT_NODE) continue;
      const hidden = closed && node !== summary;
      if (node.nodeType === Node.TEXT_NODE) {
        const { data } = node as Text;
        if (visible && data && !hidden) {
          pieces.push({ node: node as Text, start: at });
          text.add(data, at);
        }
        at += data.length;
        continue;
      }
      const el = node as HTMLElement;
      if (el.tagName === 'BR' && !hidden) text.space(at);
      // The text in a player is for browsers that cannot play it.
      const style = hidden || el.tagName === 'VIDEO' || el.tagName === 'AUDIO' ? null : getComputedStyle(el);
      if (!style || style.display === 'none') {
        at += el.textContent?.length ?? 0;
        continue;
      }
      const inline = /^(inline|contents|ruby)/.test(style.display);
      if (!inline) text.stop(at);
      visit(el, style.visibility === 'visible');
      if (!inline) text.stop(at);
    }
  };
  visit(root, true);
  return { source: root.textContent ?? '', text: text.done(), pieces };
}

export class ArticleFinder implements Finder {
  private query = '';
  /** Kept until the nodes change (`refresh`). */
  private read: Article | null = null;
  private matches: Match[] = [];
  private index = -1;
  /** Where the current match is, and where the view was then. A longer query goes on from there, if the user did not scroll. */
  private anchor: { start: number; top: number } | null = null;
  /** The matches that are marked now, from which one on. */
  private marked: { matches: Match[]; from: number } | null = null;

  constructor(
    private root: () => HTMLElement | undefined,
    private scroller: () => HTMLElement | undefined,
    private tell: (state: FindState) => void,
    /** Called before the find scrolls to a match. */
    private jumping: () => void,
    /** Null while the text scrolls. */
    private pages: () => Pages | null = () => null,
  ) {}

  /** Where the view is. */
  private at(scroller: HTMLElement): number {
    return this.pages()?.now() ?? scroller.scrollTop;
  }

  search(query: string, go: boolean) {
    const [root, scroller] = [this.root(), this.scroller()];
    this.query = foldQuery(query);
    this.index = -1;
    if (!root || !scroller || !this.query) {
      this.matches = [];
      this.anchor = null;
      return this.show();
    }
    this.read ??= readArticle(root);
    this.matches = this.read.text.matches(this.query);
    if (go && this.matches.length) this.go(this.fromHere(scroller), scroller);
    this.show();
  }

  private fromHere(scroller: HTMLElement): number {
    const { anchor, matches } = this;
    const pages = this.pages();
    const { pieces } = this.read!;
    const first =
      anchor?.top === this.at(scroller)
        ? firstIndex(matches.length, (i) => matches[i].start >= anchor.start)
        : pages
          ? firstOnPage(pieces, matches, pages)
          : firstInView(pieces, matches, scroller);
    return first % matches.length;
  }

  step(by: 1 | -1) {
    const scroller = this.scroller();
    const { length } = this.matches;
    if (!scroller || !length) return;
    this.go(this.index < 0 ? this.fromHere(scroller) : (this.index + by + length) % length, scroller);
    this.show();
  }

  private go(index: number, scroller: HTMLElement) {
    this.index = index;
    const range = rangeOf(this.read!.pieces, this.matches[index]);
    if (range) {
      const pages = this.pages();
      this.jumping();
      if (pages) revealPage(range, pages, scroller);
      else reveal(range, scroller);
    }
    this.anchor = { start: this.matches[index].start, top: this.at(scroller) };
  }

  refresh() {
    const [root, scroller] = [this.root(), this.scroller()];
    const before = this.read;
    this.read = null;
    if (!this.query || !root || !scroller) return;
    this.read = readArticle(root);
    const current = this.matches[this.index];
    this.matches = this.read.text.matches(this.query);
    if (this.read.source !== before?.source) this.anchor = null;
    if (current) {
      // The same text with other nodes keeps the current match, if it can still be seen.
      const same = this.read.source === before?.source ? firstIndex(this.matches.length, (i) => this.matches[i].start >= current.start) : -1;
      if (this.matches[same]?.start === current.start) this.index = same;
      else this.index = this.matches.length ? this.fromHere(scroller) : -1;
    }
    this.show();
  }

  /** The first match to mark. It stays the same as long as it can, so that a step marks only the current match again. */
  private firstMarked(): number {
    const { matches, index, marked } = this;
    if (matches.length <= MAX_MARKS) return 0;
    if (marked?.matches === matches) {
      const { from } = marked;
      const to = from + MAX_MARKS;
      if ((from === 0 || index >= from + MARKS_AHEAD) && (to >= matches.length || index < to - MARKS_AHEAD)) return from;
    }
    return Math.max(0, Math.min(index - MAX_MARKS / 2, matches.length - MAX_MARKS));
  }

  private show() {
    const { matches, index } = this;
    const range = (match: Match) => rangeOf(this.read!.pieces, match);
    const from = this.firstMarked();
    if (this.marked?.matches !== matches || this.marked.from !== from) {
      markAll(matches.slice(from, from + MAX_MARKS).map(range).filter((r) => r !== null));
      this.marked = { matches, from };
    }
    markCurrent(matches[index] ? range(matches[index]) : null);
    if (index < 0) dropSelection();
    this.tell({ index, total: matches.length, done: true, noText: false });
  }

  close() {
    this.query = '';
    this.read = null;
    this.matches = [];
    this.index = -1;
    this.anchor = this.marked = null;
    clearMarks();
  }

  free() {
    this.close();
  }
}

/** What the find needs from the view of a PDF. Pages count from 1. */
export interface PdfPages {
  /** The number of pages, when the PDF is open. 0 if it did not open. */
  opened: Promise<number>;
  /** The text of a page, the same as that of its text layer (`pageModel`). */
  text(page: number): Promise<string>;
  /** The page at the top of the view. */
  top(): number;
  scroller(): HTMLElement | undefined;
  /** Called before the find scrolls to a match. */
  jumping(): void;
  /** The text layers that are there now. */
  layers(): [page: number, layer: HTMLElement][];
  /** Scrolls to a page if it has no text layer yet, and waits for it. */
  layer(page: number): Promise<HTMLElement | null>;
}

/** The text of a page. A word that a hyphen divides at the end of a line is one word. Other line ends are spaces. */
function foldPage(raw: string): FoldedText {
  const text = new Folder();
  let at = 0;
  for (const m of raw.matchAll(/(\p{L})-\n(?=\p{Ll})/gu)) {
    const cut = m.index + m[1].length;
    text.add(raw.slice(at, cut), at);
    at = cut + 2;
  }
  text.add(raw.slice(at), at);
  return text.done();
}

const piecesOf = (layer: HTMLElement) => pageModel(layer).segs.filter((s) => s.node.nodeType === Node.TEXT_NODE).map((s): Piece => ({ node: s.node as Text, start: s.start }));

/** Reads the pages one after the other, from the one in view on, and keeps their text as long as the PDF is open. */
export class PdfFinder implements Finder {
  private query = '';
  private texts: FoldedText[] = [];
  /** The matches of each page that was searched. */
  private matches: Match[][] = [];
  private pages = 0;
  private current: { page: number; k: number } | null = null;
  /** As in `ArticleFinder`. `top` is null while the page is not there yet. */
  private anchor: { page: number; start: number; top: number | null } | null = null;
  private done = true;
  private searching: Promise<void> = Promise.resolve();
  /** Increases with each search and each step, so that an older one stops. */
  private run = 0;
  private going = 0;

  constructor(private pdf: PdfPages, private tell: (state: FindState) => void) {}

  search(query: string, go: boolean) {
    this.run++;
    this.going++;
    this.query = foldQuery(query);
    this.matches = [];
    this.current = null;
    this.done = !this.query;
    if (!this.query) this.anchor = null;
    this.show();
    if (this.query) this.searching = this.readAll(this.run, go).catch(() => {});
  }

  private async readAll(run: number, go: boolean) {
    this.pages = await this.pdf.opened;
    if (run !== this.run) return;
    const scroller = this.pdf.scroller();
    const anchor = this.anchor && (this.anchor.top === null || this.anchor.top === scroller?.scrollTop) ? this.anchor : null;
    const first = anchor?.page ?? this.pdf.top();
    let told = performance.now();
    for (let i = 0; i < this.pages; i++) {
      const page = ((first - 1 + i) % this.pages) + 1;
      const text = this.texts[page] ?? foldPage(await this.pdf.text(page).catch(() => ''));
      // The reader can be closed by now, and then nothing is kept.
      if (run !== this.run) return;
      this.texts[page] = text;
      const found = (this.matches[page] = text.matches(this.query));
      if (go && !this.current && found.length) {
        const k = i > 0 ? 0 : anchor ? firstIndex(found.length, (n) => found[n].start >= anchor.start) : this.firstInView(page, found);
        if (k < found.length) this.go(page, k);
      }
      if (performance.now() - told > 100) {
        this.show();
        // Also lets the page paint and take keys when all texts are here already.
        await new Promise((next) => setTimeout(next));
        if (run !== this.run) return;
        told = performance.now();
      }
    }
    this.done = true;
    // All matches are above the place where the search began, on the same page.
    if (go && !this.current && this.matches[first]?.length) this.go(first, 0);
    this.show();
  }

  private firstInView(page: number, found: Match[]): number {
    const layer = this.pdf.layers().find(([n]) => n === page)?.[1];
    const scroller = this.pdf.scroller();
    return layer && scroller ? firstInView(piecesOf(layer), found, scroller) : 0;
  }

  async step(by: 1 | -1) {
    if (!this.query) return;
    const run = this.run;
    const going = ++this.going;
    let at = this.current;
    if (!at) {
      await this.searching;
      if (run !== this.run || going !== this.going) return;
      if (!this.current && this.matches.some((m) => m.length)) this.searching = this.readAll(++this.run, true).catch(() => {});
      return;
    }
    if (this.matches[at.page]?.[at.k + by]) return this.go(at.page, at.k + by);
    for (let i = 1; i <= this.pages; i++) {
      const page = ((at.page - 1 + by * i + this.pages * 2) % this.pages) + 1;
      // This page is not read yet.
      if (!this.matches[page]) await this.searching;
      if (run !== this.run || going !== this.going) return;
      const n = this.matches[page]?.length;
      if (n) return this.go(page, by > 0 ? 0 : n - 1);
    }
  }

  /** Makes this the current match, and shows it when its page is there. */
  private async go(page: number, k: number) {
    const going = ++this.going;
    this.current = { page, k };
    const match = this.matches[page][k];
    this.anchor = { page, start: match.start, top: null };
    this.show();
    const layer = await this.pdf.layer(page);
    if (going !== this.going) return;
    const range = layer && rangeOf(piecesOf(layer), match);
    const scroller = this.pdf.scroller();
    if (range && scroller) {
      this.pdf.jumping();
      reveal(range, scroller);
    }
    this.anchor.top = scroller?.scrollTop ?? null;
    this.refresh();
  }

  /** Marks the matches on the pages that are there. Call it when a text layer comes, goes or is painted. */
  refresh() {
    if (!this.query) return;
    const ranges: Range[] = [];
    let now: Range | null = null;
    for (const [page, layer] of this.pdf.layers()) {
      const found = this.matches[page];
      if (!found?.length) continue;
      const pieces = piecesOf(layer);
      found.forEach((match, k) => {
        const range = rangeOf(pieces, match);
        if (!range) return;
        ranges.push(range);
        if (this.current?.page === page && this.current.k === k) now = range;
      });
    }
    markAll(ranges);
    markCurrent(now);
  }

  private show() {
    const { current, matches, done } = this;
    let total = 0;
    let before = 0;
    matches.forEach((m, page) => {
      total += m.length;
      if (current && page < current.page) before += m.length;
    });
    this.refresh();
    if (!this.query) {
      markAll([]);
      markCurrent(null);
    }
    if (!current) dropSelection();
    // The number of a match is known when the pages before it are.
    this.tell({ index: current && done ? before + current.k : -1, total, done, noText: done && !!this.query && this.pages > 0 && this.texts.every((t) => !t.text.trim()) });
  }

  close() {
    this.run++;
    this.going++;
    this.query = '';
    this.matches = [];
    this.current = this.anchor = null;
    this.done = true;
    clearMarks();
  }

  free() {
    this.close();
    this.texts = [];
  }
}
