-- Public links. A row makes the highlights and the notes of one document readable for anyone who has its link (`/s/<secret>`),
-- without a sign-in. Turning a link off deletes the row. See shares.rs.
CREATE TABLE shares (
    -- One link for each document.
    doc_id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    -- SHA-256 of the secret in the link. The secret itself is nowhere, so a copy of the database opens no link.
    token_hash BYTEA NOT NULL UNIQUE,
    -- When this link was made. A new link takes the place of the old one, hash and date.
    created_at TIMESTAMPTZ NOT NULL,
    FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE
);

-- Clients see a share as `shared_at` of the document, so it has no `rev` of its own.
CREATE TRIGGER sync_shares_insert AFTER INSERT ON shares REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_shares_update AFTER UPDATE ON shares REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
CREATE TRIGGER sync_shares_delete AFTER DELETE ON shares REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION sync_touch_documents();
