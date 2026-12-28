/** The rules for a note that the server does not have yet. It stays on the device as a draft. Pure functions. */

export interface Draft {
  text: string;
  /** The note that the server had when the user wrote this one. */
  base: string;
  /** The server refused it, so only the user sends it again. */
  refused?: boolean;
}

/** The note on the server is not the one that the user saw while writing, so somebody changed it on another device. */
export const isConflict = (draft: Draft, stored: string) => draft.base !== stored && draft.text !== stored;

/**
 * The draft of a note whose text goes into another document, because its own is gone. `there` is the draft that one has already. The user
 * did not see the note of that document, so the base is empty: if it has one, the field shows both and replaces nothing. Null if the
 * draft cannot go there.
 */
export function carried(draft: Draft, there?: Draft): Draft | null {
  if (!draft.text || (there && there.text !== draft.text)) return null;
  return there ?? { text: draft.text, base: '' };
}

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

export const count = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

/** What is lost with the copy of this device, in words. Empty if there is nothing. `problems`: what the server refused, which only the list on this device has. */
export function unsaved({ changes = 0, notes = 0, places = 0, problems = 0 }: { changes?: number; notes?: number; places?: number; problems?: number }): string {
  const parts = [
    changes && count(changes, 'change'),
    notes && count(notes, 'note'),
    places && `how far you read in ${count(places, 'document')}`,
    problems && `the list of ${count(problems, 'change')} that could not be saved`,
  ].filter(Boolean);
  return parts.length > 1 ? `${parts.slice(0, -1).join(', ')} and ${parts.at(-1)}` : parts.join('');
}

/**
 * The notes that have no place any more. `without` are the drafts whose document or highlight is not in the copy after a sync. One
 * that is missing once can be new, or it changed between two pages. After a second sync it is gone. `seen` keeps the first look.
 */
export function orphans(without: string[], seen: Set<string>): string[] {
  const gone = without.filter((key) => seen.has(key));
  seen.clear();
  for (const key of without) seen.add(key);
  return gone;
}
