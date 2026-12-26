import assert from 'node:assert/strict';
import { test } from 'node:test';
import { anchorAt, elementAt, topOfAnchor } from '../src/lib/anchor.ts';
import { atTheEnd, placeAfterAnswer, placeOf, readUpTo, screenOf, STAY, topOf, visit, placeToSave } from '../src/lib/place.ts';

/** Goes through scrolls (`[time in seconds, place]`), and says how far the user read at the end. One screen is 5 %. */
function read(steps, end) {
  let visits = [];
  for (const [at, place] of steps) visits = visit(visits, place, at * 1000);
  return readUpTo(visits, 0.05, end * 1000);
}

test('only where the user stayed is read', () => {
  assert.equal(read([], 100), null, 'nobody scrolled by hand');
  assert.equal(read([[0, 0.2]], 4.9), null);
  assert.equal(read([[0, 0.2]], 5), 0.2);
  assert.equal(read([[0, 0.2], [60, 1]], 60.1), null, 'the end, and closed at once');
  assert.equal(read([[0, 0.98], [60, 1]], 60.1), 0.98, 'the end is less than a screen away, and closed at once');
  assert.equal(read([[0, 0.2], [60, 1]], 65), 1, 'stayed at the end');
  assert.equal(read([[0, 0.2], [60, 1], [62, 0.2]], 66), null, 'a look at the end and back');
  assert.equal(read([[0, 0.2], [60, 1], [62, 0.2]], 67), 0.2);
});

test('who reads on reads', () => {
  // A line at a time, never 5 seconds without a scroll: one screen in 25 seconds.
  const slow = Array.from({ length: 101 }, (_, i) => [i, 0.2 + i * 0.002]);
  assert.ok(Math.abs(read(slow, 100) - 0.39) < 1e-9);
  // Page by page, a minute each.
  assert.equal(read([[0, 0.2], [60, 0.245], [120, 0.29]], 121), 0.245);
  assert.equal(read([[0, 0.2], [60, 0.245], [120, 0.29]], 125), 0.29);
  // Through all of it in 20 seconds.
  const fast = Array.from({ length: 201 }, (_, i) => [i / 10, i / 200]);
  for (let i = 1; i < fast.length; i++) assert.equal(read(fast.slice(0, i + 1), fast[i][0]), null);
});

/** As the reader does it: what was read until then is noted before each scroll. Closes right after the last one. */
function readOnTheWay(steps, screen = 0.05, before = 0) {
  let visits = [];
  let far = before;
  const note = (now) => {
    const stayed = readUpTo(visits, screen, now);
    far = Math.max(far, stayed ?? 0);
    if (atTheEnd(visits, far, screen)) far = 1;
  };
  for (const [at, place] of steps) {
    note(at * 1000);
    visits = visit(visits, place, at * 1000);
  }
  note(steps.at(-1)[0] * 1000 + 100);
  return far;
}
const steps = (count, seconds, by, from = 0) => Array.from({ length: count }, (_, i) => [i * seconds, from + i * by]);

test('reading without a pause is noted on the way', () => {
  // Page Down, which goes on by 0.9 of a screen, every 4 and every 2.5 seconds.
  assert.ok(readOnTheWay(steps(11, 4, 0.045)) >= 0.36 - 1e-9);
  assert.ok(readOnTheWay(steps(11, 2.5, 0.045)) >= 0.36 - 1e-9);
  // An arrow key that is held: 30 steps in a second for a minute, one screen in 6 seconds.
  const held = steps(1800, 1 / 30, 0.05 / 180);
  assert.ok(readOnTheWay(held) > held.at(-1)[1] - 0.05);
  // Faster than a screen in 5 seconds, nobody reads.
  assert.equal(readOnTheWay(steps(300, 1 / 30, 0.05 / 60)), 0);
  // End, and closed at once: what was read before it stays.
  assert.ok(Math.abs(readOnTheWay([...steps(11, 4, 0.045), [44, 1]]) - 0.45) < 0.05);
  assert.ok(readOnTheWay([...steps(11, 4, 0.045), [44, 1]]) < 0.5);
});

test('the end is read when nothing else was left', () => {
  // 1.5 screens: the text scrolls by half a screen.
  assert.equal(readOnTheWay([[0, 0.4], [0.2, 1]], 1), 1);
  assert.equal(readOnTheWay([[0, 0.4]], 1), 0, 'not at the end yet');
  assert.equal(readOnTheWay([[0, 1]], 0.05, 0.96), 1, 'read up to the last screen before');
  assert.equal(readOnTheWay([[0, 1]], 0.05, 0.9), 0.9);
});

/** An article: `[top, bottom, parent]` for each element. */
const boxes = (list) => [list.map((e) => e[2] ?? -1), (i) => ({ top: list[i][0], bottom: list[i][1] })];

