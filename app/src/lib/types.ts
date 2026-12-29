export type Location = 'inbox' | 'later' | 'shortlist' | 'archive' | 'feed';
export type DocStatus = 'processing' | 'ready' | 'failed';
/** `pending` while the server reads the page of a feed item. `done`: the page replaced the text of the feed. `kept`: it did not. */
export type FullText = 'pending' | 'done' | 'kept' | 'failed';
/** `ready`: the new version waits on the server until the user keeps it or stays with the old one. */
export type Refetch = 'pending' | 'ready' | 'failed';
/** The new version of an article. The document itself has not changed. */
export interface NewVersion {
  /** Another one for each fetch. */
  id: string;
  state: Refetch;
  /** Why the fetch failed, in words for the user. */
  error: string | null;
  /** Only of one that is ready. */
  content_html: string | null;
  word_count: number;
  title: string | null;
  author: string | null;
  site_name: string | null;
  fetched_at: string | null;
}
export type LibraryMode = 'triage' | 'shortlist' | 'classic';

/** The metadata that the user can edit. An empty text removes a value. */
export interface Metadata {
  title: string;
  author: string;
  site_name: string;
  /** `2026-01-31`, or a time. */
  published_at: string;
  excerpt: string;
  image_url: string;
}

/** What a list shows, as `GET /api/documents` takes it. `lists.ts` gives the same lists without a connection. */
export interface ListParams {
  location?: string;
  category?: string;
  tag?: string;
  feed_id?: string;
  folder?: string;
  seen?: boolean;
  q?: string;
  filter?: string;
  sort?: string;
  limit?: number;
  offset?: number;
}

export interface Doc {
  id: string;
  url: string | null;
  /** Where the text was read from, if that is another address than `url`: a copy in a web archive. Missing in a row from before this. */
  read_from?: string | null;
  title: string;
  author: string | null;
  site_name: string | null;
  excerpt: string | null;
  image_url: string | null;
  word_count: number;
  category: 'article' | 'pdf' | 'rss';
  location: Location;
  seen: boolean;
  /** Where the reader is now. */
  reading_progress: number;
  /** How far the user ever read. A row that this device stored before there was one does not have it: use `furthestOf`. */
  furthest_progress?: number;
  note: string | null;
  feed_id: string | null;
  /** A date or a time in the words of the page or the feed. It can be any text. */
  published_at: string | null;
  /** The metadata that the user edited. The server does not replace it. */
  edited_fields: string[];
  saved_at: string;
  updated_at: string;
  last_opened_at: string | null;
  deleted_at: string | null;
  tags: string[];
  highlight_count: number;
  /** `processing` while the server still fetches the page or reads the PDF. */
  status: DocStatus;
  /** Why the processing failed, in words for the user. */
  error: string | null;
  /** Only for items of feeds. `null` if nobody asked for the full article yet. */
  full_text: FullText | null;
  /** Of a PDF: if `content_html` has its text (`PdfText`). Null or missing while the server has not made it yet. */
  pdf_text?: PdfText | null;
  /** The size of that text in bytes. */
  text_size?: number | null;
  /** When its public link was made. Null without one, and missing in a row from before there were links. */
  shared_at?: string | null;
  /** How far a new version of an article is that the user asked for with "Fetch again". Null or missing if there is none. */
  refetch?: Refetch | null;
  /**
   * What a job outside the server says of the document, or the user. Missing in a row from before there was this. The summary is plain
   * text from a program that read text from strangers: show it as text, never as HTML.
   */
  summary?: string | null;
  kind?: string | null;
  /** Two letters, such as `en`. */
  language?: string | null;
  /** Why the text is not what the user wanted to save. Null if nothing is wrong. */
  problem?: string | null;
  topics?: string[];
  /** The title from before the job changed it. Null if the title is not from a job, and missing in a row from before there was this. */
  found_title?: string | null;
  content_html?: string;
  /** The images of the article that the server has a copy of. Comes together with `content_html`. */
  images?: StoredImage[];
  /** The number of the last change, and of the last change of the content. See `SyncPage`. */
  rev: number;
  content_rev: number;
  /**
   * The `content_rev` that a new version of the article got when it took the place of the text ("Fetch again"). What is from before it,
   * such as the range of a highlight, is about another text. A higher `content_rev` alone does not say that: copies of images raise it
   * too. Null or missing if the text was never replaced this way.
   */
  replaced_rev?: number | null;
}

