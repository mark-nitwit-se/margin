-- A highlight of an image in an article. An image has no text, so its range is empty: both offsets are the place of the image in the
-- text content of the stored HTML. `image` is its address, exactly as it stands in the `src` of that HTML, as in `document_images`.
-- The reader looks for this address from the offset on. Null for a highlight of text.
ALTER TABLE highlights ADD COLUMN image TEXT CHECK (image IS NULL OR (start_offset = end_offset AND page IS NULL AND text_page IS NULL));

-- As in `0018_pdf_text.sql`, with `image`.
DROP TRIGGER sync_update ON highlights;
CREATE TRIGGER sync_update BEFORE UPDATE OF text, note, color, tags, start_offset, end_offset, page, text_page, image, created_at, updated_at ON highlights
    FOR EACH ROW WHEN ((OLD.text, OLD.note, OLD.color, OLD.tags, OLD.start_offset, OLD.end_offset, OLD.page, OLD.text_page, OLD.image, OLD.created_at, OLD.updated_at)
        IS DISTINCT FROM (NEW.text, NEW.note, NEW.color, NEW.tags, NEW.start_offset, NEW.end_offset, NEW.page, NEW.text_page, NEW.image, NEW.created_at, NEW.updated_at))
    EXECUTE FUNCTION sync_set_rev();
