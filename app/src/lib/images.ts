import type { StoredImage } from './types';

/**
 * Makes the elements of an article from its stored HTML, and marks the images that the server has a copy of.
 *
 * - Such an <img> loses `src`, `srcset` and `sizes`, so that nothing comes from the original site. It gets the hash of
 *   the copy in `data-stored` and the original address in `data-original`. In a <picture>, the <source> elements go too.
 * - Every other image stays as it is.
 *
 * The text does not change, so the offsets of highlights stay valid. The elements belong to a document that is not
 * shown: no image loads before they are in the page. `DOMParser` is not used, because without a doctype it reads
 * tables inside paragraphs in a different way than `innerHTML` in the page does.
 */
export function prepareArticle(html: string, images: StoredImage[]): DocumentFragment {
  const inert = document.implementation.createHTMLDocument('');
  const root = inert.createElement('div');
  root.innerHTML = html;
  const hashes = new Map(images.map((i) => [i.url, i.hash]));
  for (const img of root.querySelectorAll('img')) {
    const original = img.getAttribute('src');
    const hash = original !== null && hashes.get(original);
    if (!hash) continue;
    useCopy(img, original, hash);
  }
  const out = inert.createDocumentFragment();
  while (root.firstChild) out.append(root.firstChild);
  return out;
}

/** Takes the original address from an image, and marks it for its copy. */
function useCopy(img: HTMLImageElement, original: string, hash: string) {
  for (const name of ['src', 'srcset', 'sizes']) img.removeAttribute(name);
  img.dataset.stored = hash;
  img.dataset.original = original;
  img.closest('picture')?.querySelectorAll('source').forEach((source) => source.remove());
}

/**
 * Gives the images that did not load their stored copies, which came after the article was shown. The others stay as they are
 * until the article is made again, so that nothing moves and a selection stays.
 */
export function adoptCopies(root: HTMLElement, images: StoredImage[]) {
  const hashes = new Map(images.map((i) => [i.url, i.hash]));
  for (const img of root.querySelectorAll<HTMLImageElement>('img:not([data-stored])')) {
    const original = img.getAttribute('src');
    const hash = original !== null && hashes.get(original);
    if (!hash || !img.complete || img.naturalWidth) continue;
    useCopy(img, original, hash);
    img.classList.remove('missing');
  }
}

/** How many images are fetched at the same time. */
const PARALLEL = 4;
/** How far outside the visible area an image starts to load. */
const MARGIN = '1000px 0px';
const MARGIN_PAGED = '0px 3000px 0px 0px';

/**
 * Shows the stored images of one open document. A request for an image needs the session, so a plain address does not
 * work: each image is fetched when it comes near the visible area, and shown from an address in memory.
 */
export class StoredImages {
  /** The addresses in memory, by hash. They stay until `close`, because the article is made again for each highlight. */
  private ready = new Map<string, string>();
  private pending = new Map<string, Promise<string>>();
  private waiting: (() => void)[] = [];
  private running = 0;
  private observer: IntersectionObserver | undefined;
  private closed = false;

  /** The images that did not show, and came once more. */
  private again = new Set<string>();
  /** The copy that an element shows, by its address. Null: it has the address of the original site. */
  private shown = new WeakMap<HTMLImageElement, string | null>();
  private load: (hash: string, fresh: boolean) => Promise<Blob>;

  /** `fresh`: not the copy that is on this device. */
  constructor(load: (hash: string, fresh: boolean) => Promise<Blob>) {
    this.load = load;
  }

