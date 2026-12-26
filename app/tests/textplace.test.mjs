import assert from 'node:assert/strict';
import { test } from 'node:test';
import { atTheEnd, heardPlace, runFrom, spokenPlace } from '../src/lib/place.ts';
import { FINISHED } from '../src/lib/pages.ts';
import { mapOf, mostlyEmpty, screenInPages, toPages, toText } from '../src/lib/textplace.ts';

const near = (a, b, by = 1e-9) => assert.ok(Math.abs(a - b) <= by, `${a} is not ${b}`);
const mark = (page, top, height = 800) => ({ page, top, height });

test('the same page, and the same part of its text', () => {
  // 4 pages. The third one has little text.
  const map = mapOf([mark(1, 100), mark(2, 1000), mark(3, 2000), mark(4, 2100)], 4000);
  near(toPages(map, 1000 / 4000), 0.25);
  near(toPages(map, 1500 / 4000), 0.375);
  near(toPages(map, 2050 / 4000), 0.625);
  near(toText(map, 0.875), (2100 + 950) / 4000);
  // The ends are the ends in both.
  for (const f of [0, 1]) near(toPages(map, f), f), near(toText(map, f), f);
});

test('pages of another size count with their height', () => {
  const map = mapOf([mark(1, 0, 400), mark(2, 500, 1200)], 1000);
  near(toPages(map, 0.5), 0.25);
  // A page whose height nobody knows is like the others.
  const some = mapOf([mark(1, 0, 400), mark(2, 500, 0)], 1000);
  near(toPages(some, 0.5), 0.5);
});

test('there and back is the same page', () => {
  let seed = 5;
  const random = () => (seed = (seed * 16807) % 2147483647) / 2147483647;
  for (let round = 0; round < 200; round++) {
    const count = 1 + Math.floor(random() * 40);
    let top = 50;
    const marks = Array.from({ length: count }, (_, i) => mark(i + 1, (top += random() < 0.2 ? 0 : 20 + random() * 2000), 500 + random() * 900));
    const map = mapOf(marks, top + 300);
    let last = -1;
    for (let t = 0; t <= 1; t += 0.01) {
      const f = toPages(map, t);
      assert.ok(f >= last && f >= 0 && f <= 1);
      last = f;
      // From the text to the pages and back is the same place, also beside a page without text.
      near(toText(map, f), t, 1e-6);
    }
    const all = marks.reduce((sum, m) => sum + m.height, 0);
    const pageOf = (f) => {
      let sum = 0;
      return marks.findIndex((m) => (sum += m.height / all) > f + 1e-9);
    };
    for (let f = 0; f < 1; f += 0.013) {
      const page = pageOf(f);
      // A page without text goes to the next one that has some.
      let to = page;
      while (to + 1 < count && marks[to + 1].top === marks[to].top) to++;
      const back = pageOf(toPages(map, toText(map, f)));
      assert.ok(back >= page && back <= to, `${page} ${back} ${to}`);
    }
  }
});

test('a text that is cut', () => {
  // Of 10 pages, the text has two, and then the mark that says how many there are.
  const last = (page, top) => ({ ...mark(page, top), last: true });
  const map = mapOf([mark(1, 0), mark(2, 500), last(10, 990)], 1000);
  near(toPages(map, 0.5), 0.1);
  // Its end is where the third page begins, in both directions.
  near(map.end, 0.2);
  near(toPages(map, 1), 0.2);
  for (const f of [0.2, 0.7, 1]) near(toText(map, f), 1);
  // Reading and hearing it to its end is not the end of the PDF.
  const way = { max: 200, height: 800, stored: (p) => toPages(map, p), end: map.end };
  near(heardPlace({ start: 0, ms: 6000 }, 990, true, 0, way), 0.2);
  const visits = [{ place: map.end, at: 0 }];
  assert.equal(atTheEnd(visits, 0.1, 0.12, map.end), true);
  assert.equal(atTheEnd(visits, 0.1, 0.12), false);
  assert.equal(atTheEnd(visits, 0.01, 0.12, map.end), false);
  // Cut on the last page, and still not finished.
  const almost = mapOf([mark(1, 0), mark(2, 500), last(2, 990)], 1000);
  assert.ok(almost.end < FINISHED && almost.end > 0.9);
  near(toPages(almost, 1), almost.end);
  // A PDF whose text is all here ends at its end.
  assert.equal(mapOf([mark(1, 0), mark(2, 500)], 1000).end, 1);
});

test('a PDF that is mostly a scan', () => {
  const page = (n, empty) => `<span data-page="${n}" data-height="800"${empty ? ' data-empty="1"' : ''}></span>`;
  assert.equal(mostlyEmpty(page(1) + '<p>x</p>' + page(2, true) + page(3, true)), true);
  assert.equal(mostlyEmpty(page(1) + '<p>data-empty="1"</p>' + page(2, true)), false);
  assert.equal(mostlyEmpty(''), false);
});

test('without marks there is no map', () => {
  assert.equal(mapOf([], 1000), null);
  assert.equal(mapOf([mark(1, 0)], 0), null);
  assert.equal(toPages(null, 0.3), 0.3);
  assert.equal(screenInPages(null, 0.3, 0.1), 0.1);
});

test('one screen of the text', () => {
  const map = mapOf([mark(1, 0), mark(2, 900)], 1000);
  near(screenInPages(map, 0, 0.09), 0.05);
  // The last screen, although nothing is below it.
  near(screenInPages(map, 1, 0.1), 0.5);
  near(screenInPages(map, 0.2, 1), 1);
});

test('listening in the text of a PDF', () => {
  const map = mapOf([mark(1, 0), mark(2, 3000)], 4000);
  const way = { max: 3200, height: 800, stored: (p) => toPages(map, p) };
  near(spokenPlace(1600, way), toPages(map, 0.5));
  const run = { ...runFrom(1600, way), ms: 6000 };
  near(run.start, toPages(map, 0.5));
  near(heardPlace(run, 2400, false, run.start, way), 0.5);
  assert.equal(heardPlace(run, 2400, false, 0, way), null);
  assert.equal(heardPlace(run, 3990, true, run.start, way), 1);
});
