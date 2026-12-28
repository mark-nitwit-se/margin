# A document and its text

Covers what may write the text and the metadata of a document, and how a row gets a new field. These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `server/src/documents.rs` | One document: its row for the clients, its text and files, edits, tags, the Trash, and a new attempt to read it |
| `server/src/text.rs` | `text::replace`, the one way to give a document another text |
| `server/src/metadata_tests.rs` | Edits of metadata, and that no job overwrites them |
| `server/src/row_fields.json`, `row_fields_tests.rs` | The names of the fields of a document, a highlight, a feed and a view, and the test that the real answers have them |
| `app/src/lib/fields.ts` | The names of the fields of the rows in `types.ts` and when they come (not their types), checked by the compiler, and compared by a test with `server/src/row_fields.json` |

## Rules

- **Another text for a document** goes through `text::replace`, under the lock of the document. It also does the search entry, the number of words, both places, `from_token`, `read_from` and `organized_at`. What must be different has a name in `NewText`. `Progress::Keep` is only for the first text, because a place that is there came from an import. The caller queues the images after it. The one exception is `store_reflow`, whose comment says why.
- **A saved document is never parsed again.** Highlights depend on this: an article highlight is a pair of character offsets into the text content of the stored HTML. The first exception: the text of a feed item is replaced by its full page at most once, and only while the document has no highlights (`full_text.rs`). The second: the text view of a PDF is made again by a newer `REFLOW_VERSION`, only while the document has no highlight in the text (`store_reflow` in `jobs/pdf.rs`). The third: an article whose text is the bytes of a PDF becomes that PDF, only while it has no highlights (`refetch_pdf`). Each start tries it until there is a final answer, which sets `pdf_refetched_at`. A client that shows the text of the feed says so with `feed_text` when it sends a highlight or the progress.
- **An edit of the metadata by the user wins** over every later write of the server. `documents.edited_fields` has the names of the columns that the user edited (`title`, `author`, `site_name`, `excerpt`, `image_url`, `published_at`), and `PATCH /api/documents/{id}` sets it. Code that writes one of these columns after the insert uses `db::unless_edited`, and takes the title and author for the search index from `RETURNING`. An undo sends `as_found`, which takes the mark away.
- **A new field of a document, highlight, feed or view** goes in `types.ts`, in `fields.ts` and in `server/src/row_fields.json`, or a test fails. `always` means that the server sends the name in each answer, also with null. `sometimes` means that it can leave the name out, and then the type must have a `?`. A `?` on a field with `always` is for rows of an older local copy or server. A field of a document that a list shows also goes in `rowKey`, if a change that waits can have it.