  /**
   * Call this each time the article is put in the page. `scroller` is the element that scrolls. `paged`: it goes sideways, and only
   * images on the page and after it load, because one before it would move the text on the page.
   */
  show(root: HTMLElement, scroller: HTMLElement | null, paged = false) {
    this.observer?.disconnect();
    if (this.closed) return;
    const observer = new IntersectionObserver(
      (entries) => {
        for (const e of entries) {
          if (!e.isIntersecting) continue;
          observer.unobserve(e.target);
          this.fill(e.target as HTMLImageElement);
        }
      },
      { root: scroller, rootMargin: paged ? MARGIN_PAGED : MARGIN },
    );
    this.observer = observer;
    for (const img of root.querySelectorAll<HTMLImageElement>('img[data-stored]')) {
      const address = this.ready.get(img.dataset.stored!);
      // A new `src` would load it again, also when it is the same.
      if (address) this.shown.get(img) === address || this.put(img, address);
      else observer.observe(img);
    }
  }

  /** Loads all images of the article, also those far away, for a print. It ends when each one is there or failed. */
  async all(root: HTMLElement): Promise<void> {
    const images = [...root.querySelectorAll('img')];
    await Promise.all(images.filter((img) => img.dataset.stored && !this.shown.has(img)).map((img) => this.fill(img)));
    const ends = images.filter((img) => !img.complete).map((img) => {
      img.loading = 'eager';
      return new Promise((done) => ['load', 'error'].forEach((end) => img.addEventListener(end, done, { once: true })));
    });
    await Promise.all(ends);
  }

  /**
   * Call this when an image did not show. Its stored copy comes once more, from the server. Gives false if that is no use: it did
   * already, or this is the address of the original site.
   */
  retry(img: HTMLImageElement): boolean {
    const hash = img.dataset.stored;
    // Never compare `src` with the original address: the browser gives it back in another form.
    const address = this.shown.get(img);
    if (!hash || !address || this.closed) return false;
    this.shown.delete(img);
    // The article can show the same image twice, and then the first of them asked already.
    if (address === this.ready.get(hash)) {
      if (this.again.has(hash)) return false;
      this.again.add(hash);
      this.ready.delete(hash);
      this.pending.delete(hash);
      URL.revokeObjectURL(address);
    } else if (!this.again.has(hash)) return false;
    this.fill(img);
    return true;
  }

  /** Call this when the document closes. */
  close() {
    this.closed = true;
    this.observer?.disconnect();
    for (const address of this.ready.values()) URL.revokeObjectURL(address);
    this.ready.clear();
    this.waiting.splice(0).forEach((go) => go());
  }

  private put(img: HTMLImageElement, address: string) {
    this.shown.set(img, address);
    img.classList.remove('missing');
    img.src = address;
  }

  private async fill(img: HTMLImageElement) {
    const hash = img.dataset.stored!;
    let address: string;
    try {
      let fetched = this.pending.get(hash);
      if (!fetched) this.pending.set(hash, (fetched = this.fetch(hash)));
      address = await fetched;
    } catch {
      // The original site may still have it. The next `show` tries the copy again.
      this.pending.delete(hash);
      if (this.closed) return;
      this.shown.set(img, null);
      img.src = img.dataset.original ?? '';
      return;
    }
    if (!this.closed) this.put(img, address);
  }

  private async fetch(hash: string): Promise<string> {
    if (this.running >= PARALLEL) await new Promise<void>((go) => this.waiting.push(go));
    this.running++;
    try {
      if (this.closed) throw new Error('closed');
      const address = await addressFor(await this.load(hash, this.again.has(hash)));
      if (this.closed) {
        URL.revokeObjectURL(address);
        throw new Error('closed');
      }
      this.ready.set(hash, address);
      return address;
    } finally {
      this.running--;
      this.waiting.shift()?.();
    }
  }
}

/**
 * An address for an image in memory. An SVG gets a `data:` address: a `blob:` address belongs to this app, so a script in
 * the SVG could read the session when someone opens the image in a tab of its own.
 */
export function addressFor(blob: Blob): Promise<string> | string {
  if (!blob.type.startsWith('image/svg')) return URL.createObjectURL(blob);
  return new Promise((done, failed) => {
    const reader = new FileReader();
    reader.onload = () => done(reader.result as string);
    reader.onerror = () => failed(reader.error);
    reader.readAsDataURL(blob);
  });
}
