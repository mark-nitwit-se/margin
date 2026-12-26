import assert from 'node:assert/strict';
import { test } from 'node:test';
import { between, clickEdge, edgeAt, fits, flowAt, linesOf, nextLayout, pageAt, pageAtMiddle, pageCount, pressEdge, reachesLast, pageTops, perPage, readLayoutSetting, sheetOf, swipeOf, unread, wheelPixels, wheelTurn } from '../src/lib/pages.ts';
import { FAR, farOf, placeOf, readPage, renew, screenOf, STAY, topOf, visit } from '../src/lib/place.ts';
import { eventKey, findAction, isFindKey, isPrintKey, readRangeKey, resolveKeys } from '../src/lib/shortcuts.ts';

const view = (width, height = 800) => ({ width, height });

test('the sizes of a page', () => {
  for (const [layout, width, columns] of [['paged', 1400, 1], ['columns', 1400, 2], ['columns', 900, 2], ['columns', 899, 1], ['columns', 375, 1], ['paged', 320, 1]]) {
    const s = sheetOf(layout, view(width), 616);
    assert.equal(s.columns, columns, `${layout} ${width}`);
    // The view moves by its own width, so the columns with their spaces are as wide.
    assert.equal(s.columns * (s.width + s.gap), width);
    assert.ok(s.width <= 616 && s.gap >= 36);
    assert.ok(s.height > 0 && s.above + s.height <= 800);
  }
  assert.equal(readLayoutSetting('grid'), 'scroll');
  assert.equal(nextLayout(nextLayout(nextLayout('scroll'))), 'scroll');
});

test('a point in the columns and its position in the flow', () => {
  const s = sheetOf('columns', view(1000), 616);
  assert.equal(flowAt(20, s.above + 10, s), 10);
  assert.equal(flowAt(520, s.above + 10, s), s.height + 10);
  assert.equal(flowAt(1020, s.above + 10, s), 2 * s.height + 10);
  assert.equal(flowAt(20, s.above - 5, s), 0);
});

/** An article of paragraphs. In the columns each line is a little narrower, so the text is longer there. */
function article(sheet, heights, longer = 1.2) {
  const [flow, text] = [[], []];
  let [x, y] = [0, 0];
  for (const h of heights) {
    flow.push({ top: x, bottom: x + h * longer });
    text.push({ top: y, bottom: y + h });
    x += h * longer + 20;
    y += h + 20;
  }
  const end = { flow: x - 20, text: y - 20 };
  const lines = linesOf(flow, text, end);
  const pages = pageCount(end.flow, sheet);
  return { flow, text, end, lines, pages, tops: pageTops(pages, lines, sheet) };
}
const heights = Array.from({ length: 60 }, (_, i) => 80 + ((i * 137) % 400));

test('the page of a place, and the place of a page', () => {
  for (const [layout, width] of [['paged', 1000], ['columns', 1000], ['paged', 375]]) {
    const sheet = sheetOf(layout, view(width), 616);
    const { flow, text, end, lines, pages, tops } = article(sheet, heights);
    const way = end.text - 500;
    for (let i = 0; i < pages; i++) {
      assert.equal(pageAt(tops[i], pages, lines, sheet), i, `${layout} ${i}`);
      // The same after the server had it as a fraction.
      if (i < pages - 1) assert.equal(pageAt(topOf(placeOf(tops[i], way), way), pages, lines, sheet), i);
      if (i) assert.ok(tops[i] > tops[i - 1]);
    }
    // A paragraph at the top of the scroll layout is on the page that opens for it.
    text.forEach((box, n) => {
      const page = pageAt(box.top, pages, lines, sheet);
      const from = page * perPage(sheet);
      assert.ok(flow[n].top >= from - 3 && flow[n].top < from + perPage(sheet), `${layout} paragraph ${n}`);
    });
    // And the first paragraph of a page is within one screen in the scroll layout.
    tops.forEach((top, i) => {
      const n = flow.findIndex((b) => b.bottom > i * perPage(sheet) + 1);
      assert.ok(text[n].top <= top + 21 && text[n].bottom >= top - 1, `${layout} page ${i}`);
    });
  }
});

