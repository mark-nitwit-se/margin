import type { Shortcuts } from './types';

/** Where an action works. `everywhere` is also active in the others. */
export type Scope = 'everywhere' | 'lists' | 'reading' | 'review';

export const SCOPES: { id: Scope; name: string }[] = [
  { id: 'everywhere', name: 'Everywhere' },
  { id: 'lists', name: 'Lists' },
  { id: 'reading', name: 'Reading' },
  { id: 'review', name: 'Daily review' },
];

/**
 * All shortcuts. The ids are in the settings of users, so they must not change. They start with the scope.
 *
 * `keys` are the default keys, written as `eventKey` gives them. The user can replace them with one other key. `fixed`
 * keys always work and cannot be changed.
 *
 * An action can have two default keys at most. The settings hold one key for each action. When another action takes one
 * of the default keys, the rest has to fit there, and with three keys that would be two.
 */
const REGISTRY = [
  { id: 'everywhere.add', label: 'Add a link', keys: ['a'], fixed: [] },
  { id: 'everywhere.upload', label: 'Upload a PDF', keys: ['u'], fixed: [] },
  { id: 'everywhere.search', label: 'Search', keys: ['/'], fixed: [] },
  { id: 'everywhere.review', label: 'Open the daily review', keys: ['shift+r'], fixed: [] },
  { id: 'everywhere.topics', label: 'Go to Topics', keys: [], fixed: [] },
  { id: 'everywhere.undo', label: 'Undo', keys: ['z'], fixed: [] },
  { id: 'everywhere.help', label: 'Show the keyboard shortcuts', keys: ['?'], fixed: [] },

  { id: 'lists.next', label: 'Next document', keys: ['j'], fixed: ['ArrowDown'] },
  { id: 'lists.previous', label: 'Previous document', keys: ['k'], fixed: ['ArrowUp'] },
  { id: 'lists.open', label: 'Open', keys: ['o'], fixed: ['Enter'] },
  { id: 'lists.archive', label: 'Archive', keys: ['e'], fixed: [] },
  { id: 'lists.later', label: 'Later', keys: ['l'], fixed: [] },
  { id: 'lists.shortlist', label: 'Shortlist', keys: ['s'], fixed: [] },
  { id: 'lists.inbox', label: 'Inbox', keys: ['shift+e', 'i'], fixed: [] },
  { id: 'lists.favorite', label: 'Favorite', keys: ['f'], fixed: [] },
  { id: 'lists.bump', label: 'Bump to top', keys: ['b'], fixed: [] },
  { id: 'lists.bulk', label: 'Bulk actions on the whole list', keys: ['shift+b'], fixed: [] },
  { id: 'lists.seen', label: 'Toggle seen', keys: ['m'], fixed: [] },
  { id: 'lists.metadata', label: 'Edit metadata', keys: ['shift+m'], fixed: [] },
  { id: 'lists.retry', label: 'Retry a document that failed', keys: ['r'], fixed: [] },
  { id: 'lists.delete', label: 'Delete', keys: ['#', 'd'], fixed: ['Backspace'] },

  { id: 'reading.next', label: 'Next paragraph, or scroll a PDF down', keys: [], fixed: ['ArrowDown'] },
  { id: 'reading.previous', label: 'Previous paragraph, or scroll a PDF up', keys: [], fixed: ['ArrowUp'] },
  { id: 'reading.nextPage', label: 'Next page, in the paged layouts', keys: [], fixed: ['ArrowRight', 'PageDown', ' '] },
  { id: 'reading.previousPage', label: 'Previous page', keys: [], fixed: ['ArrowLeft', 'PageUp', 'shift+ '] },
  { id: 'reading.firstPage', label: 'First page', keys: [], fixed: ['Home'] },
  { id: 'reading.lastPage', label: 'Last page', keys: [], fixed: ['End'] },
  { id: 'reading.layout', label: 'Change the layout: scroll, pages, columns', keys: ['v'], fixed: [] },
  { id: 'reading.pdfText', label: 'Pages or text of a PDF', keys: ['x'], fixed: [] },
  { id: 'reading.nextDocument', label: 'Next document of the list', keys: ['shift+j'], fixed: [] },
  { id: 'reading.previousDocument', label: 'Previous document of the list', keys: ['shift+k'], fixed: [] },
  { id: 'reading.highlight', label: 'Highlight the paragraph or selection', keys: ['h'], fixed: [] },
  { id: 'reading.note', label: 'Note on the highlight', keys: ['n'], fixed: [] },
  { id: 'reading.documentNote', label: 'Document note', keys: ['shift+n'], fixed: [] },
  { id: 'reading.highlightTags', label: 'Tags of the highlight', keys: ['shift+t'], fixed: [] },
  { id: 'reading.tags', label: 'Tags', keys: ['t'], fixed: [] },
  { id: 'reading.metadata', label: 'Edit metadata', keys: ['shift+m'], fixed: [] },
  { id: 'reading.describe', label: 'Edit summary and topics', keys: ['shift+s'], fixed: [] },
  { id: 'reading.jobLog', label: 'What the job changed', keys: [], fixed: [] },
  { id: 'reading.autoHighlight', label: 'Auto highlighting on or off', keys: ['shift+h'], fixed: [] },
  { id: 'reading.original', label: 'Open the original', keys: ['o'], fixed: [] },
  { id: 'reading.find', label: 'Find in document', keys: ['shift+f'], fixed: [] },
  { id: 'reading.listen', label: 'Listen, or pause', keys: ['p'], fixed: [] },
  { id: 'reading.furthest', label: 'Jump to the furthest place, and back', keys: ['g'], fixed: [] },
  { id: 'reading.setFurthest', label: 'Set the furthest place here', keys: [], fixed: [] },
  { id: 'reading.print', label: 'Print', keys: [], fixed: [] },
  { id: 'reading.share', label: 'Share highlights', keys: [], fixed: [] },
  { id: 'reading.panel', label: 'Toggle the right panel', keys: [']'], fixed: [] },
  { id: 'reading.archive', label: 'Archive', keys: ['e'], fixed: [] },
  { id: 'reading.later', label: 'Later', keys: ['l'], fixed: [] },
  { id: 'reading.shortlist', label: 'Shortlist', keys: ['s'], fixed: [] },
  { id: 'reading.inbox', label: 'Inbox', keys: ['shift+e'], fixed: [] },
  { id: 'reading.favorite', label: 'Favorite', keys: ['f'], fixed: [] },
  { id: 'reading.retry', label: 'Retry a document that failed', keys: ['r'], fixed: [] },
  { id: 'reading.fetchAgain', label: 'Fetch the page of an article again', keys: [], fixed: [] },
  { id: 'reading.delete', label: 'Delete', keys: ['#'], fixed: [] },
  { id: 'reading.back', label: 'Back to the list', keys: [], fixed: ['Escape'] },

  { id: 'review.next', label: 'Next highlight', keys: ['j'], fixed: ['ArrowRight'] },
  { id: 'review.often', label: 'More often', keys: ['+'], fixed: [] },
  { id: 'review.rarely', label: 'Less often', keys: ['-'], fixed: [] },
  { id: 'review.never', label: 'Never again', keys: ['x'], fixed: [] },
  { id: 'review.copy', label: 'Copy', keys: ['c'], fixed: [] },
  { id: 'review.open', label: 'Open the document', keys: ['o'], fixed: [] },
  { id: 'review.note', label: 'Note', keys: ['n'], fixed: [] },
  { id: 'review.tags', label: 'Tags', keys: ['t'], fixed: [] },
] as const satisfies { id: `${Scope}.${string}`; label: string; keys: readonly string[]; fixed: readonly string[] }[];