test('the place hangs on the innermost element', () => {
  // A list item of 3000 px with three paragraphs, and a paragraph after it.
  const list = [[0, 90], [100, 3100], [100, 900, 1], [1000, 1900, 1], [2000, 3100, 1], [3200, 3300]];
  const [parents, box] = boxes(list);
  for (const from of [0, 1, 2, 3, 4, 5, 6]) {
    assert.equal(elementAt(parents, box, 1500, from), 3, String(from));
    assert.equal(elementAt(parents, box, 950, from), 3, 'between two');
    assert.equal(elementAt(parents, box, 3250, from), 5);
    assert.equal(elementAt(parents, box, 3400, from), 6, 'below the last one');
  }
  // Text without an element of its own: the item, and not a paragraph far below.
  const loose = boxes([[0, 90], [100, 3100], [2000, 3100, 1]]);
  for (const from of [0, 1, 2]) assert.equal(elementAt(...loose, 1000, from), 1, String(from));
  // An image that is not there yet has no height.
  assert.equal(elementAt(...boxes([[0, 90], [100, 100], [120, 200]]), 95), 2);
});

test('when only a height changes, not a pixel moves', () => {
  // The top of the view is 500 px into an item of 1000 px. An image of 800 px loads further down in it.
  const anchor = anchorAt(0, { top: 100, bottom: 1100 }, 600, [{ top: 900, missing: 400 }]);
  assert.equal(topOfAnchor(anchor, { top: 100, bottom: 1900 }, false), 600);
  assert.equal(topOfAnchor(anchor, { top: 100, bottom: 1900 }, true), 1000, 'the fraction is only for new lines');
  // An image above all of it.
  assert.equal(topOfAnchor(anchor, { top: 900, bottom: 1900 }, false), 1400);
  // An image that is still to come between the two: only the browser knows what is at the top.
  assert.equal(topOfAnchor(anchorAt(0, { top: 100, bottom: 1100 }, 600, [{ top: 300, missing: 400 }]), { top: 100, bottom: 1500 }, false), null);
  const below = anchorAt(0, { top: 700, bottom: 1100 }, 600, []);
  assert.equal(topOfAnchor(below, { top: 750, bottom: 1500 }, false), 650);
  assert.equal(topOfAnchor(below, { top: 750, bottom: 1500 }, true), 650);
  assert.equal(topOfAnchor(anchorAt(0, { top: 700, bottom: 1100 }, 600, [{ top: 650, missing: 400 }]), { top: 1100, bottom: 1500 }, false), null);
});

test('old visits go, and that changes nothing', () => {
  let visits = [];
  for (let i = 0; i < 1000; i++) visits = visit(visits, i / 1000, i * 100);
  assert.ok(visits.length <= STAY / 100 + 2, String(visits.length));
  assert.ok(readUpTo(visits, 0.06, 99_900) > 0.94);
});

test('the place after an answer of the server', () => {
  const item = (full_text) => ({ category: 'rss', full_text });
  const at = (moved, summary, same) => ({ moved, summary, same });
  // The full article came in the place of the text of the feed.
  assert.equal(placeAfterAnswer(at(true, true, false), item('done')), 'screen', 'the fraction was one of the old text');
  assert.equal(placeAfterAnswer(at(false, true, false), item('done')), 'server');
  assert.equal(placeAfterAnswer(at(true, true, false), item('pending')), 'keep');
  assert.equal(placeAfterAnswer(at(true, false, false), item('done')), 'keep', 'it was the full article before');
  const article = { category: 'article', full_text: null };
  assert.equal(placeAfterAnswer(at(true, false, true), article), 'keep');
  assert.equal(placeAfterAnswer(at(false, false, true), article), 'keep');
  assert.equal(placeAfterAnswer(at(false, false, false), article), 'server');
  assert.equal(placeAfterAnswer(at(false, false, false), { ...article, reading_progress: 0 }), 'server', 'the top is a place too');
});

test('images that are not there yet count for the place', () => {
  assert.equal(placeOf(500, 1000), 0.5);
  assert.equal(placeOf(0, 0), 1);
  assert.equal(placeOf(1200, 1000), 1);
  assert.equal(screenOf(800, 8000), 0.1);
  assert.equal(screenOf(800, 0), 1);
  // 4000 of text, and two images of 800 without a height: at 1000 and at 3000.
  const gaps = [{ top: 1000, missing: 800 }, { top: 3000, missing: 800 }];
  assert.equal(placeOf(900, 4000, gaps), 900 / 5600);
  assert.equal(placeOf(2000, 4000, gaps), 2800 / 5600);
  assert.equal(placeOf(4000, 4000, gaps), 1);
  assert.equal(screenOf(560, 4000, gaps), 0.1);
  for (const top of [0, 500, 1500, 2500, 3500, 4000]) assert.ok(Math.abs(topOf(placeOf(top, 4000, gaps), 4000, gaps) - top) < 1e-6, String(top));
  assert.equal(topOf(1400 / 5600, 4000, gaps), 1000, 'a place in an image is where the image will be');
  assert.equal(topOf(0.5, 1000), 500);
});

test('a look at a highlight does not take the place back', () => {
  // No look, a finished document, a place before the stored one, and one after it.
  assert.deepEqual([placeToSave(null, 0.2), placeToSave(1, 0.2), placeToSave(0.5, 0.2), placeToSave(0.5, 0.7), placeToSave(0, 0.3)], [0.2, 1, 0.5, 0.7, 0.3]);
});
