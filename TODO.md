# TODO

What somebody can pick up. The most important comes first in each part. Keep each item to one or two lines. When an item is done, delete it; the git history is the record.

Two other files have the rest: `docs/KNOWN-LIMITS.md` has what is as it is, and why. `docs/MANUAL-CHECKS.md` has what a person must check, because an agent cannot.

The reference for features is Readwise Reader. The server calls no language model: help from one comes from outside, through the API. EPUB is out of scope in v1 (see `CLAUDE.md`).

## First: help from outside

The server has what a job needs, and `margin organize run` is that job (`docs/ORGANIZE.md`; `docs/DECISIONS.md`, "Help from outside"). What is left, in this order:

- [ ] **Topics screen:** merge two topics into one. Today: give the documents the other topic by hand, then delete the first.
- [ ] **A look across documents.** The job sees one document at a time. Another pass could write a page for each topic, find documents that belong together or say the same (the problem `duplicate`, which the job never sets), and suggest topics to merge.
- [ ] `margin organize run`: a way to leave documents out (a tag or a filter), because their text goes to Anthropic.
- [ ] `PUT /documents/{id}/organize` needs a condition, such as the `content_rev` that the job read. Without it, a text that changes between the second look of `margin organize run` and its write gets the answer about the old one.
- [ ] `margin organize run`: on Windows, a second Ctrl+C can leave `claude` running.
- [ ] Talk through the feature set, the code quality and the security with the owner: sorting and finding what was saved, also old things, counts more than the queue.

## Fixes and improvements

Small things: bugs, gaps and polish. Most are a few lines to a few hours.

### First

What can lose something of the user, leak something, or stop the server for everyone.

- [ ] A page with tens of thousands of elements inside each other, such as `<div>`, takes the HTML parser very long (40,000 took 35 seconds in a build without optimisation, and the time grows with the square). The one worker is busy for all users meanwhile. A limit on the depth before the page is parsed.
- [ ] A feed that takes all the memory when it is read (`refresh_feed`) runs again after every hard stop of the server. The other jobs that read something from outside are given up after three (`JobKind::after_stops`), but `give_up_after_stops` looks only at jobs with a document.
- [ ] A job with the content of an import (`import_content`) that stops the server runs again at each start. Jobs that read a page or a PDF are given up after three times (`give_up_after_stops`). (This looks done: `JobKind::after_stops` gives up on `import_content` too. Check it, then delete this line.)
- [ ] No memory limit on the PDF extraction child process. Only the time limit applies. `flatten.rs` has a budget of its own, but a page that is over it goes to `pdf-extract` as it is, which has none.
- [ ] The `Referer` of an image is right only until a redirect, because the HTTP client then sets it by itself. The next site gets the whole address of the image before the redirect, also on another origin. From https to http the header stays as it was, so an image on the origin of its page sends the whole address of the page on.
- [ ] The address of a feed item is stored without a check that it is http or https (`feeds::entry_key`). No attack is known; the safety is in the clients.
- [ ] The desktop app has no content security policy (`tauri.conf.json`), and its HTTP plugin allows every host. This matters only if the HTML sanitiser fails.
- [ ] An administrator can still take over another administrator in two steps: make them a member, then make a reset link. The other one sees it (signed out, no longer an administrator). To close it, a reset would have to start with the user, or the next sign-in should say that an administrator reset the password.
- [ ] A save sends all settings, so a window that was open before a change on another device puts the old settings back (also the layout of Home, the changed keys and the theme) when something is changed in it.
- [ ] A window that closes while the focus is still in the field of a note loses what was typed: the draft is stored when the user leaves the field.
- [ ] "Remove the copy from this device" also forgets a reading progress that was not sent yet, without a word. An invitation link that another person uses in a browser where somebody is signed in does the same, also with notes.
- [ ] A view, a folder or its name that another device changes replaces what the user types in the field of its name, if they stop for more than 3 seconds. The query of a view keeps the text.
- [ ] An import with two rows for one page (also with other tracking parameters or another fragment) keeps the first row only. The tags and the note of the second row are lost.
- [ ] A second import of a user is refused while the first is being stored, but only after its file has arrived. A ZIP of some GB is uploaded for nothing.
- [ ] The rest of an import that stops halfway comes only when the user imports the file again. The import history does not say that it stopped, only how many links it has.

