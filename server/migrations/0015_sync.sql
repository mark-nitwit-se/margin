-- Changes that a client can ask for: "what is different since number N?". See sync.rs for the route and the rules.
--
-- Each user has one counter. Whatever changes something that a client keeps takes the next number of its user, and the
-- changed rows get that number in `rev`. The row of the counter stays locked until the transaction ends, so numbers become
-- visible in their order: who sees number 12 sees everything up to 12.
--
-- Triggers do this, not the server code: a statement that forgot it would make clients miss a change for ever.

CREATE TABLE sync_state (
    user_id TEXT PRIMARY KEY REFERENCES users (id) ON DELETE CASCADE,
    -- The last number that was taken. It starts at the time in milliseconds, not at 0: if an old backup without this table is
    -- restored, its numbers start after all that a client has seen, and not in the middle of them.
    rev BIGINT NOT NULL DEFAULT (extract(epoch FROM clock_timestamp()) * 1000)::bigint,
    -- The highest number of a deletion that is not remembered any more. Who has not seen it has to start again.
    pruned_rev BIGINT NOT NULL DEFAULT 0
);
INSERT INTO sync_state (user_id) SELECT id FROM users;
UPDATE sync_state SET pruned_rev = rev;

-- What was deleted for good. `kind` is the name of the table. The highlights of a deleted document are not in here: a client
-- drops them with the document. If an id is in here and in its table too, it was added again after the deletion.
CREATE TABLE sync_deleted (
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    id TEXT NOT NULL,
    rev BIGINT NOT NULL,
    deleted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, rev, kind, id)
);
CREATE INDEX idx_sync_deleted_time ON sync_deleted (deleted_at);

-- ---------------------------------------------------------------- columns

-- Rows from before this have 0. A first sync reads them all, whatever their number is.
ALTER TABLE documents ADD COLUMN rev BIGINT NOT NULL DEFAULT 0;
-- The number of the last change of what the reader shows: the text, the file, or the copies of the images.
ALTER TABLE documents ADD COLUMN content_rev BIGINT NOT NULL DEFAULT 0;
ALTER TABLE feeds ADD COLUMN rev BIGINT NOT NULL DEFAULT 0;
ALTER TABLE views ADD COLUMN rev BIGINT NOT NULL DEFAULT 0;
ALTER TABLE user_settings ADD COLUMN rev BIGINT NOT NULL DEFAULT 0;

-- A highlight gets the user of its document, for the index below and because the document can be gone when the highlight is
-- deleted. A trigger fills it in, and the foreign key makes sure that it is the right one.
ALTER TABLE highlights ADD COLUMN rev BIGINT NOT NULL DEFAULT 0, ADD COLUMN user_id TEXT;
UPDATE highlights h SET user_id = d.user_id FROM documents d WHERE d.id = h.doc_id;
ALTER TABLE highlights
    ALTER COLUMN user_id SET NOT NULL,
    DROP CONSTRAINT highlights_doc_id_fkey,
    ADD FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE;

-- "The rows of this user after number N", in an order that pages can follow: many rows can have the same number.
CREATE INDEX idx_documents_rev ON documents (user_id, rev, id);
CREATE INDEX idx_highlights_rev ON highlights (user_id, rev, id);
-- A user has few feeds and views. Their other indexes are enough.

-- ---------------------------------------------------------------- the counter

-- The number of this transaction for a user. The first call takes the next one, and the others give the same again: a bulk
-- action on 12,000 documents changes the counter once. `margin.sync` holds "<number> <user>" until the transaction ends. A
-- rollback, also to a savepoint, takes the number and the setting back together. A number is never below the time in
-- milliseconds, so after a restore the server does not give out the same numbers again for other changes. In a transaction for two users in turn, a
-- user can get several numbers, which does no harm.
-- The answer is NULL for a user who is being deleted: then there is nobody left who could sync.
CREATE FUNCTION sync_next(owner TEXT) RETURNS BIGINT LANGUAGE plpgsql AS $$
DECLARE
    held TEXT := current_setting('margin.sync', TRUE);
    n BIGINT;
BEGIN
    IF substr(held, strpos(held, ' ') + 1) = owner THEN
        RETURN split_part(held, ' ', 1)::bigint;
    END IF;
    INSERT INTO sync_state AS s (user_id) SELECT id FROM users WHERE id = owner
        ON CONFLICT (user_id) DO UPDATE
        SET rev = greatest(s.rev + 1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) RETURNING rev INTO n;
    IF n IS NOT NULL THEN
        PERFORM set_config('margin.sync', n || ' ' || owner, TRUE);
    END IF;
    RETURN n;
END $$;

-- ---------------------------------------------------------------- changed rows

-- Gives a new or changed row its number. For tables with `user_id` and `rev`.
CREATE FUNCTION sync_set_rev() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    NEW.rev := coalesce(sync_next(NEW.user_id), NEW.rev);
    RETURN NEW;
END $$;

