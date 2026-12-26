import type { HomeLayout, SavedView } from './types';

/**
 * The built-in sections of Home in their default order: key and name. The keys are in the settings of users, so they
 * must not change. A new section only needs a line here and its card in `Home.svelte`: it shows up for all users, also
 * for those who have an order of their own, after the section that is before it here.
 */
const BUILT_IN: [key: string, name: string][] = [
  ['digest', 'Daily Digest'],
  ['review', 'Daily review'],
  ['continue', 'Continue reading'],
  ['quote', 'Highlight of the day'],
  ['library', 'Your library'],
  ['recent', 'Recently added'],
  ['feed', 'New in Feed'],
  ['highlighted', 'Recently highlighted'],
];

/** A built-in section, or a view. */
export interface HomeSection {
  key: string;
  name: string;
  view?: SavedView;
}

const viewKey = (id: string) => `view:${id}`;

const viewSection = (view: SavedView): HomeSection => ({ key: viewKey(view.id), name: view.name, view });

const isView = (key: string) => key.startsWith(viewKey(''));

/** The layout in the settings as the server gave them. It can be missing or damaged: the server stores what a client sends. */
export function readLayout(value: unknown): HomeLayout {
  const { order, hidden } = (value ?? {}) as Record<string, unknown>;
  const strings = (list: unknown) => (Array.isArray(list) ? list.filter((x) => typeof x === 'string') : []);
  return { order: strings(order), hidden: strings(hidden) };
}

/**
 * The layout without views that no longer exist. Another key that is not known here can be a section of a newer version,
 * so it stays, and Home only does not show it. Call it only when the views are loaded. The key of a view that is not on
 * Home stays: the change that hides it can still fail, or another device can have put the view on Home.
 */
function cleaned(layout: HomeLayout, views: SavedView[]): HomeLayout {
  const known = new Set(views.map((v) => viewKey(v.id)));
  return {
    order: [...new Set(layout.order)].filter((key) => !isView(key) || known.has(key)),
    hidden: [...new Set(layout.hidden)].filter((key) => !isView(key)),
  };
}

/** The whole order: that of the user, with the built-in sections and the views on Home that it lacks in their default places. */
function fullOrder(layout: HomeLayout, views: SavedView[]): string[] {
  const keys = cleaned(layout, views).order;
  BUILT_IN.forEach(([key], i) => {
    if (!keys.includes(key)) keys.splice(i ? keys.indexOf(BUILT_IN[i - 1][0]) + 1 : 0, 0, key);
  });
  for (const view of views) if (view.on_home && !keys.includes(viewKey(view.id))) keys.push(viewKey(view.id));
  return keys;
}

/** The sections that can be on Home, in order: all built-in ones, also the hidden ones, and the views with `on_home`. */
function allSections(layout: HomeLayout, views: SavedView[]): HomeSection[] {
  const sections = new Map<string, HomeSection>(BUILT_IN.map(([key, name]) => [key, { key, name }]));
  for (const view of views) if (view.on_home) sections.set(viewKey(view.id), viewSection(view));
  return fullOrder(layout, views).flatMap((key) => sections.get(key) ?? []);
}

/** What Home shows, and what the user can add to it. `without`: built-in sections that are turned off, so they are nowhere. */
export function homeSections(layout: HomeLayout, views: SavedView[], without: string[] = []): { shown: HomeSection[]; hidden: HomeSection[] } {
  const all = allSections(layout, views).filter((s) => !without.includes(s.key));
  const isHidden = (s: HomeSection) => layout.hidden.includes(s.key);
  return {
    shown: all.filter((s) => s.view || !isHidden(s)),
    hidden: [...all.filter((s) => !s.view && isHidden(s)), ...views.filter((v) => !v.on_home).map(viewSection)],
  };
}

/** Moves a section over the one that Home shows before it (-1) or after it (1). Null if there is none. */
export function moveSection(layout: HomeLayout, views: SavedView[], key: string, by: -1 | 1, without: string[] = []): HomeLayout | null {
  const { shown } = homeSections(layout, views, without);
  const from = shown.findIndex((s) => s.key === key);
  const other = shown[from + by];
  if (from < 0 || !other) return null;
  const order = fullOrder(layout, views).filter((k) => k !== key);
  order.splice(order.indexOf(other.key) + (by > 0 ? 1 : 0), 0, key);
  return { ...cleaned(layout, views), order };
}

/** Hides a built-in section, or shows it in its old place. */
export function hideSection(layout: HomeLayout, views: SavedView[], key: string, hide: boolean): HomeLayout {
  const { order, hidden } = cleaned(layout, views);
  const others = hidden.filter((k) => k !== key);
  return { order, hidden: hide ? [...others, key] : others };
}

/** Puts a view at the end, for when it comes to Home. Null if the user has no order: then the views follow their own order. */
export function putViewLast(layout: HomeLayout, views: SavedView[], id: string): HomeLayout | null {
  if (!layout.order.length) return null;
  const order = fullOrder(layout, views).filter((k) => k !== viewKey(id));
  return { ...cleaned(layout, views), order: [...order, viewKey(id)] };
}
