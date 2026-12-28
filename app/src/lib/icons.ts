import { Archive, Clock, Inbox, Star } from '@lucide/svelte';
import type { Location } from './types';

/** The icon of each location, also on the button that moves a document there. The sidebar has another one for the Feed. */
export const LOCATION_ICON: Record<Location, typeof Inbox> = { inbox: Inbox, later: Clock, shortlist: Star, archive: Archive, feed: Inbox };
