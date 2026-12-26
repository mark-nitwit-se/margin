-- The address in the form that lookups compare: without tracking parameters, fragment and the slash at the end. `url` stays
-- as the user gave it. Only `address::key` makes this value. The server fills in the rows from before this in the
-- background when it starts (`address::fill_keys`), so a row can have an address and no key for a while.
ALTER TABLE documents ADD COLUMN url_key TEXT;
-- An address can be longer than an index entry, so the index has its hash.
CREATE INDEX idx_documents_url_key ON documents (user_id, md5(url_key)) WHERE url_key IS NOT NULL;
CREATE INDEX idx_documents_no_url_key ON documents (user_id, id) WHERE url IS NOT NULL AND url_key IS NULL;
