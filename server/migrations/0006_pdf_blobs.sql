-- The file of a PDF is stored once for each content, like the images of articles. See blobs.rs.

-- The file of the document in `blobs`. `file_path` is only for a file from before this, until the server has moved it
-- to `blobs` in the background. A document has one of the two, or no file at all.
ALTER TABLE documents ADD COLUMN file_hash TEXT REFERENCES blobs (hash);
CREATE INDEX idx_documents_file_hash ON documents (file_hash) WHERE file_hash IS NOT NULL;