export type ActionId = (typeof REGISTRY)[number]['id'];

export interface Action {
  id: ActionId;
  label: string;
  keys: readonly string[];
  fixed: readonly string[];
}

export const ACTIONS: readonly Action[] = REGISTRY;

const KNOWN_IDS: ReadonlySet<string> = new Set(ACTIONS.map((a) => a.id));

/** The keys that each action has now, without the fixed ones. No key is there twice in scopes that overlap. */
export type Keys = ReadonlyMap<ActionId, readonly string[]>;

/** What is read from a key press. */
type KeyPress = Pick<KeyboardEvent, 'key' | 'shiftKey' | 'altKey' | 'ctrlKey' | 'metaKey' | 'isComposing'>;

export const scopeOf = (action: Action) => action.id.split('.')[0] as Scope;

const overlap = (a: Action, b: Action) => {
  const [x, y] = [scopeOf(a), scopeOf(b)];
  return x === y || x === 'everywhere' || y === 'everywhere';
};

const sameKeys = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((k, i) => k === b[i]);

const isLetter = (char: string) => char.toLowerCase() !== char.toUpperCase();

/** One character that can be seen. */
const isCharacter = (text: string) => /^[\p{L}\p{N}\p{P}\p{S}]$/u.test(text);

/**
 * The key of an event in one notation. A letter is `m` or `shift+m`, also with Caps Lock. Another character is what the
 * keyboard layout makes, however it is typed: `#` needs Shift on some keyboards only. Other keys have their name, such as
 * `Enter`, and the space bar can have Shift too. Null for a combination with Alt, Ctrl or Cmd, and while an input method composes a character.
 */
