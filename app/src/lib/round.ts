import { isSessionError } from './requests.ts';
import { Superseded } from './syncrules.ts';
import type { Sent } from './queue.ts';

/**
 * The order of one round of the sync. `sync.svelte.ts` has the loop, and gives the steps. There is nothing of a browser or of
 * Svelte here, so that `node --test` can run it.
 *
 * First the rows of the server, so that a note goes out only if nobody else changed it. Then what waits, and the rows that it
 * became. The changes in the queue need no rows. So they go out also when the server cannot give the rows: one row that makes
 * it fail must not hold up what the user did.
 */
export interface Steps {
  /** Brings the rows that changed. */
  pull(): Promise<void>;
  /** Changes wait in the queue. */
  waits(): boolean;
  send(): Promise<Sent>;
  /** Sends the notes. Throws after the last one if some did not work, and says how many worked to `onNotes`. */
  notes(): Promise<{ sent: number; error?: unknown }>;
  /** Looks for notes that have no document any more. */
  lostNotes(): Promise<void>;
  progress(): Promise<void>;
  /** The device has no space for the rows. That is no fault of the server, and nothing else stops for it. */
  isFull(e: unknown): boolean;
  /** The server cannot be reached at all. */
  isAway(): Promise<boolean>;
  /** False when the user is gone. */
  mayGo(): boolean;
  told(sent: number, refused: number): void;
}

/** One round. Throws the first problem at its end, after all that can go on in spite of it. */
export async function syncRound(steps: Steps): Promise<void> {
  const problems: unknown[] = [];
  /** Gives false if the rows are not those of the server now. */
  const pull = async (): Promise<boolean> => {
    try {
      await steps.pull();
      return true;
    } catch (e) {
      if (isSessionError(e) || e instanceof Superseded) throw e;
      problems.push(e);
      return steps.isFull(e);
    }
  };
  let fresh = await pull();
  if (!steps.mayGo()) return;
  if (!fresh && (await steps.isAway())) throw problems[0];
  const full = fresh && problems.length > 0;
  if (steps.mayGo() && steps.waits()) {
    const { sent, refused, error } = await steps.send();
    if (!steps.mayGo()) return;
    steps.told(sent, refused);
    // Without the rows from before, those that come now would fail in the same way.
    if (sent && fresh) fresh = await pull();
    if (error) throw error;
  }
  // The rest compares with what other devices did.
  if (fresh) {
    if (!steps.mayGo()) return;
    const { sent, error } = await steps.notes();
    if (!steps.mayGo()) return;
    if (sent) steps.told(sent, 0);
    if (error) problems.push(error);
    if (!full) await steps.lostNotes();
    if (!steps.mayGo()) return;
    await steps.progress().catch((e) => {
      if (isSessionError(e)) throw e;
      problems.push(e);
    });
    if (sent && steps.mayGo()) await pull();
  }
  if (problems.length) throw problems[0];
}
