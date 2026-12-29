import { byPosition, pageOfOffset, spanOf, textMarksIn, type Color, type Flat } from './highlight.ts';
import { applyTags, markRange, mergedReview, newId, rowOfNew, tagChange, type MarkChange, type MarkRange, type NewHighlight, type ShownText } from './queue.ts';
import { ApiError } from './requests.ts';
import { mergeHighlights } from './syncrules.ts';
import { rangeBack, textOf, type Span } from './words.ts';
import type { Highlight } from './types';

/**
 * The highlights of the open document, and every change of them by the user. A change shows at once, except a colour, and goes back if
 * the server refuses it. The reader says where in the text a change is, and paints the list. No browser code, so `node --test` runs it.
 *
 * - An answer has only the fields that its request changed taken from it (`patch`): it can be older than another change.
 * - A list of the server can be from before a change here. Which highlights it says nothing about is in `touched` and `making`.
 * - Every function also works to its end when the reader closes in the meantime, and an undo does so much later.
 */

export interface MarksHost {
  /** The requests of `api.ts`. Each one waits in the queue if the server is not there. */
  add(docId: string, id: string, body: NewHighlight, replaces: string[]): Promise<Pick<Highlight, 'created_at' | 'updated_at'>>;
  /** `h` is the highlight as the user saw it. */
  update(h: Highlight, change: MarkChange): Promise<Highlight>;
  remove(h: Highlight): Promise<unknown>;
  /** The highlights of a document that is closed by now. */
  load(docId: string): Promise<Highlight[]>;
  /** False if no change is possible now. The user has heard why. */
  mayChange(): boolean;
  /** Changes wait on this device, so an answer can lack what another device did. */
  waits(): boolean;
  /** The text of a note that the server does not have yet. */
  draft(id: string): string | undefined;
  /** Such a note is of no use any more. */
  forgetDraft(id: string): void;
  error(e: unknown): void;
  pushUndo(label: string, run: () => Promise<string | void>): void;
  show(list: Highlight[]): void;
  /** This highlight is new, and in the list from now on. */
  made(id: string): void;
  /** The place of a highlight in the text is another one. */
  moved(): void;
  /** The server knows other tags now. */
  tagsChanged(): void;
  /** The server has another text than the one that shows, so the offsets are wrong. `range`: that of a highlight was to change. */
  textIsOld(what: 'new' | 'range'): void;
  /** An undo gave a highlight this range. The reader that is open by then can be another one, or none. */
  rangeSet(id: string, range: MarkRange): void;
}

/** The words of a new highlight, and where it begins in the text of a PDF. */
export interface MarkText {
  textOf(span: Span): string;
  pageOf(start: number): number | null;
}

const isStatus = (e: unknown, status: number) => e instanceof ApiError && e.status === status;

export class Marks {
  private readonly docId: string;
  private readonly host: MarksHost;
  private all: Highlight[] = [];
  /** When the user made, changed or deleted a highlight, by its id. */
  private readonly touched = new Map<string, number>();
  /**
   * The new highlights whose request has no answer yet, those that they replace, and those whose range changes. By id, how many
   * requests that are: a second merge can take in a highlight that the first one still makes.
   */
  private readonly making = new Map<string, number>();
  /** The new highlights whose request failed. The server does not have them, unless a list of it says so (`take`): the answer can be lost. */
  private readonly refused = new Set<string>();
  /** The last tags of each highlight that were sent. */
  private readonly sentTags = new Map<string, string[]>();
  private tagSaves: Promise<unknown> = Promise.resolve();
  private closed = false;

  constructor(docId: string, host: MarksHost) {
    this.docId = docId;
    this.host = host;
  }

  /** The reader is gone. What runs goes on, but nothing loads for the screen any more. */
  close() {
    this.closed = true;
  }

  get list(): readonly Highlight[] {
    return this.all;
  }

  find(id: string | null | undefined): Highlight | undefined {
    return this.all.find((h) => h.id === id);
  }

  private show(list: Highlight[]) {
    this.all = list;
    this.host.show(list);
  }

  private touch(id: string) {
    this.touched.set(id, Date.now());
  }

  /** No list says anything about this highlight until `release`. */
  private hold(id: string) {
    this.making.set(id, (this.making.get(id) ?? 0) + 1);
  }

  private release(id: string) {
    const others = (this.making.get(id) ?? 0) - 1;
    if (others > 0) this.making.set(id, others);
    else this.making.delete(id);
    this.touch(id);
  }