test('one long paragraph, no paragraph, and what is hidden', () => {
  const sheet = sheetOf('paged', view(700), 600);
  const long = linesOf([{ top: 0, bottom: 9000 }], [{ top: 0, bottom: 6000 }], { flow: 9000, text: 6000 });
  assert.equal(between(long.flow, long.text, 4500), 3000);
  const bare = linesOf([], [], { flow: 9000, text: 6000 });
  assert.equal(between(bare.text, bare.flow, 3000), 4500);
  // An image that is not there yet has no height, and says nothing.
  const none = { top: 0, bottom: 0 };
  assert.deepEqual(linesOf([none], [none], { flow: 900, text: 600 }), { flow: [0, 900], text: [0, 600] });
  assert.equal(pageCount(0, sheet), 1);
  assert.equal(pageCount(perPage(sheet), sheet), 1);
  assert.equal(pageCount(perPage(sheet) + 30, sheet), 2);
  // The cells of a row are beside each other.
  const row = linesOf([{ top: 0, bottom: 50 }, { top: 0, bottom: 30 }], [{ top: 0, bottom: 40 }, { top: 0, bottom: 45 }], { flow: 60, text: 60 });
  assert.deepEqual([...row.text].sort((a, b) => a - b), row.text);
});

/** Turns through pages of a text of `count` pages as the reader does. Each step is the seconds on a page and the page after it. */
function read(count, steps, before = 0) {
  const start = (i) => i / (count - 0.4);
  const end = (i) => (i >= count - 1 ? 1 : start(i + 1));
  let [far, now] = [before, 0];
  let visits = visit([], 0, 0, end(0));
  const note = () => (far = Math.max(far, readPage(visits, now) ?? 0));
  for (const [seconds, page] of steps) {
    now += seconds * 1000;
    note();
    visits = visit(visits, start(page), now, end(page));
  }
  note();
  return Math.round(far * (count - 0.4) * 1000) / 1000;
}

test('a page is read after 5 seconds, up to its end', () => {
  // The result is in pages: 3 means that the fourth page is the next one to read.
  assert.equal(read(20, [[6, 1], [6, 2], [6, 3]]), 3);
  assert.equal(read(20, [[0.5, 1], [0.5, 2], [0.5, 3], [0.5, 4]]), 0, 'only paging through');
  assert.equal(read(20, [[6, 1], [1, 2], [6, 3]]), 3, 'a page with one image, between two that were read');
  assert.equal(read(20, [[0.5, 9], [6, 10]]), 10, 'the user stays further on');
  assert.equal(read(20, [[6, 1], [1, 0], [6, 1]], 7 / 19.6), 7, 'back');
  assert.equal(readPage(visit([], 0, 0, 0.1), STAY - 1), null);
  assert.equal(readPage([], 9000), null);
  assert.equal(readPage(visit([], 0.5, 0), 9000), null, 'a visit of the scroll layout');
});

test('the last page is read after 5 seconds too', () => {
  assert.equal(read(3, [[6, 1], [6, 2]]), 2, 'it was only reached');
  assert.equal(read(3, [[6, 1], [6, 2], [6, 2]]), 2.6);
  assert.equal(read(3, [[4, 0]]), 0);
  // A document that opened on its last page, or that has one page only: nobody turns away from it.
  assert.equal(readPage(visit([], 0.9, 0, 1), STAY - 1), null);
  assert.equal(readPage(visit([], 0.9, 0, 1), STAY), 1);
  assert.equal(readPage(visit([], 0, 0, 1), STAY), 1);
  assert.ok(read(20, [[0.5, 19]]) < 1, 'the End key');
  assert.equal(read(20, [[0.5, 19], [6, 19]]), 19.6, 'the user stays there');
});

/** The pages that a list of `[milliseconds since the last event, delta]` turns. */
function roll(events) {
  let [wheel, now, turns] = [null, 1000, []];
  for (const [wait, delta] of events) {
    now += wait;
    const next = wheelTurn(wheel, delta, now);
    wheel = next.wheel;
    if (next.turn) turns.push(next.turn);
  }
  return turns;
}
const swipe = (peak, sign = 1) => [...[4, 12, 30, 60].map((d) => [16, sign * Math.min(d, peak)]), ...Array.from({ length: 60 }, (_, i) => [16, sign * Math.max(1, peak * 0.93 ** i)])];

test('one page for one gesture of the wheel', () => {
  assert.deepEqual(roll(swipe(120)), [1]);
  assert.deepEqual(roll(swipe(120, -1)), [-1]);
  assert.deepEqual(roll(Array.from({ length: 150 }, (_, i) => [16, 40 + (i % 7)])), [1], 'a long push');
  assert.deepEqual(roll([[0, 100]]), [1], 'one click of a mouse wheel');
  assert.deepEqual(roll([[0, 100], [300, 100], [300, 100]]), [1, 1, 1], 'three clicks');
  assert.deepEqual(roll([[0, 100], [60, 100], [60, 100]]), [1], 'three fast ones');
  assert.deepEqual(roll([...swipe(120), ...swipe(120)]), [1, 1], 'a second push while the first runs out');
  assert.deepEqual(roll([...swipe(120), ...swipe(120, -1)]), [1, -1], 'back at once');
  assert.deepEqual(roll([[0, 3], [16, 5], [16, 4]]), [], 'a finger that only rests');
  assert.equal(wheelPixels({ deltaX: 0, deltaY: 3, deltaMode: 1 }), 48);
  assert.equal(wheelPixels({ deltaX: -90, deltaY: 3, deltaMode: 0 }), -90);
});

