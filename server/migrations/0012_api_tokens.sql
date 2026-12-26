-- Keys that a user makes for a phone Shortcut or a script. A key can only add links (see `Access::UserOrToken` in
-- api.rs). It has no end: it works until the user revokes it, or an admin turns the user off. The token itself is not
-- stored, only its SHA-256 hash.
CREATE TABLE api_tokens (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    token_hash BYTEA NOT NULL UNIQUE,
    -- The last 4 characters of the token, so that the user can tell which one it is.
    hint TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL,
    -- Empty until the first use.
    last_used_at TIMESTAMPTZ
);
CREATE INDEX idx_api_tokens_user ON api_tokens (user_id, created_at DESC);