/** The selection of one day. The server makes it once, so it is the same all day. */
export interface Digest {
  day: string;
  items: DigestItem[];
}

/** `from` is the part that chose the document. Its location can be another one by now. */
export type DigestItem = Doc & { from: 'feed' | 'later' };

/** The highlights to see again on one day. The server chooses them once, as for the digest. */
export interface Review {
  day: string;
  items: ReviewItem[];
}

/** `done`: the user has seen it on this day, or does not want to see it again. */
export type ReviewItem = Highlight & { doc_title: string; doc_author: string | null; done: boolean };

export interface StoredImage {
  /** The address in the `src` of the stored HTML. */
  url: string;
  hash: string;
  /** In bytes. */
  size: number;
}

/** The text view of a PDF. `truncated`: it has only the first part. `none`: a scan. `failed`: the server could not make it. */
export type PdfText = 'done' | 'truncated' | 'none' | 'failed';

export type Frequency = 'often' | 'normal' | 'rarely' | 'never';

export interface Highlight {
  id: string;
  doc_id: string;
  text: string;
  note: string | null;
  color: string;
  tags: string[];
  start_offset: number;
  end_offset: number;
  /** The page of a highlight in the pages of a PDF, from 1: its offsets are into that page. Null in the text of an article or of a PDF. */
  page?: number | null;
  /** The page where a highlight in the text of a PDF begins, for the order and the label. */
  text_page?: number | null;
  /**
   * The address of a highlighted image, as it stands in the stored HTML. Then both offsets are the place of the image in the text, and
   * `text` is its description. Null for a highlight of text.
   */
  image?: string | null;
  /** How often the daily review shows it. Null is normal, and it is missing in a row from before there was a review. */
  review?: Exclude<Frequency, 'normal'> | null;
  /** The stored copy of the image, or null if there is none. Only the list of all highlights of the server has it. */
  image_hash?: string | null;
  created_at: string;
  updated_at: string;
  doc_title?: string;
}

export interface Feed {
  id: string;
  url: string;
  title: string;
  site_url: string | null;
  folder: string | null;
  last_fetched_at: string | null;
  last_error: string | null;
  unseen: number;
}

/** The feeds with the same folder name. A folder without feeds does not exist. */
export interface FeedFolder {
  name: string;
  feeds: Feed[];
  unseen: number;
}

export interface Tag {
  name: string;
  count: number;
}

/** A topic is for many documents, and a name can be inside another one: `ai/agents`. */
export interface Topic {
  name: string;
  description: string;
  /** Null if only the copy on this device knows the topic: a sync brings the names with the documents, and nothing else. */
  made_by: 'user' | 'machine' | null;
  /** The documents that have this very name, without those in the Trash. */
  count: number;
}

/** What `PUT /documents/{id}/organize` takes from the user. Null removes a value. */
export interface Organized {
  summary: string | null;
  kind: string | null;
  language: string | null;
  problem: string | null;
  topics: string[];
}

/** One change in the log of what a job wrote. The values are by the names of the fields: texts or null, and for the topics a list. */
export interface LogEntry {
  id: number;
  at: string;
  by: 'token' | 'user';
  /** The name of the token. Null for the user, and for a token that is gone. */
  token: string | null;
  before: Record<string, unknown>;
  after: Record<string, unknown>;
}

/** What a write of these fields did. `left`: the fields that kept their value. `document`: its row after the write. */
export interface OrganizeDone {
  changed: string[];
  left: string[];
  document?: Doc;
}

export interface SavedView {
  id: string;
  name: string;
  query: string;
  icon: string | null;
  pinned: boolean;
  on_home: boolean;
  show_count: boolean;
  split: 'none' | 'location' | 'seen';
  sort: string;
  count: number | null;
}

export type Counts = Partial<Record<Location | 'feed_unseen' | 'trash' | 'processing' | 'feeds_pending', number>>;

