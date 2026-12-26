// Everything that needs `chrome.*`. `stub.js` has the same functions for a normal page.

import { MAX_HTML, TOO_LARGE } from './api.js';

/** Runs in the page, so it can use nothing from outside. */
function read(max) {
  const html = document.documentElement?.outerHTML ?? '';
  // A page over the limit stays where it is.
  return { url: location.href, title: document.title, type: document.contentType, html: html.length > max ? null : html };
}

/** Checks what `read` gave. Throws an error for the user. */
export function checkPage(page) {
  if (!/^https?:/.test(page.url)) throw new Error('Margin can only save pages from the web.');
  if (page.type !== 'text/html' && page.type !== 'application/xhtml+xml') {
    throw new Error(page.type === 'application/pdf' ? 'This is a PDF. Download it and upload it in Margin.' : 'This is not a web page, so Margin cannot save it.');
  }
  if (page.html === null) throw new Error(TOO_LARGE);
  return page;
}

export const browser = {
  /** The server address and the session token, as far as there are any. */
  load: () => chrome.storage.local.get(['server', 'token']),
  store: (session) => chrome.storage.local.set({ server: session.server, token: session.token }),
  /** Forgets the token. The address stays for the next sign-in. */
  forget: () => chrome.storage.local.remove('token'),

  /** The page in the active tab, as the browser shows it. */
  async readPage() {
    const [tab] = await chrome.tabs.query({ active: true, currentWindow: true });
    let result;
    try {
      [{ result }] = await chrome.scripting.executeScript({ target: { tabId: tab.id }, func: read, args: [MAX_HTML] });
    } catch {
      result = null;
    }
    // Pages of Chrome itself, the Web Store and some viewers.
    if (!result) throw new Error('Chrome does not let extensions read this page.');
    return checkPage(result);
  },
};
