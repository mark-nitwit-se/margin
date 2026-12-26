-- Tickets for downloads. A link in a browser cannot send the session, so the client asks for a ticket first, and the link
-- has the ticket in it. A ticket gives one export of one user, once, and only for a minute. The ticket itself is not
-- stored, only its SHA-256 hash. See exports.rs.
CREATE TABLE export_tickets (
    token_hash BYTEA PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    what TEXT NOT NULL CHECK (what IN ('documents', 'feeds', 'highlights', 'files')),
    -- A download that starts before this can take as long as it needs.
    expires_at TIMESTAMPTZ NOT NULL,
    -- Empty until the download starts.
    used_at TIMESTAMPTZ
);
CREATE INDEX idx_export_tickets_user ON export_tickets (user_id);
CREATE INDEX idx_export_tickets_end ON export_tickets (expires_at);
