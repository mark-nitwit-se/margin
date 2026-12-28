-- The second address of a document: where its text was read from, if that is another address than `url`. A page saved from a web archive
-- is known under the address of the original article, and this is the one of the archive. NULL: the text is from `url`. Only
-- `store_article` (jobs.rs) sets it.
ALTER TABLE documents
    ADD COLUMN read_from TEXT,
    -- Its `address::key`, so that a save of the address of the archive finds the document. Set together with `read_from`.
    ADD COLUMN read_from_key TEXT;
CREATE INDEX idx_documents_read_from_key ON documents (user_id, md5(read_from_key)) WHERE read_from_key IS NOT NULL;

-- As in `0024_organize.sql`, with `read_from`, which clients show. Not `read_from_key`, which only the server uses. No row changes here,
-- so no client loads anything again: a row without this field has no second address.
DROP TRIGGER sync_update ON documents;
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, author, site_name, excerpt, image_url, word_count, category, location, seen,
        reading_progress, furthest_progress, note, feed_id, published_at, published_time, edited_fields, saved_at, updated_at, last_opened_at,
        deleted_at, status, error, full_text, pdf_text, summary, kind, language, problem, read_from ON documents
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.author, OLD.site_name, OLD.excerpt, OLD.image_url, OLD.word_count, OLD.category, OLD.location,
        OLD.seen, OLD.reading_progress, OLD.furthest_progress, OLD.note, OLD.feed_id, OLD.published_at, OLD.published_time, OLD.edited_fields,
        OLD.saved_at, OLD.updated_at, OLD.last_opened_at, OLD.deleted_at, OLD.status, OLD.error, OLD.full_text, OLD.pdf_text,
        OLD.summary, OLD.kind, OLD.language, OLD.problem, OLD.read_from)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.author, NEW.site_name, NEW.excerpt, NEW.image_url, NEW.word_count, NEW.category, NEW.location,
        NEW.seen, NEW.reading_progress, NEW.furthest_progress, NEW.note, NEW.feed_id, NEW.published_at, NEW.published_time, NEW.edited_fields,
        NEW.saved_at, NEW.updated_at, NEW.last_opened_at, NEW.deleted_at, NEW.status, NEW.error, NEW.full_text, NEW.pdf_text,
        NEW.summary, NEW.kind, NEW.language, NEW.problem, NEW.read_from))
    EXECUTE FUNCTION sync_set_rev();