  /** The highlights of the local copy, before anything else is known. */
  open(list: Highlight[]) {
    this.show(list);
  }

  /** Takes the highlights of an answer to a request from this time. The list stays the same object if nothing is different. */
  take(answer: Highlight[], since: number) {
    for (const h of answer) this.refused.delete(h.id);
    const touched = new Set([...this.making.keys(), ...[...this.touched].filter(([, at]) => at >= since).map(([id]) => id)]);
    const merged = mergeHighlights(this.all, answer, touched);
    if (merged !== this.all) this.show([...merged].sort(byPosition));
  }

  /** Shows new values of a highlight. */
  patch(id: string, values: Partial<Highlight>) {
    this.touch(id);
    this.show(this.all.map((h) => (h.id === id ? { ...h, ...values } : h)));
  }

  showRange(id: string, range: MarkRange) {
    this.touch(id);
    this.show(this.all.map((h) => (h.id === id ? { ...h, text_page: null, ...range } : h)).sort(byPosition));
    if (!this.closed) this.host.moved();
  }

  /** Those that are there already stay as they are. */
  private putBack(list: Highlight[]) {
    this.show([...this.all, ...list.filter((h) => !this.find(h.id) && !this.refused.has(h.id))].sort(byPosition));
  }

  // ------------------------------------------------------------ new ones

  /**
   * A new highlight of text takes the place of those that it touches, with their notes, tags and colour. An image stays one of its own.
   * `page` is set for the pages of a PDF: the offsets are then into the text of that page, and only highlights there merge. In the text
   * of a PDF the page is only for the order and the label. Gives the highlight, or nothing if there is no text or it failed.
   */
  async add(at: Span & { page?: number }, text: MarkText, shown: ShownText): Promise<Highlight | undefined> {
    const page = at.page ?? null;
    const old = textMarksIn(this.all, at, { page, touching: true });
    const start = Math.min(at.start, ...old.map((h) => h.start_offset));
    const end = Math.max(at.end, ...old.map((h) => h.end_offset));
    const words = text.textOf({ start, end });
    if (!words.trim()) return;
    const body: NewHighlight = {
      text: words,
      start_offset: start,
      end_offset: end,
      page: at.page,
      text_page: text.pageOf(start) || undefined,
      note: old.map((h) => this.host.draft(h.id) ?? h.note).filter(Boolean).join('\n') || undefined,
      color: old[0]?.color,
      review: mergedReview(old),
      tags: [...new Set(old.flatMap((h) => h.tags))],
      ...shown,
    };
    return this.make(body, old);
  }

  addImage(image: string, at: number, text: string, shown: ShownText): Promise<Highlight | undefined> {
    return this.make({ text, start_offset: at, end_offset: at, image, ...shown });
  }

  /** `old`: the highlights that the new one takes the place of. */
  private async make(body: NewHighlight, old: Highlight[] = []): Promise<Highlight | undefined> {
    const id = newId();
    const replaces = old.map((h) => h.id);
    const changing = [id, ...replaces];
    // It is there before the answer. Without it, the user would select the text again.
    for (const x of changing) this.hold(x);
    this.show([...this.all.filter((h) => !replaces.includes(h.id)), rowOfNew(id, this.docId, body, new Date().toISOString())].sort(byPosition));
    this.host.made(id);
    try {
      const { created_at, updated_at } = await this.host.add(this.docId, id, body, replaces);
      this.patch(id, { created_at, updated_at });
      for (const h of old) await this.replaced(h);
      return this.find(id);
    } catch (e) {
      this.refused.add(id);
      this.show(this.all.filter((h) => h.id !== id));
      this.putBack(old);
      this.host.error(e);
      // The full article arrived in the meantime, or a new text of the PDF.
      if (isStatus(e, 409) && !this.closed) this.host.textIsOld('new');
    } finally {
      for (const x of changing) this.release(x);
    }
  }

  /** Deletes a highlight that a new one took the place of. If that fails, both are there, because nothing may get lost. */
  private async replaced(h: Highlight) {
    try {
      await this.host.remove(h);
    } catch (e) {
      // One that is gone already is fine.
      if (!isStatus(e, 404)) {
        this.putBack([h]);
        return this.host.error(e);
      }
    }
    // Its note is in the new one.
    this.host.forgetDraft(h.id);
  }

  // ------------------------------------------------------------ changes