### Server

- [ ] `POST /documents/bulk-move` (`bulk_move` in `documents.rs`) is not the same as the move of `POST /documents/bulk`: it does not make the documents seen, it also writes those that are there already (from = to), it can move a whole list to the Feed, and it answers only a number. So the two are not merged. The app still uses it (`bulkMove` in `api.ts`) and should use `/documents/bulk`. The old route stays for old clients.
- [ ] A feed with relative links (`<link>/posts/1</link>`, `href="/posts/1"`) stores them as they are, so "Open the original" and the full article do not work for its items. The parser can make them whole (`base_uri` of feed-rs), but then every such item that is there already comes a second time under its whole address: the known items must be found under both. `a_relative_link_is_kept_as_it_is` in `feeds_tests.rs` has what happens today.
- [ ] The Highlights screen shows at most 500 highlights. `/api/highlights` has `limit` and `offset`, but the app does not use them.
- [ ] Filtered views cannot use the tags of highlights. `filter.rs` needs a field for it (an `EXISTS` on `highlights`), a test and a row in the reference table.
- [ ] An import of Margin's own CSV reads each page from the web again, so an edited title is lost, and the author and the publication date are not taken. Rows without an address (uploaded PDFs) are skipped, and highlights have no import.
- [ ] Articles and their images have no export. Only PDFs are in the ZIP of uploaded files.
- [ ] An excerpt can be very long (one document of an import has 179,000 characters), and every list row carries it. Cut the excerpt of a row to the 2,000 characters that an edit allows, in a migration and at the import.
- [ ] Cover images in lists (`image_url`) still load from the original site. Copies need thumbnails.
- [ ] Only the `src` of an image is copied, not the variants in `srcset` and `<source>`.
- [ ] A feed item that waits for its full article behind a bulk move (low priority) does not move up in the queue when someone opens it.
- [ ] A feed item that links to a PDF keeps the text of the feed, also in the library. A way to turn it into a PDF.
- [ ] The text of a PDF is extracted once for each document, also when another document has the same file.
- [ ] A PDF is read into memory as a whole when someone opens it, up to 500 MB, also from the copy on the device. Uploads are not. From the copy, pdf.js could read parts of it (`PDFDataRangeTransport`).
- [ ] Feed polling and the Subscribe button do not use the job queue.
- [ ] "Retry failed" on an import runs at low priority, so it can wait a long time behind a backlog.
- [ ] A PDF whose text view failed (`pdf_text` is `failed`), or that has no search text, is tried again only by a new `REFLOW_VERSION`, except when its file was missing. A button for it.
- [ ] A PDF with a highlight in its text view keeps the text of the version that made it, with its wrong letters too, and nothing tells the user. Only its search text gets better. The reader could say that a better text is there, and what happens to the highlights.
- [ ] `pdf-extract` reads the character map of each font again on every page. A report of 704 pages takes 31 seconds in a release build on a fast Mac, almost all because of it (the limit is 60). Leaving out the characters that the document does not use would make the maps small.
- [ ] No request log. Add a trace layer for debugging. It must leave out what is secret in an address: all after `/s/` (public links) and the ticket of `/exports/download`.
- [ ] No limit on how many downloads of exports one user has running at the same time. Only the tickets that are not used have a limit.
- [ ] A download of an export that is running goes on after the user is turned off or signs out.
- [ ] `documents.from_token` is written with every text, and only `PDF_AS_TEXT` in `jobs/become_pdf.rs` reads it, which leaves such a page out of the repair of PDFs that were stored as text. Without that reader, the column and its writes can go.

### The app