-- The same for a document whose content is new.
CREATE FUNCTION sync_set_content_rev() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    NEW.rev := coalesce(sync_next(NEW.user_id), NEW.rev);
    NEW.content_rev := NEW.rev;
    RETURN NEW;
END $$;

-- The same for a new highlight, which first gets the user of its document.
CREATE FUNCTION sync_new_highlight() RETURNS TRIGGER LANGUAGE plpgsql AS $$
BEGIN
    SELECT user_id INTO NEW.user_id FROM documents WHERE id = NEW.doc_id;
    NEW.rev := coalesce(sync_next(NEW.user_id), NEW.rev);
    RETURN NEW;
END $$;

-- Gives a new number to the documents of the rows in `changed`, because their tags, their images or the number of their
-- highlights are part of what a client keeps of a document. With the argument 'content', also a new `content_rev`. It works
-- on all rows of a statement at once. A document that is being deleted is not there any more, and nothing happens.
CREATE FUNCTION sync_touch_documents() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    owner TEXT;
    n BIGINT;
BEGIN
    FOR owner IN SELECT DISTINCT d.user_id FROM changed c JOIN documents d ON d.id = c.doc_id LOOP
        n := sync_next(owner);
        IF TG_NARGS = 0 THEN
            UPDATE documents SET rev = n WHERE user_id = owner AND id IN (SELECT doc_id FROM changed) AND rev <> n;
        ELSE
            UPDATE documents SET rev = n, content_rev = n WHERE user_id = owner AND id IN (SELECT doc_id FROM changed) AND content_rev <> n;
        END IF;
    END LOOP;
    RETURN NULL;
END $$;

-- An update gives a number only if it changes a column in its trigger. The columns that are left out are those that no
-- client keeps: `sync_tests.rs` has them in a list, and a new column fails that test until somebody decides.
CREATE TRIGGER sync_insert BEFORE INSERT ON documents FOR EACH ROW EXECUTE FUNCTION sync_set_content_rev();
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, author, site_name, excerpt, image_url, word_count, category, location, seen,
        reading_progress, note, feed_id, published_at, published_time, edited_fields, saved_at, updated_at, last_opened_at, deleted_at,
        status, error, full_text ON documents
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.author, OLD.site_name, OLD.excerpt, OLD.image_url, OLD.word_count, OLD.category, OLD.location,
        OLD.seen, OLD.reading_progress, OLD.note, OLD.feed_id, OLD.published_at, OLD.published_time, OLD.edited_fields, OLD.saved_at,
        OLD.updated_at, OLD.last_opened_at, OLD.deleted_at, OLD.status, OLD.error, OLD.full_text)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.author, NEW.site_name, NEW.excerpt, NEW.image_url, NEW.word_count, NEW.category, NEW.location,
        NEW.seen, NEW.reading_progress, NEW.note, NEW.feed_id, NEW.published_at, NEW.published_time, NEW.edited_fields, NEW.saved_at,
        NEW.updated_at, NEW.last_opened_at, NEW.deleted_at, NEW.status, NEW.error, NEW.full_text))
    EXECUTE FUNCTION sync_set_rev();
-- What the reader shows. `full_text` counts when it becomes 'done': the text is then the full article, which the client has to
-- know of the copy that it has. A file that only moves to the store (it had a `file_path`) is still the same file. The text is
-- compared last, because that has to read it, and the list of columns keeps it out of updates that do not write it. The size of a
-- file comes with the file. For an old file it is filled in once, and a client has to hear of that.
CREATE TRIGGER sync_update_content BEFORE UPDATE OF content_html, status, category, file_hash, file_size, full_text ON documents
    FOR EACH ROW WHEN (OLD.status <> NEW.status OR OLD.category <> NEW.category
        OR (OLD.file_hash IS DISTINCT FROM NEW.file_hash AND OLD.file_path IS NULL)
        OR (OLD.file_size IS NULL AND NEW.file_size IS NOT NULL)
        OR (OLD.full_text IS NOT DISTINCT FROM 'done') <> (NEW.full_text IS NOT DISTINCT FROM 'done')
        OR OLD.content_html <> NEW.content_html)
    EXECUTE FUNCTION sync_set_content_rev();

CREATE TRIGGER sync_tags_insert AFTER INSERT ON doc_tags REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_tags_update AFTER UPDATE ON doc_tags REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_tags_delete AFTER DELETE ON doc_tags REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();

CREATE TRIGGER sync_images_insert AFTER INSERT ON document_images REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents('content');
CREATE TRIGGER sync_images_update AFTER UPDATE ON document_images REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents('content');
CREATE TRIGGER sync_images_delete AFTER DELETE ON document_images REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents('content');