  async remove(h: Highlight) {
    if (!this.host.mayChange()) return;
    this.touch(h.id);
    this.show(this.all.filter((x) => x.id !== h.id));
    try {
      await this.host.remove(h);
      this.host.forgetDraft(h.id);
    } catch (e) {
      this.host.error(e);
      // It is still there. A highlight that is gone on the server too does not come back.
      if (!isStatus(e, 404)) this.putBack([h]);
    }
  }

  /** The new colour shows when the server or the queue has it. The answers come in the order of the changes (`order.ts`). */
  async setColor(h: Highlight, color: Color) {
    try {
      const { updated_at } = await this.host.update(h, { color });
      this.patch(h.id, { updated_at, color });
    } catch (e) {
      this.host.error(e);
    }
  }

  /** Shows the new tags at once, so that a second tag adds to the first one, and saves them in the same order. */
  setTags(h: Highlight, tags: string[]) {
    if (!this.host.mayChange()) return;
    this.touch(h.id);
    // What was on the screen, which a sync can have changed since the last time. Only the difference is sent.
    const { add, remove } = tagChange(h.tags, tags);
    const change = (to: (tags: string[]) => string[]) => this.show(this.all.map((x) => (x.id === h.id ? { ...x, tags: to(x.tags) } : x)));
    this.sentTags.set(h.id, tags);
    change(() => tags);
    this.tagSaves = this.tagSaves.then(async () => {
      try {
        const updated = await this.host.update(h, { tags });
        this.touch(h.id);
        // The server can know tags of another device. This one alone cannot.
        if (this.sentTags.get(h.id) === tags && !this.host.waits()) change(() => updated.tags);
        if (!this.closed) this.host.tagsChanged();
      } catch (e) {
        change((now) => applyTags(now, { add: remove, remove: add }));
        this.host.error(e);
      }
    });
  }

  // ------------------------------------------------------------ the range

  /** Gives a highlight of text another range. `text` is the one that shows, `pdf` says that it is that of a PDF, and `rev` is its `content_rev`. */
  async setRange(h: Highlight, span: Span, text: Flat, pdf: boolean, rev?: number) {
    const before = markRange(h);
    const range: MarkRange = { start_offset: span.start, end_offset: span.end, text: textOf(text, span), ...(pdf && { text_page: pageOfOffset(text, span.start) ?? undefined }) };
    // Without the nodes, because an undo can come much later.
    const was = { text: text.text, breaks: text.breaks, pages: text.pages, rev };
    this.hold(h.id);
    this.showRange(h.id, range);
    try {
      const saved = await this.host.update(h, { range, ...(rev !== undefined && { content_rev: rev }) });
      // An older server does not know the range, and leaves it out.
      if (saved.start_offset !== range.start_offset || saved.end_offset !== range.end_offset) throw new Error('This server cannot change a highlight yet.');
      this.patch(h.id, { updated_at: saved.updated_at });
      this.host.pushUndo('Highlight changed', () => this.undoRange(h.id, before, was));
    } catch (e) {
      const now = this.find(h.id);
      if (now?.start_offset === span.start && now.end_offset === span.end) this.showRange(h.id, before);
      this.host.error(e);
      // The text of the PDF was made again.
      if (isStatus(e, 409) && !this.closed) this.host.textIsOld('range');
    } finally {
      this.release(h.id);
    }
  }

  /** The document can be closed by now, or open again. Gives what to say, if not all of the old range came back. */
  private async undoRange(id: string, before: MarkRange, text: Pick<Flat, 'text' | 'breaks' | 'pages'> & { rev?: number }): Promise<string | void> {
    const gone = 'This highlight is gone.';
    const list = this.closed ? await this.host.load(this.docId).catch((e) => (isStatus(e, 404) ? [] : Promise.reject(e))) : this.all;
    const now = list.find((h) => h.id === id);
    if (!now) return gone;
    const others = list.filter((h) => h.id !== id && !h.image && h.page == null).map(spanOf);
    const span = rangeBack(text, spanOf(before), spanOf(now), others);
    if (!span) return 'Nothing changed. Another highlight is there now.';
    const whole = span.start === before.start_offset && span.end === before.end_offset;
    const range: MarkRange = whole ? before : { start_offset: span.start, end_offset: span.end, text: textOf(text, span), ...(before.text_page && { text_page: pageOfOffset(text, span.start) ?? undefined }) };
    try {
      // Its offsets are into the text of then.
      await this.host.update(now, { range, ...(text.rev !== undefined && { content_rev: text.rev }) });
    } catch (e) {
      if (isStatus(e, 404)) return gone;
      throw e;
    }
    this.host.rangeSet(id, range);
    if (!whole) return 'Undone up to the next highlight.';
  }
}
