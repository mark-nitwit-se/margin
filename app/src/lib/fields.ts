import type { Doc, Feed, Highlight, SavedView } from './types';

/**
 * The fields of the types in `types.ts` that are rows of the server. A type is gone when the app runs, so this list is what a test can
 * compare with `server/src/row_fields.json`, and the compiler compares it with the types: a field that is missing here, or one too many,
 * is an error. It says which names there are and when they come, not what type a value has.
 *
 * `sometimes`: the server leaves the field out of some answers, so its type must have a `?`. The compiler checks that too. A field can
 * have a `?` and be `always` here: the server sends it, but a row that this device stored before there was the field does not have it.
 */
type Fields<T> = { [K in keyof T]-?: undefined extends T[K] ? 'always' | 'sometimes' : 'always' };

const documents = {
  id: 'always', url: 'always', read_from: 'always', title: 'always', author: 'always', site_name: 'always', excerpt: 'always', image_url: 'always',
  word_count: 'always', category: 'always', location: 'always', seen: 'always', reading_progress: 'always', furthest_progress: 'always', note: 'always',
  feed_id: 'always', published_at: 'always', edited_fields: 'always', saved_at: 'always', updated_at: 'always', last_opened_at: 'always', deleted_at: 'always',
  tags: 'always', highlight_count: 'always', status: 'always', error: 'always', full_text: 'always', pdf_text: 'always', text_size: 'always', shared_at: 'always', refetch: 'always',
  summary: 'always', kind: 'always', language: 'always', problem: 'always', topics: 'always', found_title: 'always', rev: 'always', content_rev: 'always', replaced_rev: 'always',
  content_html: 'sometimes', images: 'sometimes',
} satisfies Fields<Doc>;

const highlights = {
  id: 'always', doc_id: 'always', text: 'always', note: 'always', color: 'always', tags: 'always', start_offset: 'always', end_offset: 'always',
  page: 'always', text_page: 'always', image: 'always', review: 'always', created_at: 'always', updated_at: 'always',
  image_hash: 'sometimes', doc_title: 'sometimes',
} satisfies Fields<Highlight>;

const feeds = {
  id: 'always', url: 'always', title: 'always', site_url: 'always', folder: 'always', last_fetched_at: 'always', last_error: 'always', unseen: 'always',
} satisfies Fields<Feed>;

const views = {
  id: 'always', name: 'always', query: 'always', icon: 'always', pinned: 'always', on_home: 'always', show_count: 'always', split: 'always', sort: 'always', count: 'always',
} satisfies Fields<SavedView>;

export const FIELDS = { documents, highlights, feeds, views };
