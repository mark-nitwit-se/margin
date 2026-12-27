-- Some documents of the category 'article' have the bytes of a PDF as their text: an import stored a PDF that had the name of a page,
-- or a link was one. The server fetches these again as a PDF after it starts (`enqueue_pdfs_as_text` in jobs.rs). This says when
-- the site gave a final answer that is no PDF, so that it is not tried again. No client needs it, so it is not in the triggers.
ALTER TABLE documents ADD COLUMN pdf_refetched_at TIMESTAMPTZ;
