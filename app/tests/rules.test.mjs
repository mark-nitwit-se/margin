// The rules about which file may use what (see "Layout" and "How things work" in CLAUDE.md), read from the sources.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';

const SRC = new URL('../src/', import.meta.url);

/**
 * Without comments. Each keeps its line breaks, so that a message has the right line. A `//` inside a word is an
 * address, and a `/*` there a kind of file (`image/*`). */
const plain = (text) => text.replace(/(?<=^|[\s({,;])\/\*[\s\S]*?\*\/|<!--[\s\S]*?-->|(?<=^|\s)\/\/.*$/gm, (c) => c.replace(/[^\n]/g, ''));

const sources = readdirSync(SRC, { recursive: true })
  .map((name) => name.replaceAll('\\', '/'))
  .filter((name) => /\.(svelte|ts|js)$/.test(name))
  .map((name) => ({ name, text: plain(readFileSync(new URL(name, SRC), 'utf8')) }));

/** Where the pattern is, as `file:line: code`. */
const findIn = ({ name, text }, pattern) =>
  text.split('\n').flatMap((line, i) => (pattern.test(line) ? [`${name}:${i + 1}: ${line.trim().slice(0, 120)}`] : []));

/** `allowed` has the files that may do it, with how many lines at most (or any number). `samples` must be found, `fine` must not. */
const RULES = [
  {
    rule: 'only the client of the server sends requests',
    // A method with the name `fetch`, and a call of one (`this.fetch(`), are something else.
    pattern: /(?<![\w$.]|async )fetch\(|\b(window|self|globalThis)\.fetch\(|\b(XMLHttpRequest|EventSource|sendBeacon)\b/,
    allowed: {
      'lib/api.ts': Infinity, // chooses between the browser and the Tauri plugin
      'lib/requests.ts': Infinity,
      'sw.js': Infinity, // the service worker is no part of the page
      'swparts.js': Infinity,
    },
    samples: ['const r = await fetch(url)', 'window.fetch(url)', 'new EventSource(url)'],
    fine: ['await this.fetch(job)', 'private async fetch(hash) {'],
  },
  {
    rule: 'only `openExternal` opens a window, because Tauri needs its plugin for that',
    pattern: /\bwindow\.open\b|(?<![\w$.])open\([^)]*_blank/,
    allowed: { 'lib/util.ts': Infinity },
    samples: ["window.open(url, '_blank')"],
    fine: ['app.open(doc)'],
  },
  {
    rule: 'only the local copy uses the database of the browser',
    pattern: /\bindexedDB\b/,
    allowed: { 'lib/local.ts': Infinity }, // the database of the files too
    samples: ['indexedDB.open(name)'],
    fine: [],
  },
  {
    rule: 'only the player uses the voices',
    pattern: /\bspeechSynthesis\b/,
    allowed: { 'lib/player.svelte.ts': Infinity },
    samples: ['speechSynthesis.cancel()'],
    fine: ['new SpeechSynthesisUtterance(text)'],
  },
  {
    rule: 'only `history.ts` changes the address and the history',
    // `location.reload()` keeps the address, so it is no part of this.
    pattern: /\bhistory(\.(pushState|replaceState|back|forward|go)\b|\[)|\blocation\.(assign|replace)\(|\blocation\.(href|hash|search|pathname)\s*=(?!=)|\b(window|document|self|globalThis)\.location\s*=(?!=)/,
    allowed: {
      'lib/history.ts': Infinity,
      'lib/state.svelte.ts': 1, // takes the token of an invitation or a reset link out of the address
    },
    samples: ["history.pushState(null, '', '/')", 'history.back()', "location.href = '/'", 'window.location = url', 'location.replace(url)'],
    fine: ['if (location.href === url)', 'location.reload()', 'p.location = tab'],
  },
  {
    rule: 'no `prompt`: it does not work in the webview of Tauri',
    pattern: /\bwindow\.prompt\b|(?<![\w$.])prompt\(/,
    allowed: {},
    samples: ["window.prompt('Name')", "prompt('Name')"],
    fine: ['this.prompt(x)'],
  },
  {
    rule: 'every dialog is a `Dialog.svelte`, and `app.modals` says which are open, not the elements of the page',
    pattern: /role="dialog"|<dialog\b|\bclass(="([^"]*\s)?|=\{[^}>]*['"`]([^'"`]*\s)?|:)(overlay|dialog)(?![\w-])|querySelector(All)?(<\w+>)?\(['"`][^'"`]*\.(overlay|dialog)(?![\w-])/,
    allowed: { 'components/Dialog.svelte': 2 }, // the layer and the box
    samples: [
      '<div class="overlay">',
      '<div class="card overlay">',
      '<form class="dialog" onsubmit={submit}>',
      "<div class={['dialog', name]}>",
      "<div class={['card', wide && 'wide dialog']}>",
      '<div role="dialog">',
      '<dialog open>',
      "document.querySelector('.overlay')",
      "document.querySelector('.shell .dialog')",
    ],
    fine: ['<div class="dialog-buttons">', "<div class={['row', 'dialog-buttons']}>", "box?.querySelector('.cancel')", '<Dialog label="Help">'],
  },
];

for (const { rule, pattern, allowed, samples, fine } of RULES) {
  test(rule, () => {
    for (const code of samples) assert.match(code, pattern);
    for (const code of fine) assert.doesNotMatch(code, pattern);
    const wrong = sources.flatMap((source) => {
      const found = findIn(source, pattern);
      // A file that does not need its exception any more must lose it.
      if (source.name in allowed) assert.ok(found.length, `${source.name} is in the list of exceptions for nothing`);
      return found.length > (allowed[source.name] ?? 0) ? found : [];
    });
    assert.deepEqual(wrong, []);
    for (const name of Object.keys(allowed)) assert.ok(sources.some((s) => s.name === name), `there is no ${name}`);
  });
}

// `rgba(var(--hl), 0.4)` and `hsl(calc(var(--h) + 50), …)` are made of tokens. `&#8230;` is a character, and `white-space` a property.
const COLOUR = /(?<![&\w])#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})\b|\b(rgb|hsl)a?\((?!\s*(calc\(\s*)?var\()|[:,(\s"'](black|white)(?=\s*[;,)"'}!]|\s*$|\s+\d)/i;

test('no component has a colour of its own, only tokens of app.css', () => {
  for (const code of ['color: #fff;', 'color: #0a1b2c', 'background: rgba(0, 0, 0, 0.4);', 'color: hsl(210 50% 50%)', 'color: white;', 'border: 1px solid black;']) assert.match(code, COLOUR);
  for (const code of ['white-space: nowrap;', 'background: rgba(var(--hl), 0.4);', 'hsl(calc(var(--h) + 50), var(--to))', '&#8230;', '{#each all as one}', 'color: var(--text);']) {
    assert.doesNotMatch(code, COLOUR);
  }
  // The script of a component can have these words in a text.
  const markup = ({ name, text }) => ({ name, text: text.replace(/<script[\s\S]*?<\/script>/g, (s) => s.replace(/[^\n]/g, '')) });
  assert.deepEqual(
    sources.filter((s) => s.name.endsWith('.svelte')).flatMap((s) => findIn(markup(s), COLOUR)),
    [],
  );
});

test('Back closes every dialog that a field of `app` opens', () => {
  const textOf = (name) => sources.find((s) => s.name === name).text;
  const main = textOf('App.svelte');
  const isDialog = (component) => textOf(`components/${component}.svelte`).includes('<Dialog ');
  const shown = [...main.matchAll(/<([A-Z]\w+)/g)].map((m) => m[1]).filter((c) => sources.some((s) => s.name === `components/${c}.svelte`) && isDialog(c));
  const fields = [...main.matchAll(/\{#if app\.(\w+)\}\s*<([A-Z]\w+)/g)].filter((m) => isDialog(m[2])).map((m) => m[1]);
  assert.ok(fields.length > 5);
  assert.equal(fields.length, shown.length, 'each dialog in App.svelte is right inside an `{#if app.<field>}`');
  const body = /private closeDialogs\(\) \{([\s\S]*?)\n  \}/.exec(textOf('lib/state.svelte.ts'))[1];
  assert.deepEqual(fields.filter((f) => !new RegExp(`\\bthis\\.${f} = `).test(body)), []);
});