export type ExportKind = 'documents' | 'feeds' | 'highlights' | 'files';

/** What each export has in it now. */
export interface ExportCounts {
  documents: number;
  feeds: number;
  highlights: number;
  /** The documents with a highlight or a note. */
  highlight_documents: number;
  files: number;
  /** In bytes. */
  files_size: number;
}

/** What an import adds. A dry run returns it without `import_id`. */
export interface ImportSummary {
  format: string;
  label: string;
  filename: string;
  links: number;
  archived: number;
  feeds: number;
  existing_links: number;
  existing_feeds: number;
  invalid: number;
  duplicates: number;
  ignored: number;
  sample: { url: string; title: string | null; tags: string[]; location: Location; saved_at: string | null }[];
  sample_feeds: { url: string; title: string | null; folder: string | null }[];
  import_id?: number;
  /** How many of the links get their content from the ZIP file. Only after an import with one. */
  with_content?: number;
}

/** A past import, with live counts of its documents. */
export interface ImportRecord {
  id: number;
  format: string;
  label: string;
  filename: string | null;
  created_at: string;
  links: number;
  feeds: number;
  existing: number;
  invalid: number;
  duplicates: number;
  ready: number;
  processing: number;
  failed: number;
}

/** The layout of Home. The keys are those of `home.ts`. Which views are on Home is in the views themselves. */
export interface HomeLayout {
  /** The keys of the sections in the order of the user. Empty means the default order. */
  order: string[];
  /** The keys of the built-in sections that are hidden. */
  hidden: string[];
}

/** The keys that differ from the defaults in `shortcuts.ts`, by the id of the action. Null means that the action has no key. */
export type Shortcuts = Record<string, string | null>;

/** `auto` is light or dark, like the system. */
export type Theme = 'dark' | 'light' | 'sepia' | 'auto';

export type Layout = 'scroll' | 'paged' | 'columns';

/** The two views of a PDF. */
export type PdfMode = 'pages' | 'text';

export interface Settings {
  theme: Theme;
  libraryMode: LibraryMode;
  font: 'serif' | 'sans' | 'mono';
  fontSize: number;
  lineHeight: number;
  width: number;
  /** How an article is shown: it scrolls, or it has pages with one or two columns. */
  layout: Layout;
  autoHighlight: boolean;
  /** The speed of reading aloud, from 0.5 to 3. The voice belongs to the device (`player.svelte.ts`). */
  speechRate: number;
  /** Also offer voices that send the text to the maker of the browser. */
  onlineVoices: boolean;
  afterMove: 'next' | 'list';
  /** What a PDF shows when it opens. */
  openPdfs: PdfMode;
  /** The hint on a phone that a PDF has a text view was there. */
  pdfHintSeen: boolean;
  /** The names of the feed folders that are open in the sidebar. */
  openFolders: string[];
  home: HomeLayout;
  shortcuts: Shortcuts;
  /** The daily review is in the sidebar and on Home. */
  dailyReview: boolean;
  /** How many highlights it has, from 1 to 20. The server reads this one. */
  reviewCount: number;
  /** The Markdown of a notebook, in the language of `template.ts`. Empty is the built-in format. The server reads this one too. */
  notebookTemplate: string;
}

export type Role = 'admin' | 'member';

export interface User {
  id: string;
  email: string;
  name: string;
  role: Role;
}

export interface ServerStatus {
  name: string;
  version: string;
  /** Nobody has made the first account yet. */
  setup_required: boolean;
  registration_open: boolean;
}

/** The answer to a sign-in, and to everything else that signs a user in. */
export interface SignedIn {
  token: string;
  user: User;
}

/** What an invitation or a reset link is for. */
export interface AccountLink {
  kind: 'invite' | 'reset';
  /** The address that the invitation is for, if there is one, or the address of the account. */
  email: string | null;
  /** Who sent the invitation, or whose account it is. */
  name: string;
}

/** A device that is signed in. */
export interface Device {
  id: string;
  device: string;
  current: boolean;
  created_at: string;
  last_used_at: string;
}

