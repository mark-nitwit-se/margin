import assert from 'node:assert/strict';
import { test } from 'node:test';
import { moveMarks } from '../src/lib/movemarks.ts';
import { textOf } from '../src/lib/words.ts';

/** A text from its blocks, as `flatText` gives it: nothing between two blocks. `[address]` alone is an image. */
function page(...blocks) {
  const out = { text: '', breaks: [], images: [] };
  for (const b of blocks) {
    if (out.breaks.at(-1) !== out.text.length) out.breaks.push(out.text.length);
    const image = /^\[(.*)\]$/.exec(b);
    if (image) out.images.push({ address: image[1], at: out.text.length });
    else out.text += b;
  }
  if (out.breaks.at(-1) !== out.text.length) out.breaks.push(out.text.length);
  return out;
}

/** The highlight of the `n`th place of these characters, as the reader makes it. */
function mark(from, words, n = 0) {
  let start = from.text.indexOf(words);
  for (; n; n--) start = from.text.indexOf(words, start + 1);
  assert.ok(start >= 0, words);
  const end = start + words.length;
  return { id: `${words}@${start}`, start_offset: start, end_offset: end, text: textOf(from, { start, end }), image: null };
}
const image = (from, address, n = 0) => {
  const { at } = from.images.filter((i) => i.address === address)[n];
  return { id: `${address}@${at}`, start_offset: at, end_offset: at, text: 'a chart', image: address };
};

/** Moves them, and checks what is always true. Gives the starts, in the order of the highlights, and null for one that is lost. */
function move(from, to, highlights) {
  const { places, lost } = moveMarks(from, to, highlights);
  assert.equal(places.length + lost.length, highlights.length);
  const dense = (s) => s.replace(/\s+/g, '');
  for (const p of places) {
    const h = highlights.find((x) => x.id === p.id);
    if (h.image) assert.deepEqual([p.start_offset, p.text], [p.end_offset, h.text]);
    else {
      assert.equal(dense(to.text.slice(p.start_offset, p.end_offset)), dense(h.text));
      assert.equal(p.text, textOf(to, { start: p.start_offset, end: p.end_offset }));
      assert.equal(to.text.slice(p.start_offset, p.end_offset).trim(), to.text.slice(p.start_offset, p.end_offset));
    }
  }
  return highlights.map((h) => places.find((p) => p.id === h.id)?.start_offset ?? null);
}

const A = 'The harbour was quiet that morning, and nobody spoke.';
const B = 'A small boat came in with the tide and tied up at the wall.';
const C = 'Its owner went ashore and asked for the way to the market.';
const MORE = 'Something that was not there before, with words of its own.';

test('the same text, and no highlights', () => {
  const from = page(A, B);
  assert.deepEqual(moveMarks(from, page('x'), []), { places: [], lost: [] });
  const all = [mark(from, 'quiet'), mark(from, 'small boat')];
  assert.deepEqual(move(from, from, all), all.map((h) => h.start_offset));
});

test('more text before, between and after', () => {
  const from = page(A, B, C);
  const to = page(MORE, A, MORE, B, C, MORE);
  const words = ['quiet that morning', 'tied up', 'Its owner'];
  assert.deepEqual(move(from, to, words.map((w) => mark(from, w))), words.map((w) => to.text.indexOf(w)));
});

test('words that are there several times', () => {
  const from = page(A, B, C);
  const to = page(MORE, B, MORE, A, B, C, 'the end of the page');
  const all = [0, 1, 2, 3].map((n) => mark(from, ' the ', n)).map((h) => ({ ...h, start_offset: h.start_offset + 1, end_offset: h.end_offset - 1, text: 'the' }));
  // Those of the second B, whose neighbours are the same, and not those of the first.
  const start = to.text.indexOf(A);
  assert.deepEqual(move(from, to, all), all.map((h) => h.start_offset + start));
  // Nothing around them says where they are, so only their order does. Each one keeps its own.
  const [name, few] = ['harbourmaster', page('harbourmaster no', 'harbourmaster')];
  assert.deepEqual(move(few, page('oh', name, name), [mark(few, name, 0), mark(few, name, 1)]), [2, 15]);
  assert.deepEqual(move(few, page(`maybe ${name}`, `or ${name}`), [mark(few, name, 1), mark(few, name, 0)]), [22, 6]);
  // Two of them and one place: one is lost, and not both at the same place.
  assert.deepEqual(move(few, page(name), [mark(few, name, 0), mark(few, name, 1)]).filter((x) => x === null).length, 1);
});

