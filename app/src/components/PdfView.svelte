<script lang="ts">
  import { onMount, untrack, type Snippet } from 'svelte';
  import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask, TextLayer } from 'pdfjs-dist';
  import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url';
  import { PdfFinder, type Finder, type FindState } from '../lib/find';
  import { cleanText, pageModel, paintLayer, rangeAnchors, type PageAnchor } from '../lib/pdftext';
  import type { Highlight } from '../lib/types';
  import { connection } from '../lib/connection.svelte';
  import { worker } from '../lib/worker.svelte';

  let {
    data,
    highlights,
    zoom,
    initialProgress,
    scrollEl = $bindable(),
    onprogress,
    onjump,
    onmouseup,
    overlay,
  }: {
    data: ArrayBuffer;
    highlights: Highlight[];
    /** 1 is fit to width. */
    zoom: number;
    initialProgress: number;
    scrollEl?: HTMLElement;
    onprogress: (p: number) => void;
    /** Called before this scrolls to a match or a highlight. */
    onjump: () => void;
    onmouseup: (e: MouseEvent) => void;
    overlay?: Snippet;
  } = $props();

  /** One page. Plain objects, not state: a long PDF has hundreds and they change often. */
  interface Slot {
    num: number;
    /** Size at scale 1, in CSS pixels. */
    w: number;
    h: number;
    el: HTMLDivElement;
    canvas: HTMLCanvasElement | null;
    layer: HTMLDivElement | null;
    /** The scale the canvas and text layer were rendered at; 0 when not rendered. */
    rendered: number;
    near: boolean;
    job: number;
    task: RenderTask | null;
    textLayer: TextLayer | null;
    waiters: (() => void)[];
  }

  /** The files of an older version of the app are gone after an update of the server. */
  const OLD_PAGE = 'A part of the app did not load. Reload the page to get the new version.';
  const NO_VIEWER = 'The PDF viewer is not on this device yet. It needs a connection once.';
  const PAD = 18;
  const GAP = 14;
  /** Upper limit of canvas pixels, so zoomed pages stay below the WebKit canvas limit. */
  const MAX_CANVAS_PX = 16_000_000;

  let pagesEl = $state<HTMLDivElement>();
  let error = $state('');

  /** It could not start without a connection. The data is still whole, so a new view can show it. */
  export const waitsForViewer = () => error === NO_VIEWER;
  let loading = $state(true);
  let pageNum = $state(1);
  let pageCount = $state(0);

  /** pdf.js is loaded on first use, so it is not in the main bundle. */
  let pdfjs: typeof import('pdfjs-dist') | null = null;
  let pdf: PDFDocumentProxy | null = null;
  let loadingTask: PDFDocumentLoadingTask | null = null;
  let slots: Slot[] = [];
  let scale = 1;
  let ready = false;
  let lastWidth = 0;
  let rerenderTimer: ReturnType<typeof setTimeout>;
  let finder: PdfFinder | null = null;
  /** Gives the number of pages when the PDF is open, or 0 if it does not open. */
  let setOpened: (pages: number) => void;
  const opened = new Promise<number>((done) => (setOpened = done));

  const asset = (path: string) => new URL(`/pdfjs/${path}/`, location.href).href;

  onMount(() => {
    let io: IntersectionObserver | undefined;
    let ro: ResizeObserver | undefined;
    let destroyed = false;

    const clearSelecting = () => pagesEl?.querySelectorAll('.textLayer.selecting').forEach((l) => l.classList.remove('selecting'));
    document.addEventListener('pointerup', clearSelecting);
    window.addEventListener('blur', clearSelecting);

    (async () => {
      try {
        if (!(await worker.hasViewer())) throw new Error(NO_VIEWER);
        pdfjs = await import('pdfjs-dist').catch(async (): Promise<never> => {
          throw new Error((await connection.check()) ? NO_VIEWER : OLD_PAGE);
        });
        pdfjs.GlobalWorkerOptions.workerSrc = workerUrl;
        if (destroyed) return;
        loadingTask = pdfjs.getDocument({
          data: new Uint8Array(data),
          cMapUrl: asset('cmaps'),
          cMapPacked: true,
          standardFontDataUrl: asset('standard_fonts'),
          wasmUrl: asset('wasm'),
          iccUrl: asset('iccs'),
        });
        pdf = await loadingTask.promise;
        if (destroyed) return;
        // Page sizes first, so every placeholder has its final size and the scroll position is stable.
        const sizes = await Promise.all(
          Array.from({ length: pdf.numPages }, (_, i) =>
            pdf!.getPage(i + 1).then((p) => {
              const v = p.getViewport({ scale: 1 });
              return { w: v.width, h: v.height };
            }),
          ),
        );
        if (destroyed || !pagesEl || !scrollEl) return;
        slots = sizes.map(({ w, h }, i) => {
          const el = document.createElement('div');
          el.className = 'pdf-page';
          el.dataset.page = String(i + 1);
          pagesEl!.append(el);
          return { num: i + 1, w, h, el, canvas: null, layer: null, rendered: 0, near: false, job: 0, task: null, textLayer: null, waiters: [] };
        });
        pageCount = slots.length;
        // Lay out twice when the first layout adds a scroll bar that makes the view narrower.
        for (let i = 0; i < 2 && lastWidth !== scrollEl.clientWidth; i++) {
          lastWidth = scrollEl.clientWidth;
          scale = targetScale();
          layout();
        }
        loading = false;
        if (initialProgress > 0.001) scrollEl.scrollTop = initialProgress * (scrollEl.scrollHeight - scrollEl.clientHeight);
        updatePageNum();
        setOpened(slots.length);

        const bySlot = new Map(slots.map((s) => [s.el as Element, s]));
        io = new IntersectionObserver(
          (entries) => {
            for (const e of entries) {
              const slot = bySlot.get(e.target);
              if (!slot) continue;
              slot.near = e.isIntersecting;
              if (slot.near) renderSlot(slot);
              else dropSlot(slot);
            }
          },
          { root: scrollEl, rootMargin: '150% 0px' },
        );
        for (const s of slots) io.observe(s.el);
        ro = new ResizeObserver(() => {
          if (!scrollEl || scrollEl.clientWidth === lastWidth) return;
          lastWidth = scrollEl.clientWidth;
          applyScale();
        });
        ro.observe(scrollEl);
        requestAnimationFrame(() => (ready = true));
      } catch (e) {
        const message = (e as Error).message || 'The PDF did not open.';
        // Its worker is a file of its own.
        if (!destroyed) error = message !== NO_VIEWER && /worker/i.test(message) ? OLD_PAGE : message;
        loading = false;
        setOpened(0);
      }
    })();

    return () => {
      destroyed = true;
      clearTimeout(rerenderTimer);
      document.removeEventListener('pointerup', clearSelecting);
      window.removeEventListener('blur', clearSelecting);
      io?.disconnect();
      ro?.disconnect();
      for (const s of slots) dropSlot(s);
      slots = [];
      loadingTask?.destroy();
    };
  });

  // Zoom changes come from the reader's top bar.
  $effect(() => {
    zoom;
    untrack(applyScale);
  });

  // Paint again when the highlight list changes.
  $effect(() => {
    const list = highlights;
    untrack(() => {
      slots.forEach((s) => paintSlot(s, list));
      finder?.refresh();
    });
  });

  // ------------------------------------------------------------ layout

  function targetScale() {
    if (!scrollEl || !slots.length) return 1;
    const widest = Math.max(...slots.map((s) => s.w));
    const fit = Math.max(0.2, (scrollEl.clientWidth - PAD * 2) / widest);
    return fit * zoom;
  }

  function layout() {
    for (const s of slots) {
      s.el.style.width = `${Math.floor(s.w * scale)}px`;
      s.el.style.height = `${Math.floor(s.h * scale)}px`;
      s.el.style.setProperty('--total-scale-factor', String(scale));
    }
  }

  /** The page at the top of the view and how far into it the view is, to keep the place on zoom. */
  function anchor() {
    if (!scrollEl) return null;
    const top = scrollEl.scrollTop;
    const slot = slots.find((s) => s.el.offsetTop + s.el.offsetHeight + GAP > top) ?? slots[slots.length - 1];
    if (!slot) return null;
    return { slot, frac: (top - slot.el.offsetTop) / slot.el.offsetHeight, x: scrollEl.scrollLeft / Math.max(1, scrollEl.scrollWidth) };
  }

  function applyScale() {
    if (!slots.length || !scrollEl) return;
    const next = targetScale();
    if (Math.abs(next - scale) < 0.0005) return;
    const a = anchor();
    scale = next;
    layout();
    if (a) {
      scrollEl.scrollTop = a.slot.el.offsetTop + a.frac * a.slot.el.offsetHeight;
      scrollEl.scrollLeft = a.x * scrollEl.scrollWidth;
    }
    // The old canvases stretch to the new size until the new ones are ready.
    clearTimeout(rerenderTimer);
    rerenderTimer = setTimeout(() => slots.forEach((s) => s.near && renderSlot(s)), 140);
  }

  // ------------------------------------------------------------ rendering

  async function renderSlot(slot: Slot) {
    if (!pdf || !pdfjs || !slot.near || slot.rendered === scale) return;
    const lib = pdfjs;
    const job = ++slot.job;
    const sc = scale;
    slot.task?.cancel();
    slot.textLayer?.cancel();
    try {
      const page = await pdf.getPage(slot.num);
      if (job !== slot.job) return;
      const viewport = page.getViewport({ scale: sc });
      // Draw at device pixels so text is sharp on Retina screens.
      let out = window.devicePixelRatio || 1;
      const css = Math.floor(viewport.width) * Math.floor(viewport.height);
      if (css * out * out > MAX_CANVAS_PX) out = Math.sqrt(MAX_CANVAS_PX / css);
      const canvas = document.createElement('canvas');
      canvas.width = Math.floor(viewport.width * out);
      canvas.height = Math.floor(viewport.height * out);
      canvas.className = 'pdf-canvas';
      slot.task = page.render({ canvas, viewport, transform: out !== 1 ? [out, 0, 0, out, 0, 0] : undefined });
      await slot.task.promise;
      if (job !== slot.job) return;

      const layer = document.createElement('div');
      layer.className = 'textLayer';
      slot.textLayer = new lib.TextLayer({ textContentSource: page.streamTextContent({ includeMarkedContent: true }), container: layer, viewport });
      await slot.textLayer.render();
      if (job !== slot.job) return;
      const end = document.createElement('div');
      end.className = 'endOfContent';
      layer.append(end);

      freeCanvas(slot.canvas);
      slot.layer?.remove();
      slot.el.append(canvas, layer);
      slot.canvas = canvas;
      slot.layer = layer;
      slot.rendered = sc;
      slot.task = null;
      slot.textLayer = null;
      paintSlot(slot, highlights);
      finder?.refresh();
      for (const done of slot.waiters.splice(0)) done();
    } catch (e) {
      const name = (e as Error)?.name;
      if (name !== 'RenderingCancelledException' && name !== 'AbortException') console.warn(`page ${slot.num} did not render`, e);
    }
  }

  function freeCanvas(c: HTMLCanvasElement | null) {
    if (!c) return;
    // Setting the size to 0 frees the bitmap memory at once in WebKit.
    c.width = 0;
    c.height = 0;
    c.remove();
  }

  /** Pages far from the view give back their canvas and text layer. */
  function dropSlot(slot: Slot) {
    slot.job++;
    slot.task?.cancel();
    slot.textLayer?.cancel();
    slot.task = null;
    slot.textLayer = null;
    freeCanvas(slot.canvas);
    slot.layer?.remove();
    slot.canvas = null;
    slot.layer = null;
    slot.rendered = 0;
  }

  function paintSlot(slot: Slot, list: Highlight[]) {
    if (slot.layer) paintLayer(slot.layer, list.filter((h) => h.page === slot.num));
  }

  // ------------------------------------------------------------ scrolling

  function updatePageNum() {
    if (!scrollEl || !slots.length) return;
    const line = scrollEl.scrollTop + scrollEl.clientHeight * 0.35;
    const slot = slots.find((s) => s.el.offsetTop + s.el.offsetHeight + GAP / 2 > line);
    pageNum = slot?.num ?? slots.length;
  }

  function onScroll() {
    if (!scrollEl) return;
    updatePageNum();
    if (!ready) return;
    const max = scrollEl.scrollHeight - scrollEl.clientHeight;
    onprogress(max > 0 ? Math.min(1, scrollEl.scrollTop / max) : 1);
  }

  function onMouseDown(e: MouseEvent) {
    // While selecting, the end-of-content block covers the page so the selection does not jump.
    (e.target as HTMLElement).closest('.textLayer')?.classList.add('selecting');
  }

  // ------------------------------------------------------------ used by the reader

  /** The selection as one anchor per rendered page. */
  export function anchors(range: Range): PageAnchor[] {
    const layers = new Map<number, HTMLElement>();
    for (const s of slots) if (s.layer) layers.set(s.num, s.layer);
    return rangeAnchors(range, layers);
  }

  /** Clean text between two offsets of a page, or null when the page is not rendered. */
  export function pageText(page: number, start: number, end: number): string | null {
    const layer = slots[page - 1]?.layer;
    return layer ? cleanText(pageModel(layer).text.slice(start, end)) : null;
  }

  /** The text layer of a page. If the page is not rendered, this scrolls to it and waits. */
  async function textLayerOf(slot: Slot): Promise<HTMLElement | null> {
    if (scrollEl && (!slot.layer || slot.rendered !== scale)) {
      onjump();
      scrollEl.scrollTop = slot.el.offsetTop - PAD;
      await new Promise<void>((resolve) => {
        slot.waiters.push(resolve);
        setTimeout(resolve, 5000);
      });
    }
    return slot.layer;
  }

  /** The find of this PDF. It keeps the text of the pages, so there is one as long as the PDF is open. */
  export function find(tell: (state: FindState) => void): Finder {
    finder ??= new PdfFinder(
      {
        opened,
        text: async (page) => {
          // The same items as in the text layer, so the offsets are those of `pageModel`.
          const { items } = await (await pdf!.getPage(page)).getTextContent({ includeMarkedContent: true });
          return items.map((item) => ('str' in item ? item.str + (item.hasEOL ? '\n' : '') : '')).join('');
        },
        top: () => slots.find((s) => s.el.offsetTop + s.el.offsetHeight > (scrollEl?.scrollTop ?? 0))?.num ?? 1,
        scroller: () => scrollEl,
        jumping: onjump,
        layers: () => slots.flatMap((s): [number, HTMLElement][] => (s.layer ? [[s.num, s.layer]] : [])),
        layer: (page) => textLayerOf(slots[page - 1]),
      },
      tell,
    );
    return finder;
  }

  /** Scrolls to a highlight, renders its page if necessary, and returns its first mark. */
  export async function reveal(h: Highlight): Promise<HTMLElement | null> {
    const slot = slots[(h.page ?? 1) - 1];
    if (!slot || !scrollEl) return null;
    const layer = await textLayerOf(slot);
    const mark = layer?.querySelector<HTMLElement>(`mark[data-hid="${h.id}"]`) ?? null;
    if (mark) onjump();
    mark?.scrollIntoView({ block: 'center', behavior: 'smooth' });
    return mark;
  }

  /** Ends when the pages have their places, or when the PDF does not open. */
  export const whenOpen = () => opened;

  /** The pages have their places, so the view can go to one. */
  export const isOpen = () => !loading && !error;

  /** Scrolls by a part of the view height, for the arrow keys. */
  export function scrollStep(dir: number) {
    scrollEl?.scrollBy({ top: dir * scrollEl.clientHeight * 0.15, behavior: 'smooth' });
  }
