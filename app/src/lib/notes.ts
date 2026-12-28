import { api, ApiError, isAnswer, isSessionError, settled } from './api';
import { connection } from './connection.svelte';
import { copy } from './copy';
import { noteKey } from './local';
import type { Marks } from './marks';
import { app } from './state.svelte';
import type { Doc, Highlight } from './types';
import { copyText } from './util';

/**
 * Sends a note. Until the server has it, the device keeps it as a draft, also when the window closes in the meantime. Without
 * a connection it stays one, and the next sync sends it. `take` gets the answer of the server.
 * `gone`: what was written on is not there. True if it took the draft to another place. Else the text goes in the list of problems.
 */
export async function saveNote<K extends 'document' | 'highlight'>(kind: K, of: string, text: string, base: string, take: (answer: K extends 'document' ? Doc : Highlight) => void, gone?: () => Promise<boolean>) {
  const key = noteKey(kind, of);
  // While other changes wait, the highlight of the note can be one of them.
  const waits = () => copy.able && (connection.offline || copy.holds);
  copy.setDraft(key, { text, base });
  if (waits()) return;
  const saved = copy.drafts.get(key);
  // The highlight can be on its way to the server just now.
  await settled(of);
  // It waits now, or the user wrote something else or is gone.
  if (waits() || copy.drafts.get(key) !== saved) return;
  copy.sendDraft(key, { text, base });
  try {
    take(await api.sendNote(kind, of, text));
    copy.draftSent(key, text, true);
  } catch (e) {
    // The drafts can be those of another user by now.
    if (isSessionError(e)) return;
    copy.draftSent(key, text, false);
    if (e instanceof ApiError && e.status === 404) {
      const mine = copy.name;
      if (await gone?.()) return;
      // The user can be another one by now.
      if (copy.name !== mine) return;
      const left = copy.drafts.get(key)?.text ?? text;
      if (!left) return copy.setDraft(key, null);
      const what = `Your note could not be saved: its ${kind} is not there any more.`;
      if (copy.noteGone(key, left)) return app.sayStuck(what);
      copy.setDraft(key, null);
      return app.toast(what, 'error', undefined, { label: 'Copy the note', run: () => copyText(left) });
    }
    // Without an answer, the next sync sends it again.
    if (!copy.ready || isAnswer(e)) app.error(e);
  }
}

/** The same for a highlight of the open document. */
export const saveMarkNote = (marks: Marks, of: string, text: string, base: string) =>
  saveNote('highlight', of, text, base, ({ note, updated_at }) => marks.patch(of, { note, updated_at }));