test('a short word goes only to a place with the same text around it', () => {
  const from = page(A, 'Was it cold? He said yes.', B, 'Did she come? They said yes, twice.', C);
  // The first one is gone, and the other one stayed.
  const to = page(A, B, 'Did she come? They said yes, twice.', C);
  assert.deepEqual(move(from, to, [mark(from, 'yes', 0), mark(from, 'yes', 1)]), [null, to.text.indexOf('yes')]);
  // Two others are no better.
  assert.deepEqual(move(from, page(to.text, 'Oh yes.'), [mark(from, 'yes', 0)]), [null]);
  // The text is the same on one side of it.
  const edited = page(A, 'Was it cold? He said yes and went home.');
  assert.deepEqual(move(from, edited, [mark(from, 'yes', 0)]), [edited.text.indexOf('yes')]);
  // It is all of the text, or its beginning or end.
  assert.deepEqual(move(page('yes'), page('yes'), [mark(page('yes'), 'yes')]), [0]);
  assert.deepEqual(move(page('Yes, it was.'), page('Yes: no.'), [mark(page('Yes, it was.'), 'Yes')]), [0]);
  // More words say enough by themselves.
  assert.deepEqual(move(from, page('Oh, a small boat came by.'), [mark(from, 'small boat came')]), [6]);
});

test('a highlight over two blocks, and other white space', () => {
  const from = page(A, B);
  const h = mark(from, 'nobody spoke.A small boat');
  assert.equal(h.text, 'nobody spoke. A small boat');
  assert.deepEqual(move(from, page(MORE, A, B), [h]), [MORE.length + A.indexOf('nobody')]);
  // The two blocks are one, with a line break and a hard space, or the words are in three.
  const one = page(`${A}\n   ${B.replace('A small', 'A\u00a0small')}`);
  assert.deepEqual(move(from, one, [h]), [A.indexOf('nobody')]);
  const three = page(A, 'A ', B.slice(2));
  assert.deepEqual(move(from, three, [h]), [A.indexOf('nobody')]);
  assert.equal(moveMarks(from, three, [h]).places[0].text, h.text);
});

test('one that is lost', () => {
  const from = page(A, B, C);
  const to = page(MORE, A, C);
  const all = [mark(from, 'the market'), mark(from, 'small boat'), mark(from, 'quiet'), mark(from, 'tied up')];
  const { places, lost } = moveMarks(from, to, all);
  assert.deepEqual(lost.map((h) => h.text), ['small boat', 'tied up']);
  assert.equal(places.length, 2);
  // Nothing is left of the text.
  assert.equal(moveMarks(from, page(), all).lost.length, 4);
  // Changed words are other words.
  assert.deepEqual(move(from, page(A.replace('quiet', 'Quiet')), [mark(from, 'quiet')]), [null]);
});

test('a word is not a part of another one', () => {
  const from = page('This is art.', B);
  assert.deepEqual(move(from, page('A part of it.', B), [mark(from, 'art')]), [null]);
  assert.deepEqual(move(from, page('A party.', 'This is art.', B), [mark(from, 'art')]), [16]);
  // Two blocks touch, and that is an edge.
  const state = page('the state of art', 'work');
  assert.deepEqual(move(state, page('the state of', 'art', 'work'), [mark(state, 'art')]), [12]);
  // The user highlighted a part of a word.
  assert.deepEqual(move(from, page('This is art.', 'A small boathouse.'), [mark(from, 'boa')]), [20]);
  // A script without spaces has no such edges.
  const ja = page('学生です。');
  assert.deepEqual(move(ja, page('私は学生です。'), [mark(ja, '学生')]), [2]);
});

