import type { Doc } from './types';

/** A number of documents in words, such as "1 document" or "1,200 documents". */
export const documents = (n: number) => `${n.toLocaleString('en')} ${n === 1 ? 'document' : 'documents'}`;

export function readingTime(words: number): string {
  if (!words) return '';
  const min = Math.max(1, Math.round(words / 230));
  return min < 60 ? `${min} min` : `${Math.floor(min / 60)}h ${min % 60}m`;
}

export function timeLeft(doc: Doc): string {
  const left = Math.round((doc.word_count * (1 - doc.reading_progress)) / 230);
  return left <= 0 ? 'Almost done' : `${left} min left`;
}

export function relativeDate(iso: string | null): string {
  if (!iso) return '';
  const then = new Date(iso).getTime();
  const diff = Date.now() - then;
  const min = Math.floor(diff / 60000);
  if (min < 1) return 'now';
  if (min < 60) return `${min}m`;
  const h = Math.floor(min / 60);
  if (h < 24) return `${h}h`;
  const d = Math.floor(h / 24);
  if (d < 7) return `${d}d`;
  return new Date(iso).toLocaleDateString(undefined, { month: 'short', day: 'numeric', year: d > 300 ? 'numeric' : undefined });
}

/** The date of a moment where the user is, as 2026-01-31. */
function dayOf(d: Date): string {
  return [d.getFullYear(), d.getMonth() + 1, d.getDate()].map((n) => String(n).padStart(2, '0')).join('-');
}

export const today = () => dayOf(new Date());

/** A publication date. A day without a time is that day everywhere. Null if the text is not a date. */
function publishedDate(text: string): Date | null {
  // Without a time, the browser would read a day as UTC, and that can be the day before.
  const d = new Date(/^\d{4}-\d{2}-\d{2}$/.test(text) ? `${text}T00:00` : text);
  return Number.isNaN(d.getTime()) ? null : d;
}

/** The day of a publication date for a date field, or nothing if the text is not a date. */
export function publishedDay(text: string | null): string {
  const d = text && publishedDate(text);
  return d ? dayOf(d) : '';
}

export function publishedInWords(text: string): string {
  return publishedDate(text)?.toLocaleDateString(undefined, { dateStyle: 'medium' }) ?? text;
}

/** A date such as 2026-01-31 in words. */
export function dayInWords(day: string): string {
  // Without a time, the browser would read it as UTC, and that can be the day before.
  return new Date(`${day}T00:00`).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric' });
}

export function greeting(): string {
  const h = new Date().getHours();
  return h < 5 ? 'Good night' : h < 12 ? 'Good morning' : h < 18 ? 'Good afternoon' : 'Good evening';
}

/** A stable hue for a string, used for cover art when a document has no image. */
export function hueOf(s: string): number {
  let h = 0;
  for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
  return h % 360;
}

/** The day of a time that the server gave, in words. */
export const longDay = (iso: string) => new Date(iso).toLocaleDateString(undefined, { dateStyle: 'long' });

export function openExternal(url: string) {
  if ('__TAURI_INTERNALS__' in window) import('@tauri-apps/plugin-opener').then((m) => m.openUrl(url));
  else window.open(url, '_blank', 'noopener');
}

/**
 * Downloads a file from an address that needs no session (see `api.exportUrl`). The browser writes it to the disk as it
 * arrives, so its size does not matter. The app has no downloads of its own, so it gives the address to the browser of the system.
 */
export async function download(url: string) {
  if ('__TAURI_INTERNALS__' in window) return (await import('@tauri-apps/plugin-opener')).openUrl(url);
  const a = document.createElement('a');
  a.href = url;
  // With this, a page from the same server stays also when the answer is an error.
  a.download = '';
  a.rel = 'noreferrer';
  a.click();
}

/** Saves a file that is in memory. */
export function saveFile(content: Blob, name: string) {
  const a = document.createElement('a');
  a.href = URL.createObjectURL(content);
  a.download = name;
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
}

/**
 * Prints the page. All printing goes through here. Gives false if that failed: a web view can be without a print, and in the app it
 * is a command of Tauri that can be refused. The rules for the paper are in `app.css` and `Reader.svelte`. `plain`: without
 * highlights and notes. Nothing sets that back when the print ends: `print` and `afterprint` can come while the dialog is still open.
 */
export async function printPage(plain: boolean): Promise<boolean> {
  if (typeof window.print !== 'function') return false;
  ours = true;
  document.documentElement.dataset.print = plain ? 'plain' : 'article';
  try {
    // In the app this is a promise.
    await (window.print() as unknown);
    return true;
  } catch {
    document.documentElement.dataset.print = 'article';
    ours = false;
    return false;
  }
}

/** `printPage` started the print that begins now. */
let ours = false;

/** Call this when a print begins. One from the menu of the browser has the highlights and notes, whatever the last one had. */
export function printBegins() {
  if (!ours) document.documentElement.dataset.print = 'article';
  ours = false;
}

let pdfFrame: HTMLIFrameElement | null = null;

/** Takes the file of the last print away. Call this when its document closes: nothing of it may stay after a sign-out. */
export function closePdfPrint() {
  if (!pdfFrame) return;
  URL.revokeObjectURL(pdfFrame.src);
  pdfFrame.remove();
  pdfFrame = null;
}

