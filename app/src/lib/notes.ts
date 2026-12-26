import { api, ApiError, isAnswer, isSessionError, settled } from './api';
import { connection } from './connection.svelte';
import { copy } from './copy';
import { noteKey } from './local';
import { app } from './state.svelte';
import type { Doc, Highlight } from './types';

/**
 * Sends a note. Until the server has it, the device keeps it as a draft, also when the window closes in the meantime. Without
 * a connection it stays one, and the next sync sends it. `take` gets the answer of the server.
 */
export async function saveNote<K extends 'document' | 'highlight'>(kind: K, of: string, text: string, base: string, take: (answer: K extends 'document' ? Doc : Highlight) => void) {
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
    // Nobody can see the note of something that is gone.
    if (e instanceof ApiError && e.status === 404) copy.setDraft(key, null);
    // Without an answer, the next sync sends it again.
    if (!copy.ready || isAnswer(e)) app.error(e);
  }
}
