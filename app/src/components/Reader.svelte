<script lang="ts">
  import { flushSync, onMount, tick, untrack } from 'svelte';
  import { api, ApiError, isSessionError, madeOf } from '../lib/api';
  import { connection } from '../lib/connection.svelte';
  import { copy as localCopy, NotHere } from '../lib/copy';
  import { anchorAt, anchorsIn, boxOf, elementAt, flowBoxes, gapsIn, topOfAnchor, type Anchor, type Anchors, type Box } from '../lib/anchor';
  import { ArticleFinder, isFindSelection, NOTHING, rangeOf, type Finder, type FindState } from '../lib/find';
  import { addressOfImage, byPosition, elementOffsets, flatText, imageText, pageOfOffset, paint, rangeOffsets, spanOf, textMarksIn, type Flat } from '../lib/highlight';
  import { adoptCopies, prepareArticle, StoredImages } from '../lib/images';
  import { narrow, phone, shortBar, tightBar } from '../lib/layout.svelte';
  import type { PageAnchor } from '../lib/pdftext';
  import { player } from '../lib/player.svelte';
  import { followTop, offsetOf, sentenceAt, startsAtPicked, type Utterance } from '../lib/speech';
  import { firstSentence, markSpoken, readAloud, spokenRange, type Spoken } from '../lib/spoken';
  import { between, clickEdge, edgeAt, fits, LAYOUTS, linesOf, nextLayout, pageAt, pageAtMiddle, pageCount, pageTops, pressEdge, reachesLast, sheetOf, swipeOf, TWO_COLUMNS, unread, wheelPixels, wheelTurn, type Clicks, type Lines, type Sheet, type Wheel } from '../lib/pages';
  import { atTheEnd, FAR, farOf, heardPlace, isSummary, spokenPlace, placeAfterAnswer, placeOf, placeToSave, readPage, readUpTo, renew, runFrom, SAME_PLACE, screenOf, STAY, topOf, visit, type Gap, type Run, type Visits } from '../lib/place';
  import { mapOf, mostlyEmpty, screenInPages, toPages, toText, type PlaceMap } from '../lib/textplace';
  import { applyTags, FREQUENCIES, markRange, mergedReview, newId, tagChange, type MarkRange, type NewHighlight } from '../lib/queue';
  import { endMoving, lineAt, offsetAt, showMoving } from '../lib/range';
  import { isFindKey, isPrintKey, readRangeKey } from '../lib/shortcuts';
  import { app, LOCATION_LABEL, withTimeout, type OpenReader } from '../lib/state.svelte';
  import { noteKey } from '../lib/local';
  import { saveNote } from '../lib/notes';
  import { notebook } from '../lib/template';
  import { afterSync, furthestOf, mergeDocument, mergeHighlights, type Changed } from '../lib/syncrules';
  import type { Doc, Frequency, Highlight, Layout, Location, PdfMode } from '../lib/types';
  import { rangeBack, roomFor, textOf, Words, type Side, type Span } from '../lib/words';
  import { closePdfPrint, printBegins, copyText, isTyping, MAC, openExternal, PRINT_KEY, printPage, printPdf, publishedInWords, readingTime, relativeDate, saveFile } from '../lib/util';
  import {
    Archive, ArrowDown, ArrowDownToLine, FileText, LetterText, ArrowLeft, ArrowUp, ALargeSmall, ChevronLeft, ChevronRight, Clock, Copy, Download, Ellipsis, ExternalLink, Globe, Headphones, Highlighter, Inbox, Info, LoaderCircle, Minus, NotebookPen, Pencil, Plus, Printer, RotateCw, Search, Share2, Star, Tag, Trash2,
    TriangleAlert, Heart, Undo2, X, ZoomIn, ZoomOut,
  } from '@lucide/svelte';
  import FindBar from './FindBar.svelte';
  import HighlightImage from './HighlightImage.svelte';
  import HighlightTags from './HighlightTags.svelte';
  import ListenBar from './ListenBar.svelte';
  import NoteField from './NoteField.svelte';
  import OrganizeInfo from './OrganizeInfo.svelte';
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
  /** The same file for the next time that the pages show, because the viewer takes the bytes that it gets. */
  let pdfFile: Blob | null = null;
  let fileError = $state.raw<{ title: string; text: string } | null>(null);
  let pdfView = $state<ReturnType<typeof PdfView>>();
  /** Increases to start the view of the PDF again. */
  let pdfTry = $state(0);
  let zoom = $state(1);
  let progress = $state(0);
  /** How far the user read in this visit, or on this device before the server heard of it. */
  let reached = $state(0);
  const furthest = $derived(doc ? Math.max(furthestOf(doc), reached) : 0);
  /** How far away the furthest place must be for a button (`farOf`). */
  let far = FAR;
  /** The button that is offered: to the furthest place, or back to `cameFrom` after a jump. */
  let offer = $state<'furthest' | 'back' | null>(null);
  let cameFrom = $state(0);
  /** That was the last page. Its place is not its true one (`unread`). */
  let cameFromEnd = false;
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
  let popEl = $state<HTMLElement>();
  let pageEl = $state<HTMLElement>();
  let endEl = $state<HTMLElement>();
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
  /** The view of a PDF in this visit. Null until the document is here, and `openView` chooses. */
  let pdfMode = $state<PdfMode | null>(null);
  /** The user chose it here, and not the setting. Then a PDF without a text says so. */
  let pdfChosen = $state(false);
  const hasPdfText = $derived(doc?.pdf_text === 'done' || doc?.pdf_text === 'truncated');
  /** No text view comes any more: of a scan, or because the server could not read the file. */
  const noPdfText = $derived(doc?.pdf_text === 'none' || doc?.pdf_text === 'failed' || (doc?.status === 'failed' && !hasPdfText));
  /** What the server said when the reader asked for the text, and for which state of the document: if a job makes it. */
  let asked = $state.raw<{ of: string | null; waits: boolean } | null>(null);
  const textComes = $derived(asked && asked.of === (doc?.pdf_text ?? null) ? asked.waits : null);
  const textView = $derived(doc?.category === 'pdf' && pdfMode === 'text' && (pdfChosen || !noPdfText));
  /** The pages of a PDF are on the screen. In its text view, a PDF is an article for everything here. */
  const pdfPages = $derived(doc?.category === 'pdf' && !textView);
  const isArticle = $derived(!!doc && !!doc.content_html && (doc.category === 'pdf' ? textView : doc.status !== 'processing' && doc.status !== 'failed'));
  /** The highlights whose offsets are into the text that shows. Those of the pages of a PDF are only in the Notebook. */
  const textMarks = $derived(doc?.category === 'pdf' ? highlights.filter((h) => h.page == null) : highlights);
  const paged = $derived(isArticle && s.layout !== 'scroll');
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
      get canPage() {
        return isArticle;
      },
      setLayout,
      get otherPdfView() {
        return doc?.category === 'pdf' ? (textView ? 'pages' : 'text') : null;
      },
      showPdf: (view) => showPdf(view),
      get canPrint() {
        return canPrint;
      },
      print,
      get canListen() {
        return isArticle;
      },
      listen: pressListen,
      synced,
      back,
      noteSent,
      markSet: (hid, values) => {
        if (highlights.some((h) => h.id === hid)) showChange(hid, values);
      },
      rangeSet: (hid, range) => {
        if (highlights.some((h) => h.id === hid)) showRange(hid, range);
      },
    };
    app.reader = handle;
    localCopy.reading = id;
    load();
    return () => {
      // It saves the place of the voice.
      stopListening();
      markSpoken(null);
      endRange(ranging?.by === 'key');
      closed = true;
      if (app.reader === handle) app.reader = null;
      if (localCopy.reading === id) localCopy.reading = null;
      storedImages.close();
      finder?.free();
      clearTimeout(saveTimer);
      clearTimeout(endTimer);
      clearTimeout(fullTimer);
      closePdfPrint();
      if (printing) document.title = beforePrint.title;
      if (doc && !error && (unsaved || hasRead())) saveProgress();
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
      if (local?.kept && local.row?.status === 'ready' && (local.row.category !== 'pdf' || local.kept.content_html) && !settled) {
        highlights = local.highlights;
        doc = local.kept;
        openView();
        progress = doc.reading_progress;
        showAsked(false);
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
      // The text of a PDF can be made again while it is open. The place is that of the pages, so it is still right, but not its pixels.
      const again = restored && textView && !!shown?.content_html && !!now.content_html && now.content_html !== shown.content_html;
      if (again) {
        if (unsaved || hasRead()) saveProgress();
        clearTimeout(saveTimer);
        forgetVisits();
        popover = touchRange = null;
        focusIdx = -1;
        looking = true;
      }
      const at = place === 'server' ? d.reading_progress : progress;
      if (glance !== null && !readHere) glance = d.reading_progress;
      if (shown && sameText) {
        // The same text stays as it is on the screen, with its selection and its images.
        const { content_html, images, ...fields } = now;
        Object.assign(shown, fields);
        if (JSON.stringify(images) !== JSON.stringify(shown.images)) {
          shown.images = images;
          if (articleEl && images) {
            adoptCopies(articleEl, images);
            storedImages.show(articleEl, scrollEl ?? null, paged);
          }
        }
      } else doc = now;
      openView();
      settleDrafts();
      if (again) {
        await tick();
        if (closed) return;
        progress = at;
        restorePlace(true);
      } else if (place === 'screen') {
        await tick();
        if (closed) return;
        measurePlace();
      } else if (place === 'server') {
        progress = d.reading_progress;
        if (restored) {
          // The height is that of the new text only when it is on the page.
          await tick();
          if (closed) return;
          if (!moved) restorePlace(true);
        }
      }
      if (!compared) {
        compared = true;
        // The text is on the page only then.
        tick().then(() => {
          if (closed) return;
          measureFar();
          if (furthest - progress > far) offer = 'furthest';
        });
      }
      if (pdfPages) await loadFile();
      if (closed) return;
      showAsked(true);
      const ask = d.full_text === null && !hl.length && /^https?:/i.test(d.url ?? '');
      if (d.category === 'rss' && !d.deleted_at && !loadingFull && !connection.offline && (ask || d.full_text === 'pending')) waitForFullText();
    } catch (e) {
      if (closed) return;
      // The text of the copy stays on the screen, unless the server says that the document is gone.
      if (doc?.content_html && !(e instanceof ApiError && e.status === 404)) {
        showAsked(true);
        return app.error(e);
      }
      error = { title: e instanceof NotHere ? e.title : 'This document did not open', text: (e as Error).message };
    }
  }

  /** The highlight that another screen opened this document for. */
  let askedMark = app.takeAskedHighlight();
  /** `answered`: these are the highlights of the server. Those of the copy can be without it. */
  async function showAsked(answered: boolean) {
    const h = highlights.find((x) => x.id === askedMark);
    if (h || answered) askedMark = null;
    if (!h) return;
    // The text view of a PDF does not wait for its file.
    if (h.page != null && pdfPages) await loadFile();
    // First the text is made, and then it goes to its old place.
    await tick();
    await tick();
    if (h.page != null) await pdfView?.whenOpen();
    // Who scrolled in the meantime reads already.
    if (!closed && !byHand) jumpTo(h, true);
  }

  /** The stored place, if this visit began with a jump to a highlight. See `placeToSave`. */
  let glance: number | null = null;
  /** The user read here, so a later jump to a highlight is a part of the reading. */
  let readHere = false;

  // ------------------------------------------------------------ the two views of a PDF

  /** Chooses the view when the document is here. A setting that changes later is for the next PDF. */
  function openView() {
    if (doc?.category === 'pdf') pdfMode ??= s.openPdfs;
  }

  let loadingFile: Promise<void> | null = null;
  /** Gets the file of a PDF, which only its pages need. */
  function loadFile(): Promise<void> {
    if (pdfData || !doc) return Promise.resolve();
    const of = doc;
    fileError = null;
    return (loadingFile ??= (async () => {
      try {
        pdfFile ??= new Blob([await api.fileData(of)], { type: 'application/pdf' });
        const data = await pdfFile.arrayBuffer();
        if (!closed && pdfPages) pdfData = data;
      } catch (e) {
        if (!closed && !isSessionError(e)) fileError = { title: e instanceof NotHere ? e.title : 'This document did not open', text: (e as Error).message };
      } finally {
        loadingFile = null;
      }
    })());
  }

  /** Goes to the other view, at the same place. That is no reading, so nothing is saved until the user scrolls there. */
  async function showPdf(view: PdfMode, chosen = true) {
    if (doc?.category !== 'pdf') return;
    const other = view !== (textView ? 'text' : 'pages');
    pdfMode = view;
    pdfChosen = chosen;
    asked = null;
    if (!other) return;
    // What was read in the old view, with its sizes.
    stopListening();
    if (unsaved || hasRead()) saveProgress();
    clearTimeout(saveTimer);
    clearTimeout(endTimer);
    clearTimeout(layTimer);
    forgetVisits();
    closeFind();
    finder?.free();
    finder = undefined;
    popover = touchRange = null;
    lastMade = null;
    focusIdx = -1;
    blocks = [];
    anchors = { elements: [], parents: [] };
    looking = true;
    spoken = restored = swapped = false;
    painted = undefined;
    anchor = remade = sheet = pageMap = null;
    stale = true;
    page = shownAt = 0;
    pdfData = null;
    await tick();
    if (pdfPages) await loadFile();
    // The text finds its place after it is on the page.
    else await new Promise((done) => setTimeout(done));
    await tick();
  }

  // The pages need the file, whatever brought them on the screen: the user, a PDF that turns out to have no text, or an error of the
  // server while the text of the copy shows.
  $effect(() => {
    if (pdfPages && !pdfData && !fileError) untrack(() => loadFile());
  });

  const TEXT_AGAIN = 15_000;
  /**
   * The user waits for the text of the PDF. The server makes it next, and a sync brings it. Not each device has a sync, so this asks too,
   * until the server says that nothing comes. It asks for one that failed as well: its file can be back.
   */
  const waitsForText = $derived(textView && !hasPdfText && doc?.pdf_text !== 'none' && textComes !== false && doc?.status === 'ready' && !connection.away);
  $effect(() => {
    if (!waitsForText) return;
    const ask = async () => {
      const answer = await api.pdfText(id).catch(() => null);
      if (!answer || !waitsForText || closed) return;
      if (answer.pdf_text !== (doc?.pdf_text ?? null)) await load();
      else asked = { of: answer.pdf_text, waits: answer.job === 'waits' };
    };
    ask();
    const timer = setInterval(ask, TEXT_AGAIN);
    return () => clearInterval(timer);
  });

  /** The hint on a phone was there. Offline it comes again next time. */
  let hintClosed = $state(false);
  const showHint = $derived(phone.current && pdfPages && hasPdfText && !!pdfData && !s.pdfHintSeen && !hintClosed);
  function closeHint() {
    hintClosed = true;
    if (!connection.offline) app.updateSettings({ pdfHintSeen: true });
  }

  /** Where the pages of the PDF begin in its text, measured in the scroll layout. Null for an article. */
  let pageMap: PlaceMap | null = null;
  let mapOfSize = '';
  function measureMap() {
    if (!textView || !articleEl || !scrollEl) return;
    const zero = scrollEl.getBoundingClientRect().top - scrollEl.scrollTop;
    const marks = [...articleEl.querySelectorAll<HTMLElement>('span[data-page]')].map((el) => ({ page: Number(el.dataset.page), height: Number(el.dataset.height ?? 0), top: el.getBoundingClientRect().top - zero, last: !!el.dataset.last }));
    pageMap = mapOf(marks, scrollEl.scrollHeight);
  }
  function currentMap() {
    if (!textView || !scrollEl || !articleEl || sheet || printing) return pageMap;
    const size = `${scrollEl.scrollHeight} ${scrollEl.clientWidth}`;
    if (!pageMap || size !== mapOfSize) measureMap();
    mapOfSize = size;
    return pageMap;
  }
  // All places in this component are those that are stored, which for a PDF are those of its pages (`textplace.ts`). Only where
  // they meet pixels, these two translate.
  const stored = (place: number) => toPages(currentMap(), place);
  const inText = (place: number) => toText(currentMap(), place);
  /** The place where the text ends. That is not the end of a PDF whose text was too long. */
  const ending = () => currentMap()?.end ?? 1;
  /** One screen of what shows, at this position. */
  const screenHere = (waiting: Gap[]) =>
    screenInPages(currentMap(), placeOf(sheet ? pageTop : scrollEl!.scrollTop, way(), waiting), screenOf(scrollEl!.clientHeight, way(), waiting));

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
    storedImages.show(articleEl, scrollEl ?? null, paged);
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
      await leaveGone();
      return;
    }
    // `checkStatus` looks at a document that is processing, and `waitForFullText` at one without its full article.
    if (!row || doc.status === 'processing' || loadingFull) return;
    if (next === 'load') return load();
    // What is here can be newer than the copy.
    if (next === 'take') {
      const { reading_progress, full_text, pdf_text, ...fields } = row;
      Object.assign(doc, fields);
    }
    // The copy can be from just before the last change here.
    showHighlights(fresh, Date.now() - 10_000);
    settleDrafts();
  }

  // The window became narrow or wide. This is not a choice of the user, so it saves nothing.
  $effect(() => {
    // The paper is narrow too, and the browser can say so while it prints.
    if (narrow.current === wasNarrow || printing) return;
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
      if (closed || !doc || (d.status === doc.status && (d.pdf_text ?? null) === (doc.pdf_text ?? null))) return;
      if (d.category === 'pdf') {
        // Its pages are open already. Its details change, and it can have a text now.
        const { title, excerpt, word_count, status, error, content_html, pdf_text, images, rev, content_rev } = d;
        doc = { ...doc, title, excerpt, word_count, status, error, content_html, pdf_text, images, rev, content_rev };
      } else {
        doc = d;
      }
      app.patchLocal(d);
    } catch (e) {
      if (e instanceof ApiError && e.status === 404) await leaveGone();
    }
  }

  let leaving: Promise<boolean> | null = null;
  /**
   * The document is not on the server any more. A copy from a web archive goes like this while the server reads it: the text is then in the
   * document of the original, which had failed before. Opens that one, and takes a note along that is not sent. Else the reader closes.
   * True if the note went along.
   */
  const leaveGone = () => (leaving ??= goAway());
  async function goAway(): Promise<boolean> {
    const url = doc?.status === 'ready' ? null : doc?.url;
    // The text just came, so it is among the last ones that changed, whatever its date of saving is.
    const newest = url ? await api.docs({ location: 'library', sort: 'updated', limit: 50 }).catch(() => []) : [];
    const original = newest.find((d) => d.id !== id && d.read_from === url);
    // What the user types is a draft only when the field is left. The draft must go along before its request says that there is no document.
    if (!closed) noteEl?.blur();
    const took = !!original && localCopy.carryNote(id, original.id);
    if (closed) return took;
    if (original) app.open(original);
    else {
      app.toast('This document was deleted on another device');
      app.closeDoc();
    }
    return took;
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
    const list = textMarks;
    if (!articleEl || html === undefined) return;
    if (html !== painted) {
      untrack(dropListening);
      anchor = null;
      remade = null;
      stale = true;
      swapped = restored;
      pageMap = null;
    } else if (restored && scrollEl && !paged) remade ??= { top: scrollEl.scrollTop, height: scrollEl.scrollHeight };
    flat = null;
    pick = null;
    articleEl.replaceChildren(prepareArticle(html, untrack(() => doc?.images) ?? []));
    paint(articleEl, list);
    storedImages.show(articleEl, untrack(() => scrollEl) ?? null, untrack(() => paged));
    blocks = Array.from(articleEl.querySelectorAll<HTMLElement>('p, li, blockquote, h1, h2, h3, h4, h5, h6, pre, figure, figcaption, td')).filter((el) => {
      const inner = !!el.querySelector('p, li, blockquote, pre');
      const words = (el.textContent ?? '').trim().length > 0;
      // An image is one too, and then its caption is another one.
      if (el.tagName === 'FIGURE' && imageIn(el)) return true;
      if (el.tagName === 'FIGCAPTION') return !inner && words && !!el.closest('figure') && !!imageIn(el.closest('figure')!);
      return !inner && (words || !!imageIn(el));
    });
    blocks[focusIdx]?.classList.add('focused');
    anchors = anchorsIn(articleEl);
    untrack(() => {
      if (ranging) drawRange();
      if (popover) tick().then(placeGrips);
    });
    // The marks of the find were on the old nodes.
    untrack(() => findOpen && finder?.refresh());
    untrack(readAgain);
    if (remade) untrack(() => keepPlace(false));
    // The same text on the same pages. Images that come once more can move it for a moment.
    else if (sheet && !stale && scrollEl) scrollEl.scrollLeft = page * sheet.view;
    painted = html;
    if (!restored) {
      restored = true;
      tick().then(() => restorePlace());
    }
  });

  /** `again`: the text is somewhere already. Then the top is a place to go to, too. */
  function restorePlace(again = false) {
    const waiting = gaps();
    if (paged) keepPlace(true);
    if (progress > 0.01 || again) scrollToPlace(progress, paged ? gaps() : waiting);
    holdPlace(paged ? gaps() : waiting);
    openedAt = performance.now();
    measureFar();
    watchEnd();
  }

  /** How far the text can scroll now. */
  const way = () => (sheet ? scrolled.way : scrollEl ? scrollEl.scrollHeight - scrollEl.clientHeight : 0);
  /** The images that are not there yet. A PDF has the sizes of all its pages from the start. */
  const gaps = () => (sheet ? scrolled.gaps : articleEl && scrollEl && !pdfPages ? gapsIn(articleEl, scrollEl) : []);

  function scrollToPlace(p: number, waiting: Gap[]) {
    putAt(topOf(inText(p), way(), waiting));
  }

  /** The scroll position that the reader chose itself. Its scroll event says nothing about the user. */
  let placed = NaN;
  function putAt(top: number) {
    if (!scrollEl) return;
    if (sheet) return showTop(top);
    if (Math.abs(scrollEl.scrollTop - top) > 1) scrollEl.scrollTop = top;
    placed = scrollEl.scrollTop;
  }

  /** The last time that the text scrolled, but not because `putAt` moved it. */
  let scrolledAt = -Infinity;

  /** The width of the view that the place on the screen belongs to. */
  let shownWidth = 0;
  const typography = $derived([s.font, s.fontSize, s.lineHeight, s.width, paged && s.layout].join());
  /** What the place in an article hangs on: the paragraph at the top of the view. */
  let anchors: Anchors = { elements: [], parents: [] };
  let anchor: Anchor | null = null;
  let lastElement = 0;
  /**
   * The same article was made again, for a highlight, and its images need a moment. Without them the text can be too short for the
   * place. This is where the view was, and it is right again when the text has its height back.
   */
  let remade: { top: number; height: number } | null = null;

  const boxAt = (i: number) => (sheet ? scrolled.boxes[i] : boxOf(anchors.elements[i], scrollEl!));

  function holdPlace(waiting: Gap[]) {
    if (!scrollEl || pdfPages) return;
    remade = null;
    const top = sheet ? pageTop : scrollEl.scrollTop;
    lastElement = elementAt(anchors.parents, (i) => boxAt(i) ?? { top: 0, bottom: 0 }, top, lastElement);
    // At the very top it is the title that stays, and below the last element nobody knows.
    const box = top < 1 ? null : boxAt(lastElement);
    anchor = box && anchorAt(lastElement, box, top, waiting);
    // Far above the next element there is text without one, and new lines move it. The fraction is nearer then.
    if (sheet && anchor && anchor.px < -200) anchor = null;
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
    if (paged) return keepPage(lines);
    sheet = null;
    const box = anchor && boxAt(anchor.index);
    if (lines) {
      remade = null;
      const waiting = gaps();
      const top = anchor && box && box.bottom > box.top ? topOfAnchor(anchor, box, true)! : topOf(inText(progress), way(), waiting);
      putAt(top);
      // The fraction stays, so that the old width gives the old place.
      if (anchor && box) anchor = { ...anchorAt(anchor.index, box, top, waiting), into: anchor.into };
      measureFar();
    } else if (remade) {
      const whole = Math.abs(scrollEl.scrollHeight - remade.height) <= 1;
      putAt(whole ? remade.top : anchor && box ? box.top + anchor.px : topOf(inText(progress), way(), gaps()));
      if (whole) remade = null;
    } else {
      const top = anchor && box && topOfAnchor(anchor, box, false);
      if (top === null) holdPlace(gaps());
      else putAt(top);
    }
  }

  // ------------------------------------------------------------ pages

  let page = $state(0);
  let pages = $state(1);
  /** The sizes of a page. Null while the text scrolls. */
  let sheet: Sheet | null = null;
  /** The pages do not fit the text any more: `layPages` has to run. */
  let stale = true;
  /** Another text took the place of the one on the screen. */
  let swapped = false;
  /** The article in the scroll layout, measured together with the pages. A place belongs to that layout (see `pages.ts`). */
  let scrolled: { boxes: (Box | null)[]; way: number; gaps: Gap[] } = { boxes: [], way: 0, gaps: [] };
  let lines: Lines = { flow: [], text: [] };
  /** Where each page begins: its position in the scroll layout, and its place. */
  let tops: number[] = [];
  let starts: number[] = [];
  /** Since when this page shows. */
  let shownAt = 0;
  /** The position in the scroll layout that is on the page: its beginning, or the place that a jump or another layout asked for. */
  let pageTop = 0;
  /** When the document opened at this page, or null after a jump and after the user turned a page. */
  let openedAt: number | null = null;

  /** Measures the text as it scrolls, then lays it out in columns. Nothing is painted in between. */
  function layPages() {
    if (!scrollEl || !articleEl || !pageEl || !endEl || (sheet && !stale)) return;
    const [view, article] = [scrollEl, articleEl];
    view.classList.remove('paged');
    // In the scroll layout, a popover of a page further on would be far to the right, and add a scroll bar.
    const left = popEl?.style.left;
    if (popEl) popEl.style.left = '0';
    const style = getComputedStyle(pageEl);
    const line = pageEl.clientWidth ? Math.min(s.width, view.clientWidth) - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight) : s.width;
    const zero = view.getBoundingClientRect().top - view.scrollTop;
    scrolled = {
      boxes: anchors.elements.map((el) => boxOf(el, view)),
      way: view.scrollHeight - view.clientHeight,
      gaps: gapsIn(article, view),
    };
    measureMap();
    const end = article.getBoundingClientRect().bottom - zero;
    view.classList.add('paged');
    if (popEl) popEl.style.left = left!;

    const now = (sheet = sheetOf(s.layout, { width: view.clientWidth, height: view.clientHeight }, line));
    const sizes = { columns: now.columns, width: `${now.columns * now.width + (now.columns - 1) * now.gap}px`, gap: `${now.gap}px`, height: `${now.height}px`, above: `${now.above}px` };
    for (const [name, value] of Object.entries(sizes)) view.style.setProperty(`--p-${name}`, String(value));
    const none = { top: 0, bottom: 0 };
    const last = flowBoxes([article], view, now)[0]?.bottom ?? 0;
    lines = linesOf(flowBoxes(anchors.elements, view, now).map((b) => b ?? none), scrolled.boxes.map((b) => b ?? none), { flow: last, text: end });
    pages = pageCount(last, now);
    // The last page can be scrolled to only if something is at its right edge.
    endEl.style.left = `${pages * now.view - 1}px`;
    const long = scrolled.way > 0;
    tops = pageTops(pages, lines, now);
    starts = tops.map((top, i) => stored(long ? placeOf(top, scrolled.way, scrolled.gaps) : i / pages));
    stale = false;
  }

  const lastPage = () => pages - 1;

  /** The place that is on the page now. That of the last page is the end of the text only when it was read. */
  function placeNow(): number {
    if (page >= lastPage() && Math.max(furthest, read, stayedAt() ?? 0) >= ending()) return ending();
    return unread(page < lastPage() && scrolled.way > 0 ? stored(placeOf(pageTop, scrolled.way, scrolled.gaps)) : starts[page], pages);
  }

  /** An image can fail without a word, or never load because it is out of sight in a wide table. */
  const PATIENCE = 10_000;
  /** Images on the last page are still to come, so nobody knows if it is the last one. */
  const imagesComing = () => page >= lastPage() && performance.now() - shownAt < PATIENCE && scrolled.gaps.some((g) => g.missing > 1 && g.top >= pageTop - 1);

  /** The place where the page ends. */
  const endNow = () => (page < lastPage() ? Math.min(starts[page + 1], 0.999) : imagesComing() ? starts[page] : ending());

  /** The same as a position in the text (`upTo` of a visit). */
  function textEnd(): number {
    if (page >= lastPage()) return anchors.elements.length;
    const top = tops[page + 1];
    const i = elementAt(anchors.parents, (n) => boxAt(n) ?? { top: 0, bottom: 0 }, top, lastElement);
    const box = boxAt(i);
    return i + (box ? Math.min(1, anchorAt(i, box, top, []).into) : 0);
  }

  let endTimer: ReturnType<typeof setTimeout> | undefined;
  /** Nobody turns away from the last page, so this looks again when it was there for long enough, or when its images did not come. */
  function watchEnd() {
    clearTimeout(endTimer);
    if (closed || !sheet || page < lastPage() || (openedAt === null && !visits.length)) return;
    const due = Math.max(visits.length ? 0 : openedAt! + STAY, imagesComing() ? shownAt + PATIENCE : 0);
    if (!due) return;
    endTimer = setTimeout(() => {
      if (closed) return;
      renewPlace();
      if (hasRead()) saveProgress();
    }, Math.max(0, due - performance.now()) + 20);
  }

  /** The user writes a note in the text. The keyboard of a phone takes half of the page, and the pages wait until the note is done. */
  const writing = () => !!popNoteEl && document.activeElement === popNoteEl;

  const pagesFit = () => !!sheet && !!scrollEl && !stale && fits(sheet, { width: scrollEl.clientWidth, height: scrollEl.clientHeight });

  /** Makes the pages anew if they do not fit the text or the view any more. Call this before anything that uses their sizes. */
  function fitPages() {
    if (!paged || !sheet || !scrollEl?.clientWidth || printing || pagesFit() || writing()) return;
    clearTimeout(layTimer);
    const wide = sheet.view !== scrollEl.clientWidth;
    stale = true;
    keepPlace(wide);
    replacePopover();
  }

  /** Shows the page that has this position of the scroll layout. */
  function showTop(top: number) {
    if (!sheet) return;
    showPage(top > 0 && top >= scrolled.way - 0.5 ? lastPage() : pageAt(top, pages, lines, sheet));
    pageTop = top;
  }

  function showPage(to: number) {
    if (!sheet || !scrollEl) return;
    to = Math.max(0, Math.min(lastPage(), to));
    if (to !== page || !shownAt) shownAt = performance.now();
    page = to;
    pageTop = tops[page];
    scrollEl.scrollLeft = page * sheet.view;
    if (scrollEl.scrollTop && !writing()) scrollEl.scrollTop = 0;
    // A link that was clicked keeps the focus, and the browser goes to it when the window comes back.
    const focused = document.activeElement as HTMLElement | null;
    if (focused && articleEl?.contains(focused) && !partsInView(focused).length) focused.blur();
  }

  /** The pages are new, and the text that was on the screen stays there. */
  function keepPage(newLines: boolean) {
    const kept = anchor;
    const first = !sheet;
    // The pages from before say what was read until now.
    if (visits.length) read = Math.max(read, stayedAt() ?? 0);
    layPages();
    const box = kept && scrolled.boxes[kept.index];
    if (kept && box) showTop((newLines ? null : topOfAnchor(kept, box, false)) ?? topOfAnchor(kept, box, true)!);
    else if (swapped && !first) showPage(page);
    else showTop(progress > 0.001 ? topOf(inText(progress), way(), gaps()) : 0);
    swapped = false;
    renewPlace();
    measureFar();
    watchEnd();
    // The sentence can be on another page now.
    if (listening && following) follow();
  }

  /** The place that the user turned to is another number on the new pages. */
  function renewPlace() {
    const last = visits.at(-1);
    if (last?.end === undefined) return;
    visits = renew(visits, last.place, endNow(), textEnd(), performance.now());
    const now = placeNow();
    visits = renew(visits, now, endNow(), textEnd(), performance.now());
    if (looking || (Math.abs(now - progress) <= SAME_PLACE && Math.abs(endNow() - last.end) <= SAME_PLACE)) return;
    progress = now;
    unsaved = true;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(saveProgress, 900);
  }

  let layTimer: ReturnType<typeof setTimeout> | undefined;
  /** Something changed the height of the text. Several images often come together. */
  function reflowed() {
    if (!paged) return;
    stale = true;
    clearTimeout(layTimer);
    layTimer = setTimeout(() => {
      if (closed || printing) return;
      if (writing()) return reflowed();
      fitPages();
    }, 80);
  }

  // The lines above the text, which are on the first page too.
  $effect(() => {
    void [doc?.title, doc?.author, doc?.site_name, doc?.word_count, doc?.full_text, doc?.pdf_text, loadingFull, !highlights.length];
    untrack(() => sheet && reflowed());
  });

  /** The user goes to a page. */
  function turnTo(to: number) {
    // While the user writes, the note would close, and the next letters would be shortcuts.
    if (!sheet || !paged || writing()) return;
    fitPages();
    to = Math.max(0, Math.min(lastPage(), to));
    if (to === page && visits.length) return;
    // The page where the document opened was read too, if it was there for long enough.
    if (!visits.length && openedAt !== null) visits = visit(visits, placeNow(), openedAt, endNow(), textEnd());
    openedAt = null;
    moved = byHand = true;
    looking = false;
    if (player.state !== 'playing') spoken = false;
    followedAt = -Infinity;
    if (to !== page) {
      popover = pick = null;
      lastMade = null;
    }
    showPage(to);
    lookForVoice();
    holdPlace(gaps());
    takePlace(gaps());
  }
  function turnBy(by: number) {
    if (!by) return;
    // This can change the number of the page.
    fitPages();
    turnTo(page + by);
  }

  /** Code goes to a page, for a match or a highlight. Call `jumping` first. */
  function landOn(to: number) {
    showPage(to);
    lookForVoice();
    holdPlace(gaps());
    takePlace(gaps());
  }

  /** The page of something in the article: of the first part of it, or of the last one. */
  function pageOf(what: Element | Range, part: 'first' | 'last' = 'first'): number {
    fitPages();
    if (!sheet || !scrollEl) return 0;
    const table = (what instanceof Element ? what : what.startContainer.parentElement)?.closest('table');
    const rect = table ? table.getBoundingClientRect() : ([...what.getClientRects()].filter((r) => r.height > 0).at(part === 'first' ? 0 : -1) ?? what.getBoundingClientRect());
    return Math.floor((rect.left + Math.min(rect.width, sheet.width) / 2 - scrollEl.getBoundingClientRect().left + scrollEl.scrollLeft) / sheet.view);
  }
  const findPages = {
    now: () => {
      fitPages();
      return page;
    },
    of: (range: Range) => pageOf(range),
    turnTo: landOn,
  };

  /** The parts of an element or a range that are on the screen. */
  function partsInView(el: Element | Range): DOMRect[] {
    const view = scrollEl!.getBoundingClientRect();
    return [...el.getClientRects()].filter((r) => r.height > 0 && r.right > view.left && r.left < view.right && r.bottom > view.top && r.top < view.bottom);
  }

  /** The browser scrolled by itself, as its own find does. The view goes to the whole page that has the middle of it. */
  function onPagedScroll() {
    if (!scrollEl || !sheet) return;
    // A wider view moves the text too. That is no turn, and the pages for it are not there yet.
    if (!pagesFit()) return fitPages();
    if (scrollEl.scrollTop && !writing()) scrollEl.scrollTop = 0;
    if (Math.abs(scrollEl.scrollLeft - page * sheet.view) < 2) return;
    const to = pageAtMiddle(scrollEl.scrollLeft, pages, sheet);
    if (to === page || writing()) return void (scrollEl.scrollLeft = page * sheet.view);
    jumping();
    landOn(to);
  }

  /** The Tab key is down. The browser says `focusin` also when the window comes back, and then nobody wants to go there. */
  let tabbing = false;
  /** The Tab key goes to a link on another page. The browser shows it with half of that page only. */
  function onFocusIn(e: FocusEvent) {
    if (!tabbing || !paged || !sheet || !scrollEl) return;
    tabbing = false;
    fitPages();
    scrollEl.scrollLeft = page * sheet.view;
    const target = e.target as HTMLElement;
    if (target.getClientRects().length && !partsInView(target).length) turnTo(pageOf(target));
  }

  function setLayout(layout: Layout) {
    if (layout === s.layout) return;
    app.updateSettings({ layout });
    // Everything else can be seen.
    if (s.layout === 'columns' && (scrollEl?.clientWidth ?? 0) < TWO_COLUMNS) app.toast('Two columns need more width, so this shows one');
  }

  /** Something between this element and the text that can still scroll in this direction, such as a wide table. */
  function scrollsInside(from: EventTarget | null, dx: number, dy: number): boolean {
    for (let el = from as HTMLElement | null; el && el !== scrollEl; el = el.parentElement) {
      const across = Math.abs(dx) > Math.abs(dy);
      const [at, room, by] = across ? [el.scrollLeft, el.scrollWidth - el.clientWidth, dx] : [el.scrollTop, el.scrollHeight - el.clientHeight, dy];
      if (room > 1 && (by > 0 ? at < room - 1 : at > 1) && /auto|scroll/.test(getComputedStyle(el)[across ? 'overflowX' : 'overflowY'])) return true;
    }
    return false;
  }

  // Such a listener makes the browser wait before it scrolls, so it is there only while pages show.
  $effect(() => {
    if (!paged || !scrollEl) return;
    const view = scrollEl;
    view.addEventListener('wheel', onWheel, { passive: false });
    return () => view.removeEventListener('wheel', onWheel);
  });

  let wheel: Wheel | null = null;
  function onWheel(e: WheelEvent) {
    if (!paged || e.ctrlKey || (e.target as HTMLElement).closest('.pop')) return;
    const now = performance.now();
    if (scrollsInside(e.target, e.deltaX, e.deltaY)) {
      // The rest of this gesture turns no page when the table is at its end.
      wheel = { at: now, sum: Math.sign(wheelPixels(e)), turned: now, peak: Math.abs(wheelPixels(e)), low: Math.abs(wheelPixels(e)) };
      return;
    }
    // Without this, a push to the side goes back in the history of the browser.
    e.preventDefault();
    if (writing()) return;
    const next = wheelTurn(wheel, wheelPixels(e), now);
    wheel = next.wheel;
    turnBy(next.turn);
  }

  let finger: { x: number; y: number; at: number } | null = null;
  function onTouchStart(e: TouchEvent) {
    const [t] = e.touches;
    const target = e.target as HTMLElement;
    const free = paged && e.touches.length === 1 && !userSelection() && !target.closest('.pop, .grip, .pick') && !scrollsInside(target, 1, 0) && !scrollsInside(target, -1, 0);
    finger = free ? { x: t.clientX, y: t.clientY, at: performance.now() } : null;
  }
  function onTouchEnd(e: TouchEvent) {
    const [from, t] = [finger, e.changedTouches[0]];
    finger = null;
    if (from && !userSelection()) turnBy(swipeOf(t.clientX - from.x, t.clientY - from.y, performance.now() - from.at));
  }

  /** Where the last press began, and if it only closes something or ends a selection. */
  let press = { x: 0, y: 0, busy: false };
  let clicks: Clicks = { turned: -Infinity, row: false };
  /** The next presses of a row would select a word or a paragraph of the new page, and highlight it. */
  function onPageMouseDown(e: MouseEvent) {
    clicks = pressEdge(clicks, e.detail);
    if (paged && clicks.row && !(e.target as HTMLElement).closest('.pop')) e.preventDefault();
  }
  /** A click at the edge of the text turns the page. A double click turns one page. */
  function onPageClick(e: MouseEvent) {
    if (!paged || !scrollEl || e.metaKey || e.ctrlKey || e.altKey || e.shiftKey) return;
    if ((e.target as HTMLElement).closest('a, [data-hid], button, summary, table, input, textarea, video, audio, .pop, .grip')) return;
    const { left, width } = scrollEl.getBoundingClientRect();
    const by = edgeAt(e.clientX - left, width);
    if (press.busy) {
      popover = null;
      if (!(e.target as HTMLElement).closest('img')) pick = null;
      // The next click of this row can turn.
      if (by) clicks = { ...clicks, row: true };
      return;
    }
    if (!by || Math.hypot(e.clientX - press.x, e.clientY - press.y) > 6 || userSelection()) return;
    const next = clickEdge(clicks, e.timeStamp);
    clicks = next.clicks;
    if (next.turns) turnBy(by);
  }

  $effect(() => {
    if (!articleEl || !scrollEl) return;
    const view = scrollEl;
    shownWidth = view.clientWidth;
    let later: ReturnType<typeof setTimeout>;
    const look = () => {
      clearTimeout(later);
      if (printing) return;
      if (paged) {
        if (!pagesFit()) reflowed();
        return;
      }
      // While the text scrolls, by a jump or by the keys, this would stop it. Each step of the scroll takes the place anew.
      const lines = view.clientWidth !== shownWidth;
      if (lines || performance.now() - scrolledAt > 200) keepPlace(lines);
      else later = setTimeout(look, 200);
      pick = null;
      // What was above it can have another height now. The mark can be out of sight for a moment while the article is made again, but
      // with another width it is really gone.
      if (popover && !grab && !writing()) {
        if (visiblePart(popover.hid)) showPopover(popover.hid);
        else if (lines) popover = null;
      }
    };
    const watch = new ResizeObserver(look);
    watch.observe(view);
    watch.observe(articleEl);
    return () => {
      clearTimeout(later);
      clearTimeout(layTimer);
      watch.disconnect();
    };
  });
  let articleNow: HTMLElement | undefined;
  let layoutNow: string | false = false;
  $effect(() => {
    void typography;
    const layout = paged && s.layout;
    const article = articleEl;
    untrack(() => {
      if (!article) return;
      stale = true;
      const other = layoutNow !== layout;
      layoutNow = layout;
      if (articleNow !== article) {
        // It came just now, and has no pages yet. When the document opens, `restorePlace` makes them.
        articleNow = article;
        sheet = null;
        if (paged && restored) tick().then(() => !closed && keepPlace(true));
        return;
      }
      if (other) {
        // What counts as read is another rule now. After a jump, nothing counts until the user goes on.
        read = Math.max(read, stayedAt() ?? 0);
        const reading = openedAt !== null || visits.length > 0;
        forgetVisits();
        if (reading) openedAt = performance.now();
        storedImages.show(article, scrollEl ?? null, paged);
      }
      keepPlace(true);
      replacePopover();
    });
  });

  // ------------------------------------------------------------ the furthest place

  const canJump = $derived(pdfPages ? !!pdfView?.isOpen() : !!articleEl && !!doc?.content_html);
  const percent = (p: number) => `${Math.round(p * 100)}%`;
  /** Where a jump goes now. The shortcut and the command palette also work without the button, and for a small distance. */
  const jumpTarget = $derived(!canJump ? null : offer === 'back' ? 'back' : Math.abs(furthest - progress) > SAME_PLACE ? 'furthest' : null);
  const jumpLabel = $derived(jumpTarget === 'back' ? `Back to where you were (${percent(cameFrom)})` : jumpTarget ? `Jump to furthest (${percent(furthest)})` : null);

  /** Call this when the text or the layout is a new one. */
  function measureFar() {
    if (scrollEl) far = farOf(pdfPages ? null : sheet ? 1 / Math.max(1, lastPage()) : screenHere(gaps()));
  }

  /** Goes to the furthest place, or back from there. Each one offers the other, so that a jump by mistake costs nothing. */
  function jump() {
    if (!jumpTarget) return;
    const back = jumpTarget === 'back';
    let to = back ? cameFrom : furthest;
    const toEnd = back ? cameFromEnd : reachesLast(to, starts);
    if (!back) {
      cameFrom = progress;
      cameFromEnd = !!sheet && page === lastPage();
    }
    // The arrow keys go on from the paragraphs on the screen.
    blocks[focusIdx]?.classList.remove('focused');
    focusIdx = -1;
    lastMade = null;
    if (narrow.current) setPanel(null);
    jumping();
    // The user knows this place, so it is saved at once. It is not read again only because the reader is there.
    looking = false;
    if (glance !== null && !back) glance = Math.min(glance, furthest);
    fitPages();
    const waiting = gaps();
    if (sheet && toEnd) showPage(lastPage());
    else scrollToPlace(to, waiting);
    lookForVoice();
    holdPlace(waiting);
    if (sheet) {
      to = placeNow();
      // There is no page after it to turn to, so the time there counts.
      if (page === lastPage()) openedAt = performance.now();
    }
    landed = to;
    setProgress(to, waiting);
    offer = !back ? 'back' : furthest - to > far ? 'furthest' : null;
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
      glance = null;
      takeFields(updated);
      app.patchLocal(updated);
      // The server leaves out a place in the text of the feed when it has the full article already.
      if (Math.abs(furthestOf(updated) - place) > SAME_PLACE) app.toast('The full article is here now, so the furthest place was not set', 'error');
      else app.toast(`Furthest place set to ${percent(place)}`);
    } catch (e) {
      // What was not saved yet, still is not. A reader that closed before the request has saved it itself.
      if (!closed && (waits || unsaved)) saveProgress();
      else if (waits) app.progressSave = api.saveProgress(of, placeToSave(glance, place), read, summary).catch(() => {});
      app.error(e);
    }
  }

  /** The text is a different one now, and the places in the old one mean nothing in it. Nothing is saved until `measurePlace`. */
  function forgetPlaces() {
    dropListening();
    clearTimeout(saveTimer);
    unsaved = false;
    looking = true;
    forgetVisits();
    progress = reached = read = 0;
    glance = null;
    offer = null;
  }

  function forgetVisits() {
    visits = [];
    byHand = false;
    openedAt = null;
  }

  /** Takes the place on the screen as one that the user scrolled to, in a text that came just now. */
  function measurePlace() {
    looking = false;
    byHand = true;
    // The pages are still those of the old text.
    stale = true;
    if (paged) keepPlace(true);
    const waiting = gaps();
    holdPlace(waiting);
    takePlace(waiting);
    measureFar();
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
    followedAt = -Infinity;
    if (player.state !== 'playing') spoken = false;
  }

  const SCROLL_KEYS = ['ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End', ' '];
  const onInput = () => (lastInput = handAt = performance.now());
  /** Only what can scroll the text: a click on a button beside it is no scroll. */
  const onText = (e: Event) => !!scrollEl?.contains(e.target as Node) && onInput();
  const onScrollKey = (e: KeyboardEvent) => {
    onAfterPrint(true);
    tabbing = e.key === 'Tab' && !e.metaKey && !e.ctrlKey && !e.altKey;
    if (SCROLL_KEYS.includes(e.key) && !isTyping(e)) onInput();
  };

  /** Looks if this scroll is one of the user. After the first, all are, until the next jump. */
  function lookForHand() {
    if (!pressed && performance.now() - lastInput > 1000) return;
    moved = byHand = true;
    looking = false;
    followedAt = -Infinity;
    // Without the voice, the view says again where the user is.
    if (player.state !== 'playing') spoken = false;
  }

  function onScroll() {
    if (printing) return;
    if (paged) return onPagedScroll();
    // The scroll of a new layout can come before the observer.
    if (scrollEl?.clientWidth !== shownWidth) return keepPlace(true);
    if (Math.abs(scrollEl.scrollTop - placed) < 1) return;
    placed = NaN;
    scrolledAt = performance.now();
    lookForHand();
    lookForVoice();
    const waiting = gaps();
    holdPlace(waiting);
    if (moved) takePlace(waiting);
  }

  function takePlace(waiting: Gap[]) {
    if (sheet) setProgress(placeNow(), waiting);
    else if (scrollEl && restored) setProgress(stored(placeOf(scrollEl.scrollTop, way(), waiting)), waiting);
  }

  function setProgress(p: number, waiting: Gap[]) {
    closePopover();
    // The voice says where the user is, not the view.
    if (spoken) return;
    progress = p;
    if (byHand && scrollEl) {
      // Who reads on without a pause never waits for a save, so what was read until now is noted at each step.
      read = Math.max(read, stayedAt() ?? 0);
      visits = visit(visits, p, performance.now(), sheet ? endNow() : undefined, sheet ? textEnd() : undefined);
      screen = screenHere(waiting);
    }
    settleOffer(p);
    clearTimeout(saveTimer);
    watchEnd();
    if (looking) return;
    unsaved = true;
    saveTimer = setTimeout(saveProgress, 900);
  }

  /** The user is there without the button, or went on from where it led. */
  function settleOffer(p: number) {
    if (offer === 'furthest' ? furthest - p <= far : Math.abs(p - landed) > FAR) offer = null;
  }

  /** The text moved under it. Not while the user writes in it: focus alone can scroll the text on a phone, and what comes next would go nowhere. */
  function closePopover() {
    pick = null;
    if (grab) return;
    if (document.activeElement !== popNoteEl && (popNoteEl?.value ?? '') === (active ? (draftOf('highlight', active.id)?.text ?? active.note ?? '') : '')) popover = null;
  }

  /** How far the user read by now, or null. */
  function stayedAt(): number | null {
    if (sheet) {
      // Nobody turns away from the last page, so it counts from the time when the document opened there.
      const onLast = !visits.length && openedAt !== null && page === lastPage();
      return readPage(onLast ? visit([], starts[page], openedAt!, endNow()) : visits, performance.now());
    }
    const stayed = readUpTo(visits, screen, performance.now());
    return atTheEnd(visits, Math.max(stayed ?? 0, read, furthest), screen, ending()) ? ending() : stayed;
  }

  /** The user stayed, and that says more than what was saved. */
  const hasRead = () => (stayedAt() ?? 0) > furthest || (!!sheet && visits.length > 0 && placeNow() - progress > SAME_PLACE);

  function saveProgress() {
    clearTimeout(saveTimer);
    // Who stays on the last page, where the document opened, has read it without a scroll.
    if (looking && stayedAt() === null) return;
    looking = false;
    read = Math.max(read, stayedAt() ?? 0);
    if (sheet && (visits.length || stayedAt() !== null)) progress = placeNow();
    reached = Math.max(reached, read);
    readHere = true;
    app.progressSave = api.saveProgress(id, placeToSave(glance, progress), read, feedText).catch(() => {});
    read = 0;
    unsaved = false;
    const last = visits.at(-1);
    // The place counts as read when the user stays.
    if (last && !closed) saveTimer = setTimeout(() => hasRead() && saveProgress(), Math.max(0, last.at + STAY - performance.now()) + 20);
  }

  /** On a phone this is often the last that the page hears before the system ends it. */
  function onHidden() {
    // The keys wait a moment for more, and the window can be gone by then.
    if (document.hidden && ranging?.by === 'key') endRange(true);
    if (document.hidden && unsaved && doc && !error) saveProgress();
  }

  /**
   * A document after a change, which comes without its text. `full_text` is about the text that is shown. A document that
   * was processing stays that way here, so that `checkStatus` loads its text.
   */
  function keepText(updated: Doc, shown: Doc): Doc {
    const status = shown.status === 'processing' ? shown.status : updated.status;
    return { ...updated, status, content_html: shown.content_html, images: shown.images, full_text: shown.full_text, pdf_text: shown.pdf_text, content_rev: shown.content_rev };
  }

  /**
   * Takes the answer to a change of this document. The text on the screen is not touched, so that it is not painted again. With
   * its `rev`, an older answer that still comes does not take the change back.
   */
  function takeFields(updated: Doc) {
    // The answer to a newer change can be here already.
    if (!doc || doc.id !== updated.id || updated.rev < doc.rev) return;
    const { content_html, images, content_rev, full_text, pdf_text, status, ...fields } = updated;
    Object.assign(doc, fields);
  }

  function setZoom(z: number) {
    zoom = Math.round(Math.max(0.5, Math.min(4, z)) * 100) / 100;
  }

  // ------------------------------------------------------------ find in document

  const canFind = $derived(pdfPages ? !!pdfView : !!articleEl && !!doc?.content_html);

  /** Opens the find bar, or goes back to its field. At once and not after a tick, because iOS opens the keyboard only then. */
  function openFind() {
    if (!canFind) return;
    if (!findOpen) {
      if (narrow.current) setPanel(null);
      typeOpen = false;
      const tell = (state: FindState) => (found = state);
      finder ??= pdfView?.find(tell) ?? new ArticleFinder(() => articleEl, () => scrollEl, tell, jumping, () => (sheet ? findPages : null));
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

  // ------------------------------------------------------------ listening

  /** The voice reads this document, or waits in it. */
  const listening = $derived(player.state !== 'idle');
  /** The sentences of the article and its text nodes. Made at the start, and again with the nodes. */
  let aloud: Spoken | null = null;
  /** The current sentence, its range in the article, and the character where the voice is. */
  let current: { u: Utterance; range: Range | null; char: number } | null = null;
  /** The view goes with the voice. It stops when the user goes away from the spoken sentence. */
  let following = $state(true);
  /** The voice menu is open. */
  let voiceMenu = $state(false);
  /**
   * The place of the document is that of the voice, and not of the view: from the start of the voice until the user scrolls or turns a
   * page after it is quiet.
   */
  let spoken = false;
  /** When the view last went after the voice, or was still on its way. A smooth scroll is none of the user. */
  let followedAt = -Infinity;
  const FOLLOWS = 500;
  /** The last time that the user moved the text, also when it still rolls on after a push. The view does not pull against that. */
  let handAt = -Infinity;
  const HAND = 1000;
  /** When the user went to a paragraph with the arrow keys, and when the voice last started or stopped (`startsAtPicked`). */
  let pickedAt = -Infinity;
  let turnedAt = -Infinity;
  /** What was heard in a row until now. */
  let run: Run | null = null;
  /** While it speaks, the place is saved this often. A pause saves it at once. */
  const SAVE_SPOKEN = 15_000;

  /** The buttons and the command palette. What says "Pause" is a pause. */
  const pressListen = () => (player.state === 'playing' ? player.pause() : listen());

  /** The key. Starts, pauses, or goes on. A selection, or a paragraph that the user just went to, is where it starts, also while it speaks. */
  function listen() {
    if (!isArticle || !articleEl || !scrollEl) return;
    if (!player.supported) return app.toast('This device cannot read aloud');
    const from = pickedPlace();
    if (listening && from === null) return player.state === 'playing' ? player.pause() : goOn();
    startListening(from);
  }

  const listenLabel = $derived({ idle: 'Listen', playing: 'Pause listening', paused: 'Go on listening' }[player.state]);

  function goOn() {
    spoken = true;
    turnedAt = performance.now();
    forgetVisits();
    player.resume();
  }

  /** The offset of the selection, or of the focused paragraph if it is on the screen. */
  function pickedPlace(): number | null {
    const sel = userSelection();
    if (sel) {
      const start = rangeOffsets(articleEl!, sel.getRangeAt(0))?.start ?? null;
      // Else the next press would start there again, and not pause.
      sel.removeAllRanges();
      return start;
    }
    const el = blocks[focusIdx];
    if (!el || !startsAtPicked(pickedAt, turnedAt, player.state === 'playing', performance.now()) || !partsInView(el).length) return null;
    return elementOffsets(articleEl!, el)?.start ?? null;
  }

  function startListening(from: number | null) {
    fitPages();
    const text = readAloud(articleEl!);
    const index = from === null ? firstInView(text) : sentenceAt(text.list, from);
    if (!text.list[index]) return app.toast(text.list.length ? 'There is no text to read aloud from here on' : 'There is no text to read aloud');
    aloud = text;
    // What the user read until now.
    if (unsaved || hasRead()) saveProgress();
    forgetVisits();
    clearTimeout(endTimer);
    spoken = moved = following = true;
    turnedAt = performance.now();
    player.play(aloud.list, index, {
      sentence: onSentence,
      word: onWord,
      heard: onHeard,
      quiet: onQuiet,
    });
  }

  /** The first sentence that is on the screen, at least a part of it. */
  function firstInView(aloud: Spoken): number {
    if (sheet) return firstSentence(aloud, (range) => pageOf(range, 'last') >= page);
    const top = scrollEl!.getBoundingClientRect().top + 4;
    return firstSentence(aloud, (range) => range.getBoundingClientRect().bottom > top);
  }

  function onSentence(u: Utterance, jumped: boolean) {
    if (jumped) run = null;
    showSentence(u);
    if (sentenceInView()) following = true;
    if (following) follow();
    const lines = current?.range && linesInText(current.range);
    if (!lines) return;
    run ??= runFrom(lines.top, wayOfText());
    takeSpoken(spokenPlace(lines.top, wayOfText()), null);
  }

  /** A sentence can go on on the next page. A voice that does not say its words turns there with the next sentence. */
  function onWord(_u: Utterance, char: number) {
    if (current) current.char = char;
    if (!sheet || !following || busy() || !pagesFit()) return;
    const to = pageOfVoice();
    // Not back: the user can be on the page where the sentence ends already.
    if (to !== null && to > page) followTo(() => showPage(to));
  }

  /** The page of the word that is spoken, or of the beginning of the sentence if the voice does not say its words. */
  function pageOfVoice(): number | null {
    if (!current || !aloud) return null;
    const at = offsetOf(current.u, current.char);
    const range = spokenRange(aloud, { start: at, end: at + 1 });
    return range && pageOf(range);
  }

  function onHeard(_u: Utterance, last: boolean, ms: number) {
    const lines = current?.range && linesInText(current.range);
    if (!run || !lines) return;
    run.ms += ms;
    const heard = heardPlace(run, lines.bottom, last, Math.max(furthest, read), wayOfText(), scrollEl ? screenHere(gaps()) : undefined);
    // Who only looked at the end is not done with the document.
    takeSpoken(last && Math.max(furthest, heard ?? 0) >= ending() ? ending() : null, heard);
  }

  function onQuiet(state: 'paused' | 'idle', atEnd: boolean) {
    turnedAt = performance.now();
    if (unsaved) saveProgress();
    if (state === 'paused') return;
    endListening();
    // Nobody turns away from the last page, so the time there counts from now on.
    if (sheet && !atEnd && !closed) {
      openedAt = performance.now();
      watchEnd();
    }
  }

  function endListening() {
    markSpoken(null);
    aloud = current = run = null;
    voiceMenu = false;
  }

  const stopListening = () => listening && player.stop();

  /** The text is another one, and nothing is saved about the old one. */
  function dropListening() {
    spoken = false;
    if (!listening) return;
    player.drop();
    endListening();
  }

  /** The nodes of the article are new, or other parts of it can be seen. The voice goes on. */
  function readAgain() {
    if (!listening || !aloud || !articleEl || !current) return;
    aloud = readAloud(articleEl);
    const index = sentenceAt(aloud.list, current.u.start);
    // The sentence is gone, as in details that were closed.
    if (aloud.list[index]?.start !== current.u.start) return player.stop();
    player.take(aloud.list, index);
    showSentence(aloud.list[index], current.char);
  }

  function showSentence(u: Utterance, char = 0) {
    const range = aloud && spokenRange(aloud, u);
    current = { u, range, char };
    markSpoken(range);
  }

  /** Where the first and the last line of a range are, in pixels of the scroll layout. */
  function linesInText(range: Range): Box | null {
    if (!scrollEl) return null;
    // Else the lines are those of the pages from before.
    fitPages();
    if (!sheet) {
      const box = range.getBoundingClientRect();
      const zero = scrollEl.getBoundingClientRect().top - scrollEl.scrollTop;
      return box.height ? { top: box.top - zero, bottom: box.bottom - zero } : null;
    }
    const box = flowBoxes([range], scrollEl, sheet)[0];
    return box && { top: between(lines.flow, lines.text, box.top), bottom: between(lines.flow, lines.text, box.bottom) };
  }
  const wayOfText = () => ({ max: way(), height: scrollEl?.clientHeight || 1, gaps: gaps(), stored, end: ending() });

  /** The voice is at this place, or has read up to there. */
  function takeSpoken(place: number | null, heard: number | null) {
    if (place !== null) {
      progress = place;
      settleOffer(place);
    }
    if (heard !== null) read = Math.max(read, heard);
    if (place === null && heard === null) return;
    looking = false;
    if (unsaved) return;
    unsaved = true;
    clearTimeout(saveTimer);
    saveTimer = setTimeout(saveProgress, SAVE_SPOKEN);
  }

  function sentenceInView(): boolean {
    return !!current?.range && partsInView(current.range).length > 0;
  }

  /** The view moved, and not after the voice. If the sentence is on the screen, the view goes on with it. */
  function lookForVoice() {
    if (!listening) return;
    if (performance.now() - followedAt < FOLLOWS) return void (followedAt = performance.now());
    handAt = performance.now();
    following = sentenceInView();
  }

  /** The user scrolls, writes a note, selects text, or looks at a highlight. The view must not go away under the hands. */
  const busy = () => performance.now() - handAt < HAND || writing() || pressed || !!popover || !!touchRange || printing;

  /** Goes to the spoken sentence if it is not well in view. */
  function follow(always = false) {
    const range = current?.range;
    if (!range || !scrollEl || (busy() && !always)) return;
    if (sheet) {
      const to = pagesFit() ? pageOfVoice() : null;
      if (to !== null && to !== page) followTo(() => showPage(to));
      return;
    }
    const box = range.getBoundingClientRect();
    if (!box.height) return;
    const zero = scrollEl.getBoundingClientRect().top;
    const top = followTop({ top: box.top - zero, bottom: box.bottom - zero }, scrollEl.clientHeight, scrollEl.scrollTop);
    if (top === null) return;
    // A long way takes the browser seconds.
    const far = Math.abs(top - scrollEl.scrollTop) > scrollEl.clientHeight * 1.5;
    followTo(() => scrollEl!.scrollTo({ top, behavior: far || matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' }));
  }

  /** A jump by code like the others, but the voice says what is read, so `jumping` has nothing to save. */
  function followTo(go: () => void) {
    lastInput = -Infinity;
    scrolledAt = followedAt = performance.now();
    go();
    if (sheet) holdPlace(gaps());
  }

  function backToVoice() {
    if (writing()) popNoteEl?.blur();
    popover = null;
    following = true;
    fitPages();
    follow(true);
  }

  // ------------------------------------------------------------ highlights

  /** The article as text. Its nodes are new after each paint. */
  let flat: Flat | null = null;
  const textNow = () => (flat ??= flatText(articleEl!));

  /**
   * `page` is set for the pages of a PDF: offsets are then into that page's text, and only highlights on the same page merge. In the text
   * of a PDF the page is only for the order and the label.
   */
  async function addHighlight(o: { start: number; end: number; page?: number; text?: string }) {
    // A new highlight that touches existing highlights merges with them. An image stays one of its own.
    const page = o.page ?? null;
    const touching = textMarksIn(highlights, o, { page, touching: true });
    const start = Math.min(o.start, ...touching.map((h) => h.start_offset));
    const end = Math.max(o.end, ...touching.map((h) => h.end_offset));
    const note = touching.map((h) => draftOf('highlight', h.id)?.text ?? h.note).filter(Boolean).join('\n') || undefined;
    const text = page === null ? textOf(textNow(), { start, end }) : (pdfView?.pageText(page, start, end) ?? o.text ?? '');
    if (!text.trim()) return;
    const tags = [...new Set(touching.flatMap((h) => h.tags))];
    const text_page = (textView && articleEl && pageOfOffset(textNow(), start)) || undefined;
    const body = { text, start_offset: start, end_offset: end, page: page ?? undefined, text_page, note, color: touching[0]?.color, review: mergedReview(touching), tags, feed_text: feedText };
    return makeHighlight(body, touching);
  }

  /** `touching`: the highlights that the new one takes the place of. */
  async function makeHighlight(body: NewHighlight, touching: Highlight[] = []) {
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
      // The full article arrived in the meantime, or a new text of the PDF, so the offsets were those of the old text.
      if (e instanceof ApiError && e.status === 409) (doc?.category === 'pdf' ? load() : showFullText()).catch(() => {});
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

  // ------------------------------------------------------------ the range of a highlight

  /** An end of the open highlight moves. `by` says if a handle does it, or the keys. */
  let ranging = $state.raw<{ hid: string; span: Span; by: 'handle' | 'key' } | null>(null);
  /** The handle that is held. `dx` and `dy` lead from the pointer to the middle of its line, because a finger covers the text. */
  let grab = $state.raw<{ side: Side; id: number; x: number; y: number; dx: number; dy: number } | null>(null);
  /** The handles: the area for a finger, and in it the beginning and the height of the line. In pixels of the text that scrolls. */
  let grips = $state.raw<Record<Side, { left: number; top: number; x: number; y: number; line: number }> | null>(null);
  const GRIP = 44;
  /** How much of the area lies over the line. The rest is above the beginning or below the end, so that those of a short word do not cover each other. */
  const GRIP_IN = 8;
  /** The keys are often pressed several times, and that is one change. */
  const KEYS_END = 700;
  let keysTimer: ReturnType<typeof setTimeout> | undefined;
  let words: { of: Flat; words: Words } | null = null;

  /** The pages of a PDF have a text of their own, and an image has none. */
  const canRange = (h: Highlight | undefined) => !!h && isArticle && h.page == null && !h.image && h.end_offset > h.start_offset;

  function wordsNow(): Words {
    const of = textNow();
    if (words?.of !== of) words = { of, words: new Words(of) };
    return words.words;
  }

  function placeGrips() {
    const h = active;
    if (closed || !h || !articleEl || !scrollEl || !canRange(h)) return void (grips = null);
    const span = ranging?.span ?? spanOf(h);
    const view = scrollEl.getBoundingClientRect();
    let [start, end] = [lineAt(textNow(), span, 'start'), lineAt(textNow(), span, 'end')];
    if (sheet) {
      // A part of the highlight can be on another page. The handle is at the edge of what shows here.
      const range = rangeOf(textNow().pieces, span);
      const parts = range ? partsInView(range) : [];
      const here = (x: number) => x >= view.left - 1 && x <= view.right + 1;
      const [a, b] = [parts[0], parts.at(-1)];
      if (a && start && !here(start.x)) start = { x: a.left, top: a.top, bottom: a.bottom };
      if (b && end && !here(end.x)) end = { x: b.right, top: b.top, bottom: b.bottom };
    }
    if (!start || !end) return void (grips = null);
    const { scrollLeft, scrollTop, clientWidth, clientHeight } = scrollEl;
    const grip = (line: { x: number; top: number; bottom: number }, side: Side) => {
      const [x, edge] = [line.x - view.left + scrollLeft, (side === 'start' ? line.top : line.bottom) - view.top + scrollTop];
      // It must not make the text scroll sideways, or the page downwards.
      const left = Math.max(scrollLeft, Math.min(x - GRIP / 2, scrollLeft + clientWidth - GRIP));
      let top = side === 'start' ? edge - GRIP + GRIP_IN : edge - GRIP_IN;
      if (sheet) top = Math.max(0, Math.min(top, clientHeight - GRIP));
      const height = line.bottom - line.top;
      return { left, top, x: x - left, y: (side === 'start' ? edge : edge - height) - top, line: height };
    };
    grips = { start: grip(start, 'start'), end: grip(end, 'end') };
  }

  /** Shows the range that the user has moved to, without a change of the article. */
  function drawRange() {
    const h = ranging && highlights.find((x) => x.id === ranging!.hid);
    const range = h && articleEl && rangeOf(textNow().pieces, ranging!.span);
    if (range) showMoving(articleEl!, h.id, range, h.color);
  }

  /** `to` says where the side goes. */
  function moveSide(h: Highlight, side: Side, by: 'handle' | 'key', to: (words: Words, span: Span, room: Span) => number) {
    const span = ranging?.hid === h.id ? ranging.span : spanOf(h);
    const room = roomFor(spanOf(h), textMarks.filter((x) => x.id !== h.id).map(spanOf), textNow().text.length);
    const next = { ...span, [side]: to(wordsNow(), span, room) };
    if (ranging && next.start === span.start && next.end === span.end) return;
    ranging = { hid: h.id, span: next, by };
    drawRange();
    placeGrips();
  }

  function gripDown(e: PointerEvent, side: Side) {
    // The focus stays where it is, and no text is selected.
    e.preventDefault();
    if (e.button || grab || !grips || !popover || !scrollEl) return;
    endRange(true);
    if (!connection.mayChange(true)) return;
    (e.currentTarget as HTMLElement).setPointerCapture(e.pointerId);
    const view = scrollEl.getBoundingClientRect();
    const g = grips[side];
    const x = g.left + g.x + view.left - scrollEl.scrollLeft;
    const line = g.top + g.y + g.line / 2;
    grab = { side, id: e.pointerId, x: e.clientX, y: e.clientY, dx: x - e.clientX, dy: line + view.top - scrollEl.scrollTop - e.clientY };
  }

  function gripMove(e: PointerEvent) {
    const h = active;
    if (!grab || e.pointerId !== grab.id || !h || !articleEl) return;
    // A tap on a handle moves nothing.
    if (!ranging && Math.hypot(e.clientX - grab.x, e.clientY - grab.y) < 4) return;
    const { side } = grab;
    const at = offsetAt(textNow(), articleEl, e.clientX + grab.dx, e.clientY + grab.dy);
    if (at === null) return;
    const exact = e.altKey && e.pointerType !== 'touch';
    moveSide(h, side, 'handle', (words, span, room) => words[exact ? 'exact' : 'nearest'](at, side, span, room));
  }

  function gripUp(e: PointerEvent, save: boolean) {
    if (!grab || e.pointerId !== grab.id) return;
    if (save) gripMove(e);
    endRange(save);
  }

  /** The keys move an end of the open highlight by a word. */
  function moveByKey({ side, by }: { side: Side; by: 1 | -1 }) {
    const h = active;
    if (!h || grab || !connection.mayChange(true)) return;
    moveSide(h, side, 'key', (words, span, room) => words.step(side, by, span, room));
    clearTimeout(keysTimer);
    keysTimer = setTimeout(() => endRange(true), KEYS_END);
  }

  /** The user is done, or gave it up: then the old range is there again. */
  function endRange(save: boolean) {
    clearTimeout(keysTimer);
    grab = null;
    if (!ranging) return;
    const { hid, span } = ranging;
    ranging = null;
    endMoving(articleEl);
    const h = highlights.find((x) => x.id === hid);
    if (save && h && flat && (span.start !== h.start_offset || span.end !== h.end_offset)) saveRange(h, span, flat);
    else placeGrips();
  }

  // The popover closed, or is that of another highlight.
  $effect(() => {
    const open = active?.id;
    if (ranging && ranging.hid !== open) untrack(() => endRange(ranging?.by === 'key'));
    // Another device deleted it, and the handle went with it. No release comes any more.
    else if (grab && !open) grab = null;
  });

  function showRange(hid: string, range: MarkRange) {
    showChange(hid, { text_page: null, ...range });
    highlights = [...highlights].sort(byPosition);
    if (!closed) tick().then(replacePopover);
  }

  async function saveRange(h: Highlight, span: Span, text: Flat) {
    const old = $state.snapshot(h);
    const before = markRange(old);
    const range: MarkRange = { start_offset: span.start, end_offset: span.end, text: textOf(text, span), ...(textView && { text_page: pageOfOffset(text, span.start) ?? undefined }) };
    // Without the nodes, because an undo can come much later.
    const was = { text: text.text, breaks: text.breaks, pages: text.pages };
    making.add(h.id);
    showRange(h.id, range);
    try {
      const saved = await api.updateHighlight(old, { range });
      // An older server does not know the range, and leaves it out.
      if (saved.start_offset !== range.start_offset || saved.end_offset !== range.end_offset) throw new Error('This server cannot change a highlight yet.');
      showChange(h.id, { updated_at: saved.updated_at });
      const undo = () => undoRange(old.doc_id, old.id, before, was);
      app.pushUndo('Highlight changed', undo, true);
    } catch (e) {
      const now = highlights.find((x) => x.id === old.id);
      if (now?.start_offset === span.start && now.end_offset === span.end) showRange(old.id, before);
      app.error(e);
      // The text of the PDF was made again.
      if (!closed && e instanceof ApiError && e.status === 409) load().catch(() => {});
    } finally {
      making.delete(old.id);
      touched.set(old.id, Date.now());
    }
  }

  /** The document can be closed by now, or open again. Answers what to say, if not all of the old range came back. */
  async function undoRange(docId: string, hid: string, before: MarkRange, text: Pick<Flat, 'text' | 'breaks' | 'pages'>): Promise<string | void> {
    const gone = 'This highlight is gone.';
    const notThere = (e: unknown) => e instanceof ApiError && e.status === 404;
    const list = !closed && id === docId ? highlights : await api.highlights(docId).catch((e) => (notThere(e) ? [] : Promise.reject(e)));
    const now = list.find((h) => h.id === hid);
    if (!now) return gone;
    const others = list.filter((h) => h.id !== hid && !h.image && h.page == null).map(spanOf);
    const span = rangeBack(text, spanOf(before), spanOf(now), others);
    if (!span) return 'Nothing changed. Another highlight is there now.';
    const whole = span.start === before.start_offset && span.end === before.end_offset;
    const range: MarkRange = whole ? before : { start_offset: span.start, end_offset: span.end, text: textOf(text, span), ...(before.text_page && { text_page: pageOfOffset(text, span.start) ?? undefined }) };
    try {
      await api.updateHighlight($state.snapshot(now), { range });
    } catch (e) {
      if (notThere(e)) return gone;
      throw e;
    }
    app.reader?.rangeSet(hid, range);
    if (!whole) return 'Undone up to the next highlight.';
  }

  // ------------------------------------------------------------ images

  /** The image that the user pressed, and where its buttons are. */
  let pick = $state.raw<{ img: HTMLImageElement; x: number; y: number; link: string | null } | null>(null);
  /** Smaller ones are icons and the like. */
  const SMALL_IMAGE = 48;

  /** The server takes only addresses like this. */
  function canMark(img: HTMLImageElement): boolean {
    const address = addressOfImage(img) ?? '';
    if (doc?.category === 'pdf' || img.classList.contains('missing') || !/^https?:\/\//i.test(address) || new TextEncoder().encode(address).length > 4000) return false;
    const width = Number(img.getAttribute('width')) || SMALL_IMAGE;
    return width >= SMALL_IMAGE && (!img.naturalWidth || !img.clientWidth || (img.clientWidth >= SMALL_IMAGE && img.clientHeight >= SMALL_IMAGE));
  }
  const imageIn = (el: Element) => [...el.querySelectorAll('img')].find(canMark);

  const linkOf = (el: Element | null | undefined) => {
    const href = el?.closest('a')?.getAttribute('href') ?? '';
    return href.startsWith('http') ? href : null;
  };
  /** The highlighted image can be a link, and a click on it opens the popover. */
  const imageLink = $derived(active?.image ? linkOf(articleEl?.querySelector(`img[data-hid="${active.id}"]`)) : null);

  function pickImage(e: MouseEvent) {
    const img = e.target;
    const same = img === pick?.img;
    pick = null;
    if (same || e.button || e.metaKey || e.ctrlKey || !(img instanceof HTMLImageElement) || !scrollEl || !canMark(img)) return;
    const view = scrollEl.getBoundingClientRect();
    const link = linkOf(img);
    // There a click turns the page.
    if (paged && !link && edgeAt(e.clientX - view.left, view.width)) return;
    const box = img.getBoundingClientRect();
    pick = {
      img,
      link,
      x: Math.max(box.left, view.left) - view.left + scrollEl.scrollLeft + 8,
      y: Math.max(box.top, view.top) - view.top + scrollEl.scrollTop + 8,
    };
  }

  async function addImage(img: HTMLImageElement) {
    pick = null;
    const image = addressOfImage(img);
    const at = textNow().images.find((i) => i.img === img)?.at;
    if (!image || at === undefined) return;
    return makeHighlight({ text: imageText(img), start_offset: at, end_offset: at, image, feed_text: feedText });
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
    const seen = [...scrollEl!.querySelectorAll(`[data-hid="${lastMade}"]`)].some((mark) => {
      const { top, bottom } = mark.getBoundingClientRect();
      return bottom > view.top && top < view.bottom && (!sheet || partsInView(mark).length > 0);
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
    const focused = focusedHighlights();
    if (!focused) return setPanel('notebook');
    const h = focused.over[0] ?? (await focused.make());
    if (h) tagHighlight(h.id);
  }

  function showPopover(hid: string, focusNote = false) {
    const mark = scrollEl?.querySelector<HTMLElement>(`[data-hid="${hid}"]`);
    if (!mark || !scrollEl) return;
    pick = null;
    if (narrow.current) setPanel(null);
    if (sheet && !visiblePart(hid)) {
      jumping();
      landOn(pageOf(mark));
    }
    const c = scrollEl.getBoundingClientRect();
    const m = pdfPages ? mark.getBoundingClientRect() : (partInView(hid) ?? mark.getBoundingClientRect());
    // The handles have their place between the text and the popover.
    const gap = canRange(highlights.find((h) => h.id === hid)) ? 22 : 8;
    popover = {
      hid,
      x: Math.max(8, Math.min(m.left - c.left, scrollEl.clientWidth - 308)) + scrollEl.scrollLeft,
      y: m.bottom - c.top + scrollEl.scrollTop + gap,
    };
    placeGrips();
    tick().then(() => {
      // It has to fit in the view, because a page does not scroll, and a scroll closes it: above the mark, or else at the bottom.
      if (!pdfPages && popover && popEl && scrollEl) {
        const { scrollTop } = scrollEl;
        const room = scrollTop + scrollEl.clientHeight - popEl.offsetHeight - 8;
        const over = m.top - c.top + scrollTop - popEl.offsetHeight - gap;
        if (popover.y > room) popover.y = over >= scrollTop + 8 ? over : Math.max(scrollTop + 8, room);
      }
      if (focusNote) popNoteEl?.focus();
    });
  }

  const partsOfMark = (hid: string) => [...(articleEl?.querySelectorAll(`[data-hid="${hid}"]`) ?? [])].flatMap(partsInView);
  const visiblePart = (hid: string): DOMRect | undefined => partsOfMark(hid)[0];

  /** What of a highlight can be seen, as one box. Where it goes on in the next column, only what is in the last one. */
  function partInView(hid: string) {
    const parts = partsOfMark(hid);
    const last = parts.at(-1);
    if (!last || !scrollEl) return null;
    const view = scrollEl.getBoundingClientRect();
    const column = (r: DOMRect) => (sheet ? Math.floor((r.left - view.left) / (sheet.width + sheet.gap)) : 0);
    const own = parts.filter((r) => column(r) === column(last));
    return {
      left: Math.min(...own.map((r) => r.left)),
      top: Math.max(view.top, Math.min(...own.map((r) => r.top))),
      bottom: Math.min(view.bottom, Math.max(...own.map((r) => r.bottom))),
    };
  }

  /** The text moved under the popover. It goes with its mark, or closes. */
  function replacePopover() {
    if (!popover || !articleEl || !scrollEl) return;
    if (visiblePart(popover.hid)) showPopover(popover.hid);
    else popover = null;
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
    onAfterPrint(true);
    tabbing = false;
    byTouch = e.pointerType === 'touch';
    // On the text or its scroll bar.
    pressed = !!scrollEl?.contains(e.target as Node);
    press = { x: e.clientX, y: e.clientY, busy: !!popover || !!pick || printOpen || !!userSelection() || (shortBar.current && typeOpen) };
    if (!(e.target as HTMLElement).closest?.('.print-wrap')) printOpen = false;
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
    const mark = (e.target as HTMLElement).closest<HTMLElement>('[data-hid]');
    if (mark) return showPopover(mark.dataset.hid!);
    popover = null;
    pickImage(e);
  }

  /** An image that does not load leaves no gap, only its description. */
  function onImageError(e: Event) {
    if (e.target instanceof HTMLImageElement && !storedImages.retry(e.target)) e.target.classList.add('missing');
    reflowed();
  }

  function onArticleClick(e: MouseEvent) {
    const a = (e.target as HTMLElement).closest('a');
    if (!a) return;
    e.preventDefault();
    // The link of an image is a button beside "Highlight", or in the popover.
    if (e.target instanceof HTMLImageElement && canMark(e.target) && !e.metaKey && !e.ctrlKey) return;
    const href = a.getAttribute('href') ?? '';
    if (href.startsWith('http')) openExternal(href);
  }

  // ------------------------------------------------------------ keyboard

  function setFocus(i: number, back = false) {
    lastMade = null;
    pickedAt = performance.now();
    blocks[focusIdx]?.classList.remove('focused');
    focusIdx = Math.max(0, Math.min(i, blocks.length - 1));
    const el = blocks[focusIdx];
    el?.classList.add('focused');
    if (sheet) {
      // Up from the text after it: the end of a long paragraph comes first.
      if (el && !partsInView(el).length) turnTo(pageOf(el, back ? 'last' : 'first'));
    } else el?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
  }

  function moveFocus(delta: number) {
    if (!blocks.length || !scrollEl) return;
    if (sheet) {
      fitPages();
      const now = blocks[focusIdx];
      const view = scrollEl.getBoundingClientRect();
      if (!now || !partsInView(now).length) {
        // The user turned the page, so it goes on from there. A page can have the middle of one long paragraph only.
        const here = blocks.findIndex((b) => partsInView(b).length > 0);
        return here < 0 ? turnBy(delta) : setFocus(here);
      }
      const parts = [...now.getClientRects()].filter((r) => r.height > 0);
      // The paragraph goes on before or after this page.
      if (delta > 0 ? parts.at(-1)!.left >= view.right : parts[0].right <= view.left) return turnBy(delta);
      return setFocus(focusIdx + delta, delta < 0);
    }
    if (focusIdx < 0) {
      const top = scrollEl.getBoundingClientRect().top;
      const first = blocks.findIndex((b) => b.getBoundingClientRect().bottom > top + 40);
      setFocus(Math.max(0, first));
    } else setFocus(focusIdx + delta);
  }

  /** The highlights in the focused paragraph or on the focused image, and how to make one there. Null if nothing has the focus. */
  function focusedHighlights(): { over: Highlight[]; make: () => Promise<Highlight | undefined> } | null {
    const el = blocks[focusIdx];
    const o = el && articleEl ? elementOffsets(articleEl, el) : null;
    const img = el && (el.tagName === 'FIGURE' || !el.textContent?.trim()) ? imageIn(el) : undefined;
    if (img) return { over: highlights.filter((h) => h.id === img.dataset.hid), make: () => addImage(img) };
    return o && { over: textMarksIn(textMarks, o), make: () => addHighlight(o) };
  }

  async function highlightFocused() {
    const sel = userSelection();
    if (sel) {
      await highlightRange(sel.getRangeAt(0));
      return;
    }
    const focused = focusedHighlights();
    if (!focused) return;
    if (focused.over.length) for (const h of focused.over) await removeHighlight(h);
    else await focused.make();
  }

  async function noteFocused() {
    const focused = focusedHighlights();
    if (!focused) return setPanel('notebook');
    const h = focused.over[0] ?? (await focused.make());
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
    if (isFindKey(e, MAC) && canFind && !(findOpen && findBar?.hasFocus())) {
      e.preventDefault();
      openFind();
      return;
    }
    if (isPrintKey(e, MAC) && canPrint) {
      e.preventDefault();
      if (!e.repeat) print();
      return;
    }
    // The old range is there again, and the popover stays. The note can have the focus.
    if ((grab || ranging) && e.key === 'Escape') return endRange(false);
    if (isTyping(e)) {
      if (e.key === 'Escape') (e.target as HTMLElement).blur();
      return;
    }
    const step = canRange(active) && !userSelection() ? readRangeKey(e) : null;
    if (step) {
      e.preventDefault();
      return moveByKey(step);
    }
    const action = app.actionFor(e, 'reading');
    // These two also work before the document is here, and after it did not open.
    if (action === 'reading.nextDocument' || action === 'reading.previousDocument') {
      e.preventDefault();
      app.openNeighbour(action === 'reading.nextDocument' ? 1 : -1);
      return;
    }
    if (!action || !doc) return;
    // A player has uses for the arrows and the space bar.
    if ((e.key === ' ' || e.key.startsWith('Arrow')) && (e.target as HTMLElement).closest?.('video, audio')) return;
    if (e.shiftKey && e.key.startsWith('Arrow') && userSelection()) return;
    if (action === 'reading.nextPage' || action === 'reading.previousPage' || action === 'reading.firstPage' || action === 'reading.lastPage') {
      // Else the browser scrolls. With Shift, a key makes the selection longer. The space bar presses a button that has the focus.
      if (!paged || (e.shiftKey && e.key !== ' ') || (e.key === ' ' && (e.target as HTMLElement).closest('button, a, summary'))) return;
      e.preventDefault();
      if (action === 'reading.nextPage') turnBy(1);
      else if (action === 'reading.previousPage') turnBy(-1);
      else {
        fitPages();
        turnTo(action === 'reading.firstPage' ? 0 : lastPage());
      }
      return;
    }
    // Escape can also have a use outside the page, such as the end of full screen.
    if (e.key !== 'Escape') e.preventDefault();
    switch (action) {
      case 'reading.back':
        if (popover) popover = null;
        else if (pick) pick = null;
        else if (voiceMenu) voiceMenu = false;
        else if (printOpen) printOpen = false;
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
      case 'reading.listen':
        if (pdfPages) toTextView('Listening works in the text view of a PDF');
        else if (!e.repeat) listen();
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
      case 'reading.describe':
        app.describe(doc);
        break;
      case 'reading.jobLog':
        app.openLog(doc);
        break;
      case 'reading.share':
        app.openShare(doc);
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
      case 'reading.layout':
        if (isArticle) setLayout(nextLayout(s.layout));
        else if (pdfPages) toTextView('The layouts are for the text view of a PDF');
        break;
      case 'reading.pdfText':
        if (doc.category === 'pdf') showPdf(textView ? 'pages' : 'text');
        else app.toast('This is not a PDF');
        break;
      case 'reading.print':
        print();
        break;
      case 'reading.panel':
        setPanel(panel ? null : 'info');
        break;
      case 'reading.delete':
        remove();
        break;
    }
  }

  const toTextView = (why: string) => app.toast(why, 'info', undefined, { label: 'Show the text', run: () => !closed && showPdf('text') });

  // ------------------------------------------------------------ panel actions

  const draftOf = (kind: 'document' | 'highlight', of: string) => localCopy.drafts.get(noteKey(kind, of));

  /** A note can have arrived although its answer did not. Then its draft has no use. */
  function settleDrafts() {
    if (doc && draftOf('document', id)?.text === (doc.note ?? '')) localCopy.setDraft(noteKey('document', id), null);
    for (const h of highlights) if (draftOf('highlight', h.id)?.text === (h.note ?? '')) localCopy.setDraft(noteKey('highlight', h.id), null);
  }

  const saveDocumentNote = (of: string, note: string, base: string) =>
    saveNote('document', of, note, base, (updated) => {
      takeFields(updated);
      app.patchLocal(updated);
    }, async () => doc?.id === of && doc.status !== 'ready' && leaveGone());
  const saveHighlightNote = (of: string, note: string, base: string) => saveNote('highlight', of, note, base, ({ note, updated_at }) => showChange(of, { note, updated_at }));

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

  /** In the format of the user. If that does not work, the user hears about it and has the built-in one. */
  function markdown() {
    if (!doc) return '';
    const { text, failed } = notebook(s.notebookTemplate, doc, highlights);
    if (failed) app.toast('Your notebook template did not work, so this is the built-in format. See "Format of a notebook" in Settings.', 'error');
    return text;
  }

  async function copy(text: string, done: string) {
    if (await copyText(text)) app.toast(done);
    else app.toast('Margin could not copy the text.', 'error');
  }

  function copyNotebook() {
    return copy(markdown(), 'Notebook copied as Markdown');
  }

  function downloadNotebook() {
    saveFile(new Blob([markdown()], { type: 'text/markdown' }), `${doc?.title ?? 'notebook'}.md`);
  }

  // ------------------------------------------------------------ print

  const canPrint = $derived(isArticle ? 'article' : pdfPages && pdfData ? 'file' : null);
  let printOpen = $state(false);
  /** A print waits for its images or its file. */
  let preparing = false;
  /** The browser lays the article out for paper, and nothing of that is about the reader on the screen. */
  let printing = false;
  let prints = 0;
  let beforePrint = { top: 0, title: '' };
  /** The notes of the highlights, at the end of the paper. Also those that the server does not have yet. */
  const printNotes = $derived(textMarks.map((h) => ({ id: h.id, image: h.image ? h.text : '', note: (draftOf('highlight', h.id)?.text ?? h.note ?? '').trim() })).filter((h) => h.note));

  // Says to the styles in `app.css` that the article is what prints, also when the user prints with the menu of the browser.
  $effect(() => {
    if (canPrint !== 'article') return;
    document.documentElement.dataset.print = 'article';
    // The margins of the sheet. No selector can say for which page they are, and lists print as before.
    const sheetStyle = document.createElement('style');
    sheetStyle.textContent = '@page { margin: 18mm 17mm; }';
    document.head.append(sheetStyle);
    return () => {
      delete document.documentElement.dataset.print;
      sheetStyle.remove();
    };
  });

  // The number of a note is after its highlight. It is an attribute, so the text and its offsets stay as they are.
  $effect(() => {
    void [articleHtml, textMarks];
    if (!articleEl) return;
    for (const mark of articleEl.querySelectorAll<HTMLElement>('[data-ref]')) delete mark.dataset.ref;
    printNotes.forEach(({ id }, i) => {
      const last = [...articleEl!.querySelectorAll<HTMLElement>(`[data-hid="${id}"]`)].at(-1);
      // Nothing can be written after an image itself.
      const at = last instanceof HTMLImageElement ? last.parentElement : last;
      if (at && at !== articleEl) at.dataset.ref = `${at.dataset.ref ? `${at.dataset.ref}, ` : ''}${i + 1}`;
    });
  });

  async function print(plain = false) {
    printOpen = false;
    if (preparing) return;
    preparing = true;
    try {
      if (canPrint === 'file' && doc) await printFile(doc);
      else if (canPrint === 'article' && articleEl) await printArticle(articleEl, plain);
    } catch (e) {
      app.error(e);
    } finally {
      preparing = false;
    }
  }

  async function printFile(of: Doc) {
    const { title } = of;
    // The viewer took the bytes that were loaded.
    const file = new Blob([await api.fileData(of)], { type: 'application/pdf' });
    if (closed || (await printPdf(file)) || closed) return;
    app.toast('Margin cannot print a PDF here. Download it and print it with another app.', 'info', undefined, { label: 'Download', run: () => saveFile(file, `${title}.pdf`) });
  }

  async function printArticle(article: HTMLElement, plain: boolean) {
    const slow = setTimeout(() => app.toast('Loading the images'), 700);
    await Promise.race([storedImages.all(article), new Promise((done) => setTimeout(done, 15_000))]);
    clearTimeout(slow);
    if (!closed && !(await printPage(plain))) app.toast('Margin cannot print here', 'error');
  }

  function onBeforePrint() {
    if (canPrint !== 'article' || !scrollEl) return;
    printBegins();
    // The end of the last print may not have come.
    if (!printing) beforePrint = { top: scrollEl.scrollTop, title: document.title };
    printing = true;
    prints++;
    // The name of the file, for a print to PDF.
    document.title = doc!.title;
    // What is not there yet can still come for the preview of some browsers.
    storedImages.all(articleEl!);
  }

  /**
   * Also at the next input: in some browsers and in the app, `afterprint` never comes. The layout is the one of the screen again by
   * then, and the place is put back only once, because the input can scroll.
   */
  function onAfterPrint(input = false) {
    if (!printing) return;
    document.title = beforePrint.title;
    const ended = prints;
    const back = () => {
      if (closed || !scrollEl) return;
      if (sheet) scrollEl.scrollLeft = page * sheet.view;
      else putAt(beforePrint.top);
    };
    back();
    requestAnimationFrame(() => {
      if (!input) back();
      // The events of the layout for paper come before this.
      setTimeout(() => {
        // The next print can have begun by now.
        if (prints !== ended) return;
        printing = false;
        if (!input) back();
        if (paged && !pagesFit()) reflowed();
      });
    });
  }

  /** `atOnce`: the document opens here, so there is no way to show. */
  async function jumpTo(h: Highlight, atOnce = false) {
    if (narrow.current) setPanel(null);
    // Nothing was saved here yet, so the document has the stored place. After a jump of the search, `progress` is another one.
    const looks = glance ?? (readHere || unsaved || hasRead() ? null : (doc?.reading_progress ?? null));
    let marks: HTMLElement[] = [];
    // Each view of a PDF shows its own highlights.
    const view: PdfMode = h.page == null ? 'text' : 'pages';
    const other = doc?.category === 'pdf' && view !== (textView ? 'text' : 'pages');
    if (other) {
      await showPdf(view);
      if (view === 'pages') await pdfView?.whenOpen();
      if (closed || view !== (textView ? 'text' : 'pages')) return;
    }
    if (pdfView) {
      glance = looks;
      // The page may need to render first.
      await pdfView.reveal(h);
      marks = Array.from(scrollEl?.querySelectorAll<HTMLElement>(`mark[data-hid="${h.id}"]`) ?? []);
    } else {
      const mark = articleEl?.querySelector<HTMLElement>(`[data-hid="${h.id}"]`);
      if (mark) {
        glance = looks;
        jumping();
      }
      if (mark && sheet) landOn(pageOf(mark));
      else mark?.scrollIntoView({ block: 'center', behavior: other || atOnce ? 'auto' : 'smooth' });
      if (mark) marks = [mark];
    }
    for (const m of marks) m.classList.add('flash');
    setTimeout(() => marks.forEach((m) => m.classList.remove('flash')), 1200);
  }

  function step(key: 'fontSize' | 'lineHeight' | 'width', delta: number, min: number, max: number) {
    app.updateSettings({ [key]: Math.round(Math.max(min, Math.min(max, s[key] + delta)) * 100) / 100 });
  }
</script>

<svelte:window onbeforeprint={onBeforePrint} onafterprint={() => onAfterPrint()} onkeydown={onKey} onfocus={() => onAfterPrint()} onkeyupcapture={() => (tabbing = false)} onkeydowncapture={onScrollKey} onwheelcapture={(e) => (onAfterPrint(true), onText(e))} ontouchmovecapture={onText} onpointerdowncapture={onPress} onpointerupcapture={() => (pressed = false)} onpointercancelcapture={() => (pressed = false)} onpointermovecapture={(e) => !e.buttons && (pressed = false)} />
<svelte:document onselectionchange={onSelectionChange} onvisibilitychange={onHidden} />

{#snippet highlightPopover()}
  {#if popover && active}
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class={['pop card', grab && ranging && 'away']} bind:this={popEl} style="left:{popover.x}px; top:{popover.y}px" onmouseup={(e) => e.stopPropagation()}>
      {#key active.id}
        <NoteField kind="highlight" of={active.id} stored={active.note} send={saveHighlightNote} rows={3} placeholder="Add a note…" bind:element={popNoteEl} ondone={() => (popover = null)} />
      {/key}
      <div class="pop-row">
        {#each COLORS as c}
          <button class={[`dot hl-${c}`, active.color === c && 'on']} aria-label={c} onclick={() => setColor(active!, c)}></button>
        {/each}
        <span class="pop-tools">
          <button class="icon-btn" title={app.withKey('Tags', 'reading.highlightTags')} onclick={() => tagHighlight(active!.id)}><Tag size={14} /></button>
          {#if imageLink}<button class="icon-btn" title="Open the link" onclick={() => openExternal(imageLink!)}><ExternalLink size={14} /></button>{/if}
          <button class="icon-btn" title={active.image ? 'Copy the address' : 'Copy'} onclick={() => copy(active!.image ?? active!.text, 'Copied')}><Copy size={14} /></button>
          <button class="icon-btn" title="Delete the highlight" onclick={() => removeHighlight(active!)}><Trash2 size={14} /></button>
        </span>
      </div>
      {#if s.dailyReview}
        <label class="pop-review">
          Daily review
          <select
            class="input"
            value={app.frequency(active)}
            onchange={(e) => {
              app.setFrequency(active!, e.currentTarget.value as Frequency);
              // Offline without a copy, nothing changed.
              e.currentTarget.value = app.frequency(active!);
              // The keys of the reader work again.
              e.currentTarget.blur();
            }}
          >
            {#each Object.entries(FREQUENCIES) as [id, label] (id)}<option value={id}>{label}</option>{/each}
          </select>
        </label>
      {/if}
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
    {#if doc.category === 'pdf'}
      <button onclick={() => fromMenu(() => showPdf(textView ? 'pages' : 'text'))}>{#if textView}<FileText size={16} /> Show the pages{:else}<LetterText size={16} /> Show the text{/if}</button>
    {/if}
    {#if canFind}<button onclick={() => fromMenu(openFind)}><Search size={16} /> Find in document</button>{/if}
    <button onclick={() => fromMenu(favorite)}><Heart size={16} /> {doc.tags.includes('favorite') ? 'Remove from favorites' : 'Add to favorites'}</button>
    {#if doc.url}<button onclick={() => fromMenu(() => openExternal(doc.url!))}><ExternalLink size={16} /> Open the original</button>{/if}
    {#if isArticle && player.supported}<button onclick={() => fromMenu(listen)}><Headphones size={16} /> {listenLabel}</button>{/if}
    {#if canPrint}<button onclick={() => fromMenu(() => print())}><Printer size={16} /> Print</button>{/if}
    {#if canPrint === 'article' && textMarks.length}<button onclick={() => fromMenu(() => print(true))}><Printer size={16} /> Print without annotations</button>{/if}
    {#if !doc.deleted_at}<button onclick={() => fromMenu(() => app.openShare(doc))}><Share2 size={16} /> Share highlights…</button>{/if}
    {#if !deleteInBar}<button onclick={() => fromMenu(remove)}><Trash2 size={16} /> Delete</button>{/if}
  </div>
  {#if pdfPages}<div class="stepper"><span>Zoom</span>{@render zoomButtons()}</div>{/if}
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
        {#if isArticle}
          <div class="seg" role="group" aria-label="Layout">
            {#each Object.entries(LAYOUTS) as [layout, label] (layout)}
              <button class={{ on: s.layout === layout }} aria-pressed={s.layout === layout} title={app.withKey('Layout', 'reading.layout')} onclick={() => setLayout(layout as Layout)}>{label}</button>
            {/each}
          </div>
        {/if}
        <div class="seg">
          {#each ['serif', 'sans', 'mono'] as const as f}
            <button class={{ on: s.font === f }} onclick={() => app.updateSettings({ font: f })}>{f === 'serif' ? 'Serif' : f === 'sans' ? 'Sans' : 'Mono'}</button>
          {/each}
        </div>
        {#snippet stepper(label: string, value: string, key: 'fontSize' | 'lineHeight' | 'width', d: number, min: number, max: number)}
          <div class="stepper">
            <span>{label}</span>
            <button class="icon-btn" title="Decrease" aria-label="Decrease {label.toLowerCase()}" onclick={() => step(key, -d, min, max)}><Minus size={13} /></button>
            <b>{value}</b>
            <button class="icon-btn" title="Increase" aria-label="Increase {label.toLowerCase()}" onclick={() => step(key, d, min, max)}><Plus size={13} /></button>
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

<div class={['reader', panel && 'with-panel']} style:--bar="{barHeight}px">
  <div class="main card">
    <div class="bar" bind:offsetHeight={barHeight}>
      <button class="icon-btn" title={app.withKey('Back', 'reading.back')} onclick={() => app.closeDoc()}><ArrowLeft size={16} /></button>
      <div class="crumb">{doc?.site_name ?? ''}</div>
      {#if doc?.shared_at}
        <!-- Not a button: the bar has no room for one more on a phone, or beside the panel in a small window. -->
        <span class="shared" role="img" title="Shared" aria-label="Shared"><Globe size={14} /></span>
      {/if}
      <span class="spacer"></span>
      {#if doc}
        {#if !doc.deleted_at}
          <div class="moves">
            {#each app.locations as loc}
              {const Icon = $derived(moveIcons[loc])}
              <button class={['icon-btn', doc.location === loc && 'active']} title={app.moveTitle(loc, 'reading')} onclick={() => move(loc)}>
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
          <button class={['icon-btn', doc.tags.includes('favorite') && 'fav']} title={app.withKey('Favorite', 'reading.favorite')} onclick={favorite}><Heart size={15} /></button>
          {#if doc.url}
            <button class="icon-btn" title={app.withKey('Open the original', 'reading.original')} onclick={() => openExternal(doc!.url!)}><ExternalLink size={15} /></button>
          {/if}
          {#if isArticle && player.supported}
            <button class={['icon-btn listen-btn', listening && 'active']} title={app.withKey(listenLabel, 'reading.listen')} aria-label={listenLabel} onclick={pressListen}><Headphones size={15} /></button>
          {/if}
          {#if canPrint}
            <div class="type-wrap print-wrap">
              <button class={['icon-btn', printOpen && 'active']} title="Print ({app.keyOf('reading.print') || PRINT_KEY})" aria-expanded={printOpen} onclick={() => (canPrint === 'article' && (textMarks.length || doc?.note) ? (printOpen = !printOpen) : print())}><Printer size={15} /></button>
              {#if printOpen}
                <div class="type card more print-menu">
                  <button onclick={() => print()}>Print</button>
                  <button onclick={() => print(true)}>Print without annotations</button>
                </div>
              {/if}
            </div>
          {/if}
          <button class="icon-btn" title={app.withKey('Delete', 'reading.delete')} onclick={remove}><Trash2 size={15} /></button>
          <span class="sep"></span>
        {/if}
        {#if doc.category === 'pdf' && !shortBar.current}
          {#if pdfPages}{@render zoomButtons()}{/if}
          <div class="seg pdf-seg" role="group" aria-label="View of the PDF">
            <button class={{ on: !textView }} aria-pressed={!textView} title={app.withKey('Pages of the PDF', 'reading.pdfText')} onclick={() => showPdf('pages')}>Pages</button>
            <button class={{ on: textView }} aria-pressed={textView} title={app.withKey('Text of the PDF', 'reading.pdfText')} onclick={() => showPdf('text')}>Text</button>
          </div>
          <span class="sep"></span>
        {/if}
        {#if !shortBar.current}{@render appearance()}{/if}
        <button class={['icon-btn', panel === 'info' && 'active']} title="Info" onclick={() => setPanel(panel === 'info' ? null : 'info')}><Info size={15} /></button>
        <button class={['icon-btn', panel === 'notebook' && 'active']} title="Notebook" onclick={() => setPanel(panel === 'notebook' ? null : 'notebook')}>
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
    {:else if pdfPages}
      {#if showHint}
        <div class="hint" role="status" inert={covered}>
          <span>Easier to read on a phone:</span>
          <button class="go" onclick={() => (closeHint(), showPdf('text'))}>Text view</button>
          <button class="hide" aria-label="Hide this hint" onclick={closeHint}><X size={16} /></button>
        </div>
      {/if}
      {#if fileError}
        <div class="empty state" inert={covered}>
          <strong>{fileError.title}</strong><span>{fileError.text}</span>
          {#if doc?.content_html}<div class="state-actions"><button class="btn primary" onclick={() => showPdf('text')}>Show the text</button></div>{/if}
        </div>
      {:else if pdfData}
        {#key pdfTry}
          <PdfView
            bind:this={pdfView}
            bind:scrollEl
            data={pdfData}
            {highlights}
            {zoom}
            initialProgress={progress}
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
    {:else if textView && !isArticle}
      <div class="empty state" inert={covered}>
        {#if doc?.pdf_text === 'none'}
          <strong>This PDF has no text. It is a scan.</strong>
        {:else if textComes === false || (noPdfText && !textComes)}
          <strong>Margin could not make a text view of this PDF</strong>
        {:else if hasPdfText}
          <strong>The text of this PDF is not on this device</strong><span>It needs a connection.</span>
        {:else}
          {#if !connection.away}<LoaderCircle size={22} class="spin" />{/if}
          <strong>{connection.away ? 'This PDF has no text view yet' : 'Making the text view…'}</strong>
          <span>{connection.away ? 'It needs a connection.' : 'It opens here when it is ready.'}</span>
        {/if}
        <div class="state-actions"><button class="btn" onclick={() => showPdf('pages')}>Show the pages</button></div>
      </div>
    {:else if doc?.category !== 'pdf' && doc?.status === 'processing'}
      <div class="empty state" inert={covered}>
        <LoaderCircle size={22} class="spin" />
        <strong>Margin is reading this page</strong>
        <span>It opens here when it is ready.</span>
        {#if doc.url}<span class="addr">{doc.url}</span>{/if}
      </div>
    {:else if doc?.category !== 'pdf' && doc?.status === 'failed'}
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
      <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
      <div class={['scroll', paged && 'paged']} tabindex="-1" bind:this={scrollEl} onscroll={onScroll} onmousedown={onPageMouseDown} ontouchstart={onTouchStart} ontouchend={onTouchEnd} onclick={onPageClick}>
        <div class="page" bind:this={pageEl} style="max-width:{s.width}px; --rf:{fontFamily}; --rs:{s.fontSize}px; --rl:{s.lineHeight}">
          <header>
            <h1>{doc.title}</h1>
            <div class="by">
              {#if doc.author}<span>{doc.author}</span>{/if}
              {#if doc.site_name}<span>{doc.site_name}</span>{/if}
              {#if doc.word_count}<span class="screen-only">{readingTime(doc.word_count)}</span>{/if}
              <span class="paper">{doc.published_at ? publishedInWords(doc.published_at) : `Saved ${publishedInWords(doc.saved_at)}`}</span>
            </div>
            {#if doc.url}<p class="paper paper-url">{doc.url}</p>{/if}
            {#if (draftOf('document', id)?.text ?? doc.note ?? '').trim()}<p class="paper paper-note">{draftOf('document', id)?.text ?? doc.note}</p>{/if}
          </header>
          {#if loadingFull && feedText}
            <p class="full-text" role="status">Loading the full article…</p>
          {:else if doc.full_text === 'failed' && !highlights.length && !doc.deleted_at}
            <p class="full-text" role="status">
              Margin could not load the full article. <button onclick={() => waitForFullText(true)}>Try again</button>
            </p>
          {/if}
          {#if textView && doc.pdf_text === 'truncated'}
            <p class="full-text" role="status">This PDF is very long, so the text view has only the first part of it. <button onclick={() => showPdf('pages')}>Show the pages</button></p>
          {/if}
          {#if textView && mostlyEmpty(doc.content_html ?? '')}
            <p class="full-text" role="status">Most pages of this PDF have no text. <button onclick={() => showPdf('pages')}>Show the pages</button></p>
          {/if}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="article" bind:this={articleEl} ontogglecapture={() => {
            if (findOpen) finder?.refresh();
            readAgain();
            reflowed();
          }} onloadcapture={reflowed} onfocusin={onFocusIn} onmouseup={onMouseUp} onclick={onArticleClick} onerrorcapture={onImageError}></div>
          {#if !doc.content_html}
            <div class="empty">
              <strong>There is no saved text for this document</strong>
              <span>{doc.excerpt ?? ''}</span>
              {#if doc.url}<button class="btn" onclick={() => openExternal(doc!.url!)}><ExternalLink size={14} /> Open the original</button>{/if}
            </div>
          {/if}
          {#if printNotes.length}
            <section class="paper paper-notes">
              <h2>Notes</h2>
              <ol>
                {#each printNotes as { id, image, note } (id)}<li>{#if image}<em>{image}:</em>{' '}{/if}{note}</li>{/each}
              </ol>
            </section>
          {/if}
        </div>
        <i class="end" bind:this={endEl}></i>

        {@render highlightPopover()}
        {#if grips && popover}
          {#each ['start', 'end'] as const as side (side)}
            <!-- svelte-ignore a11y_no_static_element_interactions -->
            <div
              class={['grip', side === 'start' ? 'first' : 'last', grab && 'held']}
              aria-hidden="true"
              style="left:{grips[side].left}px; top:{grips[side].top}px; --x:{grips[side].x}px; --y:{grips[side].y}px; --line:{grips[side].line}px"
              onpointerdown={(e) => gripDown(e, side)}
              onpointermove={gripMove}
              onpointerup={(e) => gripUp(e, true)}
              onpointercancel={(e) => gripUp(e, false)}
              onlostpointercapture={(e) => gripUp(e, false)}
            ></div>
          {/each}
        {/if}
        {#if pick}
          <div class="pick" style="left:{pick.x}px; top:{pick.y}px">
            <button onclick={() => addImage(pick!.img)}><Highlighter size={14} /> Highlight</button>
            {#if pick.link}<button onclick={() => (openExternal(pick!.link!), (pick = null))}><ExternalLink size={14} /> Open the link</button>{/if}
          </div>
        {/if}
      </div>
      {#if listening}<div class="listen-place" inert={covered}><ListenBar {following} bind:menu={voiceMenu} onplay={pressListen} onback={backToVoice} /></div>{/if}
      {#if paged}
        <div class="pager" inert={covered}>
          <button class="icon-btn" title="Previous page (←)" aria-label="Previous page" disabled={page === 0} onclick={() => turnBy(-1)}><ChevronLeft size={18} /></button>
          <span role="status" aria-label="Page {page + 1} of {pages}">{page + 1} of {pages}</span>
          <button class="icon-btn" title="Next page (→)" aria-label="Next page" disabled={page >= pages - 1} onclick={() => turnBy(1)}><ChevronRight size={18} /></button>
        </div>
      {/if}
    {/if}
  </div>

  {#if touchRange}
    <button class={['btn primary touch-highlight', paged && 'above-pager', listening && 'above-listen']} onclick={highlightTouched}><Highlighter size={16} /> Highlight</button>
  {/if}

  {#if panel && doc}
    <aside class="card">
      <div class="tabs">
        <button class={{ on: panel === 'info' }} onclick={() => setPanel('info')}>Info</button>
        <button class={{ on: panel === 'notebook' }} onclick={() => setPanel('notebook')}>Notebook {highlights.length || ''}</button>
        {#if narrow.current}<button class="icon-btn close" aria-label="Close the panel" onclick={() => setPanel(null)}><X size={17} /></button>{/if}
      </div>
      {#if panel === 'info'}
        <div class="pane">
          {#if app.canDescribe(doc)}<OrganizeInfo {doc} />{/if}
          <label>
            <span class="eyebrow">Title</span>
            <input class="input" value={doc.title} disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'title')} />
          </label>
          <label>
            <span class="eyebrow">Author</span>
            <input class="input" value={doc.author ?? ''} placeholder="Unknown" disabled={!app.canEditMetadata(doc)} onchange={(e) => editField(e.currentTarget, 'author')} />
          </label>
          {#if !doc.deleted_at}
            <div class="edit">
              <button class="btn" title={app.withKey('Edit metadata', 'reading.metadata')} disabled={!app.canEditMetadata(doc)} onclick={() => app.editMetadata(doc)}><Pencil size={13} /> Edit metadata</button>
              <button class="btn" title={app.withKey('Share highlights', 'reading.share')} onclick={() => app.openShare(doc)}><Share2 size={13} /> Share highlights…</button>
            </div>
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
            {#if doc.read_from}
              <dt>Read from</dt>
              <dd><button class="src" onclick={() => openExternal(doc!.read_from!)}>{doc.read_from}</button></dd>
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
              <button class="nb-text" onclick={() => jumpTo(h)}>
                {#if h.image}<HighlightImage {h} images={doc.images} />{/if}
                <span>{h.text}</span>
              </button>
              {#if doc.category === 'pdf'}<span class="nb-page">{h.page ? `Page ${h.page}` : h.text_page ? `Text, page ${h.text_page}` : 'Text'}</span>{/if}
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
              {#if pdfPages}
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
  .shared {
    display: inline-flex;
    flex: none;
    color: var(--accent);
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
  .pdf-seg button {
    padding: 0 10px;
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
  .end,
  .paper {
    display: none;
  }

  /*
   * The paged layouts. The columns go on to the right, and `Reader.svelte` moves the view over them. `--p-…` are the sizes that
   * `sheetOf` chose. Only for the screen: paper has the text of the scroll layout.
   */
  @media screen {
    .paged {
      overflow: hidden;
      overscroll-behavior: none;
      touch-action: pan-y pinch-zoom;
    }
    .paged .page {
      box-sizing: content-box;
      width: var(--p-width);
      max-width: none !important;
      height: var(--p-height);
      margin: 0;
      padding: var(--p-above) 0 0 calc(var(--p-gap) / 2);
      column-count: var(--p-columns);
      column-gap: var(--p-gap);
      column-fill: auto;
      orphans: 2;
      widows: 2;
    }
    .paged .end {
      display: block;
      position: absolute;
      top: 0;
      width: 1px;
      height: 1px;
    }
    .paged header {
      break-inside: avoid;
    }
    .paged .article :global(:is(h1, h2, h3, h4, h5, h6)) {
      break-after: avoid;
      break-inside: avoid;
    }
    .paged .article :global(figure) {
      break-inside: avoid;
    }
    .paged .article :global(:is(img, video)) {
      max-height: calc(var(--p-height) - 2em);
      object-fit: contain;
      break-inside: avoid;
    }
    .paged .article :global(figure :is(img, video)) {
      max-height: calc(var(--p-height) - 6em);
    }
    /* A box that scrolls cannot go on in the next column. Long code can, so its lines wrap. A table scrolls in itself. */
    .paged .article :global(pre) {
      overflow: visible;
      white-space: pre-wrap;
      overflow-wrap: anywhere;
      box-decoration-break: clone;
      -webkit-box-decoration-break: clone;
    }
    .paged .article :global(table) {
      max-height: calc(var(--p-height) - 1em);
      overflow: auto;
    }
  }
  .pager {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 10px;
    padding: 3px 10px 5px;
    color: var(--muted);
    font-size: 12.5px;
    font-variant-numeric: tabular-nums;
  }
  .pager span {
    min-width: 84px;
    text-align: center;
  }
  .pager .icon-btn {
    width: 44px;
  }
  .pager .icon-btn:disabled {
    opacity: 0.35;
    cursor: default;
  }
  .print-menu {
    width: 210px;
    margin: 0;
    padding: 6px;
    gap: 0;
    border-bottom: 1px solid var(--border);
  }
  .print-menu button {
    height: 32px;
    border-radius: 6px;
  }
  .print-menu button:hover {
    background: var(--accent-soft);
  }

  header h1 {
    margin: 0 0 12px;
    font-family: var(--rf);
    font-size: calc(var(--rs) * 1.85);
    line-height: 1.16;
    letter-spacing: -0.02em;
    font-weight: 700;
    text-wrap: balance;
    overflow-wrap: break-word;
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
  /* Where a page of a PDF begins, also in the middle of a sentence. It has no text, so that the offsets do not count the label. */
  .article :global(:is(span[data-page]:not([data-page='1']), span[data-page][data-empty])::before) {
    content: 'Page ' attr(data-page);
    display: block;
    margin: 0.9em 0;
    padding-top: 4px;
    border-top: 1px solid var(--border);
    font: 500 11px/1.4 var(--sans);
    letter-spacing: normal;
    text-align: right;
    color: var(--faint);
    user-select: none;
    -webkit-user-select: none;
  }
  .article :global(span[data-page][data-empty]:not([data-last])::before) {
    content: 'Page ' attr(data-page) ' has no text.';
  }
  /* The end of a text that was too long. It says only how many pages there are. */
  .article :global(span[data-page][data-last]:not([data-page='1'])::before) {
    display: none;
  }
  .hint {
    display: flex;
    align-items: center;
    gap: 6px;
    padding: 2px 6px 2px 14px;
    border-bottom: 1px solid var(--border);
    color: var(--muted);
    font-size: 13px;
  }
  .hint .go {
    min-height: 40px;
    padding: 0 8px;
    color: var(--accent);
    font-weight: 600;
  }
  .hint .hide {
    display: grid;
    place-items: center;
    width: 40px;
    height: 40px;
    margin-left: auto;
    color: var(--muted);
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
  /* The replies of a discussion. */
  .article :global(blockquote blockquote) {
    margin: 1em 0;
    padding-left: 16px;
    border-left-width: 2px;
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

  /* An outline takes no room, so the text does not move. */
  .article :global(img.hl) {
    outline: 3px solid var(--bar);
    outline-offset: 2px;
    cursor: pointer;
  }
  .article :global(img.has-note) {
    outline-style: dashed;
  }
  .article :global(img.hl.flash) {
    outline-width: 6px;
  }
  /* `::highlight(range-…)` in `app.css` shows the new range. */
  .article :global(mark.hl.moving) {
    background: none;
    border-color: transparent;
    transition: none;
  }

  .grip {
    position: absolute;
    z-index: 16;
    width: 44px;
    height: 44px;
    cursor: ew-resize;
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  /* The text under it is what counts. The handle keeps the pointer. */
  .grip.held,
  .pop.away {
    pointer-events: none;
  }
  .pop.away {
    visibility: hidden;
  }
  .grip::before,
  .grip::after {
    content: '';
    position: absolute;
    left: var(--x);
    background: var(--accent);
  }
  .grip::before {
    top: var(--y);
    width: 2px;
    height: var(--line);
    margin-left: -1px;
  }
  .grip::after {
    width: 12px;
    height: 12px;
    margin-left: -6px;
    border-radius: 50%;
    box-shadow: 0 0 0 2px var(--reader);
  }
  /* 8 px of the area are over the line (`GRIP_IN`). */
  .grip.first::after {
    bottom: 7px;
  }
  .grip.last::after {
    top: 7px;
  }

  .pick {
    position: absolute;
    z-index: 15;
    display: flex;
    flex-wrap: wrap;
    max-width: calc(100% - 16px);
    border: 1px solid var(--border-strong);
    border-radius: 9px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-note);
  }
  .pick button {
    display: inline-flex;
    align-items: center;
    gap: 6px;
    height: 32px;
    padding: 0 11px;
    font-size: 12.5px;
    font-weight: 600;
  }
  .pick button:hover {
    color: var(--accent);
  }
  .pick button + button {
    border-left: 1px solid var(--border);
  }

  .pop {
    position: absolute;
    z-index: 15;
    width: 300px;
    max-width: calc(100% - 16px);
    padding: 9px;
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 7px;
    background: var(--panel-solid);
    box-shadow: var(--shadow-note);
    border-color: var(--border-strong);
  }
  .pop-row {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
  }
  .pop-review {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 12px;
    color: var(--muted);
  }
  .pop-review .input {
    flex: 1;
    min-width: 0;
    height: 30px;
  }
  /* They go to a line of their own together. */
  .pop-tools {
    display: flex;
    gap: inherit;
    margin-left: auto;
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
    display: flex;
    flex-wrap: wrap;
    gap: 6px;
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
    display: grid;
    grid-template-columns: minmax(0, 1fr);
    gap: 6px;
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
    }
    .article :global(blockquote blockquote) {
      padding-left: 9px;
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
  /* The bar has no room for them beside the panel. The command palette and the keys have them. */
  @media (max-width: 1100px) {
    .with-panel .print-wrap {
      display: none;
    }
  }
  @media (max-width: 1050px) {
    .with-panel .listen-btn {
      display: none;
    }
  }
  .above-pager {
    bottom: calc(64px + env(safe-area-inset-bottom, 0px));
  }
  .above-listen {
    margin-bottom: 52px;
  }
  .listen-place {
    flex: none;
  }
  @media (max-width: 760px), (pointer: coarse) {
    .moves .icon-btn,
    .stepper .icon-btn {
      width: 40px;
      height: 40px;
    }
    .pick button {
      height: 44px;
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

  /* Paper. The colours and what is left out are in `app.css`. The sizes of the reader are for a screen, so paper has its own. */
  @media print {
    .paper {
      display: block;
    }
    .by .paper {
      display: inline;
    }
    /* Without an author and a site, the date is the first that prints. */
    .by .screen-only:first-child + .paper::before {
      content: none;
    }
    .screen-only,
    .full-text,
    :global([data-print='plain']) :is(.paper-note, .paper-notes) {
      display: none;
    }
    .page {
      --rf: var(--serif) !important;
      --rs: 11.5pt !important;
      --rl: 1.5 !important;
      max-width: none !important;
      padding: 0;
    }
    header {
      break-inside: avoid;
    }
    .paper-url {
      margin: -14px 0 20px;
      color: var(--muted);
      font-size: 9pt;
      overflow-wrap: anywhere;
    }
    .paper-note {
      margin: 0 0 22px;
      padding: 2px 0 2px 12px;
      border-left: 2px solid var(--border-strong);
      font: italic 11pt/1.45 var(--serif);
      color: var(--article);
      white-space: pre-wrap;
    }
    .paper-notes {
      margin-top: 26px;
      padding-top: 8px;
      border-top: 1px solid var(--border-strong);
      font: 10.5pt/1.45 var(--serif);
      color: var(--article);
    }
    .paper-notes h2 {
      margin: 6px 0 8px;
      font-size: 13pt;
      break-after: avoid;
    }
    .paper-notes ol {
      margin: 0;
      padding-left: 24px;
    }
    .paper-notes li {
      margin-bottom: 6px;
      white-space: pre-wrap;
      break-inside: avoid;
    }
    .article {
      orphans: 3;
      widows: 3;
    }
    .article :global(:is(h1, h2, h3, h4, h5, h6)) {
      break-after: avoid;
      break-inside: avoid;
    }
    .article :global(:is(figure, img, video, tr)) {
      break-inside: avoid;
    }
    .article :global(:is(img, video)) {
      max-height: 21cm;
      object-fit: contain;
      border-radius: 0;
    }
    .article :global(:is(video, audio)) {
      display: none;
    }
    .article :global(pre) {
      overflow: visible;
      white-space: pre-wrap;
      overflow-wrap: anywhere;
    }
    .article :global(table) {
      display: table;
      width: 100%;
      margin-bottom: 1.2em;
      overflow: visible;
    }
    /* Paper does not scroll, so a wide table gets narrow columns, and breaks a word before it loses a column. */
    .article :global(:is(td, th)) {
      min-width: 0;
      padding: 3px 5px;
      font-size: 9pt;
      overflow-wrap: anywhere;
    }
    .article :global(.focused) {
      background: none;
      box-shadow: none;
    }
    .article :global(mark.hl) {
      border-bottom: 1.5px solid var(--hl-ink);
      -webkit-print-color-adjust: exact;
      print-color-adjust: exact;
    }
    .article :global(mark.has-note) {
      border-bottom-style: solid;
    }
    .article :global([data-ref]::after) {
      content: attr(data-ref);
      margin-left: 1px;
      font: 700 0.68em/0 var(--sans);
      vertical-align: super;
    }
    :global([data-print='plain']) .article :global(mark.hl) {
      padding: 0;
      border: 0;
      background: none;
    }
    :global([data-print='plain']) .article :global(img.hl) {
      outline: none;
    }
    :global([data-print='plain']) .article :global([data-ref]::after) {
      content: none;
    }
  }
</style>
