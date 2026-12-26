import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { rangeBack, textOf, Words } from '../src/lib/words.ts';
import { byPosition, flatText, imageIndex, imageText, markdownImage, markdownTag, notebookMarkdown, pageOfOffset, partsOf, textMarksIn } from '../src/lib/highlight.ts';

test('tags in Markdown, as on the server', () => {
  const cases = JSON.parse(readFileSync(new URL('../../notebook/src/markdown_tags.json', import.meta.url), 'utf8'));
  for (const [tag, expected] of cases) assert.equal(markdownTag(tag), expected, JSON.stringify(tag));
});

test('a highlight whose tags are all left out has no line for tags', () => {
  const highlight = { text: 'words', note: null, page: null, tags: ['#', '& &'] };
  assert.ok(notebookMarkdown('T', null, null, [highlight]).endsWith('> words\n\n'));
  assert.ok(notebookMarkdown('T', null, null, [{ ...highlight, tags: ['#', 'a b', 'a, b'] }]).endsWith('> words\n\n#a-b\n\n'));
});

test('highlights of the pages and of the text of a PDF, in the order of the server', () => {
  // The same case is in `pdf_files_tests.rs`.
  const list = [['t3', 900, null, 3], ['p2', 50, 2, null], ['t2', 10, null, 2], ['t?', 5, null, null], ['p1', 70, 1, null], ['p2b', 60, 2, null]].map(([text, start_offset, page, text_page]) => ({ text, start_offset, page, text_page, note: null, tags: [] }));
  assert.deepEqual([...list].sort(byPosition).map((h) => h.text), ['t?', 'p1', 'p2', 'p2b', 't2', 't3']);
  assert.ok(notebookMarkdown('T', null, null, [list[0]]).endsWith('> t3 (p. 3)\n\n'));
});

test('images in Markdown, as on the server', () => {
  const cases = JSON.parse(readFileSync(new URL('../../notebook/src/markdown_images.json', import.meta.url), 'utf8'));
  for (const [text, address, expected] of cases) assert.equal(markdownImage(text, address), expected, JSON.stringify(text));
  const h = { text: 'A cat', image: 'https://a.test/cat(1).png', note: 'Nice', page: null, tags: ['pets'] };
  assert.ok(notebookMarkdown('T', null, null, [h]).endsWith('> ![A cat](https://a.test/cat%281%29.png)\n\nNice\n\n#pets\n\n'));
});

/** As much of a node as `flatText` reads. A text is a string. */
const el = (tagName, ...children) => ({ nodeType: 1, tagName, dataset: {}, childNodes: children.map((c) => (typeof c === 'string' ? { nodeType: 3, data: c } : c)) });

const table = () => el('DIV', el('P', 'Before.'), el('TABLE', el('TBODY', el('TR', el('TD', 'one ', el('B', 'two')), el('TD', '3 four')), el('TR', el('TD', 'five'), el('TD', 'six, seven')))), el('P', 'After it.'));

test('a range in a table: in a cell, across cells and across rows', () => {
  const flat = flatText(table());
  assert.equal(flat.text, 'Before.one two3 fourfivesix, sevenAfter it.');
  const at = (text) => flat.text.indexOf(text);
  const range = (from, to) => ({ start: at(from), end: at(to) + to.length });
  assert.equal(textOf(flat, range('one', 'two')), 'one two');
  assert.equal(textOf(flat, range('two', '3')), 'two 3');
  assert.equal(textOf(flat, range('four', 'six,')), 'four five six,');
  assert.equal(textOf(flat, range('Before', 'After')), 'Before. one two 3 four five six, seven After');
  // The marks: one for each text node, and together exactly the range.
  const h = { start_offset: at('two'), end_offset: at('six,') + 4 };
  const marks = flat.pieces.flatMap(({ node, start }) => partsOf(start, start + node.data.length, [h]).map((p) => node.data.slice(p.start - start, p.end - start)));
  assert.deepEqual(marks, ['two', '3 four', 'five', 'six,']);
  // The words stop at the edge of a cell, and a handle goes from one cell to the next.
  const words = new Words(flat);
  const all = { start: 0, end: flat.text.length };
  const one = range('one', 'one');
  const ends = [];
  for (let end = one.end; ends.length < 6; ends.push(flat.text.slice(one.start, end))) end = words.step('end', 1, { ...one, end }, all);
  assert.deepEqual(ends.map((t) => t.slice(3)), [' two', ' two3', ' two3 four', ' two3 fourfive', ' two3 fourfivesix,', ' two3 fourfivesix, seven']);
});

test('white space between cells and lines counts, and shows as one space', () => {
  const flat = flatText(el('DIV', el('TR', '\n  ', el('TD', 'a'), '\n  ', el('TD', 'b')), el('P', 'x', el('BR'), 'y ', el('EM', 'z'))));
  assert.equal(textOf(flat, { start: 0, end: flat.text.length }), 'a b x y z');
  // Words that touch in a line are one, also with an element in them.
  assert.equal(textOf(flatText(el('P', 'un', el('EM', 'believ'), 'able')), { start: 0, end: 12 }), 'unbelievable');
});

test('parts that lie over each other', () => {
  const h = (start_offset, end_offset) => ({ start_offset, end_offset });
  const parts = (from, to, ...list) => partsOf(from, to, list).map((p) => [p.start, p.end]);
  assert.deepEqual(parts(10, 20, h(0, 12), h(11, 15), h(15, 15), h(18, 30)), [[10, 11], [11, 15], [18, 20]]);
  assert.deepEqual(parts(10, 20, h(0, 10), h(20, 25)), []);
  // An older version of the app gets the highlight of an image: it marks nothing.
  assert.deepEqual(parts(0, 20, h(5, 5)), []);
});