test('the edges, and a finger', () => {
  assert.deepEqual([0, 149, 151, 500, 849, 851, 1000].map((x) => edgeAt(x, 1000)), [-1, -1, 0, 0, 0, 1, 1]);
  assert.equal(swipeOf(-80, 10, 200), 1);
  assert.equal(swipeOf(80, -10, 200), -1);
  assert.equal(swipeOf(-30, 0, 200), 0);
  assert.equal(swipeOf(-80, 70, 200), 0, 'more down than across');
  assert.equal(swipeOf(-80, 0, 1500), 0);
});

test('the keys that turn a page', () => {
  const press = (key, more = {}) => findAction({ key, shiftKey: false, altKey: false, ctrlKey: false, metaKey: false, isComposing: false, ...more }, 'reading', resolveKeys({}));
  assert.equal(press(' '), 'reading.nextPage');
  assert.equal(press(' ', { shiftKey: true }), 'reading.previousPage');
  assert.equal(press('ArrowLeft'), 'reading.previousPage');
  assert.equal(press('End'), 'reading.lastPage');
  assert.equal(press('v'), 'reading.layout');
  assert.equal(press('ArrowRight', { metaKey: true }), null);
  assert.equal(eventKey({ key: ' ', shiftKey: true }), 'shift+ ');
});

test('a wider view is no turn, and the middle of the view says which page it is', () => {
  const sheet = sheetOf('paged', view(700), 616);
  assert.ok(fits(sheet, view(700)));
  // On the last of 10 pages, a wider view cannot scroll as far, so the browser moves it. The pages are for the old width then.
  const wide = 1000;
  const clamped = 10 * 700 - wide;
  assert.ok(clamped < 9 * 700 && !fits(sheet, view(wide)));
  assert.ok(!fits(sheet, view(700, 500)));
  assert.equal(pageAtMiddle(3 * 700 + 200, 10, sheet), 3);
  assert.equal(pageAtMiddle(3 * 700 + 400, 10, sheet), 4);
  assert.equal(pageAtMiddle(3 * 700 - 200, 10, sheet), 3);
  assert.equal(pageAtMiddle(99_999, 10, sheet), 9);
  assert.equal(pageAtMiddle(-50, 10, sheet), 0);
});

test('the last page is not the end until it is read', () => {
  const sheet = sheetOf('paged', view(700), 616);
  for (const count of [3, 5, 20, 60]) {
    const { lines, pages, end, tops } = article(sheet, heights.slice(0, count));
    const way = end.text - 800;
    const place = unread(placeOf(tops.at(-1), way), pages);
    // "Continue reading" has what is below 0.98.
    assert.ok(pages <= 50 && place < 0.98, `${count}`);
    // The next open is less than one page before the place that the scroll layout could show.
    const back = pageAt(way, pages, lines, sheet) - pageAt(topOf(place, way), pages, lines, sheet);
    assert.ok(back <= 1, `${count}: ${back}`);
  }
  assert.equal(unread(0.5, 5), 0.5);
  assert.equal(unread(1, 5), 0.979);
  assert.equal(unread(0.99, 160), 0.99, 'a long text keeps the true place');
  assert.equal(unread(1, 160), 0.999);
});

test('new pages while the user is on one', () => {
  // A short text whose images are not there yet has one page, and nobody knows its end. It has 9 elements.
  const one = visit([], 0, 0, 0, 9);
  assert.equal(readPage(one, STAY + 1000), 0);
  // Then there are five pages, with less of the text on each. What is on the first one was there all the time.
  const five = renew(one, 0, 0.2, 2.5, 3000);
  assert.deepEqual(five, [{ place: 0, at: 0, end: 0.2, upTo: 2.5 }]);
  assert.equal(readPage(five, STAY - 1), null);
  assert.equal(readPage(five, STAY), 0.2);
  // An image further on is less high than it seemed. The page has another number, and the same text.
  assert.deepEqual(renew(five, 0, 0.3, 2.5, 3000), [{ place: 0, at: 0, end: 0.3, upTo: 2.5 }]);
  // A wider view has more text on the page, so its time starts again.
  assert.deepEqual(renew(five, 0, 0.3, 3.5, 3000), [{ place: 0, at: 3000, end: 0.3, upTo: 3.5 }]);
  // The images did not come, and one page is all.
  assert.equal(readPage(renew(one, 0, 1, 9, 10_000), 10_000), 1);
  // The last page became the third of five.
  const third = renew(visit([], 0.8, 1000, 1, 9), 0.4, 0.6, 6, 3000);
  assert.equal(readPage(third, 1000 + STAY - 1), null);
  assert.equal(readPage(third, 1000 + STAY), 0.6);
  // The full article came: nothing was visited in it, and the visits of the scroll layout have no page.
  assert.deepEqual(renew([], 0, 1, 9, 0), []);
  const scroll = visit([], 0.5, 0);
  assert.equal(renew(scroll, 0.1, 0.2, 3, 9), scroll);
});

