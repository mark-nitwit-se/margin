import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import { test } from 'node:test';
import { addressOf, insteadOfGone, placeAt, placeOf, stepTo } from '../src/lib/address.ts';
import { AddressBar } from '../src/lib/history.ts';

const NAMES = ['plain', 'two words', 'a/b', 'a/b/c d', 'what?', 'c#', '100%', '%2F', 'å ö 日本 🙂', 'read', 'assets', 'api', "it's", 'a+b&c=d', 'a\\b', '.', '..', 'a/../b', 'a//b', '/a', 'a/', '"x"', 'name', '?name=x', 'new\nline'];

const VIEWS = [
  { kind: 'home' },
  ...['inbox', 'later', 'shortlist', 'archive'].map((location) => ({ kind: 'library', location })),
  { kind: 'feed', unseenOnly: false },
  { kind: 'feed', unseenOnly: true },
  { kind: 'feed', feedId: 'f-1', unseenOnly: false },
  { kind: 'feed', feedId: 'f-1', unseenOnly: true },
  { kind: 'search', q: '' },
  { kind: 'view', id: 'v-1' },
  ...['views', 'topics', 'highlights', 'review', 'trash', 'feeds', 'settings', 'import'].map((kind) => ({ kind })),
  { kind: 'highlights', review: 'never' },
  ...['general', 'keyboard', 'account', 'people'].map((tab) => ({ kind: 'settings', tab })),
  ...['captcha', 'no-topic'].map((problem) => ({ kind: 'problem', problem })),
  ...NAMES.flatMap((name) => [
    { kind: 'feed', folder: name, unseenOnly: false },
    { kind: 'feed', folder: name, unseenOnly: true },
    { kind: 'tag', tag: name },
    { kind: 'topic', topic: name },
    { kind: 'highlights', tag: name },
    { kind: 'search', q: name },
  ]),
];

/** What a browser makes of an address: it changes some signs and removes parts such as `..`. */
const inBrowser = (address) => {
  const url = new URL(address, 'https://margin.example.com');
  assert.equal(url.origin, 'https://margin.example.com');
  assert.equal(url.hash, '');
  return [url.pathname, url.search];
};

test('each view comes back from its address, as a browser has it', () => {
  for (const view of VIEWS) {
    const address = addressOf(view);
    assert.equal(inBrowser(address).join(''), address);
    // The sidebar compares views as text, so the order of the fields counts too.
    assert.equal(JSON.stringify(placeOf(...inBrowser(address))), JSON.stringify({ view, doc: null }), address);
    assert.deepEqual(placeAt(address), { view, doc: null });
  }
  assert.equal(new Set(VIEWS.map((v) => addressOf(v))).size, VIEWS.length);
});

test('an open document has its own address, whatever list is under it', () => {
  for (const view of VIEWS) assert.equal(addressOf(view, 'd-1'), '/read/d-1');
  assert.deepEqual(placeOf('/read/d-1'), { view: { kind: 'home' }, doc: 'd-1' });
});

test('no address is one of the server or of a file', () => {
  const taken = ['api', 's', 'assets', 'pdfjs', 'sw.js', 'index.html', ...readdirSync(new URL('../public', import.meta.url))];
  for (const address of [...VIEWS.map((v) => addressOf(v)), addressOf({ kind: 'home' }, 'd-1')]) assert.ok(!taken.includes(address.split(/[/?]/)[1]), address);
});

test('the part of a settings tab is not in the address', () => {
  assert.equal(addressOf({ kind: 'settings', tab: 'account', section: 'tokens' }), '/settings/account');
  assert.equal(addressOf({ kind: 'settings', section: 'export' }), '/settings');
});

test('an address that means nothing, and one that is written another way', () => {
  for (const path of ['/nonsense', '/nonsense/x', '/read', '/read/', '/read/a/b', '/later/x', '/tag', '/view', '/view/a/b', '/feed/a/b', '/settings/x', '/settings/account/x', '/problem', '/home', '/index.html', '/tag/%', '/tag/%ff', '/constructor']) assert.equal(placeOf(path), null, path);
  assert.deepEqual(placeOf('/later/'), { view: { kind: 'library', location: 'later' }, doc: null });
  assert.deepEqual(placeOf('/later', '?utm_source=x'), { view: { kind: 'library', location: 'later' }, doc: null });
  assert.deepEqual(placeOf('/tag/a%2Fb'), { view: { kind: 'tag', tag: 'a/b' }, doc: null });
  // Half of an emoji.
  assert.equal(addressOf({ kind: 'search', q: 'a\ud83d' }), '/search?q=a%EF%BF%BD');
});

const home = { kind: 'home' };
const later = { kind: 'library', location: 'later' };
const at = (view, doc = null) => ({ view, doc });

