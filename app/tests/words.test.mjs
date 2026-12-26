import assert from 'node:assert/strict';
import { test } from 'node:test';
import { characterAt, roomFor, Words, wordsIn } from '../src/lib/words.ts';

const parts = (text, ...more) => wordsIn(text, ...more).map((w) => text.slice(w.start, w.end));

test('words with the signs that touch them', () => {
  assert.deepEqual(parts('Well (so to say), it ended.'), ['Well', '(so', 'to', 'say),', 'it', 'ended.']);
  assert.deepEqual(parts('“Quoted” words — it’s 3.14 …'), ['“Quoted”', 'words', '—', 'it’s', '3.14', '…']);
  assert.deepEqual(parts('Smörgås naïve Привет мир'), ['Smörgås', 'naïve', 'Привет', 'мир']);
  assert.deepEqual(parts('ok 👩‍👩‍👧 done'), ['ok', '👩‍👩‍👧', 'done']);
  assert.deepEqual(parts(' \n\t '), []);
  assert.deepEqual(parts(''), []);
  // A browser without the segmenter.
  assert.deepEqual(parts('Well (so to say), it ended.', null), ['Well', '(so', 'to', 'say),', 'it', 'ended.']);
});

test('scripts without spaces', () => {
  for (const text of ['私は学生です。', '我们今天去学校。', 'ภาษาไทยไม่มีช่องว่าง']) {
    const found = parts(text);
    assert.ok(found.length > 1, text);
    assert.equal(found.join(''), text);
  }
  assert.ok(parts('私は学生です。').at(-1).endsWith('。'));
  assert.ok(parts('彼は「本」と言った').includes('「本」'));
});

const TEXT = 'One two, three four.Next block here.';
const flat = { text: TEXT, breaks: [20] };
const words = new Words(flat);
const all = { start: 0, end: TEXT.length };
const span = (from, to) => ({ start: TEXT.indexOf(from), end: TEXT.indexOf(to) + to.length });

test('a pulled side goes to the nearest word', () => {
  const s = span('two,', 'three');
  const end = (at, room = all) => TEXT.slice(s.start, words.nearest(at, 'end', s, room));
  assert.equal(end(15), 'two, three');
  assert.equal(end(18), 'two, three four.');
  assert.equal(end(21), 'two, three four.');
  assert.equal(end(23), 'two, three four.Next');
  assert.equal(end(999), TEXT.slice(4));
  // Not past the other side: the first word stays.
  assert.equal(end(0), 'two,');
  const start = (at, room = all) => TEXT.slice(words.nearest(at, 'start', s, room), s.end);
  assert.equal(start(1), 'One two, three');
  assert.equal(start(-5), 'One two, three');
  assert.equal(start(8), 'three');
  assert.equal(start(999), 'three');
});

test('it stops at another highlight', () => {
  const s = span('two,', 'two,');
  // The next highlight begins inside of "three".
  const room = { start: 0, end: 11 };
  assert.equal(TEXT.slice(s.start, words.nearest(30, 'end', s, room)), 'two, th');
  assert.equal(words.step('end', 1, { ...s, end: 11 }, room), 11);
  assert.deepEqual(roomFor({ start: 10, end: 20 }, [{ start: 0, end: 5 }, { start: 7, end: 10 }, { start: 25, end: 30 }, { start: 22, end: 22 }, { start: 15, end: 40 }], 50), { start: 10, end: 25 });
  assert.deepEqual(roomFor({ start: 10, end: 20 }, [], 50), { start: 0, end: 50 });
});

