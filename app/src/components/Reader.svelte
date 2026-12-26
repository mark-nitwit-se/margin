<script lang="ts">
  import { flushSync, onMount, tick, untrack } from 'svelte';
  import { api, ApiError, isAnswer, isSessionError, madeOf, settled } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { copy as localCopy, NotHere } from '../lib/copy';
  import { anchorAt, anchorsIn, boxOf, elementAt, gapsIn, topOfAnchor, type Anchor, type Anchors } from '../lib/anchor';
  import { ArticleFinder, isFindSelection, NOTHING, type Finder, type FindState } from '../lib/find';
  import { byPosition, elementOffsets, notebookMarkdown, paint, rangeOffsets } from '../lib/highlight';
  import { adoptCopies, prepareArticle, StoredImages } from '../lib/images';
  import { narrow, phone, shortBar, tightBar } from '../lib/layout.svelte';
  import type { PageAnchor } from '../lib/pdftext';
  import { atTheEnd, isSummary, placeAfterAnswer, placeOf, readUpTo, SAME_PLACE, screenOf, STAY, topOf, visit, type Gap, type Visits } from '../lib/place';
  import { applyTags, newId, tagChange } from '../lib/queue';
  import { isFindKey } from '../lib/shortcuts';
  import { app, LOCATION_LABEL, withTimeout, type OpenReader } from '../lib/state.svelte';
  import { noteKey } from '../lib/local';
  import { afterSync, furthestOf, mergeDocument, mergeHighlights, type Changed } from '../lib/syncrules';
  import type { Doc, Highlight, Location } from '../lib/types';
  import { copyText, isTyping, openExternal, publishedInWords, readingTime, relativeDate } from '../lib/util';
  import {
    Archive, ArrowDown, ArrowDownToLine, ArrowLeft, ArrowUp, ALargeSmall, Clock, Copy, Download, Ellipsis, ExternalLink, Highlighter, Inbox, Info, LoaderCircle, Minus, NotebookPen, Pencil, Plus, RotateCw, Search, Star, Tag, Trash2,
    TriangleAlert, Heart, Undo2, X, ZoomIn, ZoomOut,
  } from '@lucide/svelte';
  import FindBar from './FindBar.svelte';
  import HighlightTags from './HighlightTags.svelte';
  import NoteField from './NoteField.svelte';
  import TagEditor from './TagEditor.svelte';
  import ThemeChoice from './ThemeChoice.svelte';
  import PdfView from './PdfView.svelte';

  let { id }: { id: string } = $props();

  const COLORS = ['yellow', 'green', 'blue', 'pink'];
  const moveIcons: Record<Location, typeof Inbox> = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };

  let doc = $state<Doc | null>(null);
  let highlights = $state<Highlight[]>([]);
  let error = $state.raw<{ title: string; text: string } | null>(null);
  let pdfData = $state.raw<ArrayBuffer | null>(null);
  let pdfView = $state<ReturnType<typeof PdfView>>();
  /** Increases to start the view of the PDF again. */
  let pdfTry = $state(0);
  let zoom = $state(1);
  let progress = $state(0);
  /** How far the user read in this visit, or on this device before the server heard of it. */
  let reached = $state(0);
  const furthest = $derived(doc ? Math.max(furthestOf(doc), reached) : 0);
  /** A jump over less than this is not worth a button: it is about one screen of a long article. */
  const FAR = 0.03;
  /** The button that is offered: to the furthest place, or back to `cameFrom` after a jump. */
  let offer = $state<'furthest' | 'back' | null>(null);
  let cameFrom = $state(0);
  /** Where the last jump went. Away from there, the way back is of no use any more. */
  let landed = 0;
  /** The place where the document opened was compared with the furthest one. That happens once in a visit. */
  let compared = false;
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
  /** The user scrolled. Until then the reader puts the text where it was, and an image that loads does not count as reading. */
  let moved = false;
  /** The reader or a jump put the text where it is, and the user did not scroll from there. Such a place is not saved. */
  let looking = true;
  /** The places since the user scrolled by hand after a jump: `readUpTo` says which of them are read. */
  let visits: Visits = [];
  let byHand = false;
  /** The height of the view, as a fraction of the way. It is kept, because the elements are gone when the reader closes. */
  let screen = 1;
  /** How far the user read since the last save. */
  let read = 0;
  /** The place on the screen is not saved yet. */
  let unsaved = false;
  /** The last time of a key, the wheel or a finger, and whether a button of the mouse is down, as on the scroll bar. */
  let lastInput = -Infinity;
  let pressed = false;
  /** When the user made, changed or deleted a highlight, by its id. */
  const touched = new Map<string, number>();
  /** The new highlights whose request has no answer yet, and those that they replace. */
  const making = new Set<string>();
  const touchedSince = (time: number) => new Set([...making, ...[...touched].filter(([, at]) => at >= time).map(([id]) => id)]);
  let saveTimer: ReturnType<typeof setTimeout> | undefined;
  /** True while the reader waits for the full article of a feed item. */
  let loadingFull = $state(false);
  let fullTimer: ReturnType<typeof setTimeout>;
  let closed = false;
  const storedImages = new StoredImages((hash, fresh) => api.image(id, hash, fresh));

  const s = $derived(app.settings);
  const active = $derived(popover ? highlights.find((h) => h.id === popover!.hid) : undefined);
  const fontFamily = $derived(s.font === 'serif' ? 'var(--serif)' : s.font === 'mono' ? 'var(--mono)' : 'var(--sans)');

  /** The reader shows the text of the feed. The server can replace that text while the document is open. */
  const feedText = $derived(!!doc && isSummary(doc));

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
      get jumpLabel() {
        return jumpLabel;
      },
      jump,
      get canSetFurthest() {
        return canSetFurthest;
      },
      setFurthest,
      synced,
      back,
      noteSent,
    };
    app.reader = handle;
    localCopy.reading = id;
    load();
    return () => {
      closed = true;
      if (app.reader === handle) app.reader = null;
      if (localCopy.reading === id) localCopy.reading = null;
      storedImages.close();
      finder?.free();
      clearTimeout(saveTimer);
      clearTimeout(fullTimer);
      if (doc && !error && (unsaved || (stayedAt() ?? 0) > furthest)) saveProgress();
    };
  });

  /** Opens the document. The local copy shows its text at once if it has the current one, and the server has the last word. */
  async function load() {
    const start = Date.now();
    error = null;
    const answer = Promise.all([api.doc(id), api.highlights(id)]);
    /** What is known of the document is about the text of the feed. */
    let summary = !!doc && feedText;
    let settled = false;
    const done = () => (settled = true);
    answer.then(done, done);
    if (!doc && localCopy.ready) {
      const local = await localCopy.forReader(id).catch(() => null);
      if (closed) return;
      // The server may not know yet how far the user read on this device.
      if (local) reached = local.read;
      summary = !!local?.row && isSummary(local.row);
      if (local?.kept && local.row?.status === 'ready' && local.row.category !== 'pdf' && !settled) {
        highlights = local.highlights;
        doc = local.kept;
        progress = doc.reading_progress;
      }
    }
    try {
      const [d, hl] = await answer;
      if (closed) return;
      showHighlights(hl, start);
      const shown = doc;
      const sameText = !!shown && shown.status === d.status && shown.content_html === d.content_html;
      const place = placeAfterAnswer({ moved, summary, same: sameText && progress === d.reading_progress }, d);
      if (summary && !isSummary(d)) forgetPlaces();
      // An answer from before a change that the user made in the meantime does not take it back.
      const now = shown ? mergeDocument(shown, d) : d;
      if (shown && sameText) {
        // The same text stays as it is on the screen, with its selection and its images.
        const { content_html, images, ...fields } = now;
        Object.assign(shown, fields);
        if (JSON.stringify(images) !== JSON.stringify(shown.images)) {
          shown.images = images;
          if (articleEl && images) {
            adoptCopies(articleEl, images);
            storedImages.show(articleEl, scrollEl ?? null);
          }
        }
      } else doc = now;
      settleDrafts();
      if (place === 'screen') {
        await tick();
        if (closed) return;
        measurePlace();
      } else if (place === 'server') {
        progress = d.reading_progress;
        if (restored) {
          // The height is that of the new text only when it is on the page.
          await tick();
          if (closed) return;
          if (!moved) restorePlace();
        }
      }
      if (!compared) {
        compared = true;
        if (furthest - progress > FAR) offer = 'furthest';
      }
      if (d.category === 'pdf' && !pdfData) {
        const data = await api.fileData(d);
        if (closed) return;
        pdfData = data;
      }
      const ask = d.full_text === null && !hl.length && /^https?:/i.test(d.url ?? '');
      if (d.category === 'rss' && !d.deleted_at && !loadingFull && !connection.offline && (ask || d.full_text === 'pending')) waitForFullText();
    } catch (e) {
      if (closed) return;
      // The text of the copy stays on the screen, unless the server says that the document is gone.
      if (doc?.content_html && !(e instanceof ApiError && e.status === 404)) return app.error(e);
      error = { title: e instanceof NotHere ? e.title : 'This document did not open', text: (e as Error).message };
    }
  }

  /** Takes the highlights of an answer. The article is painted again only if one is different. */
  function showHighlights(answer: Highlight[], since: number) {
    const merged = mergeHighlights(highlights, answer, touchedSince(since));
    if (merged !== highlights) highlights = [...merged].sort(byPosition);
  }

  /** The connection is there again. The server hears that the document is open, and has what was missing. */
  async function back() {
    if (pdfView?.waitsForViewer()) pdfTry++;
    await load();
    if (!articleEl) return;
    for (const img of articleEl.querySelectorAll<HTMLImageElement>('img.missing')) {
      // `storedImages` shows the others.
      if (img.dataset.stored) continue;
      img.classList.remove('missing');
      img.src = img.src;
    }
    storedImages.show(articleEl, scrollEl ?? null);
  }

  function noteSent(kind: 'document' | 'highlight', of: string, note: string) {
    if (kind === 'highlight') {
      touched.set(of, Date.now());
      highlights = highlights.map((h) => (h.id === of ? { ...h, note: note || null } : h));
    } else if (doc?.id === of) doc.note = note || null;
  }

  /** Shows what another device changed. */
  async function synced(changed: Changed) {
    const { documents, highlights: marks, deleted } = changed;
    const mine = changed.everything || documents.includes(id) || deleted.documents.includes(id) || marks.some((h) => h.doc_id === id) || highlights.some((h) => deleted.highlights.includes(h.id));
    if (!doc || !mine) return;
    const local = await localCopy.forReader(id).catch(() => null);
    if (closed || !doc || !local) return;
    const { row, highlights: fresh } = local;
    const next = afterSync(id, changed, row, doc);
    if (next === 'close') {
      app.toast('This document was deleted on another device');
      app.closeDoc();
      return;
    }
    // `checkStatus` looks at a document that is processing, and `waitForFullText` at one without its full article.
    if (!row || doc.status === 'processing' || loadingFull) return;
    if (next === 'load') return load();
    // What is here can be newer than the copy.
    if (next === 'take') {
      const { reading_progress, full_text, ...fields } = row;
      Object.assign(doc, fields);
    }
    // The copy can be from just before the last change here.
    showHighlights(fresh, Date.now() - 10_000);
    settleDrafts();
  }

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
    forgetPlaces();
    doc = d;
    app.patchLocal(d);
    await tick();
    if (!closed) measurePlace();
  }

  async function retry() {
    if (!doc || doc.status !== 'failed') return;
    const updated = await app.retry(doc);
    if (updated) doc = keepText(updated, doc);
  }

  const articleHtml = $derived(doc?.content_html);
  let painted: string | null | undefined;
  // Renders the article and paints the highlights again when either changes. Not for new copies of images: `load` puts them in.
  $effect(() => {
    const html = articleHtml;
    const list = highlights;
    if (!articleEl || html === undefined) return;
    if (html !== painted) {
      anchor = null;
      remade = null;
    } else if (restored && scrollEl) remade ??= { top: scrollEl.scrollTop, height: scrollEl.scrollHeight };
    articleEl.replaceChildren(prepareArticle(html, untrack(() => doc?.images) ?? []));
    paint(articleEl, list);
    storedImages.show(articleEl, untrack(() => scrollEl) ?? null);
    blocks = Array.from(articleEl.querySelectorAll<HTMLElement>('p, li, blockquote, h1, h2, h3, h4, h5, h6, pre, figure, td')).filter(
      (el) => !el.querySelector('p, li, blockquote, pre') && (el.textContent ?? '').trim().length > 0,
    );
    blocks[focusIdx]?.classList.add('focused');
    // The marks of the find were on the old nodes.
    untrack(() => findOpen && finder?.refresh());
    anchors = anchorsIn(articleEl);
    if (remade) untrack(() => keepPlace(false));
    painted = html;
    if (!restored) {
      restored = true;
      tick().then(restorePlace);
    }
  });

  function restorePlace() {
    const waiting = gaps();
    if (progress > 0.01) scrollToPlace(progress, waiting);
    holdPlace(waiting);
  }

  const isPdf = () => doc?.category === 'pdf';
  /** How far the text can scroll now. */
  const way = () => (scrollEl ? scrollEl.scrollHeight - scrollEl.clientHeight : 0);
  /** The images that are not there yet. A PDF has the sizes of all its pages from the start. */
  const gaps = () => (articleEl && scrollEl && !isPdf() ? gapsIn(articleEl, scrollEl) : []);

  function scrollToPlace(p: number, waiting: Gap[]) {
    putAt(topOf(p, way(), waiting));
  }

  /** The scroll position that the reader chose itself. Its scroll event says nothing about the user. */
  let placed = NaN;
  function putAt(top: number) {
    if (!scrollEl) return;
    if (Math.abs(scrollEl.scrollTop - top) > 1) scrollEl.scrollTop = top;
    placed = scrollEl.scrollTop;
  }

  /** The last time that the text scrolled, but not because `putAt` moved it. */
  let scrolledAt = -Infinity;

  /** The width of the view that the place on the screen belongs to. */
  let shownWidth = 0;
  const typography = $derived([s.font, s.fontSize, s.lineHeight, s.width].join());
  /** What the place in an article hangs on: the paragraph at the top of the view. */
  let anchors: Anchors = { elements: [], parents: [] };
  let anchor: Anchor | null = null;
  let lastElement = 0;
  /**
   * The same article was made again, for a highlight, and its images need a moment. Without them the text can be too short for the
   * place. This is where the view was, and it is right again when the text has its height back.
   */
  let remade: { top: number; height: number } | null = null;

  const boxAt = (i: number) => boxOf(anchors.elements[i], scrollEl!);

  function holdPlace(waiting: Gap[]) {
    if (!scrollEl || isPdf()) return;
    remade = null;
    const top = scrollEl.scrollTop;
    lastElement = elementAt(anchors.parents, (i) => boxAt(i) ?? { top: 0, bottom: 0 }, top, lastElement);
    // At the very top it is the title that stays, and below the last element nobody knows.
    const box = top < 1 ? null : boxAt(lastElement);
    anchor = box && anchorAt(lastElement, box, top, waiting);
  }

  /**
   * Puts the paragraph that was at the top of the view back there. A PDF does this itself.
   * - `lines`: the lines of the article broke in a new way. A shorter text can leave the view at its end, and that would count as
   *   read, so without a paragraph the fraction decides.
   * - Else an image got its height. Not a pixel may move then, so when that is not sure, the browser alone does what it can.
   */
  function keepPlace(lines: boolean) {
    if (!scrollEl?.clientWidth || !restored) return;
    shownWidth = scrollEl.clientWidth;
    const box = anchor && boxAt(anchor.index);
    if (lines) {
      remade = null;
      const waiting = gaps();
      const top = anchor && box && box.bottom > box.top ? topOfAnchor(anchor, box, true)! : topOf(progress, way(), waiting);
      putAt(top);
      // The fraction stays, so that the old width gives the old place.
      if (anchor && box) anchor = { ...anchorAt(anchor.index, box, top, waiting), into: anchor.into };
    } else if (remade) {
      const whole = Math.abs(scrollEl.scrollHeight - remade.height) <= 1;
      putAt(whole ? remade.top : anchor && box ? box.top + anchor.px : topOf(progress, way(), gaps()));
      if (whole) remade = null;
    } else {
      const top = anchor && box && topOfAnchor(anchor, box, false);
      if (top === null) holdPlace(gaps());
      else putAt(top);
    }
  }

  $effect(() => {
    if (!articleEl || !scrollEl) return;
    const view = scrollEl;
    shownWidth = view.clientWidth;
    let later: ReturnType<typeof setTimeout>;
    const look = () => {
      clearTimeout(later);
      // While the text scrolls, by a jump or by the keys, this would stop it. Each step of the scroll takes the place anew.
      const lines = view.clientWidth !== shownWidth;
      if (lines || performance.now() - scrolledAt > 200) keepPlace(lines);
      else later = setTimeout(look, 200);
    };
    const watch = new ResizeObserver(look);
    watch.observe(view);
    watch.observe(articleEl);
    return () => {
      clearTimeout(later);
      watch.disconnect();
    };
  });
  $effect(() => {
    void typography;
    untrack(() => articleEl && keepPlace(true));
  });

  // ------------------------------------------------------------ the furthest place

  const canJump = $derived(doc?.category === 'pdf' ? !!pdfView?.isOpen() : !!articleEl && !!doc?.content_html);
  const percent = (p: number) => `${Math.round(p * 100)}%`;
  /** Where a jump goes now. The shortcut and the command palette also work without the button, and for a small distance. */
  const jumpTarget = $derived(!canJump ? null : offer === 'back' ? 'back' : Math.abs(furthest - progress) > SAME_PLACE ? 'furthest' : null);
  const jumpLabel = $derived(jumpTarget === 'back' ? `Back to where you were (${percent(cameFrom)})` : jumpTarget ? `Jump to furthest (${percent(furthest)})` : null);

  /** Goes to the furthest place, or back from there. Each one offers the other, so that a jump by mistake costs nothing. */
  function jump() {
    if (!jumpTarget) return;
    const back = jumpTarget === 'back';
    const to = back ? cameFrom : furthest;
    if (!back) cameFrom = progress;
    // The arrow keys go on from the paragraphs on the screen.
    blocks[focusIdx]?.classList.remove('focused');
    focusIdx = -1;
    lastMade = null;
    if (narrow.current) setPanel(null);
    jumping();
    // The user knows this place, so it is saved at once. It is not read again only because the reader is there.
    looking = false;
    const waiting = gaps();
    scrollToPlace(to, waiting);
    holdPlace(waiting);
    landed = to;
    setProgress(to, waiting);
    offer = !back ? 'back' : furthest - to > FAR ? 'furthest' : null;
    // Without this, the space bar would press the button again, which goes back now.
    tick().then(() => scrollEl?.focus({ preventScroll: true }));
  }

  const canSetFurthest = $derived(canJump && Math.abs(furthest - progress) > SAME_PLACE);

  /** For a furthest place that is not true, such as after a look at the end. */
  async function setFurthest() {
    if (!canSetFurthest) return;
    // The reader can close while this waits, and then `id` is another document or none.
    const [of, place, summary] = [id, progress, feedText];
    clearTimeout(saveTimer);
    forgetVisits();
    let waits = false;
    try {
      // A save that is on its way would come after this one.
      await withTimeout(app.progressSave, 3000);
      waits = unsaved;
      unsaved = false;
      const updated = await api.setFurthest(of, place, summary);
      if (closed) return;
      reached = read = 0;
      offer = null;
      looking = false;
      takeFields(updated);
      app.patchLocal(updated);
      // The server leaves out a place in the text of the feed when it has the full article already.
      if (Math.abs(furthestOf(updated) - place) > SAME_PLACE) app.toast('The full article is here now, so the furthest place was not set', 'error');
      else app.toast(`Furthest place set to ${percent(place)}`);
    } catch (e) {
      // What was not saved yet, still is not. A reader that closed before the request has saved it itself.
      if (!closed && (waits || unsaved)) saveProgress();
      else if (waits) app.progressSave = api.saveProgress(of, place, read, summary).catch(() => {});
      app.error(e);
    }
  }

  /** The text is a different one now, and the places in the old one mean nothing in it. Nothing is saved until `measurePlace`. */
  function forgetPlaces() {
    clearTimeout(saveTimer);
    unsaved = false;
    looking = true;
    forgetVisits();
    progress = reached = read = 0;
    offer = null;
  }

  function forgetVisits() {
    visits = [];
    byHand = false;
  }

  /** Takes the place on the screen as one that the user scrolled to, in a text that came just now. */
  function measurePlace() {
    looking = false;
    byHand = true;
    const waiting = gaps();
    holdPlace(waiting);
    takePlace(waiting);
  }

  /** Call this before code scrolls to a match or a highlight. The place before is saved, and the new one only when the user scrolls on. */
  function jumping() {
    if (unsaved) saveProgress();
    clearTimeout(saveTimer);
    forgetVisits();
    moved = looking = true;
    // The key or the click that asked for the jump is not a scroll.
    lastInput = -Infinity;
    scrolledAt = performance.now();
  }

  const SCROLL_KEYS = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '];
  const onInput = () => (lastInput = performance.now());
  /** Only what can scroll the text: a click on a button beside it is no scroll. */
  const onText = (e: Event) => !!scrollEl?.contains(e.target as Node) && onInput();
  const onScrollKey = (e: KeyboardEvent) => SCROLL_KEYS.includes(e.key) && !isTyping(e) && onInput();

  /** Looks if this scroll is one of the user. After the first, all are, until the next jump. */
  function lookForHand() {
    if (!pressed && performance.now() - lastInput > 1000) return;
    moved = byHand = true;
    looking = false;
  }

  function onScroll() {
    // The scroll of a new layout can come before the observer.
    if (scrollEl?.clientWidth !== shownWidth) return keepPlace(true);
    if (Math.abs(scrollEl.scrollTop - placed) < 1) return;
    placed = NaN;
    scrolledAt = performance.now();
    lookForHand();
    const waiting = gaps();
    holdPlace(waiting);
    if (moved) takePlace(waiting);
  }

  function takePlace(waiting: Gap[]) {
    if (scrollEl && restored) setProgress(placeOf(scrollEl.scrollTop, way(), waiting), waiting);
  }

  function setProgress(p: number, waiting: Gap[]) {
    progress = p;
    if (byHand && scrollEl) {
      // Who reads on without a pause never waits for a save, so what was read until now is noted at each step.
      read = Math.max(read, stayedAt() ?? 0);
      visits = visit(visits, p, performance.now());
      screen = screenOf(scrollEl.clientHeight, way(), waiting);
    }
    // The user is there without the button, or went on from where it led.
    if (offer === 'furthest' ? furthest - p <= FAR : Math.abs(p - landed) > FAR) offer = null;
    // Not while the user writes in it: focus alone can scroll the text on a phone, and what comes next would go nowhere.
    if (document.activeElement !== popNoteEl && (popNoteEl?.value ?? '') === (active ? (draftOf('highlight', active.id)?.text ?? active.note ?? '') : '')) popover = null;
    clearTimeout(saveTimer);
    if (looking) return;
    unsaved = true;
    saveTimer = setTimeout(saveProgress, 900);
  }

  /** How far the user read by now, or null. */
  function stayedAt(): number | null {
    const stayed = readUpTo(visits, screen, performance.now());
    return atTheEnd(visits, Math.max(stayed ?? 0, read, furthest), screen) ? 1 : stayed;
  }

  function saveProgress() {
    clearTimeout(saveTimer);
    if (looking) return;
    read = Math.max(read, stayedAt() ?? 0);
    reached = Math.max(reached, read);
    app.progressSave = api.saveProgress(id, progress, read, feedText).catch(() => {});
    read = 0;
    unsaved = false;
    const last = visits.at(-1);
    // The place counts as read when the user stays.
    if (last && !closed) saveTimer = setTimeout(() => (stayedAt() ?? 0) > furthest && saveProgress(), Math.max(0, last.at + STAY - performance.now()) + 20);
  }

  /**
   * A document after a change, which comes without its text. `full_text` is about the text that is shown. A document that
   * was processing stays that way here, so that `checkStatus` loads its text.
   */
  function keepText(updated: Doc, shown: Doc): Doc {
    const status = shown.status === 'processing' ? shown.status : updated.status;
    return { ...updated, status, content_html: shown.content_html, images: shown.images, full_text: shown.full_text, content_rev: shown.content_rev };
  }

  /**
   * Takes the answer to a change of this document. The text on the screen is not touched, so that it is not painted again. With
   * its `rev`, an older answer that still comes does not take the change back.
   */
  function takeFields(updated: Doc) {
    // The answer to a newer change can be here already.
    if (!doc || doc.id !== updated.id || updated.rev < doc.rev) return;
    const { content_html, images, content_rev, full_text, status, ...fields } = updated;
    Object.assign(doc, fields);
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
      finder ??= pdfView?.find(tell) ?? new ArticleFinder(() => articleEl, () => scrollEl, tell, jumping);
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
    const note = touching.map((h) => draftOf('highlight', h.id)?.text ?? h.note).filter(Boolean).join('\n') || undefined;
    const text = page === null ? fullText(start, end) : (pdfView?.pageText(page, start, end) ?? o.text ?? '');
    const tags = [...new Set(touching.flatMap((h) => h.tags))];
    const body = { text, start_offset: start, end_offset: end, page: page ?? undefined, note, color: touching[0]?.color, tags, feed_text: feedText };
    const hid = newId();
    const old = touching.map((h) => h.id);
    const changing = [hid, ...old];
    // The mark is there before the answer. Without it, the user would select the text again.
    for (const x of changing) making.add(x);
    highlights = [...highlights.filter((h) => !old.includes(h.id)), madeOf(id, hid, body)].sort(byPosition);
    lastMade = hid;
    const putBack = (list: Highlight[]) => (highlights = [...highlights, ...list.filter((h) => !highlights.some((x) => x.id === h.id))].sort(byPosition));
    try {
      const { created_at, updated_at } = await api.addHighlight(id, hid, body, old);
      showChange(hid, { created_at, updated_at });
      for (const h of touching) {
        try {
          await api.removeHighlight(h);
          // Its note is in the new one.
          localCopy.setDraft(noteKey('highlight', h.id), null);
        } catch (e) {
          // One that is gone already is fine.
          if (e instanceof ApiError && e.status === 404) continue;
          putBack([h]);
          app.error(e);
        }
      }
      return highlights.find((h) => h.id === hid);
    } catch (e) {
      highlights = highlights.filter((h) => h.id !== hid);
      putBack(touching);
      app.error(e);
      // The full article arrived in the meantime, so the offsets were those of the old text.
      if (e instanceof ApiError && e.status === 409) showFullText().catch(() => {});
    } finally {
      for (const x of changing) {
        making.delete(x);
        touched.set(x, Date.now());
      }
    }
  }

  async function removeHighlight(h: Highlight) {
    if (!connection.mayChange(true)) return;
    popover = null;
    touched.set(h.id, Date.now());
    highlights = highlights.filter((x) => x.id !== h.id);
    try {
      await api.removeHighlight(h);
      localCopy.setDraft(noteKey('highlight', h.id), null);
    } catch (e) {
      app.error(e);
      // It is still there. A highlight that is gone on the server too does not come back.
      if (!(e instanceof ApiError && e.status === 404) && !highlights.some((x) => x.id === h.id)) highlights = [...highlights, h].sort(byPosition);
    }
  }

  async function setColor(h: Highlight, color: string) {
    try {
      const { updated_at } = await api.updateHighlight(h, { color });
      showChange(h.id, { updated_at, color });
    } catch (e) {
      app.error(e);
    }
  }

  /** Only what a request changed. Its answer can be older than another change, such as new tags. */
  function showChange(hid: string, changed: Partial<Highlight>) {
    touched.set(hid, Date.now());
    highlights = highlights.map((x) => (x.id === hid ? { ...x, ...changed } : x));
  }

  /** The last tags of each highlight that were sent. */
  const sentTags = new Map<string, string[]>();
  let tagSaves: Promise<unknown> = Promise.resolve();

  /** Shows the new tags at once, so that a second tag adds to the first one, and saves them in the same order. */
  function setHighlightTags(h: Highlight, tags: string[]) {
    if (!connection.mayChange(true)) return;
    touched.set(h.id, Date.now());
    // What was on the screen, which a sync can have changed since the last time. Only the difference is sent.
    const before = $state.snapshot(h.tags);
    const { add, remove } = tagChange(before, tags);
    const show = (change: (tags: string[]) => string[]) => (highlights = highlights.map((x) => (x.id === h.id ? { ...x, tags: change(x.tags) } : x)));
    sentTags.set(h.id, tags);
    show(() => tags);
    tagSaves = tagSaves.then(async () => {
      try {
        const updated = await api.updateHighlight({ ...h, tags: before }, { tags });
        touched.set(h.id, Date.now());
        // The server can know tags of another device. This one alone cannot.
        if (sentTags.get(h.id) === tags && !connection.offline && !localCopy.holds) show(() => updated.tags);
        if (!closed) await app.loadHighlightTags();
      } catch (e) {
        show((now) => applyTags(now, { add: remove, remove: add }));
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
      x: Math.max(8, Math.min(m.left - c.left, scrollEl.clientWidth - 308)) + scrollEl.scrollLeft,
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
  let byTouch = false;
  /** A press on the button "Highlight" can end the selection before its click comes. */
  let onButton = false;
  /** The text that a finger selected. The user still moves its ends, so it waits for the button "Highlight". */
  let touchRange = $state.raw<Range | null>(null);

  function onPress(e: PointerEvent) {
    byTouch = e.pointerType === 'touch';
    // On the text or its scroll bar.
    pressed = !!scrollEl?.contains(e.target as Node);
    onText(e);
    onButton = !!(e.target as HTMLElement).closest?.('.touch-highlight');
  }

  function onSelectionChange() {
    const ofFind = isFindSelection(window.getSelection());
    if (onButton) return;
    const sel = window.getSelection();
    const inText = byTouch && !ofFind && !!sel && !sel.isCollapsed && !!sel.anchorNode?.parentElement?.closest('.article, .textLayer');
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
      if (byTouch) return;
      // Alt or Option selects text without a highlight.
      if (!s.autoHighlight || e.altKey) return;
      highlightRange(sel.getRangeAt(0));
      return;
    }
    const mark = (e.target as HTMLElement).closest<HTMLElement>('mark[data-hid]');
    if (mark) showPopover(mark.dataset.hid!);
    else popover = null;
  }

  /** An image that does not load leaves no gap, only its description. */
  function onImageError(e: Event) {
    if (e.target instanceof HTMLImageElement && !storedImages.retry(e.target)) e.target.classList.add('missing');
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
    const updated = await app.move(doc, to);
    if (!updated) return;
    if (doc.id === moved) takeFields(updated);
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
    if ((await app.trash(doc)) && app.openDocId === removed) app.closeDoc();
  }

  async function favorite() {
    if (!doc) return;
    const updated = await app.toggleFavorite(doc);
    if (updated) takeFields(updated);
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
        onInput();
        if (pdfView) pdfView.scrollStep(1);
        else moveFocus(1);
        break;
      case 'reading.previous':
        onInput();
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
      case 'reading.furthest':
        if (jumpTarget) jump();
        else if (canJump) app.toast('This is as far as you have read');
        break;
      case 'reading.setFurthest':
        if (canSetFurthest) setFurthest();
        else if (canJump) app.toast('This is as far as you have read');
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
          if (s.autoHighlight === on) app.toast(`Auto highlighting ${on ? 'on' : 'off'}`);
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

  const draftOf = (kind: 'document' | 'highlight', of: string) => localCopy.drafts.get(noteKey(kind, of));

  /** A note can have arrived although its answer did not. Then its draft has no use. */
  function settleDrafts() {
    if (doc && draftOf('document', id)?.text === (doc.note ?? '')) localCopy.setDraft(noteKey('document', id), null);
    for (const h of highlights) if (draftOf('highlight', h.id)?.text === (h.note ?? '')) localCopy.setDraft(noteKey('highlight', h.id), null);
  }

  /**
   * Sends a note. Until the server has it, the device keeps it as a draft, also when the window closes in the meantime. Without
   * a connection it stays one, and the next sync sends it.
   */
  async function saveNote(kind: 'document' | 'highlight', of: string, text: string, base: string) {
    const key = noteKey(kind, of);
    // While other changes wait, the highlight of the note can be one of them.
    const waits = () => localCopy.able && (connection.offline || localCopy.holds);
    localCopy.setDraft(key, { text, base });
    if (waits()) return;
    const saved = localCopy.drafts.get(key);
    // The highlight can be on its way to the server just now.
    await settled(of);
    // It waits now, or the user wrote something else or is gone.
    if (waits() || localCopy.drafts.get(key) !== saved) return;
    localCopy.sendDraft(key, { text, base });
    try {
      if (kind === 'highlight') {
        const { note, updated_at } = await api.sendNote('highlight', of, text);
        showChange(of, { note, updated_at });
      }
      else {
        const updated = await api.sendNote('document', of, text);
        takeFields(updated);
        app.patchLocal(updated);
      }
      localCopy.draftSent(key, text, true);
    } catch (e) {
      // The drafts can be those of another user by now.
      if (isSessionError(e)) return;
      localCopy.draftSent(key, text, false);
      // Nobody can see the note of something that is gone.
      if (e instanceof ApiError && e.status === 404) localCopy.setDraft(key, null);
      // Without an answer, the next sync sends it again.
      if (!localCopy.ready || isAnswer(e)) app.error(e);
    }
  }
  const saveDocumentNote = (of: string, note: string, base: string) => saveNote('document', of, note, base);
  const saveHighlightNote = (of: string, note: string, base: string) => saveNote('highlight', of, note, base);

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
    if (updated) takeFields(updated);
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
      if (mark) jumping();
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

<svelte:window onkeydown={onKey} onkeydowncapture={onScrollKey} onwheelcapture={onText} ontouchmovecapture={onText} onpointerdowncapture={onPress} onpointerupcapture={() => (pressed = false)} onpointercancelcapture={() => (pressed = false)} onpointermovecapture={(e) => !e.buttons && (pressed = false)} />
<svelte:document onselectionchange={onSelectionChange} />

{#snippet highlightPopover()}
  {#if popover && active}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="pop card" style="left:{popover.x}px; top:{popover.y}px" onmouseup={(e) => e.stopPropagation()}>
      {#key active.id}
        <NoteField kind="highlight" of={active.id} stored={active.note} send={saveHighlightNote} rows={3} placeholder="Add a note…" bind:element={popNoteEl} ondone={() => (popover = null)} />
      {/key}
      <div class="pop-row">
        {#each COLORS as c}
          <button class="dot hl-{c}" class:on={active.color === c} aria-label={c} onclick={() => setColor(active!, c)}></button>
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
          <input type="checkbox" checked={s.autoHighlight} onchange={(e) => {
            app.updateSettings({ autoHighlight: e.currentTarget.checked });
            // Offline, nothing changed.
            e.currentTarget.checked = s.autoHighlight;
          }} />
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
    {#if offer && jumpLabel && !covered}
      <div class="jump-place" role="status">
        <div class="jump">
          <button class="go" title={app.withKey(jumpLabel, 'reading.furthest')} onclick={jump}>
            {#if jumpTarget === 'back'}<Undo2 size={14} />{:else}<ArrowDownToLine size={14} />{/if}
            {jumpLabel}
          </button>
          <button class="hide" aria-label="Hide this button" onclick={() => (offer = null)}><X size={14} /></button>
        </div>
      </div>
    {/if}

    {#if error}
      <div class="empty"><strong>{error.title}</strong><span>{error.text}</span></div>
    {:else if doc?.category === 'pdf'}
      {#if pdfData}
        {#key pdfTry}
          <PdfView
            bind:this={pdfView}
            bind:scrollEl
            data={pdfData}
            {highlights}
            {zoom}
            initialProgress={doc.reading_progress}
            onprogress={(p) => {
              // The place on the screen counts from now on, also when the document loads again after a connection problem.
              moved = true;
              lookForHand();
              setProgress(p, []);
            }}
            onjump={jumping}
            onmouseup={onMouseUp}
            overlay={highlightPopover}
          />
        {/key}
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
      <div class="scroll" tabindex="-1" bind:this={scrollEl} onscroll={onScroll}>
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
          <div class="article" bind:this={articleEl} ontogglecapture={() => findOpen && finder?.refresh()} onmouseup={onMouseUp} onclick={onArticleClick} onerrorcapture={onImageError}></div>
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
          <div>
            <NoteField label="Document note" kind="document" of={id} stored={doc.note} send={saveDocumentNote} rows={4} placeholder="Your thoughts about this document…" bind:element={noteEl} />
          </div>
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
              <NoteField kind="highlight" of={h.id} stored={h.note} send={saveHighlightNote} rows={h.note ? Math.min(6, Math.ceil(h.note.length / 34)) : 1} placeholder="Add a note…" plain />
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
  /* Over the first lines of the text: the bottom has the messages, the button "Highlight" and the page number of a PDF. */
  .jump-place {
    position: relative;
    z-index: 5;
    height: 0;
  }
  .jump {
    position: absolute;
    top: 10px;
    left: 50%;
    display: flex;
    max-width: calc(100% - 20px);
    transform: translateX(-50%);
    border: 1px solid var(--accent-line);
    border-radius: 999px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-toast);
    white-space: nowrap;
  }
  .jump button {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 7px;
    height: 32px;
    border-radius: 999px;
    font-weight: 550;
  }
  .jump .go {
    padding: 0 4px 0 14px;
    color: var(--accent);
  }
  .jump .hide {
    width: 34px;
    color: var(--muted);
  }
  .jump button:hover {
    background: var(--accent-soft);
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
    outline: none;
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
  .article :global(img.missing) {
    width: auto;
    height: auto;
    color: var(--muted);
    font-size: 0.85em;
  }
  .article :global(img.missing:not([alt])),
  .article :global(img.missing[alt='']) {
    display: none;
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
    max-width: calc(100% - 16px);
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
    .jump button {
      height: 40px;
    }
    .jump .hide {
      width: 40px;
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
  }
</style>