test('the order of the text can change', () => {
  const from = page(A, B, C);
  const to = page(C, MORE, A, B);
  const words = ['quiet', 'the tide', 'the market'];
  assert.deepEqual(move(from, to, words.map((w) => mark(from, w))), words.map((w) => to.text.indexOf(w)));
  // One that is there twice stays with its neighbours, although the one after it is before it now.
  const the = { ...mark(from, 'the wall'), id: 't', end_offset: from.text.indexOf('the wall') + 3, text: 'the' };
  assert.deepEqual(move(from, to, [the, mark(from, 'the market')]), [to.text.indexOf('the wall'), to.text.indexOf('the market')]);
});

test('no two of them lie over each other, except those that did', () => {
  const from = page('one two', 'two three');
  // The new text has the word in the middle once.
  const both = [mark(from, 'one two'), mark(from, 'two three')];
  const found = move(from, page('one two three'), both);
  assert.equal(found.filter((x) => x === null).length, 1);
  const over = page('one two three');
  assert.deepEqual(move(over, page('oh', 'one two three'), [mark(over, 'one two'), mark(over, 'two three'), mark(over, 'two')]), [2, 6, 6]);
  const few = page('yes', 'oh yes', 'yes');
  assert.deepEqual(move(few, few, [mark(few, 'yes', 1), { ...mark(few, 'yes', 1), id: 'other device' }, mark(few, 'yes', 2)]), [6, 6, 9]);
  // The same for one that is there twice.
  assert.deepEqual(move(over, page('one two three', 'one two'), [mark(over, 'one two'), mark(over, 'two three')]), [0, 4]);
});

test('images', () => {
  const from = page(A, '[a.png]', B, '[b.png]', '[a.png]', C);
  const to = page(MORE, '[c.png]', A, '[a.png]', B, '[b.png]', '[a.png]', C);
  const all = [image(from, 'a.png', 1), image(from, 'a.png', 0), image(from, 'b.png')];
  assert.deepEqual(move(from, to, all), all.map((h) => h.start_offset + MORE.length));
  // Another address is another image, also at the same place.
  assert.deepEqual(move(from, page(A, '[a2.png]', B), [image(from, 'a.png')]), [null]);
  // Two devices highlighted the same image. Two images do not become one.
  const twice = [image(from, 'b.png'), { ...image(from, 'b.png'), id: 'other' }];
  assert.deepEqual(move(from, page('[b.png]', A), twice), [0, 0]);
  assert.deepEqual(move(from, page(A, '[a.png]', B), [image(from, 'a.png', 0), image(from, 'a.png', 1)]), [A.length, null]);
  // An image inside of a highlight of text is no overlap.
  assert.deepEqual(move(from, to, [mark(from, 'spoke.A small'), image(from, 'a.png')]), [to.text.indexOf('spoke.A small'), MORE.length + A.length]);
});

test('odd ones', () => {
  const from = page(A);
  // Such as one from an import, whose place says nothing.
  assert.deepEqual(move(from, page(MORE, A), [{ ...mark(from, 'quiet'), start_offset: 9000, end_offset: 9005 }]), [MORE.length + A.indexOf('quiet')]);
  assert.deepEqual(move(from, page(A), [{ id: 'x', start_offset: 3, end_offset: 4, text: ' ', image: null }]), [null]);
});

test('a long article with many highlights takes no long time', () => {
  const name = 'harbourmaster';
  const word = (i) => `word${(i * 7919) % 100_003}`;
  const from = page(...Array.from({ length: 2000 }, (_, i) => Array.from({ length: 25 }, (_, j) => (j % 5 ? word(i * 25 + j) : name)).join(' ')));
  const to = { ...from, text: MORE + from.text, breaks: from.breaks.map((b) => b + MORE.length) };
  const all = [];
  for (let at = from.text.indexOf(name); all.length < 300; at = from.text.indexOf(`${name} `, at + 1300)) all.push({ id: String(at), start_offset: at, end_offset: at + name.length, text: name, image: null });
  const began = performance.now();
  assert.deepEqual(move(from, to, all), all.map((h) => h.start_offset + MORE.length));
  assert.ok(performance.now() - began < 5000, `${performance.now() - began} ms`);
});
