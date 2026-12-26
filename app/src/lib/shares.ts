// Public links: the address of one, and what the toasts say of them. Pure functions.
import { documents } from './util.ts';

/** What the page of a public link shows, or would show, as the title and as the address of the original. */
export interface SharePreview {
  shared_at: string | null;
  title: string;
  /** Null when the page leaves it out: there is none, or it may hold a key. */
  link: string | null;
}

/**
 * The address of a public link. `server` is the address that the app uses for the server, never that of the page: in the desktop
 * app and in development these differ. A proxy can have Margin under a path, which stays, as in every request. A user name and a
 * password in the address of the server are for the user only.
 */
export function shareLink(server: string, path: string): string {
  const url = new URL(server);
  return `${url.origin}${url.pathname.replace(/\/+$/, '')}${path}`;
}

/** What to say of the link of a document that went to the Trash or came back. `sent` is false while the change waits on this device: until the server has it, nothing changes for the link. */
export function linkAfter(change: 'trash' | 'restore', shared: boolean, sent = true): string {
  if (!shared) return '';
  if (change === 'trash') return sent ? ' Its public link does not work while it is there.' : ' Its public link works until the server has this change.';
  return sent ? ' Its public link works again.' : ' Its public link works again when the server has this change.';
}

/** The same for many documents, of which `shared` have a link. */
export function linksAfter(change: 'trash' | 'restore', shared = 0): string {
  if (!shared) return '';
  const links = `${shared === 1 ? 'The public link' : 'The public links'} of ${documents(shared)}`;
  if (change === 'trash') return shared === 1 ? ` ${links} does not work while it is there.` : ` ${links} do not work while they are there.`;
  return ` ${links} ${shared === 1 ? 'works' : 'work'} again.`;
}
