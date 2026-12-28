-- True if the text of the document is from a page that an API token sent. Whoever has the token chose what is in it, so the server
-- asks no other site for it: a request, or none, would say if the address was in the library (`images.rs`). Every statement that
-- replaces the text of a document sets it. No client needs it, so it is not in the triggers. The default is a constant, so no row
-- is written here.
ALTER TABLE documents ADD COLUMN from_token BOOLEAN NOT NULL DEFAULT FALSE;