- [ ] In a list, Enter on a button that got the focus by Tab ("Add link", the sidebar, the header) opens the selected document and does not press the button. `onKey` in `DocList.svelte` has only a few places where Enter stays with the button. The space bar works.
- [ ] In a list, Enter on a button that has the focus (from Tab) opens the document instead of pressing the button. Only the menu button, "Bulk actions" and the actions button of a row are right.
- [ ] Two quick resizes of one highlight that the server both refuses leave the first range, which was not saved, on the screen until the next list of highlights.
- [ ] A deleted highlight has no undo.
- [ ] Deleting a highlight that is already gone shows "Not found", though the result is right.
- [ ] A filtered view with a wrong query shows the same error twice when you press Enter and then leave the field: both save it (`saveQuery` in `DocList.svelte`).
- [ ] A change that waits for a server that hangs shows nothing until the answer or the end of the connection, which can take minutes.
- [ ] A slow answer to a feed list request can put an older list back for a moment (no sequence counter for `feeds`).
- [ ] Home reloads on each drop in the processing count during a large import.
- [ ] While a link is processing, the app asks `GET /api/counts` every few seconds. Since the server tells of changes, this is needed only without a stream. Take it out, or let it wait while there is one.
- [ ] A highlight made offline gets the time when it was sent, not when it was made. The queue has the time (`at`).
- [ ] A note with a conflict waits for the user, but only its own field and the number in Settings, Offline say so. A user who does not open the document again does not see it.
- [ ] A save of changed keys or of the theme that fails says nothing. The next save of any setting sends them again. Without one, the old keys and the old theme are back at the next start.
- [ ] The undo of a bulk action skips documents that were deleted for good in the meantime, and still says "Undone". It also moves back documents that were moved again after the action.
- [ ] The undo of a move of one document does not make it unseen again. The undo of a bulk move does.
- [ ] The keys for "Bump to top" and "Toggle seen" also work in the Trash, where they have no use. The buttons are not there.
- [ ] "Bump to top" and "Toggle seen" say nothing when they fail. "Toggle seen" shows only the dot of the row.
- [ ] A document that was opened from Home or Highlights has no next and previous one.
- [ ] The default letters do not work on a keyboard layout without Latin letters, such as Russian or Greek. A user can give each action a key of that layout in Settings. A fallback to the place of the key (`e.code`) would fix it.
- [ ] In the dark theme, the weakest text (`--faint`) has a contrast below 3:1 on the page background and on the focused row (2.7:1), and an article text on a yellow highlight under the mouse has 4.1:1. The other themes pass.
- [ ] A proxy in front of the server that refuses a large upload gives "Request failed (413)". Say that the limit is in the proxy (`docs/REVERSE-PROXY.md`).
- [ ] The cover image of some documents is a low quality site logo. Prefer an image from the article.
- [ ] A handle of a highlight does not turn the page at the edge of a page, and does not scroll the text at the edge of the view. The keys (`Shift+←/→`, `Alt+Shift+←/→`) go on to the next page.
- [ ] In a figure with several images, the keyboard reaches only the first one. A click works on each.
- [ ] Links to a place inside an article do nothing in any layout: the sanitizer takes the ids out. The direction of right-to-left text (`dir`) goes too.
- [ ] Somebody who reads a finished document again gets "Jump to furthest (100%)" each time, until "Set furthest place here" at the top. An action "Start over" could do both. The flag `furthest_here` of the PATCH is there for it.
- [ ] The import of a Margin CSV does not read the column `furthest_progress`. The furthest place starts at the progress of the file.
- [ ] Zoom level of a PDF is not saved per document.
- [ ] The sections of Home are moved with buttons only. Drag them too.
- [ ] The Daily Digest has no button for another selection, no choice of how many documents it has, and no email.
- [ ] Imported feeds have no live progress in the import history.
- [ ] Keyboard paragraph focus (arrow keys, then `H`) does not work in PDFs.
- [ ] A phone on its side is wider than 760 px, so it gets the sidebar and the wide layout, with little height left for the text.
- [ ] On a touch tablet, which has the wide bar of the reader, "Next document" and "Previous document" have no button.
- [ ] "Find in document" has no button in the wide layout, so a touch tablet from 900 px without a keyboard cannot open it.
- [ ] A jump to a highlight far down in an article with images stops too early when images on the way are not loaded yet: the browser takes the target of a smooth scroll at the start. Measured with ten images of 800 px: 5000 px short. The Home key can stop one image short for the same reason.
- [ ] The places in an article with images of an unknown size are an estimate until the images are there (`gapsIn` in `anchor.ts`). The size of a stored image could come from the server.
- [ ] A change of the tags, the note or the colour of a highlight has no undo.
- [ ] The text filter on the Highlights screen looks only in the highlights that are loaded (at most 500). The tag filter is done by the server.
- [ ] A new subscription starts without a folder. Its folder is chosen in the list after that.