CREATE TRIGGER sync_insert BEFORE INSERT ON highlights FOR EACH ROW EXECUTE FUNCTION sync_new_highlight();
CREATE TRIGGER sync_update BEFORE UPDATE OF text, note, color, tags, start_offset, end_offset, page, created_at, updated_at ON highlights
    FOR EACH ROW WHEN ((OLD.text, OLD.note, OLD.color, OLD.tags, OLD.start_offset, OLD.end_offset, OLD.page, OLD.created_at, OLD.updated_at)
        IS DISTINCT FROM (NEW.text, NEW.note, NEW.color, NEW.tags, NEW.start_offset, NEW.end_offset, NEW.page, NEW.created_at, NEW.updated_at))
    EXECUTE FUNCTION sync_set_rev();
-- `highlight_count` of the document.
CREATE TRIGGER sync_count_insert AFTER INSERT ON highlights REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_count_delete AFTER DELETE ON highlights REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();

-- Not `last_fetched_at`: each feed is polled every 15 minutes, and that would wake every client for nothing. A client gets its
-- value together with the next change of the feed.
CREATE TRIGGER sync_insert BEFORE INSERT ON feeds FOR EACH ROW EXECUTE FUNCTION sync_set_rev();
CREATE TRIGGER sync_update BEFORE UPDATE OF url, title, site_url, folder, last_error, created_at ON feeds
    FOR EACH ROW WHEN ((OLD.url, OLD.title, OLD.site_url, OLD.folder, OLD.last_error, OLD.created_at)
        IS DISTINCT FROM (NEW.url, NEW.title, NEW.site_url, NEW.folder, NEW.last_error, NEW.created_at))
    EXECUTE FUNCTION sync_set_rev();

CREATE TRIGGER sync_insert BEFORE INSERT ON views FOR EACH ROW EXECUTE FUNCTION sync_set_rev();
CREATE TRIGGER sync_update BEFORE UPDATE OF name, query, icon, pinned, on_home, show_count, split, sort, position, created_at ON views
    FOR EACH ROW WHEN ((OLD.name, OLD.query, OLD.icon, OLD.pinned, OLD.on_home, OLD.show_count, OLD.split, OLD.sort, OLD.position, OLD.created_at)
        IS DISTINCT FROM (NEW.name, NEW.query, NEW.icon, NEW.pinned, NEW.on_home, NEW.show_count, NEW.split, NEW.sort, NEW.position, NEW.created_at))
    EXECUTE FUNCTION sync_set_rev();

-- Only the settings of the UI. The other keys are notes of the server.
CREATE TRIGGER sync_insert BEFORE INSERT ON user_settings FOR EACH ROW WHEN (NEW.key = 'client') EXECUTE FUNCTION sync_set_rev();
CREATE TRIGGER sync_update BEFORE UPDATE OF key, value ON user_settings
    FOR EACH ROW WHEN (NEW.key = 'client' AND OLD.value IS DISTINCT FROM NEW.value) EXECUTE FUNCTION sync_set_rev();

-- ---------------------------------------------------------------- deleted rows

-- Remembers the rows that a statement deleted, which are in `gone`. The user can be on the way out too: then there is nothing
-- to remember, and a row that points to the user would stop the deletion.
CREATE FUNCTION sync_remember_deleted() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    owner TEXT;
    n BIGINT;
BEGIN
    FOR owner IN SELECT DISTINCT g.user_id FROM gone g JOIN users u ON u.id = g.user_id LOOP
        n := sync_next(owner);
        INSERT INTO sync_deleted (user_id, kind, id, rev) SELECT owner, TG_TABLE_NAME, id, n FROM gone WHERE user_id = owner ON CONFLICT DO NOTHING;
    END LOOP;
    RETURN NULL;
END $$;

-- The same for highlights, without those that go with their document.
CREATE FUNCTION sync_remember_deleted_highlights() RETURNS TRIGGER LANGUAGE plpgsql AS $$
DECLARE
    owner TEXT;
    n BIGINT;
BEGIN
    FOR owner IN SELECT DISTINCT d.user_id FROM gone g JOIN documents d ON d.id = g.doc_id JOIN users u ON u.id = d.user_id LOOP
        n := sync_next(owner);
        INSERT INTO sync_deleted (user_id, kind, id, rev)
            SELECT owner, 'highlights', g.id, n FROM gone g JOIN documents d ON d.id = g.doc_id WHERE d.user_id = owner ON CONFLICT DO NOTHING;
    END LOOP;
    RETURN NULL;
END $$;

CREATE TRIGGER sync_delete AFTER DELETE ON documents REFERENCING OLD TABLE AS gone FOR EACH STATEMENT EXECUTE FUNCTION sync_remember_deleted();
CREATE TRIGGER sync_delete AFTER DELETE ON feeds REFERENCING OLD TABLE AS gone FOR EACH STATEMENT EXECUTE FUNCTION sync_remember_deleted();
CREATE TRIGGER sync_delete AFTER DELETE ON views REFERENCING OLD TABLE AS gone FOR EACH STATEMENT EXECUTE FUNCTION sync_remember_deleted();
CREATE TRIGGER sync_delete AFTER DELETE ON highlights REFERENCING OLD TABLE AS gone FOR EACH STATEMENT EXECUTE FUNCTION sync_remember_deleted_highlights();
