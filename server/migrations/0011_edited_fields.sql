-- The metadata that the user changed, as names of columns: title, author, site_name, excerpt, image_url, published_at.
-- Jobs leave these columns as they are. See `unless_edited` in db.rs.
ALTER TABLE documents ADD COLUMN edited_fields TEXT[] NOT NULL DEFAULT '{}';