test('an overlap goes to the inner highlight, or to the one that starts later, so that both can be seen', () => {
  const parts = (from, to, list) => partsOf(from, to, list.map(([id, start_offset, end_offset]) => ({ id, start_offset, end_offset }))).map((p) => `${p.h.id} ${p.start}-${p.end}`);
  for (const order of [(l) => l, (l) => [...l].reverse()]) {
    const see = (from, to, ...list) => parts(from, to, order(list));
    assert.deepEqual(see(0, 60, ['A', 0, 50], ['B', 30, 40]), ['A 0-30', 'B 30-40', 'A 40-50']);
    assert.deepEqual(see(0, 60, ['A', 0, 20], ['B', 10, 30]), ['A 0-10', 'B 10-30']);
    assert.deepEqual(see(0, 60, ['A', 0, 50], ['B', 0, 10]), ['B 0-10', 'A 10-50']);
    assert.deepEqual(see(0, 60, ['A', 0, 50], ['B', 40, 50]), ['A 0-40', 'B 40-50']);
    // Over two nodes of text.
    assert.deepEqual([...see(0, 35, ['A', 0, 50], ['B', 30, 40]), ...see(35, 60, ['A', 0, 50], ['B', 30, 40])], ['A 0-30', 'B 30-35', 'B 35-40', 'A 40-50']);
  }
});

test('the undo of a resize stops at a highlight that was made since', () => {
  const text = 'one two three four five six';
  const at = (words) => ({ start: text.indexOf(words), end: text.indexOf(words) + words.length });
  const back = (before, now, ...others) => {
    const r = rangeBack({ text }, at(before), at(now), others.map(at));
    return r && text.slice(r.start, r.end);
  };
  assert.equal(back('one two three four', 'one'), 'one two three four');
  assert.equal(back('one two three four', 'one', 'three'), 'one two');
  assert.equal(back('two three four five', 'five', 'two', 'three'), 'four five');
  assert.equal(back('one two three four five', 'three', 'one', 'five', 'six'), 'two three four');
  // Smaller again is always possible.
  assert.equal(back('three', 'two three four', 'one', 'five'), 'three');
  // Directly beside it, so nothing can come back.
  assert.equal(back('one two', 'one', 'two'), null);
  // One that lay over it before does not count.
  assert.equal(back('one two three', 'one two', 'two'), 'one two three');
  // The two ranges have nothing in common.
  assert.equal(back('one two', 'four five', 'three'), 'one two');
  assert.equal(back('one two', 'four five', 'two'), null);
});

test('which highlights a new one takes in, and never that of an image', () => {
  const h = (id, start_offset, end_offset, more) => ({ id, start_offset, end_offset, page: null, ...more });
  const list = [h('after', 20, 30), h('image', 10, 10, { image: 'https://a.test/i' }), h('before', 0, 10), h('page', 10, 20, { page: 1 }), h('far', 31, 40), h('text', 12, 14)];
  const ids = (start, end, more) => textMarksIn(list, { start, end }, more).map((x) => x.id);
  assert.deepEqual(ids(10, 20, { touching: true }), ['before', 'text', 'after']);
  assert.deepEqual(ids(10, 20), ['text']);
  assert.deepEqual(ids(10, 20, { page: 1, touching: true }), ['page']);
  assert.deepEqual(ids(0, 99), ['before', 'text', 'after', 'far']);
  // Beside the image, and around it.
  for (const [start, end] of [[10, 11], [9, 10], [5, 15]]) assert.ok(!ids(start, end, { touching: true }).includes('image'));
});

test('which image a highlight means', () => {
  const images = [{ address: 'a', at: 0 }, { address: 'b', at: 5 }, { address: 'a', at: 5 }, { address: 'a', at: 9 }];
  const at = (image, start_offset) => imageIndex(images, { image, start_offset });
  assert.deepEqual([at('a', 0), at('a', 5), at('b', 5), at('a', 7), at('a', 20), at('c', 0)], [0, 2, 1, 3, 0, -1]);
  const flat = flatText(el('DIV', el('P', 'one'), el('FIGURE', el('IMG'), el('FIGCAPTION', 'Two')), el('IMG')));
  assert.deepEqual(flat.images.map((i) => i.at), [3, 6]);
  const img = (alt, caption) => ({ getAttribute: () => alt, closest: () => (caption === undefined ? null : { querySelector: () => ({ textContent: caption }) }) });
  assert.deepEqual([imageText(img(' A\n cat ', 'C')), imageText(img('', ' The  caption')), imageText(img(null)), imageText(img('', '')), imageText(img('é'.repeat(900))).length], ['A cat', 'The caption', 'Image', 'Image', 500]);
});

test('the page of an offset', () => {
  const page = (n) => ({ ...el('SPAN'), dataset: { page: String(n) } });
  const flat = flatText(el('DIV', page(1), el('P', 'one'), page(2), page(3), el('P', 'two')));
  assert.deepEqual([0, 2, 3, 5, 99].map((o) => pageOfOffset(flat, o)), [1, 1, 3, 3, 3]);
  assert.equal(pageOfOffset(flatText(el('P', 'x')), 0), null);
});