test('when a place makes a new entry in the history', () => {
  const search = (q) => ({ kind: 'search', q });
  for (const [from, to, below, step] of [
    [at(home), at(later), false, 'push'],
    [at(later), at(later), false, 'none'],
    [null, at(home), false, 'replace'],
    // Typing and filters.
    [at(search('a')), at(search('ab')), false, 'replace'],
    [at(home), at(search('')), false, 'push'],
    [at({ kind: 'feed', unseenOnly: false }), at({ kind: 'feed', unseenOnly: true }), false, 'replace'],
    [at({ kind: 'feed', unseenOnly: false }), at({ kind: 'feed', feedId: 'f', unseenOnly: false }), false, 'push'],
    [at({ kind: 'feed', folder: 'a', unseenOnly: false }), at({ kind: 'feed', folder: 'b', unseenOnly: false }), false, 'push'],
    [at({ kind: 'highlights' }), at({ kind: 'highlights', tag: 'x' }), false, 'replace'],
    [at({ kind: 'settings' }), at({ kind: 'settings', tab: 'account' }), false, 'replace'],
    [at({ kind: 'tag', tag: 'a' }), at({ kind: 'tag', tag: 'b' }), false, 'push'],
    [at({ kind: 'topics' }), at({ kind: 'topic', topic: 'a' }), false, 'push'],
    // Documents.
    [at(later), at(later, 'd'), false, 'push'],
    [at(later, 'd'), at(later, 'e'), true, 'replace'],
    [at(later, 'd'), at(later), true, 'back'],
    [at(later, 'd'), at(later), false, 'replace'],
    [at(later, 'd'), at(home), true, 'push'],
  ])
    assert.equal(stepTo(from, to, below), step, JSON.stringify([from, to, below]));
});

/** The history of a tab. Like a browser, it goes back only later. */
function tab(address = '/') {
  const entries = [{ address, state: null }];
  let i = 0;
  let waits = 0;
  const change = (state, url) => ({ address: inBrowser(url).join(''), state: structuredClone(state) });
  const browser = {
    history: {
      get state() {
        return entries[i].state;
      },
      pushState: (state, _, url) => entries.splice(++i, Infinity, change(state, url)),
      replaceState: (state, _, url) => (entries[i] = change(state, url)),
      back: () => waits++,
    },
    location: {
      get pathname() {
        return entries[i].address.split('?')[0];
      },
      get search() {
        return entries[i].address.slice(this.pathname.length);
      },
    },
  };
  return {
    bar: new AddressBar(browser),
    browser,
    /** The step back that the app asked for happens now. */
    goesBack() {
      assert.equal(waits--, 1);
      i--;
    },
    /** The user goes. */
    go: (by) => (i += by),
    get asked() {
      return waits;
    },
    get all() {
      return entries.map((e, n) => (n === i ? `[${e.address}]` : e.address)).join(' ');
    },
  };
}

test('a document opens from a list, and its end goes back to the list', () => {
  const t = tab();
  t.bar.write(at(later));
  t.bar.write(at(later, 'd'));
  assert.equal(t.all, '/ /later [/read/d]');
  assert.deepEqual(t.bar.read(), at(later, 'd'));
  // The next document.
  t.bar.write(at(later, 'e'));
  assert.equal(t.all, '/ /later [/read/e]');
  t.bar.write(at(later));
  t.goesBack();
  assert.equal(t.bar.arrived(), true);
  assert.equal(t.all, '/ [/later] /read/e');
  assert.equal(t.bar.arrived(), false);
  t.bar.write(at({ kind: 'settings' }));
  assert.equal(t.all, '/ /later [/settings]');
});

test('a document from a bookmark has Home under it, and its end makes no way back to it', () => {
  const t = tab('/read/d');
  assert.deepEqual(t.bar.read(), at(home, 'd'));
  t.bar.write(at(home, 'd'));
  t.bar.write(at(home, 'e'));
  t.bar.write(at(home));
  assert.equal(t.asked, 0);
  assert.equal(t.all, '[/]');
});

test('a document that opens before the browser went back gets its own entry', () => {
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  t.bar.write(at(later, 'e'));
  assert.equal(t.all, '/later [/read/d]');
  t.goesBack();
  assert.equal(t.bar.arrived(), true);
  assert.equal(t.all, '/later [/read/e]');
  assert.deepEqual(t.bar.read(), at(later, 'e'));
});

test('a browser that does not go back gets the list in the place of the document', (c) => {
  c.mock.timers.enable({ apis: ['setTimeout'] });
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  c.mock.timers.tick(1000);
  assert.equal(t.all, '/later [/later]');
  assert.equal(t.bar.arrived(), false);
});

test('a view that is gone leaves no entry', () => {
  const t = tab();
  t.bar.write(at({ kind: 'view', id: 'v' }));
  t.bar.write(at(home), true);
  assert.equal(t.all, '/ [/]');
  // Also when it went while the browser goes back to it.
  t.bar.write(at({ kind: 'view', id: 'v' }));
  t.bar.write(at({ kind: 'view', id: 'v' }, 'd'));
  t.bar.write(at({ kind: 'view', id: 'v' }));
  t.bar.write(at(home), true);
  t.goesBack();
  t.bar.arrived();
  assert.equal(t.all, '/ / [/] /read/d');
});

