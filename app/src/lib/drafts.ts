/** The rules for a note that the server does not have yet. It stays on the device as a draft. Pure functions. */

export interface Draft {
  text: string;
  /** The note that the server had when the user wrote this one. */
  base: string;
}

/** The note on the server is not the one that the user saw while writing, so somebody changed it on another device. */
export const isConflict = (draft: Draft, stored: string) => draft.base !== stored && draft.text !== stored;

/**
 * What to do when the user leaves the field of a note with the text `typed`. `shown` is what the field showed before that,
 * `stored` the note that the server has now, and `base` the one that it had when the user wrote.
 * - `nothing`: the user changed nothing, so nothing may be sent, whatever the field shows.
 * - `forget`: the text is that of the server, so there is no draft any more.
 * - `keep`: the note was changed on another device. The user sees both, and only the button may replace that one.
 */
export function leaveField(typed: string, shown: string, stored: string, base: string): 'nothing' | 'forget' | 'keep' | 'send' {
  if (typed === shown) return 'nothing';
  if (typed === stored) return 'forget';
  // The text in the field can have arrived while the user went on typing. Then they saw what the server has now.
  return base === stored || shown === stored ? 'send' : 'keep';
}

const count = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

/** What is lost with the copy of this device, in words. Empty if there is nothing. */
export function unsaved(notes: number, places: number): string {
  const parts = [notes && count(notes, 'note'), places && `how far you read in ${count(places, 'document')}`].filter(Boolean);
  return parts.join(' and ');
}
