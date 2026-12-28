import type { Feed, Location, SavedView, SettingsTab, View } from './types';

/**
 * The address of a place in the app, and the place of an address. Pure functions, also for when a new place makes a new entry
 * in the history of the browser. `history.ts` has the part that touches the browser.
 *
 * What is in an address: the kind of the view, ids, names of tags, topics and folders, and the text of a search. Never a token,
 * and nothing of a dialog.
 */
export interface Place {
  /** With an open document: the list under it. */
  view: View;
  /** The id of the open document. */
  doc: string | null;
}

const LIBRARY: Location[] = ['inbox', 'later', 'shortlist', 'archive'];
const TABS: SettingsTab[] = ['general', 'keyboard', 'account', 'people'];
/** The views that are only a word. */
const PLAIN = ['views', 'topics', 'highlights', 'review', 'trash', 'feeds', 'settings', 'import'] as const;

/** Half of a character, which a field can have while the user types, has no code in an address. A browser writes `'` in its own way. */
const code = (text: string) => encodeURIComponent(text.replace(/\p{Surrogate}/gu, '\uFFFD')).replace(/'/g, '%27');

/**
 * A name in the path. Its slashes stay, because some proxies refuse them as a code. A browser or a proxy removes the parts `.`,
 * `..` and empty ones from a path, so a name with such a part goes in the query.
 */
function named(start: string, name: string): string {
  const parts = name.split('/');
  return parts.some((p) => !p || p === '.' || p === '..') ? `${start}?name=${code(name)}` : `${start}/${parts.map(code).join('/')}`;
}

/** The address of a view, or of the open document. */
export function addressOf(view: View, doc: string | null = null): string {
  if (doc) return `/read/${code(doc)}`;
  switch (view.kind) {
    case 'home':
      return '/';
    case 'library':
      return `/${view.location}`;
    case 'feed': {
      const query = [view.folder && `folder=${code(view.folder)}`, view.unseenOnly && 'unseen=1'].filter(Boolean).join('&');
      return `/feed${view.feedId ? `/${code(view.feedId)}` : ''}${query && `?${query}`}`;
    }
    case 'tag':
      return named('/tag', view.tag);
    case 'search':
      return view.q ? `/search?q=${code(view.q)}` : '/search';
    case 'view':
      return `/view/${code(view.id)}`;
    case 'topic':
      return named('/topics', view.topic);
    case 'problem':
      return named('/problem', view.problem);
    case 'highlights':
      if (view.review) return '/highlights?review=never';
      return view.tag === undefined ? '/highlights' : `/highlights?tag=${code(view.tag)}`;
    case 'settings':
      return view.tab ? `/settings/${view.tab}` : '/settings';
    default:
      return `/${view.kind}`;
  }
}

/** The place of an address, or null if it means nothing. The list under a document is Home: only the history knows another one. */
export function placeOf(path: string, search = ''): Place | null {
  let parts: string[];
  try {
    parts = path.replace(/^\/|\/+$/g, '').split('/').map(decodeURIComponent);
  } catch {
    return null;
  }
  const query = new URLSearchParams(search);
  const [first, ...rest] = parts;
  if (first === 'read') return rest.length === 1 && rest[0] ? { view: { kind: 'home' }, doc: rest[0] } : null;
  const view = viewOf(first, rest, query);
  return view && { view, doc: null };
}

function viewOf(first: string, rest: string[], query: URLSearchParams): View | null {
  /** What `named` wrote. */
  const name = rest.length ? rest.join('/') : query.get('name');
  switch (first) {
    case 'tag':
      return name ? { kind: 'tag', tag: name } : null;
    case 'topics':
      return name ? { kind: 'topic', topic: name } : { kind: 'topics' };
    case 'problem':
      return name ? { kind: 'problem', problem: name } : null;
    case 'view':
      return rest.length === 1 ? { kind: 'view', id: rest[0] } : null;
    case 'feed': {
      if (rest.length > 1) return null;
      const folder = query.get('folder');
      return { kind: 'feed', ...(rest.length && { feedId: rest[0] }), ...(folder && { folder }), unseenOnly: query.get('unseen') === '1' };
    }
    case 'settings': {
      const tab = TABS.find((t) => t === rest[0]);
      if (!rest.length) return { kind: 'settings' };
      return tab && rest.length === 1 ? { kind: 'settings', tab } : null;
    }
  }
  // The others have nothing after their word.
  if (rest.length) return null;
  if (!first) return { kind: 'home' };
  if (first === 'search') return { kind: 'search', q: query.get('q') ?? '' };
  if (first === 'highlights') {
    const tag = query.get('tag');
    return query.get('review') === 'never' ? { kind: 'highlights', review: 'never' } : { kind: 'highlights', ...(tag !== null && { tag }) };
  }
  const location = LIBRARY.find((l) => l === first);
  if (location) return { kind: 'library', location };
  const plain = PLAIN.find((k) => k === first);
  return plain ? { kind: plain } : null;
}

/** The same for an address in one piece. */
export function placeAt(address: string): Place | null {
  const [path, ...search] = address.split('?');
  return placeOf(path, search.join('?'));
}

/**
 * Where to go if a view is gone, for example deleted on another device. Null if it is there, or if nobody can say: the copy on this
 * device (`local`) can be without a view or a feed that is new.
 */
export function insteadOfGone(view: View, lists: { views: Pick<SavedView, 'id'>[]; feeds: Pick<Feed, 'id' | 'folder'>[]; local: boolean }): View | null {
  if (lists.local) return null;
  if (view.kind === 'view') return lists.views.some((v) => v.id === view.id) ? null : { kind: 'home' };
  if (view.kind !== 'feed') return null;
  const there = (!view.feedId || lists.feeds.some((f) => f.id === view.feedId)) && (!view.folder || lists.feeds.some((f) => f.folder === view.folder));
  return there ? null : { kind: 'feed', unseenOnly: false };
}

/** The same screen, on which the user types or changes a filter. */
function sameScreen(a: View, b: View): boolean {
  if (a.kind === 'feed' && b.kind === 'feed') return a.feedId === b.feedId && a.folder === b.folder;
  return a.kind === b.kind && ['search', 'highlights', 'settings'].includes(a.kind);
}

/** `push` makes a new entry in the history, `replace` changes the current one, and `back` goes to the one before. */
export type Step = 'none' | 'push' | 'replace' | 'back';

/**
 * How the history goes from the place of the current entry to a new one. `from` is null if the address means nothing. `below`:
 * the entry before this one is the list under the open document.
 */
export function stepTo(from: Place | null, to: Place, below: boolean): Step {
  if (!from) return 'replace';
  if (addressOf(from.view, from.doc) === addressOf(to.view, to.doc)) return 'none';
  // The next document takes the place of this one, so that Back goes to the list.
  if (from.doc && to.doc) return 'replace';
  if (to.doc) return 'push';
  // The document closed. As a new entry, Back would open it again.
  if (from.doc) return addressOf(from.view) !== addressOf(to.view) ? 'push' : below ? 'back' : 'replace';
  return sameScreen(from.view, to.view) ? 'replace' : 'push';
}