export function eventKey(e: KeyPress): string | null {
  if (e.isComposing || e.altKey || e.ctrlKey || e.metaKey) return null;
  if (e.key === ' ') return e.shiftKey ? 'shift+ ' : ' ';
  const small = e.key.toLowerCase();
  // The small form of some capitals, such as the Turkish İ, is more than one character.
  if (!isCharacter(e.key) || !isLetter(e.key) || !isCharacter(small)) return e.key;
  return (e.shiftKey ? 'shift+' : '') + small;
}

/** A key that an action can have, in the notation of `eventKey`. */
function isAssignable(key: unknown): key is string {
  if (typeof key !== 'string') return false;
  const shift = key.length > 6 && key.startsWith('shift+');
  const char = shift ? key.slice(6) : key;
  return isCharacter(char) && char === char.toLowerCase() && (!shift || isLetter(char));
}

/** Cmd+K or Ctrl+K. It is fixed, like the one below. No other shortcut has such a key. */
export const isPaletteKey = (e: KeyPress) => (e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k';

/** Cmd on a Mac and Ctrl elsewhere, alone. On a Mac, Ctrl with a letter moves the caret in a field, and with Cmd it can be a key of the system. */
const isCommand = (e: KeyPress, mac: boolean) => (mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey;

/** Cmd+F or Ctrl+F, for the reader. */
export const isFindKey = (e: KeyPress, mac: boolean) => isCommand(e, mac) && e.key.toLowerCase() === 'f';

/**
 * Moves an end of the open highlight by a word: Shift and an arrow the end, and with Alt too the beginning. Fixed, because no action can
 * have such a key.
 */
export function readRangeKey(e: KeyPress): { side: 'start' | 'end'; by: 1 | -1 } | null {
  if (!e.shiftKey || e.ctrlKey || e.metaKey || e.isComposing || (e.key !== 'ArrowRight' && e.key !== 'ArrowLeft')) return null;
  return { side: e.altKey ? 'start' : 'end', by: e.key === 'ArrowRight' ? 1 : -1 };
}

/** Cmd+P or Ctrl+P, for the reader. The browser alone would not wait for the images. */
export const isPrintKey = (e: KeyPress, mac: boolean) => isCommand(e, mac) && e.key.toLowerCase() === 'p';

/** The changed keys in the settings as the server gave them. An id that is not known here can be an action of a newer version, so it stays. */
export function readShortcuts(value: unknown): Shortcuts {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  const valid = ([id, key]: [string, unknown]) => key === null || (KNOWN_IDS.has(id) ? isAssignable(key) : typeof key === 'string');
  return Object.fromEntries(Object.entries(value).filter(valid)) as Shortcuts;
}

/**
 * The keys of all actions. A key that the user chose comes before a default: a newer version can have an action whose
 * default key is in use already. When the user chose one key for two actions, for example on two devices, the first
 * action has it.
 */
export function resolveKeys(shortcuts: Shortcuts): Keys {
  const result = new Map<ActionId, readonly string[]>();
  const give = (action: Action, wanted: readonly string[]) => result.set(action.id, wanted.filter((key) => !usedBy(result, action, [key]).length));
  for (const action of ACTIONS) {
    const own = shortcuts[action.id];
    if (own !== undefined) give(action, own === null ? [] : [own]);
  }
  for (const action of ACTIONS) if (!result.has(action.id)) give(action, action.keys);
  return result;
}

/** The action of a key press in one scope. */
export function findAction<S extends Scope>(e: KeyPress, scope: S, keys: Keys) {
  const key = eventKey(e);
  const found = key && ACTIONS.find((a) => scopeOf(a) === scope && (a.fixed.includes(key) || keys.get(a.id)?.includes(key)));
  return (found ? found.id : null) as Extract<ActionId, `${S}.${string}`> | null;
}

/** The other actions that have one of these keys, where both could mean the same key press. */
export function usedBy(keys: Keys, action: Action, wanted: readonly string[]): Action[] {
  return ACTIONS.filter((a) => a !== action && overlap(a, action) && wanted.some((key) => keys.get(a.id)?.includes(key)));
}

export const isDefault = (keys: Keys, action: Action) => sameKeys(keys.get(action.id) ?? [], action.keys);

/** The settings without the changes of the user. What a newer version stored stays. */
export function resetAll(shortcuts: Shortcuts): Shortcuts {
  return Object.fromEntries(Object.entries(shortcuts).filter(([id]) => !KNOWN_IDS.has(id)));
}

/** The settings after an action gets these keys. Other actions lose them. */
export function assignKeys(shortcuts: Shortcuts, action: Action, wanted: readonly string[]): Shortcuts {
  const keys = new Map(resolveKeys(shortcuts));
  for (const other of usedBy(keys, action, wanted)) keys.set(other.id, keys.get(other.id)!.filter((key) => !wanted.includes(key)));
  keys.set(action.id, wanted);
  const changed = ACTIONS.filter((a) => !isDefault(keys, a)).map((a) => [a.id, keys.get(a.id)![0] ?? null]);
  return { ...resetAll(shortcuts), ...Object.fromEntries(changed) };
}

/** What a key press means while Settings waits for the new key of an action. Null if the wait goes on without a word. */
export function readNewKey(e: KeyPress): { keys: string[] } | { problem: string } | 'cancel' | null {
  if (e.isComposing || ['Shift', 'Control', 'Alt', 'AltGraph', 'Meta', 'CapsLock', 'Fn'].includes(e.key)) return null;
  const key = eventKey(e);
  if (key === null) return { problem: 'Keys with Alt, Ctrl or Cmd cannot be used. Press another key.' };
  if (key === 'Escape') return 'cancel';
  if (key === 'Backspace' || key === 'Delete') return { keys: [] };
  if (!isAssignable(key)) return { problem: 'Only letters, numbers and signs can be used. Press another key.' };
  return { keys: [key] };
}

const KEY_SIGNS: Record<string, string> = { ArrowDown: '↓', ArrowUp: '↑', Enter: '↵', Backspace: '⌫', Escape: 'Esc', ArrowLeft: '←', ArrowRight: '→', PageDown: 'PgDn', PageUp: 'PgUp', ' ': 'Space', 'shift+ ': '⇧Space' };

/** A key as people see it, such as `⇧M`. */
function keySign(key: string): string {
  if (KEY_SIGNS[key]) return KEY_SIGNS[key];
  const char = key.replace(/^shift\+/, '');
  // The capital of some letters is more than one letter.
  const capital = isCharacter(char.toUpperCase()) ? char.toUpperCase() : char;
  return (char === key ? '' : '⇧') + capital;
}

/** All keys of an action as people see them, the fixed ones first. */
export function keySigns(keys: Keys, action: Action): string[] {
  return [...action.fixed, ...(keys.get(action.id) ?? [])].map(keySign);
}

/** The one key for a tooltip or a hint, or nothing. A key that the user can change comes before a fixed one. */
export function mainKeySign(keys: Keys, id: ActionId): string {
  const key = keys.get(id)?.[0] ?? ACTIONS.find((a) => a.id === id)?.fixed[0];
  return key ? keySign(key) : '';
}