</script>

<div class="pdf-wrap">
  <div class="pdf-scroll" tabindex="-1" bind:this={scrollEl} onscroll={onScroll}>
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="pdf-pages" bind:this={pagesEl} onmousedown={onMouseDown} onmouseup={onmouseup}></div>
    {@render overlay?.()}
  </div>
  {#if error}
    <div class="empty"><strong>This PDF did not open</strong><span>{error}</span></div>
  {:else if loading}
    <div class="empty"><span>Opening the PDF…</span></div>
  {:else if pageCount}
    <div class="pageno">Page {pageNum} of {pageCount}</div>
  {/if}
</div>

<style>
  .pdf-wrap {
    position: relative;
    flex: 1;
    min-height: 0;
    display: flex;
  }
  .pdf-scroll {
    outline: none;
    position: relative;
    flex: 1;
    overflow: auto;
  }
  .pdf-pages {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 14px;
    padding: 18px 18px 60px;
    width: max-content;
    min-width: 100%;
    box-sizing: border-box;
  }
  .empty {
    position: absolute;
    inset: 0;
    align-content: center;
  }
  .pageno {
    position: absolute;
    right: 18px;
    bottom: 14px;
    padding: 4px 10px;
    border-radius: 999px;
    background: var(--pill);
    border: 1px solid var(--border);
    color: var(--muted);
    font-size: 12px;
    font-variant-numeric: tabular-nums;
    pointer-events: none;
    backdrop-filter: blur(6px);
  }

  .pdf-pages :global(.pdf-page) {
    position: relative;
    flex: none;
    background: var(--paper);
    box-shadow: var(--shadow-page);
    --scale-round-x: 1px;
    --scale-round-y: 1px;
  }
  .pdf-pages :global(.pdf-canvas) {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    display: block;
  }

  /* The text layer, after pdf.js's web/pdf_viewer.css. Its text is transparent over the canvas. */
  .pdf-pages :global(.textLayer) {
    color-scheme: only light;
    position: absolute;
    text-align: initial;
    inset: 0;
    overflow: clip;
    opacity: 1;
    line-height: 1;
    letter-spacing: normal;
    word-spacing: normal;
    -webkit-text-size-adjust: none;
    text-size-adjust: none;
    forced-color-adjust: none;
    transform-origin: 0 0;
    caret-color: CanvasText;
    z-index: 0;
    user-select: text;
    -webkit-user-select: text;
    --min-font-size: 1;
    --text-scale-factor: calc(var(--total-scale-factor) * var(--min-font-size));
    --min-font-size-inv: calc(1 / var(--min-font-size));
  }
  .pdf-pages :global(.textLayer :is(span, br)) {
    color: transparent;
    position: absolute;
    white-space: pre;
    cursor: text;
    transform-origin: 0% 0%;
    user-select: text;
    -webkit-user-select: text;
  }
  .pdf-pages :global(.textLayer > :not(.markedContent)),
  .pdf-pages :global(.textLayer .markedContent span:not(.markedContent)) {
    z-index: 1;
    --font-height: 0;
    font-size: calc(var(--text-scale-factor) * var(--font-height));
    --scale-x: 1;
    --rotate: 0deg;
    transform: rotate(var(--rotate)) scaleX(var(--scale-x)) scale(var(--min-font-size-inv));
  }
  .pdf-pages :global(.textLayer .markedContent) {
    display: contents;
  }
  .pdf-pages :global(.textLayer ::selection) {
    background: var(--paper-selection);
    color: transparent;
  }
  .pdf-pages :global(.textLayer br::selection) {
    background: transparent;
  }
  .pdf-pages :global(.textLayer .endOfContent) {
    display: block;
    position: absolute;
    inset: 100% 0 0;
    z-index: 0;
    cursor: default;
    user-select: none;
    -webkit-user-select: none;
  }
  .pdf-pages :global(.textLayer.selecting .endOfContent) {
    top: 0;
  }

  /* Highlights. The page keeps its own colours; the mark only tints it. */
  .pdf-pages :global(.textLayer mark.hl) {
    color: transparent;
    background: rgba(var(--hl), 0.42);
    border-radius: 2px;
    cursor: pointer;
    transition: background 0.2s;
  }
  .pdf-pages :global(.textLayer mark.hl:hover),
  .pdf-pages :global(.textLayer mark.hl.flash) {
    background: rgba(var(--hl), 0.7);
  }
  .pdf-pages :global(.textLayer mark.has-note) {
    box-shadow: inset 0 -0.12em 0 rgba(var(--hl), 1);
  }
</style>