/**
 * Prints a PDF file itself, with the viewer of the browser. Gives false where there is none, as on a phone and in the app: the
 * canvas of our own viewer has only the pages on the screen, and as images.
 */
export async function printPdf(file: Blob): Promise<boolean> {
  if ('__TAURI_INTERNALS__' in window || !navigator.pdfViewerEnabled) return false;
  closePdfPrint();
  const frame = (pdfFrame = document.createElement('iframe'));
  // With `display: none`, a browser would not open the file.
  frame.style.cssText = 'position:fixed;right:0;bottom:0;width:1px;height:1px;border:0;opacity:0;pointer-events:none';
  frame.title = 'Print';
  frame.tabIndex = -1;
  const loaded = new Promise<boolean>((done) => {
    frame.onload = () => done(true);
    setTimeout(() => done(false), 15_000);
  });
  frame.src = URL.createObjectURL(file);
  document.body.append(frame);
  const there = await loaded;
  // The document closed, or another print began.
  if (pdfFrame !== frame) return true;
  try {
    if (!there) throw new Error('The file did not open');
    const inside = frame.contentWindow!;
    inside.focus();
    inside.print();
  } catch {
    closePdfPrint();
    return false;
  }
  try {
    // The keys of the reader must not go to the frame after the dialog.
    const giveBack = () => {
      if (document.activeElement === frame) frame.blur();
      window.focus();
    };
    window.addEventListener('focus', giveBack, { once: true });
    // The viewer of the browser can refuse this. The dialog is open then, and the frame has to stay.
    for (const event of ['focus', 'afterprint']) frame.contentWindow!.addEventListener(event, giveBack, { once: true });
  } catch {}
  return true;
}

export const MAC = /Mac|iPhone|iPad/.test(navigator.userAgent);
/** The key of the command palette, as the keyboard of this system has it. */
export const PALETTE_KEY = MAC ? '⌘K' : 'Ctrl+K';
/** The key of the print in the reader. */
export const PRINT_KEY = PALETTE_KEY.replace('K', 'P');
/** The key of the find in the reader. */
export const FIND_KEY = PALETTE_KEY.replace('K', 'F');

export function isTyping(e: KeyboardEvent): boolean {
  const t = e.target as HTMLElement | null;
  return !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.tagName === 'SELECT' || t.isContentEditable);
}

/**
 * Gives the focus to a control after a button was pressed with the keyboard, so that the next key press works there too.
 * `App.svelte` takes the focus from a button after each click, and the button itself can be gone.
 */
export function focusAfterKey(e: MouseEvent, find: () => HTMLElement | null | undefined) {
  if (e.detail === 0) setTimeout(() => find()?.focus());
}

export function fileSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB', 'TB'];
  let n = bytes / 1024;
  let i = 0;
  while (n >= 1000 && i < units.length - 1) {
    n /= 1024;
    i++;
  }
  return `${n < 10 ? n.toFixed(1) : Math.round(n)} ${units[i]}`;
}

/** The name of this device in the list of devices of the account. */
export function deviceName(): string {
  const ua = navigator.userAgent;
  const system = /iPhone|iPad/.test(ua) ? 'iOS' : /Android/.test(ua) ? 'Android' : /Mac/.test(ua) ? 'macOS' : /Windows/.test(ua) ? 'Windows' : /Linux/.test(ua) ? 'Linux' : '';
  const browser = /Edg\//.test(ua) ? 'Edge' : /Firefox\//.test(ua) ? 'Firefox' : /Chrome\//.test(ua) ? 'Chrome' : /Safari\//.test(ua) ? 'Safari' : 'Browser';
  const client = '__TAURI_INTERNALS__' in window ? 'Margin app' : browser;
  return system ? `${client} on ${system}` : client;
}

/**
 * The address of an invitation or a reset link. The token is after the `#`: a browser does not send that part to a
 * server, so it is in no log, and any server that can give out index.html can serve the link.
 */
export function accountLink(server: string, kind: 'invite' | 'reset', token: string): string {
  return `${server}/#/${kind}/${token}`;
}

/** Reads such a link. Returns nothing for any other text. */
export function parseAccountLink(text: string): { server: string; token: string } | null {
  const m = /^(https?:\/\/[^#]+?)\/*#\/(?:invite|reset)\/([\w-]+)$/.exec(text.trim());
  return m && { server: m[1], token: m[2] };
}

/** Copies text. The clipboard of the browser is only there with https, and many home servers have plain http. */
export async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    const area = document.createElement('textarea');
    area.value = text;
    area.style.position = 'fixed';
    area.style.opacity = '0';
    document.body.append(area);
    area.select();
    const done = document.execCommand('copy');
    area.remove();
    return done;
  }
}

/** The time of today such as 10:42, and with the date for another day. */
export function clock(time: number): string {
  const at = new Date(time);
  const day = at.toDateString() === new Date().toDateString() ? {} : ({ day: 'numeric', month: 'short' } as const);
  return at.toLocaleString(undefined, { ...day, hour: '2-digit', minute: '2-digit' });
}
