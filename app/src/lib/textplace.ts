import { between, FINISHED } from './pages.ts';

/**
 * A PDF has one place for both of its views, and what is stored is always that of its pages: `f` is the point at that part of the height
 * of all pages together. The text view shows the same point: the same page, and the same part of the text of that page.
 *
 * The text has a mark where each page begins (`reflow.rs`). Between two marks both views go on evenly. A page without text, such as a
 * photo, has no height in the text, so its place there is where the next page begins.
 *
 * A text that was too long has only the first pages, and then a last mark with the number of the last page. Its end is where the first
 * page without its text begins, and never the end of the document: who has read it all has not read the PDF.
 */

/** A mark, in the order of the text: the page from 1, its height in points (0 if it is not known), and where it is in the text, in pixels. */
export interface PageMark {
  page: number;
  height: number;
  top: number;
  /** The text ends here before the PDF does, which has `page` pages. */
  last?: boolean;
}

/** The same points in both views, as fractions that go up from 0 to 1. */
export interface PlaceMap {
  text: number[];
  pages: number[];
  /** The place where the text ends: 1, or less if it was too long. */
  end: number;
}

/** `total` is the height of all that scrolls in the text view. The last mark says how many pages there are. */
export function mapOf(marks: readonly PageMark[], total: number): PlaceMap | null {
  const count = marks.at(-1)?.page ?? 0;
  if (!count || total <= 0) return null;
  const cut = !!marks.at(-1)!.last;
  const begins = cut ? marks.slice(0, -1) : marks;
  /** The last page that has its text here. */
  const lastPage = begins.at(-1)?.page ?? 0;
  const known = marks.filter((m) => m.height > 0);
  const usual = known.length ? known.reduce((sum, m) => sum + m.height, 0) / known.length : 1;
  const map: PlaceMap = { text: [0], pages: [0], end: 1 };
  let next = 0;
  let height = 0;
  let low = 0;
  let end = 0;
  for (let page = 1; page <= count; page++) {
    while (marks[next].page < page) next++;
    const mark = marks[next];
    // The title of the document is above the first page, and belongs to it.
    if (page > 1 && page <= lastPage) {
      map.text.push((low = Math.min(1, Math.max(low, mark.top / total))));
      map.pages.push(height);
    }
    height += (mark.page === page && mark.height) || usual;
    if (page <= lastPage) end = height;
  }
  map.end = cut ? Math.min(end / height, FINISHED - 0.001) : 1;
  map.pages = map.pages.map((h) => Math.min(h / height, map.end));
  map.text.push(1);
  map.pages.push(map.end);
  return map;
}

/** From a place in the text to the one that is stored. */
export const toPages = (map: PlaceMap | null, place: number) => (map ? between(map.text, map.pages, place) : place);

/** From the stored place to the one in the text. */
export const toText = (map: PlaceMap | null, place: number) => (map ? between(map.pages, map.text, place) : place);

/** What one screen of the text is at this place of it, as a part of the pages. `screen` is a part of the text. */
export function screenInPages(map: PlaceMap | null, place: number, screen: number): number {
  if (!map) return screen;
  const from = Math.max(0, Math.min(place, 1 - screen));
  return toPages(map, Math.min(1, from + screen)) - toPages(map, from);
}

/** More than half of the pages have no text, such as those of a scan with a cover in front (`data-empty` in `reflow.rs`). */
export function mostlyEmpty(html: string): boolean {
  const count = (what: RegExp) => html.match(what)?.length ?? 0;
  return count(/<span data-page="\d+"[^>]* data-empty=/g) * 2 > count(/<span data-page=/g);
}