test('the furthest place is on the last page', () => {
  // The end of page 9 of 10 is the beginning of the last one.
  const starts = Array.from({ length: 10 }, (_, i) => i / 9.4);
  assert.ok(reachesLast(starts[9], starts));
  assert.ok(reachesLast(1, starts));
  assert.ok(!reachesLast(starts[9] - 0.01, starts));
  // The last page begins behind the end of the scroll layout, so its place is 1, and the end of the page before is saved as 0.999.
  const short = [0, 0.4, 0.8, 1];
  assert.ok(reachesLast(0.999, short));
  assert.ok(!reachesLast(0.979, short), 'that page itself');
  assert.ok(reachesLast(0, [0]), 'one page');
});

/** Clicks at the right edge, at these times in milliseconds. Gives the pages turned, and how many presses could select something. */
function clicking(times) {
  let [clicks, turned, selects, last, detail] = [{ turned: -Infinity, row: false }, 0, 0, -Infinity, 0];
  for (const at of times) {
    // The browser counts clicks at one spot in a row.
    detail = at - last < 500 ? detail + 1 : 1;
    last = at;
    clicks = pressEdge(clicks, detail);
    if (detail > 1 && !clicks.row) selects++;
    const next = clickEdge(clicks, at);
    clicks = next.clicks;
    if (next.turns) turned++;
  }
  return [turned, selects];
}

test('clicks at the edge', () => {
  assert.deepEqual(clicking([0, 300, 600]), [3, 0]);
  assert.deepEqual(clicking([0, 350, 700, 1050, 1400]), [5, 0]);
  assert.deepEqual(clicking([0, 120]), [1, 0], 'a double click');
  assert.deepEqual(clicking([0, 120, 240, 360]), [2, 0]);
  assert.deepEqual(clicking([0, 900, 1800]), [3, 0]);
  // A double click in the middle of the text after a turn selects a word.
  const after = pressEdge(clickEdge({ turned: -Infinity, row: false }, 0).clicks, 1);
  assert.equal(pressEdge(after, 2).row, false);
});

test('how far the furthest place must be for its button', () => {
  // An article of this many screens.
  const far = (screens) => farOf(screenOf(800, 800 * (screens - 1)));
  assert.equal(far(1), 0.25);
  assert.equal(far(2), 0.25);
  assert.equal(far(4), 0.25);
  assert.ok(Math.abs(far(11) - 0.12) < 1e-9);
  assert.ok(far(40) > FAR && far(40) < 0.031);
  assert.equal(far(200), FAR);
  assert.equal(farOf(null), FAR, 'a PDF');
});

test('the keys for find and print are those of the system', () => {
  const press = (key, more = {}) => ({ key, shiftKey: false, altKey: false, ctrlKey: false, metaKey: false, isComposing: false, ...more });
  for (const [is, key] of [[isFindKey, 'f'], [isPrintKey, 'p']]) {
    assert.ok(is(press(key, { metaKey: true }), true));
    assert.ok(!is(press(key, { ctrlKey: true }), true), 'moves the caret on a Mac');
    assert.ok(is(press(key, { ctrlKey: true }), false));
    assert.ok(!is(press(key, { metaKey: true }), false));
    assert.ok(!is(press(key, { metaKey: true, ctrlKey: true }), true));
    assert.ok(!is(press(key, { ctrlKey: true, shiftKey: true }), false));
  }
});

test('the keys that move an end of a highlight', () => {
  const key = (key, more = {}) => readRangeKey({ key, code: key, ctrlKey: false, metaKey: false, altKey: false, shiftKey: true, isComposing: false, ...more });
  assert.deepEqual([key('ArrowRight'), key('ArrowLeft')], [{ side: 'end', by: 1 }, { side: 'end', by: -1 }]);
  assert.deepEqual([key('ArrowRight', { altKey: true }), key('ArrowLeft', { altKey: true })], [{ side: 'start', by: 1 }, { side: 'start', by: -1 }]);
  for (const none of [key('ArrowRight', { shiftKey: false }), key('ArrowRight', { metaKey: true }), key('ArrowRight', { ctrlKey: true }), key('ArrowDown'), key('L')]) assert.equal(none, null);
});
