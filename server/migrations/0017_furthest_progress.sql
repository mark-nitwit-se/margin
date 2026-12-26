-- How far a user read in a document, beside `reading_progress`, which is where the reader is now. It only goes back when the user
-- says so. It can be less than `reading_progress`: a place where the user only looked something up is not read. A document whose text is replaced starts again at 0 with both.
ALTER TABLE documents ADD COLUMN furthest_progress DOUBLE PRECISION NOT NULL DEFAULT 0;
-- Before the trigger knows the column, so no document gets a new number and no client loads its library again: a client reads a
-- row without the column as "the furthest place is the one of now", which is the same.
UPDATE documents SET furthest_progress = reading_progress WHERE reading_progress > 0;

-- As in `0015_sync.sql`, with `furthest_progress` after `reading_progress`.
DROP TRIGGER sync_update ON documents;
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, author, site_name, excerpt, image_url, word_count, category, location, seen,
        reading_progress, furthest_progress, note, feed_id, published_at, published_time, edited_fields, saved_at, updated_at, last_opened_at,
        deleted_at, status, error, full_text ON documents
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.author, OLD.site_name, OLD.excerpt, OLD.image_url, OLD.word_count, OLD.category, OLD.location,
        OLD.seen, OLD.reading_progress, OLD.furthest_progress, OLD.note, OLD.feed_id, OLD.published_at, OLD.published_time, OLD.edited_fields,
        OLD.saved_at, OLD.updated_at, OLD.last_opened_at, OLD.deleted_at, OLD.status, OLD.error, OLD.full_text)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.author, NEW.site_name, NEW.excerpt, NEW.image_url, NEW.word_count, NEW.category, NEW.location,
        NEW.seen, NEW.reading_progress, NEW.furthest_progress, NEW.note, NEW.feed_id, NEW.published_at, NEW.published_time, NEW.edited_fields,
        NEW.saved_at, NEW.updated_at, NEW.last_opened_at, NEW.deleted_at, NEW.status, NEW.error, NEW.full_text))
    EXECUTE FUNCTION sync_set_rev();
