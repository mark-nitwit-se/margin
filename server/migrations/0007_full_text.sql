-- Many feeds carry only a summary of each item. The full page is fetched when a user opens the item or moves it to the
-- library. See full_text.rs.

-- Only for documents that came from a feed (category 'rss'). Empty: nobody asked for the page yet.
--   pending  a `fetch_full_text` job is queued or runs
--   done     the page replaced the text of the feed
--   kept     the text of the feed stays: the page has no better one, or the document had highlights
--   failed   the page could not be read. The user can ask again.
ALTER TABLE documents ADD COLUMN full_text TEXT CHECK (full_text IN ('pending', 'done', 'kept', 'failed'));
