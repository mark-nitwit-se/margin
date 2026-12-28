# The text of a PDF

Covers the text view of a PDF, its search text, the child process that reads the file, and what the reader must know of both views. These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `server/src/pdf.rs` | PDF text and title extraction. Runs in a child process (`margin-server extract-pdf`). |
| `server/src/flatten.rs` | Runs before the PDF library: makes the content of each page one stream of text, with the forms in it and a name of its own for each font |
| `server/src/reflow.rs` | The text view of a PDF: makes paragraphs, headings and lists from the places of its characters. Pure functions, run in the same child process. |
| `server/src/reflow_measure.rs` | Compares the text view of a folder of real PDFs with their search text (an ignored test, see "The text view of a PDF") |
| `server/src/jobs/pdf.rs` | `extract_pdf` and `reflow_pdf`: the search text and the text view of a PDF, the child process that reads it, and the search for old PDFs without a view |

## Rules

- **The text view of a PDF** is its `content_html`, made by `extract_pdf`, or by `reflow_pdf` for old PDFs. `pdf_text` says what is there (`done`, `truncated`, `none` for a scan, `failed`, NULL while it is not made), and `pdf_text_version` which version tried it. `failed` without a version means that nobody tried, because the file was missing: the next start looks again (`not_tried`). Only `store_reflow` writes a text, under the lock of the document. Raise `REFLOW_VERSION` when the text of existing PDFs changes: each version tries a PDF once. Empty `<span data-page>` elements mark where the pages begin (`data-empty`: no text on it, `data-last`: the text was cut here). They have no text, so nothing may put a character in them.
  - **The child process** prints two lines of JSON: the search text and the title, then the text view. What came before a kill counts. All work on a page has a limit (`Limits`, `MOST_GLYPHS`), because the PDF decides how much there is.
  - **Wrong or missing letters** come from wrong widths or places far more often than from `reflow.rs`: look at what the library gives first. After a change to `pdf.rs`, `flatten.rs` or `reflow.rs`, run the measure on real PDFs: `MARGIN_PDF_FOLDER=… cargo test -p margin-server --release measure_pdfs -- --ignored --nocapture`. Each letter of the search text must be in the view, in a header that was removed, or in text that runs another way, and `flatten.rs` may not take any from the search text. It prints numbers only. `flatten.rs` drops every operator that it does not know, so one that places text must be added there.
  - **The budget of `flatten.rs`.** All that a PDF can repeat (a form, a font, a stream) must count in `Budget`, before the work and in bytes, and a page changes as a whole or not at all. The document changes only after all pages are read. Text that is lost there must make its page count as failed.
  - **The search text** of an old PDF is made again by the same `reflow_pdf` job (`store_search_text`), once for each version (`pdf_search_version`), also if a highlight holds the view. A text with less than 80 % of the letters of the old one replaces neither (`much_shorter`).
  - **Highlights.** With `page` the offsets are into the text of that page, without it into `content_html`. `text_page` is only for the order and the label. The order is in `HL_ORDER` (`highlights.rs`) and in `byPosition` (`highlight.ts`): change both. A view marks only its own kind (`textMarks` in `Reader.svelte`).
  - **The place** that is stored is always that of the pages. In `Reader.svelte` every place is a stored one, and only `stored` and `inText` translate where it meets pixels. The end of a `truncated` text is not the end of the PDF (`PlaceMap.end`).
  - In `Reader.svelte`, `pdfPages` asks if the pages show. Do not ask for the category `pdf` there: in its text view a PDF is an article.
  - While a text is made, the reader asks `POST /api/documents/{id}/pdf-text`, never `api.doc`: that marks the document as opened, and every device syncs. It stops when `job` in the answer is not `waits`.
  - A device keeps 100 MB of PDF texts (`PDF_TEXTS` in `syncrules.ts`). `planContent` alone decides which.
