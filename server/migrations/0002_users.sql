-- Users. From here on, each document, feed, view and import belongs to one user.
--
-- What is in the database already belongs to the owner: a user with no email address and no password. The owner is
-- there from the start, also in a new database, and the first setup of the server gives the owner an email address
-- and a password (see `setup` in accounts.rs). So `user_id` never has to be empty.

CREATE TABLE users (
    id TEXT PRIMARY KEY,
    -- Trimmed and in lower case. Only the owner of a server that is not set up yet has none.
    email TEXT,
    name TEXT NOT NULL,
    role TEXT NOT NULL CHECK (role IN ('admin', 'member')),
    -- argon2id, in the PHC form.
    password_hash TEXT,
    -- A user with a time here cannot sign in, and their sessions do not work.
    disabled_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL,
    last_active_at TIMESTAMPTZ,
    CHECK ((email IS NULL) = (password_hash IS NULL))
);
CREATE UNIQUE INDEX idx_users_email ON users (email);
-- At most one owner waits for the setup.
CREATE UNIQUE INDEX idx_users_unclaimed ON users ((email IS NULL)) WHERE email IS NULL;

INSERT INTO users (id, name, role, created_at) VALUES (gen_random_uuid()::text, '', 'admin', date_trunc('milliseconds', now()));

-- Devices that are signed in. The token itself is not stored, only its SHA-256 hash.
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    token_hash BYTEA NOT NULL UNIQUE,
    device TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    last_used_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX idx_sessions_user ON sessions (user_id, last_used_at DESC);

-- Links that an admin gives to a person, which work once: an invitation to make an account, or a way to choose a
-- new password. Only the hash of the token is stored. A link that was used is deleted.
CREATE TABLE account_links (
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL CHECK (kind IN ('invite', 'reset')),
    token_hash BYTEA NOT NULL UNIQUE,
    -- Of an invitation: the address it is for, if the admin gave one, and the role of the new user.
    email TEXT,
    role TEXT CHECK (role IN ('admin', 'member')),
    -- Of a reset link: whose password it changes.
    user_id TEXT REFERENCES users (id) ON DELETE CASCADE,
    -- The links of an admin go away with the admin.
    created_by TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL,
    expires_at TIMESTAMPTZ NOT NULL,
    CHECK ((kind = 'reset') = (user_id IS NOT NULL)),
    CHECK ((kind = 'invite') = (role IS NOT NULL))
);

-- One statement for each table: a new column with a fixed default does not write the rows again.
DO $$
DECLARE
    owner TEXT := (SELECT id FROM users);
    tab TEXT;
BEGIN
    FOREACH tab IN ARRAY ARRAY['imports', 'feeds', 'documents', 'views', 'jobs'] LOOP
        EXECUTE format('ALTER TABLE %I ADD COLUMN user_id TEXT NOT NULL DEFAULT %L', tab, owner);
        EXECUTE format('ALTER TABLE %I ALTER COLUMN user_id DROP DEFAULT', tab);
    END LOOP;
END $$;

ALTER TABLE imports ADD FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
ALTER TABLE feeds ADD FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
ALTER TABLE documents ADD FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;
ALTER TABLE views ADD FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE;

-- A document can only point to a feed and an import of the same user, and a job has the user of its document or feed.
-- The database refuses anything else. (`SET NULL (column)` needs PostgreSQL 15.)
-- doc_tags, highlights and document_search have no user of their own: they belong to a document.
ALTER TABLE imports ADD UNIQUE (id, user_id);
ALTER TABLE feeds ADD UNIQUE (id, user_id);
ALTER TABLE documents ADD UNIQUE (id, user_id);
ALTER TABLE documents
    DROP CONSTRAINT documents_feed_id_fkey,
    DROP CONSTRAINT documents_import_id_fkey,
    ADD FOREIGN KEY (feed_id, user_id) REFERENCES feeds (id, user_id) ON DELETE SET NULL (feed_id),
    ADD FOREIGN KEY (import_id, user_id) REFERENCES imports (id, user_id) ON DELETE SET NULL (import_id);
ALTER TABLE jobs
    DROP CONSTRAINT jobs_doc_id_fkey,
    DROP CONSTRAINT jobs_feed_id_fkey,
    ADD FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE,
    ADD FOREIGN KEY (feed_id, user_id) REFERENCES feeds (id, user_id) ON DELETE CASCADE;

-- The size of the uploaded file in bytes. The server fills it in for older files when it starts.
ALTER TABLE documents ADD COLUMN file_size BIGINT;

DROP INDEX idx_feeds_url;
CREATE UNIQUE INDEX idx_feeds_url ON feeds (user_id, md5(url));
DROP INDEX idx_documents_location;
CREATE INDEX idx_documents_location ON documents (user_id, location, saved_at DESC, id DESC) WHERE deleted_at IS NULL;
DROP INDEX idx_documents_saved;
CREATE INDEX idx_documents_saved ON documents (user_id, saved_at DESC, id DESC) WHERE deleted_at IS NULL;
CREATE INDEX idx_documents_trash ON documents (user_id) WHERE deleted_at IS NOT NULL;
CREATE INDEX idx_imports_user ON imports (user_id, id DESC);
CREATE INDEX idx_views_user ON views (user_id, position);
-- The queue takes the next job of each user, and looks at whose turn it is. See `claim_next` in jobs.rs.
DROP INDEX idx_jobs_queue;
CREATE INDEX idx_jobs_queue ON jobs (user_id, priority, id) WHERE status = 'queued';
CREATE INDEX idx_jobs_turn ON jobs (user_id, started_at DESC) WHERE started_at IS NOT NULL;

-- Settings of each user: 'client' (the settings of the UI) and 'views_seeded'.
-- `settings` keeps those of the whole server: 'search_config' and 'registration_open'.
CREATE TABLE user_settings (
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    value JSONB NOT NULL,
    PRIMARY KEY (user_id, key)
);
INSERT INTO user_settings (user_id, key, value)
    SELECT u.id, s.key, s.value FROM settings s CROSS JOIN users u WHERE s.key IN ('client', 'views_seeded');
DELETE FROM settings WHERE key IN ('client', 'views_seeded');
