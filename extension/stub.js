// Stands in for browser.js when popup.html is open in a normal page (`popup.html?stub=1`), to work on the popup without
// loading the extension. The extension never loads this file. `&page=` chooses what the "active tab" has.

import { MAX_HTML } from './api.js';
import { checkPage } from './browser.js';

const words = 'These words are only for people who are signed in, so the server cannot fetch them by itself. '.repeat(20);
const letter = {
  // Nothing listens there: a server that tries to fetch it fails.
  url: 'http://127.0.0.1:1/members/letter-42',
  title: 'Letter 42: The long way home',
  type: 'text/html',
  html: `<html><head><title>Letter 42: The long way home</title></head><body><nav><a href="/">Home</a></nav>
    <article><h1>The long way home</h1><p onclick="alert(1)">${words}</p><script>alert(1)</script><p><a href="../more">More</a> ${words}</p></article></body></html>`,
};
const pages = {
  letter,
  empty: { ...letter, url: 'http://127.0.0.1:1/empty', title: 'An app', html: '<html><body><script>app()</script></body></html>' },
  large: { ...letter, html: null },
  // Under the limit in characters, over it in bytes.
  bytes: { ...letter, html: 'é'.repeat(MAX_HTML / 2 + 1) },
  pdf: { ...letter, type: 'application/pdf' },
  file: { ...letter, url: 'file:///Users/me/notes.html' },
};

export const browser = {
  load: async () => JSON.parse(localStorage.getItem('margin-stub') ?? '{}'),
  store: async (session) => localStorage.setItem('margin-stub', JSON.stringify(session)),
  forget: async () => localStorage.setItem('margin-stub', JSON.stringify({ server: (await browser.load()).server })),
  async readPage() {
    const page = pages[new URLSearchParams(location.search).get('page') ?? 'letter'];
    if (!page) throw new Error('Chrome does not let extensions read this page.');
    return checkPage(page);
  },
};
