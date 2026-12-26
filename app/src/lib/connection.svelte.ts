import { Reach } from './reach';

export { NEEDS_CONNECTION } from './reach';

const state = $state({ away: false, offline: false, stranger: false });

/** If the server can be reached, for the whole app. The rules are in `reach.ts`. */
export const connection = new Reach(state);

window.addEventListener('online', () => connection.away && connection.check());
window.addEventListener('offline', () => connection.check());
