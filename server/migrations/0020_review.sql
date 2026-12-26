-- The daily review of highlights: how often one comes back, and when it was last reviewed. NULL in `review` is the normal frequency.
-- The rule is in review.rs.
ALTER TABLE highlights
    ADD COLUMN review TEXT CHECK (review IN ('often', 'rarely', 'never')),
    ADD COLUMN reviewed_at TIMESTAMPTZ;

-- As in `0019_highlight_images.sql`, with `review`. `reviewed_at` does not count: only the server uses it.
DROP TRIGGER sync_update ON highlights;
CREATE TRIGGER sync_update BEFORE UPDATE OF text, note, color, tags, start_offset, end_offset, page, text_page, image, review, created_at, updated_at ON highlights
    FOR EACH ROW WHEN ((OLD.text, OLD.note, OLD.color, OLD.tags, OLD.start_offset, OLD.end_offset, OLD.page, OLD.text_page, OLD.image, OLD.review, OLD.created_at, OLD.updated_at)
        IS DISTINCT FROM (NEW.text, NEW.note, NEW.color, NEW.tags, NEW.start_offset, NEW.end_offset, NEW.page, NEW.text_page, NEW.image, NEW.review, NEW.created_at, NEW.updated_at))
    EXECUTE FUNCTION sync_set_rev();

-- The highlights that were chosen for one day of a user. Two devices can have different dates, so each day has a row of its own, as in
-- `digests`. A new selection deletes the old rows.
CREATE TABLE reviews (
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- In the time zone of the user.
    day DATE NOT NULL,
    -- In order. One that is deleted later stays here, and the answer leaves it out.
    highlight_ids TEXT[] NOT NULL,
    -- Those of them that the user has seen.
    done_ids TEXT[] NOT NULL DEFAULT '{}',
    PRIMARY KEY (user_id, day)
);
