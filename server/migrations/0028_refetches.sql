-- The new version of an article that the user asked for with "Fetch again". It waits here until the user keeps it or stays with the old
-- one: until then nothing changes the text of the document. See refetch.rs.
CREATE TABLE refetches (
    -- One new version for each document.
    doc_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    -- Another one for each fetch, so that a client keeps the version that it showed, and a job knows if it still has a use.
    id TEXT NOT NULL,
    state TEXT NOT NULL CHECK (state IN ('pending', 'ready', 'failed')),
    -- Why the fetch failed, in words for the user.
    error TEXT,
    -- What was found. `html` is sanitised, and only a version that is ready has it.
    html TEXT CHECK ((html IS NOT NULL) = (state = 'ready')),
    word_count BIGINT NOT NULL DEFAULT 0,
    title TEXT,
    author TEXT,
    site_name TEXT,
    excerpt TEXT,
    image_url TEXT,
    published_at TEXT,
    asked_at TIMESTAMPTZ NOT NULL,
    fetched_at TIMESTAMPTZ,
    FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE
);

-- Clients see the state as `refetch` of the document, so it has no `rev` of its own.
CREATE TRIGGER sync_refetches_insert AFTER INSERT ON refetches REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_refetches_update AFTER UPDATE ON refetches REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_refetches_delete AFTER DELETE ON refetches REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();

-- The `content_rev` that the document got when a new version took the place of its text. A client that had an older one has offsets into
-- the old text. NULL: the text was never replaced this way. It has no trigger, because the new text gives the row a number already.
ALTER TABLE documents ADD COLUMN replaced_rev BIGINT;
