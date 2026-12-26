-- The text of a PDF as an ordinary article, for the text view of the reader. It is in `content_html`, which was empty for a PDF until
-- now, so what brings the text of an article to a client brings this one too. Highlights are offsets into it, so it is made again only
-- by a newer version of reflow.rs, and only while it has no highlight. See `store_reflow` in jobs.rs.

-- Only for documents of the category 'pdf'. Empty: the text is not made yet. The server does that for old PDFs after it starts.
--   done       `content_html` has the text
--   truncated  the same, but only the first part, because it is very long
--   none       the PDF has no text, such as a scan
--   failed     the PDF could not be read
ALTER TABLE documents ADD COLUMN pdf_text TEXT CHECK (pdf_text IN ('done', 'truncated', 'none', 'failed'));
-- The version of reflow.rs that made the text, or tried to (`REFLOW_VERSION`). A PDF that failed without one was not tried: its file
-- was missing. No client needs it, so it is not in the triggers.
ALTER TABLE documents ADD COLUMN pdf_text_version INTEGER;

-- How often the server stopped without warning while this job ran, such as for a PDF that takes all the memory (`give_up_on_pdfs`).
ALTER TABLE jobs ADD COLUMN stops BIGINT NOT NULL DEFAULT 0;

-- A highlight of a PDF belongs to the pages or to the text. `page` says so: with it, the offsets are into the text of that page, and
-- without it into `content_html`, as in an article. `text_page` is the page where a highlight of the text begins. It is for the order
-- and the label of a highlight only.
ALTER TABLE highlights ADD COLUMN text_page BIGINT CHECK (text_page IS NULL OR page IS NULL);

-- As in `0017_furthest_progress.sql`, with `pdf_text`.
DROP TRIGGER sync_update ON documents;
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, author, site_name, excerpt, image_url, word_count, category, location, seen,
        reading_progress, furthest_progress, note, feed_id, published_at, published_time, edited_fields, saved_at, updated_at, last_opened_at,
        deleted_at, status, error, full_text, pdf_text ON documents
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.author, OLD.site_name, OLD.excerpt, OLD.image_url, OLD.word_count, OLD.category, OLD.location,
        OLD.seen, OLD.reading_progress, OLD.furthest_progress, OLD.note, OLD.feed_id, OLD.published_at, OLD.published_time, OLD.edited_fields,
        OLD.saved_at, OLD.updated_at, OLD.last_opened_at, OLD.deleted_at, OLD.status, OLD.error, OLD.full_text, OLD.pdf_text)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.author, NEW.site_name, NEW.excerpt, NEW.image_url, NEW.word_count, NEW.category, NEW.location,
        NEW.seen, NEW.reading_progress, NEW.furthest_progress, NEW.note, NEW.feed_id, NEW.published_at, NEW.published_time, NEW.edited_fields,
        NEW.saved_at, NEW.updated_at, NEW.last_opened_at, NEW.deleted_at, NEW.status, NEW.error, NEW.full_text, NEW.pdf_text))
    EXECUTE FUNCTION sync_set_rev();

-- As in `0015_sync.sql`. `pdf_text` always counts as new content: the reader shows what it says.
DROP TRIGGER sync_update_content ON documents;
CREATE TRIGGER sync_update_content BEFORE UPDATE OF content_html, status, category, file_hash, file_size, full_text, pdf_text ON documents
    FOR EACH ROW WHEN (OLD.status <> NEW.status OR OLD.category <> NEW.category
        OR (OLD.file_hash IS DISTINCT FROM NEW.file_hash AND OLD.file_path IS NULL)
        OR (OLD.file_size IS NULL AND NEW.file_size IS NOT NULL)
        OR (OLD.full_text IS NOT DISTINCT FROM 'done') <> (NEW.full_text IS NOT DISTINCT FROM 'done')
        OR OLD.pdf_text IS DISTINCT FROM NEW.pdf_text
        OR OLD.content_html <> NEW.content_html)
    EXECUTE FUNCTION sync_set_content_rev();

DROP TRIGGER sync_update ON highlights;
CREATE TRIGGER sync_update BEFORE UPDATE OF text, note, color, tags, start_offset, end_offset, page, text_page, created_at, updated_at ON highlights
    FOR EACH ROW WHEN ((OLD.text, OLD.note, OLD.color, OLD.tags, OLD.start_offset, OLD.end_offset, OLD.page, OLD.text_page, OLD.created_at, OLD.updated_at)
        IS DISTINCT FROM (NEW.text, NEW.note, NEW.color, NEW.tags, NEW.start_offset, NEW.end_offset, NEW.page, NEW.text_page, NEW.created_at, NEW.updated_at))
    EXECUTE FUNCTION sync_set_rev();
