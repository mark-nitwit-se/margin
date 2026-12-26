-- Files that are stored once for each content, and the images of saved articles, which are the first to use them.

-- One row and one file for each distinct content, for all users. The file is `blobs/<first 2 characters>/<hash>` in the
-- data folder. Who may read a file comes from the rows that point to it, never from here. See blobs.rs.
CREATE TABLE blobs (
    -- SHA-256 of the bytes, in lower-case hex.
    hash TEXT PRIMARY KEY,
    size BIGINT NOT NULL,
    media_type TEXT NOT NULL,
    -- When this content was last stored. The sweep leaves new rows alone: the row that points to them can be on its way.
    created_at TIMESTAMPTZ NOT NULL
);

-- The copies of the images in an article. The HTML of the article does not change: the reader looks an image up by its
-- address, exactly as it stands in the `src` of the stored HTML.
CREATE TABLE document_images (
    doc_id TEXT NOT NULL,
    user_id TEXT NOT NULL,
    url TEXT NOT NULL,
    hash TEXT NOT NULL REFERENCES blobs (hash),
    FOREIGN KEY (doc_id, user_id) REFERENCES documents (id, user_id) ON DELETE CASCADE
);
-- An address can be longer than a B-tree index allows, so this is not a primary key on the address itself.
CREATE UNIQUE INDEX idx_document_images_url ON document_images (doc_id, md5(url));
CREATE INDEX idx_document_images_hash ON document_images (hash);
