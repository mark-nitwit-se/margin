<script lang="ts">
  import { flushSync, onMount, tick, untrack } from 'svelte';
  import { api, ApiError } from '../lib/api';
  import { ArticleFinder, isFindSelection, NOTHING, type Finder, type FindState } from '../lib/find';
  import { byPosition, elementOffsets, notebookMarkdown, paint, rangeOffsets } from '../lib/highlight';
  import { prepareArticle, StoredImages } from '../lib/images';
  import { narrow, phone, shortBar, tightBar } from '../lib/layout.svelte';
  import type { PageAnchor } from '../lib/pdftext';
  import { isFindKey } from '../lib/shortcuts';
  import { app, LOCATION_LABEL, type OpenReader } from '../lib/state.svelte';
  import type { Doc, Highlight, Location } from '../lib/types';
  import { copyText, isTyping, openExternal, publishedInWords, readingTime, relativeDate } from '../lib/util';
  import {
    Archive, ArrowDown, ArrowLeft, ArrowUp, ALargeSmall, Clock, Copy, Download, Ellipsis, ExternalLink, Highlighter, Inbox, Info, LoaderCircle, Minus, NotebookPen, Pencil, Plus, RotateCw, Search, Star, Tag, Trash2,
    TriangleAlert, Heart, X, ZoomIn, ZoomOut,
  } from '@lucide/svelte';
  import FindBar from './FindBar.svelte';
  import HighlightTags from './HighlightTags.svelte';
  import TagEditor from './TagEditor.svelte';
  import ThemeChoice from './ThemeChoice.svelte';
  import PdfView from './PdfView.svelte';

  let { id }: { id: string } = $props();

  const COLORS = ['yellow', 'green', 'blue', 'pink'];
  const moveIcons: Record<Location, typeof Inbox> = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };

  let doc = $state<Doc | null>(null);
  let highlights = $state<Highlight[]>([]);
  let error = $state('');
  let pdfData = $state.raw<ArrayBuffer | null>(null);
  let pdfView = $state<ReturnType<typeof PdfView>>();
  let zoom = $state(1);
  let progress = $state(0);
  type Panel = 'info' | 'notebook' | null;
  const savedPanel = () => localStorage.getItem('margin.panel') as 'info' | 'notebook' | '' | null;
  /** In a narrow window the panel covers the text, so it starts closed. Only `setPanel` saves what the user chose. */
  let panel = $state<Panel>(narrow.current ? null : savedPanel() || 'info');
  let wasNarrow = narrow.current;
  let barHeight = $state(0);
  let typeOpen = $state(false);
  let popover = $state<{ hid: string; x: number; y: number } | null>(null);
  let focusIdx = $state(-1);
  /** The highlight whose tags are edited in the Notebook. */
  let tagging = $state<string | null>(null);
  let highlightTagInput = $state<HTMLInputElement>();
  /** The highlight that was made last, until the user goes to a paragraph. It counts only while it is in view (`madeInView`). */
  let lastMade: string | null = null;
  let findOpen = $state(false);
  let findBar = $state<ReturnType<typeof FindBar>>();
  let finder = $state.raw<Finder>();
  let found = $state.raw<FindState>(NOTHING);

  let articleEl = $state<HTMLElement>();
  let scrollEl = $state<HTMLElement>();
  let noteEl = $state<HTMLTextAreaElement>();
  let tagInput = $state<HTMLInputElement>();
  let popNoteEl = $state<HTMLTextAreaElement>();
  let blocks: HTMLElement[] = [];
  let restored = false;
  let saveTimer: ReturnType<typeof setTimeout>;
  /** True while the reader waits for the full article of a feed item. */
  let loadingFull = $state(false);
  let fullTimer: ReturnType<typeof setTimeout>;
  let closed = false;
  const storedImages = new StoredImages((hash) => api.image(id, hash));

  const s = $derived(app.settings);
  const active = $derived(popover ? highlights.find((h) => h.id === popover!.hid) : undefined);
  const fontFamily = $derived(s.font === 'serif' ? 'var(--serif)' : s.font === 'mono' ? 'var(--mono)' : 'var(--sans)');

  /** The reader shows the text of the feed. The server can replace that text while the document is open. */
  const feedText = $derived(doc?.category === 'rss' && doc.full_text !== 'done');

  onMount(() => {
    const handle: OpenReader = {
      get doc() {
        return doc;
      },
      update: (updated) => {
        if (doc) doc = keepText(updated, doc);
      },
      get canFind() {
        return canFind;
      },
      find: openFind,
    };
    app.reader = handle;
    (async () => {
      try {
        const [d, hl] = await Promise.all([api.doc(id), api.highlights(id)]);
        highlights = hl;
        doc = d;
        progress = d.reading_progress;
        if (d.category === 'pdf') pdfData = await api.fileData(id);
        const ask = d.full_text === null && !hl.length && /^https?:/i.test(d.url ?? '');
        if (d.category === 'rss' && !d.deleted_at && (ask || d.full_text === 'pending')) waitForFullText();
      } catch (e) {
        error = (e as Error).message;
      }
    })();
    return () => {
      closed = true;
      if (app.reader === handle) app.reader = null;
      storedImages.close();
      finder?.free();
      clearTimeout(saveTimer);
      clearTimeout(fullTimer);
      if (doc) saveProgress();
    };
  });

  // The window became narrow or wide. This is not a choice of the user, so it saves nothing.
  $effect(() => {
    if (narrow.current === wasNarrow) return;
    wasNarrow = narrow.current;
    panel = narrow.current ? null : (savedPanel() ?? 'info') || null;
  });

  /** On a phone the panel covers all of the text. */
  const covered = $derived(phone.current && !!panel);
  $effect(() => {
    if (scrollEl) scrollEl.inert = covered;
  });

  /** For what the user does. The panel beside the text comes back with the next document. The one over the text does not. */
  function setPanel(to: Panel) {
    panel = to;
    if (to !== 'notebook') tagging = null;
    if (!narrow.current) localStorage.setItem('margin.panel', to ?? '');
    else if (to) {
      typeOpen = false;
      closeFind();
    }
  }

  function toggleType() {
    typeOpen = !typeOpen;
    // The panel over the text would cover it.
    if (typeOpen && narrow.current) setPanel(null);
  }

  // While the server still reads this document, check it each time the counts are polled.
  $effect(() => {
    void app.counts;
    if (doc?.status !== 'processing') return;
    untrack(() => checkStatus());
  });

  async function checkStatus() {
    try {
      const d = await api.doc(id);
      if (!doc || d.status === doc.status) return;
      if (d.category === 'pdf') {
        // The PDF is already open. Only its details change.
        doc = { ...doc, title: d.title, excerpt: d.excerpt, word_count: d.word_count, status: d.status, error: d.error };
      } else {
        doc = d;
      }
      app.patchLocal(d);
    } catch {}
  }

  /** Asks for the full article of a feed item, and looks again every 2 seconds for a minute. Later it shows at the next open. */
  async function waitForFullText(again = false) {
    const until = Date.now() + 60_000;
    loadingFull = true;
    const look = async (again: boolean) => {
      try {
        const { full_text } = await api.fullText(id, again);
        if (closed || !doc) return;
        // A highlight that came too late can have brought it already.
        if (full_text === 'done') {
          if (feedText) await showFullText();
        } else doc.full_text = full_text;
        if (full_text !== 'pending') {
          loadingFull = false;
          return;
        }
      } catch {
        // The server may be restarting. The next look can work.
      }
      if (closed) return;
      if (Date.now() < until) fullTimer = setTimeout(() => look(false), 2000);
      else loadingFull = false;
    };
    await look(again);
  }

  /** Puts the full article in the place of the text of the feed. The reader stays where it is in the page. */
  async function showFullText() {
    const d = await api.doc(id);
    if (closed || !doc) return;
    popover = null;
    focusIdx = -1;
    doc = d;
    app.patchLocal(d);
    await tick();
    onScroll();
  }

  async function retry() {
    if (!doc || doc.status !== 'failed') return;
    const updated = await app.retry(doc);
    if (updated) doc = keepText(updated, doc);
  }

  // Renders the article and paints the highlights again when either changes.
  $effect(() => {
    const html = doc?.content_html;
    const list = highlights;
    if (!articleEl || html === undefined) return;
    articleEl.replaceChildren(prepareArticle(html, doc?.images ?? []));
    paint(articleEl, list);
    storedImages.show(articleEl, untrack(() => scrollEl) ?? null);
    blocks = Array.from(articleEl.querySelectorAll<HTMLElement>('p, li, blockquote, h1, h2, h3, h4, h5, h6, pre, figure, td')).filter(
      (el) => !el.querySelector('p, li, blockquote, pre') && (el.textContent ?? '').trim().length > 0,
    );
    blocks[focusIdx]?.classList.add('focused');
    // The marks of the find were on the old nodes.
    untrack(() => findOpen && finder?.refresh());
    if (!restored) {
      restored = true;
      tick().then(() => {
        if (scrollEl && doc && doc.reading_progress > 0.01) {
          scrollEl.scrollTop = doc.reading_progress * (scrollEl.scrollHeight - scrollEl.clientHeight);
        }
      });
    }
  });

  function onScroll() {
    if (!scrollEl || !restored) return;
    const max = scrollEl.scrollHeight - scrollEl.clientHeight;
    setProgress(max > 0 ? Math.min(1, scrollEl.scrollTop / max) : 1);
  }

  function setProgress(p: number) {
    progress = p;
    popover = null;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(saveProgress, 900);
  }

  function saveProgress() {
    app.progressSave = api.update(id, { reading_progress: progress, feed_text: feedText }).catch(() => {});
  }

  /**
   * A document after a change, which comes without its text. `full_text` is about the text that is shown. A document that
   * was processing stays that way here, so that `checkStatus` loads its text.
   */
  function keepText(updated: Doc, shown: Doc): Doc {
    const status = shown.status === 'processing' ? shown.status : updated.status;
    return { ...updated, status, content_html: shown.content_html, images: shown.images, full_text: shown.full_text };
  }

  function setZoom(z: number) {
    zoom = Math.round(Math.max(0.5, Math.min(4, z)) * 100) / 100;
  }

  // ------------------------------------------------------------ find in document

  const canFind = $derived(doc?.category === 'pdf' ? !!pdfView : !!articleEl && !!doc?.content_html);

  /** Opens the find bar, or goes back to its field. At once and not after a tick, because iOS opens the keyboard only then. */
  function openFind() {
    if (!canFind) return;
    if (!findOpen) {
      if (narrow.current) setPanel(null);
      typeOpen = false;
      const tell = (state: FindState) => (found = state);
      finder ??= pdfView?.find(tell) ?? new ArticleFinder(() => articleEl, () => scrollEl, tell);
      flushSync(() => (findOpen = true));
    }
    findBar?.focus();
  }

  /** Closes the bar. The focus was in it, so the keys of the reader work again. */
  function closeFind() {
    if (!findOpen) return;
    if (findBar?.hasFocus()) (document.activeElement as HTMLElement).blur();
    findOpen = false;
    finder?.close();
  }

  // ------------------------------------------------------------ highlights

  function fullText(start: number, end: number) {
    return (articleEl?.textContent ?? '').slice(start, end).trim().replace(/\s+/g, ' ');
  }

  /** `page` is set for PDFs: offsets are then into that page's text, and only highlights on the same page merge. */
  async function addHighlight(o: { start: number; end: number; page?: number; text?: string }) {
    // A new highlight that touches existing highlights merges with them.
    const page = o.page ?? null;
    const touching = highlights
      .filter((h) => (h.page ?? null) === page && h.start_offset <= o.end && h.end_offset >= o.start)
      .sort(byPosition);
    const start = Math.min(o.start, ...touching.map((h) => h.start_offset));
    const end = Math.max(o.end, ...touching.map((h) => h.end_offset));
    try {
      const note = touching.map((h) => h.note).filter(Boolean).join('\n') || undefined;
      const text = page === null ? fullText(start, end) : (pdfView?.pageText(page, start, end) ?? o.text ?? '');
      const color = touching[0]?.color;
      const tags = [...new Set(touching.flatMap((h) => h.tags))];
      const created = await api.addHighlight(id, { text, start_offset: start, end_offset: end, page: page ?? undefined, note, color, tags, feed_text: feedText });
      await Promise.all(touching.map((h) => api.removeHighlight(h.id)));
      highlights = [...highlights.filter((h) => !touching.includes(h)), created].sort(byPosition);
      lastMade = created.id;
      return created;
    } catch (e) {
      app.error(e);
      // The full article arrived in the meantime, so the offsets were those of the old text.
      if (e instanceof ApiError && e.status === 409) showFullText().catch(() => {});
    }
  }

  async function removeHighlight(h: Highlight) {
    popover = null;
    highlights = highlights.filter((x) => x.id !== h.id);
    await api.removeHighlight(h.id).catch((e) => app.error(e));
  }

  async function patchHighlight(h: Highlight, patch: { note?: string; color?: string }) {
    try {
      const { note, color, updated_at } = await api.updateHighlight(h.id, patch);
      // Only what this changed. The answer can be older than another change, such as new tags.
      const changed = { updated_at, ...('note' in patch && { note }), ...('color' in patch && { color }) };
      highlights = highlights.map((x) => (x.id === h.id ? { ...x, ...changed } : x));
    } catch (e) {
      app.error(e);
    }
  }

  /** The last tags of each highlight that were sent, and those that the server has. */
  const sentTags = new Map<string, string[]>();
  const storedTags = new Map<string, string[]>();
  let tagSaves: Promise<unknown> = Promise.resolve();

  /** Shows the new tags at once, so that a second tag adds to the first one, and saves them in the same order. */
  function setHighlightTags(h: Highlight, tags: string[]) {
    // Before the first change, the server has what is shown.
    if (!storedTags.has(h.id)) storedTags.set(h.id, $state.snapshot(h.tags));
    const show = (tags: string[]) => (highlights = highlights.map((x) => (x.id === h.id ? { ...x, tags } : x)));
    sentTags.set(h.id, tags);
    show(tags);
    tagSaves = tagSaves.then(async () => {
      try {
        const updated = await api.updateHighlight(h.id, { tags });
        storedTags.set(h.id, updated.tags);
        if (sentTags.get(h.id) === tags) show(updated.tags);
        if (!closed) await app.loadHighlightTags();
      } catch (e) {
        if (sentTags.get(h.id) === tags) show(storedTags.get(h.id)!);
        app.error(e);
      }
    });
  }

  /** Opens the tags of a highlight in the Notebook. */
  function tagHighlight(hid: string) {
    popover = null;
    setPanel('notebook');
    tagging = hid;
    app.loadHighlightTags();
    tick().then(() => {
      highlightTagInput?.focus();
      highlightTagInput?.closest('.nb')?.scrollIntoView({ block: 'nearest' });
    });
  }

  /** The highlight that was made last, if the user still sees it. */
  function madeInView(): string | null {
    const view = scrollEl?.getBoundingClientRect();
    if (!lastMade || !view) return null;
    const seen = [...scrollEl!.querySelectorAll(`mark[data-hid="${lastMade}"]`)].some((mark) => {
      const { top, bottom } = mark.getBoundingClientRect();
      return bottom > view.top && top < view.bottom;
    });
    return seen ? lastMade : null;
  }

  /**
   * The selection, which becomes a highlight, or else the highlight of the popover, the one that was just made, or that of
   * the focused paragraph, which gets one.
   */
  async function tagCurrent() {
    const sel = userSelection();
    if (sel) {
      const made = await highlightRange(sel.getRangeAt(0));
      if (made) tagHighlight(made.id);
      return;
    }
    const known = popover?.hid ?? madeInView();
    if (known && highlights.some((h) => h.id === known)) return tagHighlight(known);
    const { o, over } = focusedHighlights();
    if (!o) return setPanel('notebook');
    const h = over[0] ?? (await addHighlight(o));
    if (h) tagHighlight(h.id);
  }

  function showPopover(hid: string, focusNote = false) {
    const mark = scrollEl?.querySelector<HTMLElement>(`mark[data-hid="${hid}"]`);
    if (!mark || !scrollEl) return;
    if (narrow.current) setPanel(null);
    const m = mark.getBoundingClientRect();
    const c = scrollEl.getBoundingClientRect();
    popover = {
      hid,
      x: Math.max(8, Math.min(m.left - c.left, c.width - 308)) + scrollEl.scrollLeft,
      y: m.bottom - c.top + scrollEl.scrollTop + 8,
    };
    if (focusNote) tick().then(() => popNoteEl?.focus());
  }

  /** The text that the user selected. The find can select a match too, and that is not to be highlighted. */
  function userSelection(): Selection | null {
    const sel = window.getSelection();
    return sel && !sel.isCollapsed && (articleEl || pdfView) && !isFindSelection(sel) ? sel : null;
  }

  /** Highlights a selection. A PDF selection over several pages makes one highlight per page. Gives the last one. */
  async function highlightRange(range: Range): Promise<Highlight | undefined> {
    const sel = window.getSelection();
    if (pdfView) {
      const anchors: PageAnchor[] = pdfView.anchors(range);
      if (!anchors.length) return;
      sel?.removeAllRanges();
      let made: Highlight | undefined;
      for (const a of anchors) made = (await addHighlight(a)) ?? made;
      return made;
    } else if (articleEl) {
      const o = rangeOffsets(articleEl, range);
      sel?.removeAllRanges();
      if (o) return addHighlight(o);
    }
  }

  /** The last press was with a finger. A pen selects like a mouse. */
  let touched = false;
  /** A press on the button "Highlight" can end the selection before its click comes. */
  let onButton = false;
  /** The text that a finger selected. The user still moves its ends, so it waits for the button "Highlight". */
  let touchRange = $state.raw<Range | null>(null);

  function onPress(e: PointerEvent) {
    touched = e.pointerType === 'touch';
    onButton = !!(e.target as HTMLElement).closest?.('.touch-highlight');
  }

  function onSelectionChange() {
    const ofFind = isFindSelection(window.getSelection());
    if (onButton) return;
    const sel = window.getSelection();
    const inText = touched && !ofFind && !!sel && !sel.isCollapsed && !!sel.anchorNode?.parentElement?.closest('.article, .textLayer');
    touchRange = inText ? sel.getRangeAt(0).cloneRange() : null;
  }

  async function highlightTouched() {
    const range = touchRange;
    touchRange = null;
    onButton = false;
    if (range) await highlightRange(range);
  }

  function onMouseUp(e: MouseEvent) {
    if (shortBar.current) typeOpen = false;
    const sel = userSelection();
    if (sel) {
      if (touched) return;
      // Alt or Option selects text without a highlight.
      if (!s.autoHighlight || e.altKey) return;
      highlightRange(sel.getRangeAt(0));
      return;
    }
    const mark = (e.target as HTMLElement).closest<HTMLElement>('mark[data-hid]');
    if (mark) showPopover(mark.dataset.hid!);
    else popover = null;
  }

  function onArticleClick(e: MouseEvent) {
    const a = (e.target as HTMLElement).closest('a');
    if (!a) return;
    e.preventDefault();
    const href = a.getAttribute('href') ?? '';
    if (href.startsWith('http')) openExternal(href);
  }

  // ------------------------------------------------------------ keyboard

  function setFocus(i: number) {
    lastMade = null;
    blocks[focusIdx]?.classList.remove('focused');
    focusIdx = Math.max(0, Math.min(i, blocks.length - 1));
    const el = blocks[focusIdx];
    el?.classList.add('focused');
    el?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  }

  function moveFocus(delta: number) {
    if (!blocks.length || !scrollEl) return;
    if (focusIdx < 0) {
      const top = scrollEl.getBoundingClientRect().top;
      const first = blocks.findIndex((b) => b.getBoundingClientRect().bottom > top + 40);
      setFocus(Math.max(0, first));
    } else setFocus(focusIdx + delta);
  }

  function focusedHighlights() {
    const el = blocks[focusIdx];
    const o = el && articleEl ? elementOffsets(articleEl, el) : null;
    return { o, over: o ? highlights.filter((h) => h.start_offset < o.end && h.end_offset > o.start) : [] };
  }

  async function highlightFocused() {
    const sel = userSelection();
    if (sel) {
      await highlightRange(sel.getRangeAt(0));
      return;
    }
    const { o, over } = focusedHighlights();
    if (!o) return;
    if (over.length) for (const h of over) await removeHighlight(h);
    else await addHighlight(o);
  }

  async function noteFocused() {
    const { o, over } = focusedHighlights();
    if (!o) return setPanel('notebook');
    const h = over[0] ?? (await addHighlight(o));
    if (h) tick().then(() => showPopover(h.id, true));
  }

  async function move(to: Location) {
    if (!doc || !app.locations.includes(to) || doc.location === to) return;
    // `id` is the document that is open now, which can be another one after a request.
    const moved = doc.id;
    const i = app.docs.findIndex((d) => d.id === moved);
    let next: Doc | undefined;
    // At the end of the rows that are here, the list can go on.
    if (s.afterMove === 'next' && i >= 0) next = app.docs[i + 1] ?? (await app.neighbour(1)) ?? app.docs[i - 1];
    await app.move(doc, to);
    doc.location = to;
    if (app.openDocId !== moved || app.docs.some((d) => d.id === moved)) return;
    if (next) app.open(next);
    else app.closeDoc();
  }

  /** Runs an action of the menu of the short bar, and closes the menu. */
  function fromMenu(action: () => void) {
    typeOpen = false;
    action();
  }

  /** On a phone the delete button is in the short bar, beside the moves. A document in the Trash keeps it in the menu: there it deletes for good. */
  const deleteInBar = $derived(shortBar.current && !tightBar.current && !!doc && !doc.deleted_at);

  async function remove() {
    if (!doc) return;
    // The user can open the next document before the answer comes.
    const removed = doc.id;
    await app.trash(doc);
    if (app.openDocId === removed) app.closeDoc();
  }

  async function favorite() {
    if (!doc) return;
    const updated = await app.toggleFavorite(doc);
    if (updated) doc.tags = updated.tags;
  }

  function onKey(e: KeyboardEvent) {
    if (app.dialogOpen) return;
    // From the find bar, the key goes to the find of the browser.
    if (isFindKey(e) && canFind && !(findOpen && findBar?.hasFocus())) {
      e.preventDefault();
      openFind();
      return;
    }
    if (isTyping(e)) {
      if (e.key === 'Escape') (e.target as HTMLElement).blur();
      return;
    }
    const action = app.actionFor(e, 'reading');
    // These two also work before the document is here, and after it did not open.
    if (action === 'reading.nextDocument' || action === 'reading.previousDocument') {
      e.preventDefault();
      app.openNeighbour(action === 'reading.nextDocument' ? 1 : -1);
      return;
    }
    if (!action || !doc) return;
    // Escape can also have a use outside the page, such as the end of full screen.
    if (e.key !== 'Escape') e.preventDefault();
    switch (action) {
      case 'reading.back':
        if (popover) popover = null;
        else if (typeOpen) typeOpen = false;
        else if (findOpen) closeFind();
        else if (narrow.current && panel) setPanel(null);
        else app.closeDoc();
        break;
      case 'reading.next':
        if (pdfView) pdfView.scrollStep(1);
        else moveFocus(1);
        break;
      case 'reading.previous':
        if (pdfView) pdfView.scrollStep(-1);
        else moveFocus(-1);
        break;
      case 'reading.highlight':
        highlightFocused();
        break;
      case 'reading.note':
        noteFocused();
        break;
      case 'reading.documentNote':
        setPanel('info');
        tick().then(() => noteEl?.focus());
        break;
      case 'reading.highlightTags':
        tagCurrent();
        break;
      case 'reading.find':
        openFind();
        break;
      case 'reading.tags':
        setPanel('info');
        tick().then(() => tagInput?.focus());
        break;
      case 'reading.metadata':
        app.editMetadata(doc);
        break;
      case 'reading.archive':
        move('archive');
        break;
      case 'reading.later':
        move('later');
        break;
      case 'reading.shortlist':
        move('shortlist');
        break;
      case 'reading.inbox':
        move('inbox');
        break;
      case 'reading.favorite':
        favorite();
        break;
      case 'reading.original':
        if (doc.url) openExternal(doc.url);
        break;
      case 'reading.retry':
        retry();
        break;
      case 'reading.autoHighlight':
        {
          const on = !s.autoHighlight;
          app.updateSettings({ autoHighlight: on });
          app.toast(`Auto highlighting ${on ? 'on' : 'off'}`);
        }
        break;
      case 'reading.panel':
        setPanel(panel ? null : 'info');
        break;
      case 'reading.delete':
        remove();
        break;
    }
  }

  // ------------------------------------------------------------ panel actions

  async function saveNote(note: string) {
    if (!doc) return;
    try {
      const updated = await api.update(id, { note });
      doc = keepText(updated, doc);
      app.patchLocal(updated);
    } catch (e) {
      app.error(e);
    }
  }

  /** The title and the author can be edited in the panel too. */
  async function editField(input: HTMLInputElement, field: 'title' | 'author') {
    const value = input.value;
    // A document always has a title.
    if (doc && (field === 'author' || value.trim())) {
      try {
        await app.saveMetadata(doc, { [field]: value });
      } catch (e) {
        app.error(e);
      }
    }
    // Shows what is stored, also after an error. Not when the user types again already.
    if (input.value === value) input.value = doc?.[field] ?? '';
  }

  async function setTags(tags: string[]) {
    if (!doc) return;
    const updated = await app.setTags(doc, tags);
    if (updated) doc.tags = updated.tags;
  }

  function markdown() {
    return doc ? notebookMarkdown(doc.title, doc.url, doc.note, highlights) : '';
  }

  async function copy(text: string, done: string) {
    if (await copyText(text)) app.toast(done);
    else app.toast('Margin could not copy the text.', 'error');
  }

  function copyNotebook() {
    return copy(markdown(), 'Notebook copied as Markdown');
  }

  function downloadNotebook() {
    const a = document.createElement('a');
    a.href = URL.createObjectURL(new Blob([markdown()], { type: 'text/markdown' }));
    a.download = `${doc?.title ?? 'notebook'}.md`;
    a.click();
    URL.revokeObjectURL(a.href);
  }

  async function jumpTo(h: Highlight) {
    if (narrow.current) setPanel(null);
    let marks: HTMLElement[] = [];
    if (pdfView) {
      // The page may need to render first.
      await pdfView.reveal(h);
      marks = Array.from(scrollEl?.querySelectorAll<HTMLElement>(`mark[data-hid="${h.id}"]`) ?? []);
    } else {
      const mark = articleEl?.querySelector<HTMLElement>(`mark[data-hid="${h.id}"]`);
      mark?.scrollIntoView({ block: 'center', behavior: 'smooth' });
      if (mark) marks = [mark];
    }
    for (const m of marks) m.classList.add('flash');
    setTimeout(() => marks.forEach((m) => m.classList.remove('flash')), 1200);
  }

  function step(key: 'fontSize' | 'lineHeight' | 'width', delta: number, min: number, max: number) {
    app.updateSettings({ [key]: Math.round(Math.max(min, Math.min(max, s[key] + delta)) * 100) / 100 });
  }
