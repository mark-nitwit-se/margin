import { MediaQuery } from 'svelte/reactivity';

// Most of the layout is CSS only. These are for what CSS cannot do. The same widths are in the media queries of the styles.

/** The phone layout: the sidebar is a drawer, and a top bar opens it. */
export const phone = new MediaQuery('(max-width: 760px)');
/** Narrower than the smallest window of the desktop app (900px): the panel of the reader opens over the text. */
export const narrow = new MediaQuery('(max-width: 899px)');
/** No room for all buttons of the reader in one row. Buttons for a finger need more of it. */
export const shortBar = new MediaQuery('(max-width: 760px), (max-width: 899px) and (pointer: coarse)');
/** The short bar on the smallest phones: the delete button has no room in it too, and stays in the menu. */
export const tightBar = new MediaQuery('(max-width: 359px)');