test('the keys go by a word', () => {
  let s = span('two,', 'two,');
  const seen = [];
  for (const [side, by] of [['end', 1], ['end', 1], ['end', 1], ['end', -1], ['start', -1], ['start', -1], ['start', 1], ['start', 1], ['start', 1], ['start', 1], ['end', -1]]) {
    s = { ...s, [side]: words.step(side, by, s, all) };
    seen.push(TEXT.slice(s.start, s.end));
  }
  assert.deepEqual(seen, ['two, three', 'two, three four.', 'two, three four.Next', 'two, three four.', 'One two, three four.', 'One two, three four.', 'two, three four.', 'three four.', 'four.', 'four.', 'four.']);
  // From the middle of a word, where the mouse left it.
  assert.equal(words.step('end', 1, { start: 0, end: 1 }, all), 3);
  assert.equal(words.step('start', 1, { start: 1, end: 14 }, all), 4);
});

test('a side that goes by characters', () => {
  const s = { start: 4, end: 14 };
  assert.deepEqual([words.exact(6, 'start', s, all), words.exact(8, 'start', s, all), words.exact(99, 'start', s, all)], [6, 9, 13]);
  assert.deepEqual([words.exact(6, 'end', s, all), words.exact(9, 'end', s, all), words.exact(0, 'end', s, all)], [6, 8, 5]);
  const smile = new Words({ text: 'a 😀 b', breaks: [] });
  assert.deepEqual([smile.exact(3, 'end', { start: 0, end: 6 }, { start: 0, end: 6 }), smile.exact(3, 'start', { start: 0, end: 6 }, { start: 0, end: 6 })], [4, 2]);
});

test('random moves keep the order, the room and a part of a word', () => {
  let n = 7;
  const next = (max) => (n = (n * 48271) % 2147483647) % max;
  for (let i = 0; i < 5000; i++) {
    const text = Array.from({ length: 3 + next(40) }, () => ['a', 'b', ' ', ',', '.', '(', '\n', '語', '😀', 'e\u0301', '\u0301', '👩‍👩‍👧', '\ud83d'][next(13)]).join('');
    const breaks = [...new Set(Array.from({ length: next(4) }, () => next(text.length + 1)))].sort((a, b) => a - b);
    const w = new Words({ text, breaks });
    const start = next(text.length);
    const s = { start, end: start + 1 + next(text.length - start) };
    const room = { start: next(s.start + 1), end: s.end + next(text.length - s.end + 1) };
    for (const side of ['start', 'end']) {
      for (const to of [w.nearest(next(text.length + 1), side, s, room), w.step(side, next(2) ? 1 : -1, s, room), w.exact(next(text.length + 1), side, s, room)]) {
        const r = { ...s, [side]: to };
        assert.ok(r.start < r.end && r.start >= room.start && r.end <= room.end, JSON.stringify([text, breaks, s, room, side, to]));
      }
      // By characters: never in the middle of one, unless the room ends there.
      const to = w.exact(next(text.length + 1), side, s, room);
      const [from, until] = [breaks.filter((b) => b <= to).at(-1) ?? 0, breaks.find((b) => b > to) ?? text.length];
      const c = characterAt(text.slice(from, until), to - from);
      assert.ok(to === room[side] || c.start === c.end, JSON.stringify([text, breaks, s, room, side, to]));
    }
  }
});

test('the character around a place', () => {
  const at = (...args) => {
    const { start, end } = characterAt(...args);
    return [start, end];
  };
  assert.deepEqual([at('ae\u0301b', 2), at('ae\u0301b', 1)], [[1, 3], [1, 1]]);
  assert.deepEqual(at('👩‍👩‍👧x', 4), [0, 8]);
  assert.deepEqual([at('ab', 0), at('ab', 2)], [[0, 0], [2, 2]]);
  // A browser without the segmenter.
  assert.deepEqual([at('a😀b', 2, null), at('ae\u0301b', 2, null)], [[1, 3], [2, 2]]);
  const w = new Words({ text: 'ae\u0301b c', breaks: [] });
  const [s, room] = [{ start: 0, end: 4 }, { start: 0, end: 6 }];
  assert.deepEqual([w.exact(2, 'end', s, room), w.exact(2, 'start', s, room)], [3, 1]);
});