### Project

- [ ] Choose the final name. "Margin" is a working name.
- [ ] Confirm the licence. The Cargo files say `AGPL-3.0-or-later`; there is no LICENSE file yet.
- [ ] Turn on private vulnerability reporting for the repository on GitHub (Settings, Advanced Security). `SECURITY.md` sends people there.
- [ ] More tests of the screens. `app/e2e` has the main ways through the app in Chromium at one size: the first account, saving, a highlight with its note, moving, offline, a PDF, a dialog and the palette. Nothing tests the phone layout, the pages of the paged layouts, reading aloud, feeds, settings, Organize or another browser.
- [ ] The random sequences of the queue (`queue-model.mjs`, also against the real server) have no notes, no progress, no text that was replaced (`feed_text`, and `content_rev` after "Fetch again") and no change of another device in between.
- [ ] Publish the image for real, so that nobody has to build it. `.github/workflows/image.yml` builds it for amd64 and arm64, by hand or for a tag `v*`, and has not run yet. Left: a first run, the visibility of the package (public cannot be undone), `docker-compose.yml` with the published image as its default, a signature, and a release process (version numbers, notes, and tests that passed before a tag publishes).

## Features

Larger pieces of work. Each one is its own iteration with a design and a brief. The order inside a group is the suggested order.

### Architecture

Decide and do these before more features. Each one gets more expensive as the code grows. Do them in this order.

BookOrbit is the model for how the project is packaged and run, as well as for the look. When a question comes up about deployment, setup, accounts or settings, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).

- [ ] **The rest of the Docker setup.** Secrets from files (`*_FILE`) and `APP_URL`, as BookOrbit has them, when something needs them.
- [ ] **Where the public server runs.** Open. A container host with managed Postgres (Fly.io, Railway, a VM). Vercel can host the static web UI and a sign-up site, not the server.
- [ ] **More for accounts.** Email (invitations, password reset, confirming an address), magic links, OIDC, two-factor sign-in, a change of email address, limits and quotas per user, and an export of all data of a user. Needed before a public server: email and quotas.
- [ ] **Offline sync.** The server part and reading offline are done (see `docs/DECISIONS.md`). Left:
  - [ ] **Add a link offline.** The entry in the queue is easy (`queue.ts`), and a link is safe to send twice because one address is one document. It needs a row for a document that the server does not know yet: the overlay must make one with status `processing`, and what the user does with it offline (tags, moving) needs its id. So the client must choose the id of the document too, and `POST /api/documents` must say what happens when the address is there already under another id. Views, feeds and uploads need an id from the client as well.
  - [ ] **Keep unsent changes across a new sign-in.** For the owner to decide. When a session ends (after 90 days, or removed on another device), the copy is deleted with all changes that wait, and the sign-in screen says how many of each kind are lost. Margin could keep them for the same user until the next sign-in. The price: what a user wrote stays on a device where nobody is signed in.
  - [ ] **Upload a PDF offline.** Today it is refused. The file has to wait in the copy, and its space counts before that of other files and must never be freed for them. The upload needs an id of the document from the client, so that the server makes one document when it arrives twice, and a row in the lists before the server knows it (the same as "Add a link offline").
  - [ ] **Full text search offline,** with the results of the server. Today it looks in titles, authors, sites, summaries, notes and tags.
  - [ ] **The Daily Digest offline,** and the filters `import:` and `published:`. A sync does not have the columns `import_id` and `published_time`, nor the digest.
  - [ ] **Every read from the copy,** also online, so that lists and documents show without a wait. Needs the search first.

### Getting content in

