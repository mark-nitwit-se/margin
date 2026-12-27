-- What a job outside the server says about a document: a summary, a kind, topics, a language, a problem. The server never calls a
-- model. A program with an API token of the scope `organize` writes these, and the user can. See organize.rs, which has the values that
-- are allowed: the lists there can grow without a migration.
ALTER TABLE documents
    -- Plain text, never HTML. A program wrote it that read text from strangers, so every client must show it as text.
    ADD COLUMN summary TEXT,
    ADD COLUMN kind TEXT,
    -- Two letters, such as `en`.
    ADD COLUMN language TEXT,
    -- Why the text is not what the user wanted to save, such as `captcha`. NULL: nothing is wrong.
    ADD COLUMN problem TEXT,
    -- When a token last wrote here, and the version of its instructions. The job asks for what has none, or an old one.
    ADD COLUMN organized_at TIMESTAMPTZ,
    ADD COLUMN organize_version INTEGER,
    -- The title from before a token replaced it. Not NULL means: the title of now is from a token and not from the user, although `title`
    -- is in `edited_fields`, which keeps the jobs of the server away from it.
    ADD COLUMN found_title TEXT;

-- The topics of a user. They are apart from the tags, which belong to the user alone.
CREATE TABLE topics (
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- Such as `ai` or `ai/coding-agents`. ASCII only.
    name TEXT NOT NULL,
    description TEXT NOT NULL DEFAULT '',
    -- 'machine': a token made it, and the user has not changed it since.
    made_by TEXT NOT NULL CHECK (made_by IN ('user', 'machine')),
    created_at TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (user_id, name)
);

CREATE TABLE doc_topics (
    doc_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    name TEXT NOT NULL,
    PRIMARY KEY (doc_id, name),
    FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (user_id, name) REFERENCES topics (user_id, name) ON DELETE CASCADE ON UPDATE CASCADE
);
CREATE INDEX idx_doc_topics_name ON doc_topics (user_id, name);

-- What changed, so that the user can see it and take it back. A write of a token goes into the newest row of the document if that is from the
-- same token, and else each write that changed something has a row.
CREATE TABLE organize_log (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    user_id TEXT NOT NULL,
    doc_id TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL,
    -- The API token that wrote. NULL: the user. The token can be gone, so this points to nothing.
    token_id TEXT,
    -- The fields that changed, and only those: `title`, `summary`, `kind`, `language`, `problem`, `topics` (a list).
    before JSONB NOT NULL,
    after JSONB NOT NULL,
    -- Who had these fields before, so that an undo gives that back too: those that the user had set, and `found_title`.
    held_before TEXT[] NOT NULL DEFAULT '{}',
    found_title_before TEXT,
    -- And `found_title` after it: not null if the title was then one of a token.
    found_title_after TEXT,
    FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE
);
CREATE INDEX idx_organize_log_doc ON organize_log (doc_id, user_id, id);

-- 'organize' reads as 'read' does, and writes the columns above. It does not add links.
ALTER TABLE api_tokens DROP CONSTRAINT api_tokens_scope_check;
ALTER TABLE api_tokens ADD CONSTRAINT api_tokens_scope_check CHECK (scope IN ('add', 'read', 'organize'));

-- As in `0018_pdf_text.sql`, with what clients show: `summary`, `kind`, `language` and `problem`. Not `organized_at`,
-- `organize_version` and `found_title`, which only the server and the job use. No row changes here, so no client loads anything again: a
-- row without these fields has none of them.
DROP TRIGGER sync_update ON documents;
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, author, site_name, excerpt, image_url, word_count, category, location, seen,
        reading_progress, furthest_progress, note, feed_id, published_at, published_time, edited_fields, saved_at, updated_at, last_opened_at,
        deleted_at, status, error, full_text, pdf_text, summary, kind, language, problem ON documents
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.author, OLD.site_name, OLD.excerpt, OLD.image_url, OLD.word_count, OLD.category, OLD.location,
        OLD.seen, OLD.reading_progress, OLD.furthest_progress, OLD.note, OLD.feed_id, OLD.published_at, OLD.published_time, OLD.edited_fields,
        OLD.saved_at, OLD.updated_at, OLD.last_opened_at, OLD.deleted_at, OLD.status, OLD.error, OLD.full_text, OLD.pdf_text,
        OLD.summary, OLD.kind, OLD.language, OLD.problem)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.author, NEW.site_name, NEW.excerpt, NEW.image_url, NEW.word_count, NEW.category, NEW.location,
        NEW.seen, NEW.reading_progress, NEW.furthest_progress, NEW.note, NEW.feed_id, NEW.published_at, NEW.published_time, NEW.edited_fields,
        NEW.saved_at, NEW.updated_at, NEW.last_opened_at, NEW.deleted_at, NEW.status, NEW.error, NEW.full_text, NEW.pdf_text,
        NEW.summary, NEW.kind, NEW.language, NEW.problem))
    EXECUTE FUNCTION sync_set_rev();

-- The topics of a document are part of its row, as its tags are. The table `topics` has no `rev`: a client gets the names with the
-- documents, and asks the server for the descriptions.
CREATE TRIGGER sync_topics_insert AFTER INSERT ON doc_topics REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_topics_update AFTER UPDATE ON doc_topics REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_topics_delete AFTER DELETE ON doc_topics REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