</script>

<svelte:window onkeydown={onKey} onpointerdowncapture={onPress} />
<svelte:document onselectionchange={onSelectionChange} />

{#snippet highlightPopover()}
  {#if popover && active}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="pop card" style="left:{popover.x}px; top:{popover.y}px" onmouseup={(e) => e.stopPropagation()}>
      <textarea
        bind:this={popNoteEl}
        class="input"
        rows="3"
        placeholder="Add a note…"
        value={active.note ?? ''}
        onblur={(e) => e.currentTarget.value !== (active!.note ?? '') && patchHighlight(active!, { note: e.currentTarget.value })}
        onkeydown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
            e.currentTarget.blur();
            popover = null;
          }
        }}
      ></textarea>
      <div class="pop-row">
        {#each COLORS as c}
          <button class="dot hl-{c}" class:on={active.color === c} aria-label={c} onclick={() => patchHighlight(active!, { color: c })}></button>
        {/each}
        <span class="spacer"></span>
        <button class="icon-btn" title={app.withKey('Tags', 'reading.highlightTags')} onclick={() => tagHighlight(active!.id)}><Tag size={14} /></button>
        <button class="icon-btn" title="Copy" onclick={() => copy(active!.text, 'Copied')}><Copy size={14} /></button>
        <button class="icon-btn" title="Delete the highlight" onclick={() => removeHighlight(active!)}><Trash2 size={14} /></button>
      </div>
    </div>
  {/if}
{/snippet}

{#snippet zoomButtons()}
  <div class="zoom">
    <button class="icon-btn" title="Zoom out" onclick={() => setZoom(zoom / 1.2)}><ZoomOut size={15} /></button>
    <button class="zoom-level" title="Fit to width" onclick={() => setZoom(1)}>{zoom === 1 ? 'Fit' : `${Math.round(zoom * 100)}%`}</button>
    <button class="icon-btn" title="Zoom in" onclick={() => setZoom(zoom * 1.2)}><ZoomIn size={15} /></button>
  </div>
{/snippet}

<!-- The buttons that the bar has no room for. -->
{#snippet shortBarActions(doc: Doc)}
  <div class="more">
    {#if app.hasNeighbours}
      <button disabled={!app.hasNeighbour(1)} onclick={() => fromMenu(() => app.openNeighbour(1))}><ArrowDown size={16} /> Next document</button>
      <button disabled={!app.hasNeighbour(-1)} onclick={() => fromMenu(() => app.openNeighbour(-1))}><ArrowUp size={16} /> Previous document</button>
    {/if}
    {#if canFind}<button onclick={() => fromMenu(openFind)}><Search size={16} /> Find in document</button>{/if}
    <button onclick={() => fromMenu(favorite)}><Heart size={16} /> {doc.tags.includes('favorite') ? 'Remove from favorites' : 'Add to favorites'}</button>
    {#if doc.url}<button onclick={() => fromMenu(() => openExternal(doc.url!))}><ExternalLink size={16} /> Open the original</button>{/if}
    {#if !deleteInBar}<button onclick={() => fromMenu(remove)}><Trash2 size={16} /> Delete</button>{/if}
  </div>
  {#if doc.category === 'pdf'}<div class="stepper"><span>Zoom</span>{@render zoomButtons()}</div>{/if}
{/snippet}

{#snippet appearance()}
  <div class="type-wrap">
    <button class={['icon-btn', typeOpen && 'active']} title={shortBar.current ? 'More' : 'Appearance'} aria-expanded={typeOpen} onclick={toggleType}>
      {#if shortBar.current}<Ellipsis size={18} />{:else}<ALargeSmall size={17} />{/if}
    </button>
    {#if typeOpen}
      <div class="type card">
        {#if shortBar.current && doc}{@render shortBarActions(doc)}{/if}
        <ThemeChoice />
        <div class="seg">
          {#each ['serif', 'sans', 'mono'] as const as f}
            <button class:on={s.font === f} onclick={() => app.updateSettings({ font: f })}>{f === 'serif' ? 'Serif' : f === 'sans' ? 'Sans' : 'Mono'}</button>
          {/each}
        </div>
        {#snippet stepper(label: string, value: string, key: 'fontSize' | 'lineHeight' | 'width', d: number, min: number, max: number)}
          <div class="stepper">
            <span>{label}</span>
            <button class="icon-btn" onclick={() => step(key, -d, min, max)}><Minus size={13} /></button>
            <b>{value}</b>
            <button class="icon-btn" onclick={() => step(key, d, min, max)}><Plus size={13} /></button>
          </div>
        {/snippet}
        {@render stepper('Font size', `${s.fontSize}`, 'fontSize', 1, 13, 30)}
        {@render stepper('Line spacing', s.lineHeight.toFixed(1), 'lineHeight', 0.1, 1.2, 2.4)}
        {@render stepper('Line width', `${s.width}`, 'width', 40, 480, 1000)}
        <label class="toggle">
          <input type="checkbox" checked={s.autoHighlight} onchange={(e) => app.updateSettings({ autoHighlight: e.currentTarget.checked })} />
          Highlight on selection
        </label>
      </div>
    {/if}
  </div>
{/snippet}

<div class="reader" class:with-panel={panel} style:--bar="{barHeight}px">
  <div class="main card">
    <div class="bar" bind:offsetHeight={barHeight}>
      <button class="icon-btn" title={app.withKey('Back', 'reading.back')} onclick={() => app.closeDoc()}><ArrowLeft size={16} /></button>
      <div class="crumb">{doc?.site_name ?? ''}</div>
      <span class="spacer"></span>
      {#if doc}
        {#if !doc.deleted_at}
          <div class="moves">
            {#each app.locations as loc}
              {@const Icon = moveIcons[loc]}
              <button class="icon-btn" class:active={doc.location === loc} title={app.moveTitle(loc, 'reading')} onclick={() => move(loc)}>
                <Icon size={15} />
              </button>
            {/each}
          </div>
        {/if}
        {#if deleteInBar}
          <button class="icon-btn" title="Delete" onclick={remove}><Trash2 size={15} /></button>
        {/if}
        {#if doc.status === 'failed' && !doc.deleted_at}
          <button class="icon-btn retry" title={app.withKey('Retry', 'reading.retry')} onclick={retry}><RotateCw size={15} /></button>
        {/if}
        {#if !shortBar.current}
          <button class="icon-btn" class:fav={doc.tags.includes('favorite')} title={app.withKey('Favorite', 'reading.favorite')} onclick={favorite}><Heart size={15} /></button>
          {#if doc.url}
            <button class="icon-btn" title={app.withKey('Open the original', 'reading.original')} onclick={() => openExternal(doc!.url!)}><ExternalLink size={15} /></button>
          {/if}
          <button class="icon-btn" title={app.withKey('Delete', 'reading.delete')} onclick={remove}><Trash2 size={15} /></button>
          <span class="sep"></span>
        {/if}
        {#if doc.category === 'pdf' && !shortBar.current}
          {@render zoomButtons()}
          <span class="sep"></span>
        {/if}
        {#if !shortBar.current}{@render appearance()}{/if}
        <button class="icon-btn" class:active={panel === 'info'} title="Info" onclick={() => setPanel(panel === 'info' ? null : 'info')}><Info size={15} /></button>
        <button class="icon-btn" class:active={panel === 'notebook'} title="Notebook" onclick={() => setPanel(panel === 'notebook' ? null : 'notebook')}>
          <NotebookPen size={15} />
          {#if highlights.length}<span class="badge">{highlights.length}</span>{/if}
        </button>
        {#if shortBar.current}{@render appearance()}{/if}
      {/if}
    </div>
    <div class="progress"><i style="width:{progress * 100}%"></i></div>
    {#if findOpen && finder}<FindBar bind:this={findBar} {finder} {found} onclose={closeFind} />{/if}

    {#if error}
      <div class="empty"><strong>This document did not open</strong><span>{error}</span></div>
    {:else if doc?.category === 'pdf'}
      {#if pdfData}
        <PdfView
          bind:this={pdfView}
          bind:scrollEl
          data={pdfData}
          {highlights}
          {zoom}
          initialProgress={doc.reading_progress}
          onprogress={setProgress}
          onmouseup={onMouseUp}
          overlay={highlightPopover}
        />
      {/if}
    {:else if doc?.status === 'processing'}
      <div class="empty state" inert={covered}>
        <LoaderCircle size={22} class="spin" />
        <strong>Margin is reading this page</strong>
        <span>It opens here when it is ready.</span>
        {#if doc.url}<span class="addr">{doc.url}</span>{/if}
      </div>
    {:else if doc?.status === 'failed'}
      <div class="empty state" inert={covered}>
        <TriangleAlert size={22} class="warn" />
        <strong>Margin could not read this page</strong>
        <span>{doc.error ?? ''}</span>
        <div class="state-actions">
          {#if !doc.deleted_at}<button class="btn primary" onclick={retry}><RotateCw size={14} /> Retry</button>{/if}
          {#if doc.url}<button class="btn" onclick={() => openExternal(doc!.url!)}><ExternalLink size={14} /> Open the original</button>{/if}
        </div>
        {#if doc.url}<span class="addr">{doc.url}</span>{/if}
      </div>
    {:else if doc}
      <div class="scroll" bind:this={scrollEl} onscroll={onScroll}>
        <div class="page" style="max-width:{s.width}px; --rf:{fontFamily}; --rs:{s.fontSize}px; --rl:{s.lineHeight}">
          <header>
            <h1>{doc.title}</h1>
            <div class="by">
              {#if doc.author}<span>{doc.author}</span>{/if}
              {#if doc.site_name}<span>{doc.site_name}</span>{/if}
              {#if doc.word_count}<span>{readingTime(doc.word_count)}</span>{/if}
            </div>
          </header>
          {#if loadingFull && feedText}
            <p class="full-text" role="status">Loading the full article…</p>
          {:else if doc.full_text === 'failed' && !highlights.length && !doc.deleted_at}
            <p class="full-text" role="status">
              Margin could not load the full article. <button onclick={() => waitForFullText(true)}>Try again</button>
            </p>
          {/if}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="article" bind:this={articleEl} ontogglecapture={() => findOpen && finder?.refresh()} onmouseup={onMouseUp} onclick={onArticleClick}></div>
          {#if !doc.content_html}
            <div class="empty">
              <strong>There is no saved text for this document</strong>
              <span>{doc.excerpt ?? ''}</span>
              {#if doc.url}<button class="btn" onclick={() => openExternal(doc!.url!)}><ExternalLink size={14} /> Open the original</button>{/if}
            </div>
          {/if}
        </div>

        {@render highlightPopover()}
      </div>
    {/if}
  </div>

  {#if touchRange}
    <button class="btn primary touch-highlight" onclick={highlightTouched}><Highlighter size={16} /> Highlight</button>
  {/if}

  {#if panel && doc}
    <aside class="card">
      <div class="tabs">
        <button class:on={panel === 'info'} onclick={() => setPanel('info')}>Info</button>
        <button class:on={panel === 'notebook'} onclick={() => setPanel('notebook')}>Notebook {highlights.length || ''}</button>
        {#if narrow.current}<button class="icon-btn close" aria-label="Close the panel" onclick={() => setPanel(null)}><X size={17} /></button>{/if}
      </div>
      {#if panel === 'info'}
        <div class="pane">
          <label>
            <span class="eyebrow">Title</span>
            <input class="input" value={doc.title} disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'title')} />
          </label>
          <label>
            <span class="eyebrow">Author</span>
            <input class="input" value={doc.author ?? ''} placeholder="Unknown" disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'author')} />
          </label>
          {#if !doc.deleted_at}
            <button class="btn edit" title={app.withKey('Edit metadata', 'reading.metadata')} disabled={!app.canEditMetadata(doc)} onclick={() => app.editMetadata(doc)}><Pencil size={13} /> Edit metadata</button>
          {/if}
          <div class="field">
            <span class="eyebrow">Tags</span>
            <TagEditor tags={doc.tags} onchange={setTags} bind:input={tagInput} />
          </div>
          <label>
            <span class="eyebrow">Document note</span>
            <textarea
              bind:this={noteEl}
              class="input"
              rows="4"
              placeholder="Your thoughts about this document…"
              value={doc.note ?? ''}
              onchange={(e) => saveNote(e.currentTarget.value)}
            ></textarea>
          </label>
          <dl>
            <dt>Location</dt>
            <dd>{LOCATION_LABEL[doc.location]}</dd>
            <dt>Type</dt>
            <dd class="cap">{doc.category}</dd>
            <dt>Saved</dt>
            <dd>{new Date(doc.saved_at).toLocaleDateString(undefined, { dateStyle: 'medium' })} ({relativeDate(doc.saved_at)})</dd>
            {#if doc.published_at}
              <dt>Published</dt>
              <dd>{publishedInWords(doc.published_at)}</dd>
            {/if}
            {#if doc.word_count}
              <dt>Length</dt>
              <dd>{doc.word_count.toLocaleString()} words · {readingTime(doc.word_count)}</dd>
            {/if}
            {#if doc.category === 'rss'}
              <dt>Text</dt>
              <dd>{feedText ? 'From the feed' : 'Full article'}</dd>
            {/if}
            {#if doc.images?.length}
              <dt>Images</dt>
              <dd>{doc.images.length} stored</dd>
            {/if}
            <dt>Progress</dt>
            <dd>{Math.round(progress * 100)}%</dd>
            {#if doc.url}
              <dt>Address</dt>
              <dd><button class="src" onclick={() => openExternal(doc!.url!)}>{doc.url}</button></dd>
            {/if}
          </dl>
        </div>
      {:else}
        <div class="pane">
          {#if highlights.length}
            <div class="nb-actions">
              <button class="btn" onclick={copyNotebook}><Copy size={13} /> Copy</button>
              <button class="btn" onclick={downloadNotebook}><Download size={13} /> Markdown</button>
            </div>
          {/if}
          {#each highlights as h (h.id)}
            <div class="nb hl-{h.color}">
              <button class="nb-text" onclick={() => jumpTo(h)}>{h.text}</button>
              {#if h.page}<span class="nb-page">p. {h.page}</span>{/if}
              <textarea
                class="nb-note"
                rows={h.note ? Math.min(6, Math.ceil(h.note.length / 34)) : 1}
                placeholder="Add a note…"
                value={h.note ?? ''}
                onchange={(e) => patchHighlight(h, { note: e.currentTarget.value })}
              ></textarea>
              <HighlightTags
                tags={h.tags}
                editing={tagging === h.id}
                onedit={() => tagHighlight(h.id)}
                onchange={(tags) => setHighlightTags(h, tags)}
                ondone={() => (tagging = null)}
                bind:input={highlightTagInput}
              />
            </div>
          {:else}
            <div class="empty small">
              <strong>No highlights</strong>
              {#if doc.category === 'pdf'}
                <span>Select text to highlight it.</span>
              {:else}
                <span>
                  Select text to highlight it.
                  {#if app.keyOf('reading.highlight')}Or use <kbd>↓</kbd> to move through paragraphs and press <kbd>{app.keyOf('reading.highlight')}</kbd>.{/if}
                </span>
              {/if}
            </div>
          {/each}
        </div>
      {/if}
    </aside>
  {/if}
</div>

<style>
  .reader {
    flex: 1;
    min-height: 0;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 12px;
  }
  .reader.with-panel {
    grid-template-columns: minmax(0, 1fr) 320px;
  }
  .main {
    display: flex;
    flex-direction: column;
    min-height: 0;
    overflow: hidden;
    background: var(--reader);
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 3px;
    padding: 8px 10px;
  }
  .crumb {
    margin-left: 6px;
    color: var(--muted);
    font-weight: 600;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .spacer {
    flex: 1;
  }
  .sep {
    width: 1px;
    height: 18px;
    margin: 0 6px;
    background: var(--border-strong);
  }
  .moves {
    display: flex;
    gap: 2px;
    padding: 2px;
    margin-right: 6px;
    border-radius: 10px;
    border: 1px solid var(--border);
  }
  .moves .icon-btn {
    width: 28px;
    height: 26px;
  }
  .icon-btn {
    position: relative;
  }
  .icon-btn.fav {
    color: var(--favorite);
  }
  .icon-btn.fav :global(svg) {
    fill: currentColor;
  }
  .badge {
    position: absolute;
    top: 0;
    right: -1px;
    min-width: 14px;
    height: 14px;
    padding: 0 3px;
    border-radius: 7px;
    background: var(--accent);
    color: var(--accent-ink);
    font-size: 9.5px;
    font-weight: 800;
    line-height: 14px;
  }
  .progress {
    height: 2px;
    background: var(--border);
  }
  .progress i {
    display: block;
    height: 100%;
    background: var(--accent);
    box-shadow: var(--glow);
    transition: width 0.15s;
  }
  .type-wrap {
    position: relative;
  }
  .type {
    position: absolute;
    right: 0;
    top: 36px;
    z-index: 20;
    width: 250px;
    padding: 12px;
    display: grid;
    gap: 10px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-menu);
  }
  .seg {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: 1fr;
    padding: 2px;
    border-radius: var(--radius-sm);
    border: 1px solid var(--border);
  }
  .seg button {
    height: 26px;
    border-radius: 6px;
    color: var(--muted);
    font-weight: 600;
  }
  .seg button.on {
    background: var(--accent);
    color: var(--accent-ink);
  }
  .stepper {
    display: flex;
    align-items: center;
    gap: 4px;
  }
  .stepper span {
    flex: 1;
    color: var(--muted);
  }
  .stepper b {
    width: 40px;
    text-align: center;
    font-variant-numeric: tabular-nums;
  }
  .stepper .icon-btn {
    border: 1px solid var(--border);
    width: 26px;
    height: 26px;
  }
  .toggle {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--muted);
  }
  .toggle input {
    accent-color: var(--accent);
  }
  .zoom {
    display: flex;
    align-items: center;
    gap: 1px;
  }
  .zoom-level {
    min-width: 42px;
    height: 26px;
    border-radius: 6px;
    color: var(--muted);
    font-size: 12px;
    font-weight: 600;
    font-variant-numeric: tabular-nums;
  }
  .zoom-level:hover {
    color: var(--text);
  }
  .scroll {
    position: relative;
    flex: 1;
    overflow-y: auto;
    scroll-padding: 90px 0;
  }
  .page {
    margin: 0 auto;
    padding: 46px 32px 30vh;
    user-select: text;
    -webkit-user-select: text;
    cursor: auto;
  }
  header h1 {
    margin: 0 0 12px;
    font-family: var(--rf);
    font-size: calc(var(--rs) * 1.85);
    line-height: 1.16;
    letter-spacing: -0.02em;
    font-weight: 700;
    text-wrap: balance;
  }
  .by {
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
    color: var(--muted);
    font-size: 13px;
    padding-bottom: 22px;
    margin-bottom: 26px;
    border-bottom: 1px solid var(--border);
  }
  .by span:not(:first-child)::before {
    content: '·';
    margin-right: 6px;
  }

  .full-text {
    margin: 0 0 20px;
    color: var(--muted);
    font-size: 13px;
  }
  .full-text button {
    margin-left: 4px;
    color: var(--accent);
    font-weight: 600;
  }

  .article {
    font-family: var(--rf);
    font-size: var(--rs);
    line-height: var(--rl);
    color: var(--article);
    overflow-wrap: break-word;
  }
  .article :global(:is(p, li, blockquote, h1, h2, h3, h4, h5, h6, pre, figure, td)) {
    scroll-margin: 110px 0;
  }
  .article :global(p) {
    margin: 0 0 1.15em;
  }
  .article :global(:is(h1, h2, h3, h4)) {
    margin: 1.7em 0 0.55em;
    line-height: 1.25;
    letter-spacing: -0.01em;
    color: var(--strong);
  }
  .article :global(h1) {
    font-size: 1.5em;
  }
  .article :global(h2) {
    font-size: 1.32em;
  }
  .article :global(h3) {
    font-size: 1.14em;
  }
  .article :global(a) {
    color: var(--article-link);
    text-decoration-color: var(--article-link-line);
    text-underline-offset: 3px;
  }
  .article :global(img),
  .article :global(video) {
    max-width: 100%;
    height: auto;
    border-radius: 8px;
  }
  .article :global(figure) {
    margin: 1.6em 0;
  }
  .article :global(figcaption) {
    margin-top: 8px;
    font-family: var(--sans);
    font-size: 12.5px;
    color: var(--muted);
  }
  .article :global(blockquote) {
    margin: 1.3em 0;
    padding: 2px 0 2px 18px;
    border-left: 3px solid var(--border-strong);
    color: var(--article-quote);
  }
  .article :global(pre) {
    padding: 14px 16px;
    border-radius: 10px;
    background: var(--code);
    border: 1px solid var(--border);
    overflow-x: auto;
    font-family: var(--mono);
    font-size: 0.76em;
    line-height: 1.55;
  }
  .article :global(code) {
    font-family: var(--mono);
    font-size: 0.86em;
  }
  .article :global(:not(pre) > code) {
    padding: 1px 5px;
    border-radius: 5px;
    background: var(--tint);
  }
  .article :global(table) {
    border-collapse: collapse;
    font-size: 0.85em;
    display: block;
    overflow-x: auto;
  }
  .article :global(:is(td, th)) {
    padding: 6px 10px;
    border: 1px solid var(--border-strong);
  }
  .article :global(hr) {
    border: 0;
    border-top: 1px solid var(--border-strong);
    margin: 2em 0;
  }
  .article :global(li) {
    margin-bottom: 0.4em;
  }
  .article :global(.focused) {
    position: relative;
    background: var(--accent-faint);
    box-shadow: -14px 0 0 var(--accent-faint), -17px 0 0 var(--accent);
    border-radius: 2px;
  }

  :global(.hl-yellow) {
    --hl: var(--hl-yellow);
    --bar: var(--bar-yellow);
  }
  :global(.hl-green) {
    --hl: var(--hl-green);
    --bar: var(--bar-green);
  }
  :global(.hl-blue) {
    --hl: var(--hl-blue);
    --bar: var(--bar-blue);
  }
  :global(.hl-pink) {
    --hl: var(--hl-pink);
    --bar: var(--bar-pink);
  }
  .article :global(mark.hl) {
    color: inherit;
    background: rgba(var(--hl), var(--hl-fill));
    border-bottom: 1.5px solid rgba(var(--hl), var(--hl-line));
    padding: 1px 0;
    cursor: pointer;
    transition: background 0.2s;
  }
  .article :global(mark.hl:hover),
  .article :global(mark.hl.flash) {
    background: rgba(var(--hl), var(--hl-strong));
  }
  .article :global(mark.has-note) {
    border-bottom-style: dashed;
  }

  .pop {
    position: absolute;
    z-index: 15;
    width: 300px;
    padding: 9px;
    display: grid;
    gap: 7px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-note);
    border-color: var(--border-strong);
  }
  .pop-row {
    display: flex;
    align-items: center;
    gap: 6px;
  }
  .dot {
    width: 18px;
    height: 18px;
    border-radius: 50%;
    background: var(--bar);
    opacity: var(--dot-rest);
    border: 2px solid transparent;
  }
  .dot.on {
    opacity: 1;
    border-color: var(--strong);
  }

  aside {
    display: flex;
    flex-direction: column;
    min-height: 0;
  }
  .tabs {
    display: flex;
    gap: 4px;
    padding: 9px 10px 0;
    border-bottom: 1px solid var(--border);
  }
  .tabs button {
    padding: 6px 10px 9px;
    font-weight: 620;
    color: var(--muted);
    border-bottom: 2px solid transparent;
    margin-bottom: -1px;
  }
  .tabs button.on {
    color: var(--text);
    border-color: var(--accent);
  }
  .pane {
    flex: 1;
    overflow-y: auto;
    padding: 14px;
    display: flex;
    flex-direction: column;
    gap: 14px;
  }
  label,
  .field {
    display: grid;
    gap: 6px;
  }
  dl {
    display: grid;
    grid-template-columns: 76px minmax(0, 1fr);
    gap: 8px 10px;
    margin: 4px 0 0;
    padding-top: 14px;
    border-top: 1px solid var(--border);
  }
  dt {
    color: var(--faint);
  }
  dd {
    margin: 0;
    color: var(--detail);
    overflow-wrap: anywhere;
  }
  .edit {
    align-self: start;
  }
  .cap {
    text-transform: capitalize;
  }
  .src {
    color: var(--accent);
    text-align: left;
    overflow-wrap: anywhere;
  }
  .nb-actions {
    display: flex;
    gap: 6px;
  }
  .nb {
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
    padding-left: 11px;
    border-left: 2.5px solid var(--bar);
  }
  .nb-text {
    text-align: left;
    font-family: var(--serif);
    font-size: 14.5px;
    line-height: 1.45;
    color: var(--excerpt);
  }
  .nb-page {
    color: var(--faint);
    font-size: 11.5px;
    font-variant-numeric: tabular-nums;
  }
  .nb-note {
    width: 100%;
    background: none;
    border: none;
    outline: none;
    resize: none;
    color: var(--muted);
    line-height: 1.45;
    padding: 0;
  }
  .nb-note:focus {
    color: var(--text);
  }
  .icon-btn.retry {
    color: var(--accent);
  }
  .state {
    flex: 1;
    align-content: center;
  }
  .state :global(.spin) {
    color: var(--accent);
    animation: spin 1.1s linear infinite;
  }
  .state :global(.warn) {
    color: var(--danger);
  }
  .state-actions {
    display: flex;
    gap: 8px;
    margin-top: 4px;
  }
  .addr {
    max-width: 520px;
    color: var(--faint);
    font-size: 12px;
    overflow-wrap: anywhere;
  }
  @keyframes spin {
    to {
      transform: rotate(360deg);
    }
  }
  .empty.small {
    padding: 40px 6px;
  }
  .empty span {
    line-height: 1.7;
  }

  .more {
    display: grid;
    margin: -4px -4px 0;
    padding-bottom: 6px;
    border-bottom: 1px solid var(--border);
  }
  .more button {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 0 8px;
    text-align: left;
  }
  .more button:disabled {
    opacity: 0.5;
    cursor: default;
  }
  .more :global(svg) {
    color: var(--muted);
  }
  /* At the bottom, because the menu of the system is beside the selection. */
  .touch-highlight {
    position: fixed;
    left: 50%;
    bottom: calc(16px + env(safe-area-inset-bottom, 0px));
    z-index: 30;
    transform: translateX(-50%);
    padding: 0 18px;
    border-radius: 999px;
    box-shadow: var(--shadow-toast);
  }

  /* The panel opens over the text, below the bar. `--bar` is the measured height of the bar, `--edge` the border above it. */
  @media (max-width: 899px) {
    .reader {
      --edge: 1px;
      position: relative;
    }
    .reader.with-panel {
      grid-template-columns: minmax(0, 1fr);
    }
    aside {
      position: absolute;
      top: calc(var(--edge) + var(--bar));
      right: 0;
      bottom: 0;
      z-index: 25;
      width: min(320px, 100%);
      background: var(--panel-solid);
      box-shadow: var(--shadow-menu);
    }
    .close {
      margin: -4px 0 0 auto;
      padding: 0;
    }
  }
  /* Beside the panel the row can be too short for buttons of this size. */
  @media (min-width: 900px) and (pointer: coarse) {
    .bar {
      flex-wrap: wrap;
      justify-content: flex-end;
    }
    .crumb {
      flex: 1 1 0;
    }
    .spacer {
      display: none;
    }
  }
  @media (max-width: 760px) {
    .reader {
      --edge: 0px;
    }
    .bar {
      padding: 4px;
      gap: 1px;
    }
    .crumb {
      display: none;
    }
    aside {
      width: 100%;
      box-shadow: none;
    }
    .page {
      padding: 26px 18px 30vh;
    }
    header h1 {
      font-size: calc(var(--rs) * 1.5);
      overflow-wrap: break-word;
    }
    .type {
      top: 44px;
      max-height: calc(100vh - 80px);
      max-height: calc(100dvh - 80px);
      overflow-y: auto;
    }
    .state-actions {
      flex-wrap: wrap;
      justify-content: center;
    }
  }
  @media (max-width: 760px), (pointer: coarse) {
    .moves .icon-btn,
    .stepper .icon-btn {
      width: 40px;
      height: 40px;
    }
    /* The dots keep their size. The area around them is for the finger. */
    .dot {
      position: relative;
      min-width: 0;
      min-height: 0;
      margin: 11px;
    }
    .dot::after {
      content: '';
      position: absolute;
      width: 40px;
      height: 40px;
      inset: -13px;
    }
    .pop-row {
      gap: 0;
    }
    dl {
      align-items: center;
    }
    .nb-note {
      min-height: 40px;
      padding: 8px 0;
    }
  }
</style>