- [ ] **Browser extension for Firefox and Safari.** Today it is Chrome only.
- [ ] **Browser extension in the Chrome Web Store.** Today people load the folder by hand.
- [ ] **PDF uploads with an API token,** for a script or a phone. First: a limit on the size and number of files.
- [ ] **The extension with an API token.** It holds a session token today. A token can send a page, but at most 5 MB, and the extension also moves documents, which is closed to tokens.
- [ ] **Browser extension (save a selection).** Save the selected text as a highlight of the saved page.
- [ ] **Browser extension (highlight on the live page).** A bar on the page with tags, a note and the location, and highlights that map back onto the saved copy.
- [ ] **Email.** Two personal addresses, one that files into the Library and one into the Feed, for newsletters and forwarding. Newsletters keep the original layout as a second view.
- [ ] **YouTube.** Save a video with its transcript, play it beside the synced transcript, and follow a channel as a feed.
- [ ] **X threads.** Save a thread as one article.
- [ ] **Readwise highlights.** The Readwise Reader export (CSV and ZIP) has no highlights. They need an import of their own.
- [ ] **Markdown and HTML upload.** Today only PDFs can be uploaded.
- [ ] **Full article for each new feed item.** A setting on a feed to fetch the full article of each new item, and to put new items in the Inbox. A later Instapaper feed needs it.
- [ ] **Mobile share target.** Comes with the mobile apps.

### Reading

- [ ] **A snapshot tool for the figures of a PDF.** The text view has no images: a figure is only its caption.
- [ ] **Download a PDF with its highlights and notes in it.**
- [ ] **Text of a scanned PDF (OCR).** Today the text view says that the PDF is a scan.
- [ ] **A better text view of a PDF** (`reflow.rs`): bold and italic, tables as tables (today each row is a line), nested lists and lists with letters, and text from right to left. Raise `REFLOW_VERSION` with it: old PDFs without a highlight in the text then get the new one at the next start.
- [ ] **Listen with media keys and on the lock screen.** The Media Session API needs an audio element, and the speech of the browser has none.
- [ ] **The language of a page.** The server does not keep the `lang` of a saved page, only that of parts of the text. So the reader guesses the language for the voice (`language.ts`: 12 languages and some alphabets). A short text, or one in another language, gets the voice of the device.

### Highlights and notes

- [ ] **Resize a highlight on the pages of a PDF.** It has no handles: its offsets are into the text of pdf.js, and the server refuses a new range for it.
- [ ] **Show a highlight in both views of a PDF.** Today each view marks its own, and the Notebook has all. It needs a map between the text of a page (pdf.js) and the text view (`reflow.rs`), which can differ in hyphens, order and running headers.
- [ ] **Highlight a whole table as one object.** Today a selection over its cells is a highlight of text.
- [ ] **Highlight an image in a PDF.** Neither view of a PDF has images that the reader knows.
- [ ] **The daily review without a connection.** Changes of how often a highlight comes back, notes and tags wait, but the review of a new day and "Next" need the server. It needs a kind in the queue for "seen", and today's review in the copy.
- [ ] **The daily review of another open window.** What was seen elsewhere shows only after the next load of the review (a change in the library, a new visit), because "seen" does not sync.

### Sharing and integrations

- [ ] **Ready programs of the command line tool** (`margin`, `docs/CLI.md`) for macOS, Linux and Windows, and a Homebrew formula. Today it needs `cargo install --locked --path cli`. Completions for shells too.
- [ ] **`margin open <id>` in the command line tool.** Each document has an address in the web app (`/read/<id>`). Links to a document in notes are not built either.
- [ ] **The command line tool on Windows and Linux.** Its tests run in CI on Linux, but nobody has used it there or on Windows: hidden typing of the token, the place of the settings, the names of files.
- [ ] **Exports with an API token.** The exports by ticket stay closed to tokens, because a ticket is a second key. `GET /api/v1/notebooks` gives a token what the Markdown export has. Left: `margin export` cannot read the template in the settings, so it has `--template <file>`.
- [ ] **Highlights to note services** (Notion, or an endpoint that speaks the API of Readwise). Not built: they need the account and the key of the owner. Tools that read Markdown files, such as Obsidian and Logseq, have `margin export` (`docs/CLI.md`), which asks only for what changed and can run by itself.
- [ ] **More of `margin export`.** The `launchd` and `systemd` files in `docs/CLI.md` were not tried on a real login, and `--watch` was not tried on Windows. A document that only moved to another place or lost its tag keeps its file in an export with `--in` or `--tag`, and the tool does not say so.

### Platforms and sync

- [ ] **Windows and Linux builds.**
- [ ] **iOS and Android apps.** Bottom bar, swipes on rows, sheets.
- [ ] **Signed and notarised macOS build,** and an update channel.
