-- The version of the PDF reader (`REFLOW_VERSION`) that gave the search text of a PDF. The text view has its own (`pdf_text_version`),
-- because a highlight in it holds the view back, but not the search text. No client needs it, so it is not in the triggers.
ALTER TABLE documents ADD COLUMN pdf_search_version INTEGER;