test('what something else stored in the entry means nothing', () => {
  const t = tab('/read/d');
  for (const margin of [1, {}, { list: 1 }, { list: '/nonsense', below: 'yes' }, { list: '/tag/%' }]) {
    const { bar } = t;
    bar.browser.history.replaceState({ margin }, '', '/read/d');
    assert.deepEqual(bar.read(), at(home, 'd'));
  }
});

test('the sign-out forgets the place', () => {
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.clear();
  assert.equal(t.all, '/later [/]');
});

test('only the server says that a view is gone', () => {
  const lists = { views: [{ id: 'v' }], feeds: [{ id: 'f', folder: 'a' }, { id: 'g', folder: null }], local: false };
  const feed = (more) => ({ kind: 'feed', unseenOnly: true, ...more });
  const all = { kind: 'feed', unseenOnly: false };
  for (const [view, instead] of [
    [{ kind: 'view', id: 'v' }, null],
    [{ kind: 'view', id: 'x' }, home],
    [feed(), null],
    [feed({ feedId: 'g' }), null],
    [feed({ feedId: 'x' }), all],
    [feed({ folder: 'a' }), null],
    [feed({ folder: 'x' }), all],
    [later, null],
    [{ kind: 'tag', tag: 'x' }, null],
  ]) {
    assert.deepEqual(insteadOfGone(view, lists), instead, JSON.stringify(view));
    // The copy on the device can be without it.
    assert.equal(insteadOfGone(view, { ...lists, local: true }), null);
  }
});

test('the user goes back from a document and forward to it, and its end goes back', () => {
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.go(-1);
  assert.equal(t.bar.arrived(), false);
  assert.deepEqual(t.bar.read(), at(later));
  t.bar.write(at(later));
  assert.equal(t.all, '[/later] /read/d');
  t.go(1);
  assert.equal(t.bar.arrived(), false);
  assert.deepEqual(t.bar.read(), at(later, 'd'));
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  t.goesBack();
  assert.equal(t.bar.arrived(), true);
  assert.equal(t.all, '[/later] /read/d');
});

test('the user goes back while the browser goes back for a closed document', () => {
  const t = tab();
  t.bar.write(at(later));
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  t.goesBack();
  assert.equal(t.bar.arrived(), true);
  t.go(-1);
  assert.equal(t.bar.arrived(), false);
  assert.deepEqual(t.bar.read(), at(home));
  t.bar.write(at(home));
  assert.equal(t.all, '[/] /later /read/d');
});

test('after a reload, the entry still knows its list', () => {
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  const bar = new AddressBar(t.browser);
  assert.deepEqual(bar.read(), at(later, 'd'));
  bar.write(at(later, 'd'));
  bar.write(at(later));
  t.goesBack();
  assert.equal(bar.arrived(), true);
  assert.equal(t.all, '[/later] /read/d');
});

test('a document with another list under it does not go back to the entry before', () => {
  const inbox = { kind: 'library', location: 'inbox' };
  const t = tab('/inbox');
  t.bar.write(at(inbox, 'd'));
  // The library mode has no Inbox any more.
  t.bar.write(at(later, 'd'), true);
  assert.deepEqual(t.bar.read(), at(later, 'd'));
  t.bar.write(at(later));
  assert.equal(t.asked, 0);
  assert.equal(t.all, '/inbox [/later]');
});

test('a browser that refuses a new entry gets the next one', () => {
  const t = tab();
  const { pushState } = t.browser.history;
  t.browser.history.pushState = () => {
    throw new Error('Too many');
  };
  t.bar.write(at(later));
  assert.equal(t.all, '[/]');
  t.browser.history.pushState = pushState;
  t.bar.write(at(later, 'd'));
  assert.equal(t.all, '/ [/read/d]');
  // The entry before it is not the list.
  t.bar.write(at(later));
  assert.equal(t.asked, 0);
  assert.equal(t.all, '/ [/later]');
});

test('a browser that goes back after all is like a user who does', (c) => {
  c.mock.timers.enable({ apis: ['setTimeout'] });
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  c.mock.timers.tick(1000);
  t.goesBack();
  assert.equal(t.bar.arrived(), false);
  assert.deepEqual(t.bar.read(), at(later));
  assert.equal(t.all, '[/later] /later');
});

test('a sign-out while the browser goes back', (c) => {
  c.mock.timers.enable({ apis: ['setTimeout'] });
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  t.bar.clear();
  t.goesBack();
  assert.equal(t.bar.arrived(), true);
  assert.equal(t.all, '[/] /read/d');
  c.mock.timers.tick(1000);
  assert.equal(t.all, '[/] /read/d');
});

test('after an invitation link, nothing writes the old place', (c) => {
  c.mock.timers.enable({ apis: ['setTimeout'] });
  const t = tab('/later');
  t.bar.write(at(later, 'd'));
  t.bar.write(at(later));
  t.bar.forget();
  c.mock.timers.tick(1000);
  assert.equal(t.all, '/later [/read/d]');
});