/** `add` saves links and pages, and nothing else. `read` also reads the library. `organize` reads it, and writes summaries, topics and titles. */
export type TokenScope = 'add' | 'read' | 'organize';

/** A key for a Shortcut or a script. */
export interface ApiToken {
  id: string;
  name: string;
  /** What it opens. A server from before there were scopes does not say it: its tokens only add. */
  scope?: TokenScope;
  /** The last characters of the token. */
  hint: string;
  created_at: string;
  last_used_at: string | null;
}

/** A user as an admin sees them. */
export interface Person extends User {
  you: boolean;
  disabled: boolean;
  created_at: string;
  last_active_at: string | null;
  documents: number;
  /** Bytes of the uploaded files. */
  storage: number;
}

export interface Invite {
  id: string;
  email: string | null;
  role: Role;
  created_at: string;
  expires_at: string;
  created_by: string;
}

/** A new invitation or reset link. The server gives the token this one time only. */
export interface NewLink {
  id: string;
  kind: 'invite' | 'reset';
  token: string;
  expires_at: string;
}

export type SettingsTab = 'general' | 'keyboard' | 'account' | 'people';

export type View =
  | { kind: 'home' }
  | { kind: 'library'; location: Location }
  /** All feeds, one feed, or the feeds in one folder. */
  | { kind: 'feed'; feedId?: string; folder?: string; unseenOnly: boolean }
  | { kind: 'tag'; tag: string }
  | { kind: 'search'; q: string }
  | { kind: 'view'; id: string }
  | { kind: 'topics' }
  /** The documents with a topic, or with one inside it. */
  | { kind: 'topic'; topic: string }
  /** The documents with a problem, or `no-topic`: those that a job looked at and that have no topic. */
  | { kind: 'problem'; problem: string }
  | { kind: 'views' }
  /** All highlights, or those with one tag, or those that the daily review never shows. */
  | { kind: 'highlights'; tag?: string; review?: 'never' }
  | { kind: 'review' }
  | { kind: 'trash' }
  | { kind: 'feeds' }
  /** `section` is a part of the tab to scroll to: 'images' and 'shares' on General, 'tokens' and 'organize' on Account. */
  | { kind: 'settings'; tab?: SettingsTab; section?: 'export' | 'images' | 'shares' | 'tokens' | 'organize' }
  | { kind: 'import' };

/**
 * One page of what changed since a number. Apply `deleted` before the rows. A deleted document means: drop every highlight
 * with this `doc_id`, also when the document was never here. A highlight can come before its document (which then comes in
 * the next sync), so keep it, and do not show it until the document is there.
 * Store `upto` as the new `since` after the last page. With `reset`, forget the local copy and start without `since`.
 */
export type SyncAnswer = { reset: true } | SyncPage;

export interface SyncPage {
  reset: false;
  upto: number;
  /** Asks for the next page. `null` on the last page. */
  next: string | null;
  /** The ids. A kind without deletions is not there. */
  deleted: Partial<Record<'documents' | 'highlights' | 'feeds' | 'views', string[]>>;
  /** `null` if they did not change. */
  settings: Partial<Settings> | null;
  /** Without what a client counts in its own copy. The time of the last fetch can be old. In the order of `title`, then `created_at`. */
  feeds: (Omit<Feed, 'unseen'> & { created_at: string })[];
  /** In the order of `position`, then `created_at`. */
  views: (Omit<SavedView, 'count'> & { position: number; created_at: string })[];
  documents: Doc[];
  highlights: Highlight[];
}

/** The content of documents for the local copy. */
export interface SyncContent {
  documents: {
    id: string;
    /** The copy is current while the document has the same number. */
    content_rev: number;
    /** As in the document. Missing with a server from before it. */
    replaced_rev?: number | null;
    content_html: string;
    images: StoredImage[];
    full_text: FullText | null;
    pdf_text?: PdfText | null;
    /** Of a PDF. The file itself comes from `api.fetchFile`. The size is in bytes, if the server knows it, and the hash says if it is still the same file. */
    file: { size: number | null; hash: string | null } | null;
  }[];
  /** The ids that did not fit in this answer. */
  rest: string[];
}
