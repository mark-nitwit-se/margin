# TODO

What we want to build, and what we know is not right yet. Keep each item to one or two lines. When an item is done, delete it; the git history is the record.

The reference for features is Readwise Reader. The server calls no language model: help from one comes from outside, through the API. EPUB is out of scope in v1 (see `CLAUDE.md`).

## First: help from outside

The server has what a job needs, and `margin organize run` is that job (`docs/ORGANIZE.md`; `docs/DECISIONS.md`, "Help from outside"). What is left, in this order:

- [ ] **Topics screen:** merge two topics into one. Today: give the documents the other topic by hand, then delete the first.
- [ ] **A look across documents.** The job sees one document at a time. Another pass could write a page for each topic, find documents that belong together or say the same (the problem `duplicate`, which the job never sets), and suggest topics to merge.
- [ ] A title that the job corrected before the server had `found_title` in the row: a client with an older copy shows "Title corrected" offline only after something else in that document changes. Online the reader gets it with the document.
- [ ] `margin organize run`: a way to leave documents out (a tag or a filter), because their text goes to Anthropic.
- [ ] `margin organize run`: not tested yet with a real usage limit (its message is taken from the documentation of Claude Code), from a real launchd or systemd timer, and on Windows. There, only the program itself is ended after the time limit, not what it started.
- [ ] `PUT /documents/{id}/organize` needs a condition, such as the `content_rev` that the job read. Without it, a text that changes between the second look of `margin organize run` and its write gets the answer about the old one.
- [ ] `margin organize run`: on Windows, a second Ctrl+C can leave `claude` running.
- [ ] Two `organize` tokens that write to one document in turn get a row in the log each time, up to the limit of a day. Old rows of the log are never deleted. They go with their document.
- [ ] A token can change a title between the moment the user looks at the preview of a public link and makes the link. After that it cannot.
- [ ] Talk through the feature set, the code quality and the security with the owner: sorting and finding what was saved, also old things, counts more than the queue.

## Features

Larger pieces of work. Each one is its own iteration with a design and a brief. The order inside a group is the suggested order.

### Architecture

Decide and do these before more features. Each one gets more expensive as the code grows. Do them in this order.

BookOrbit is the model for how the project is packaged and run, as well as for the look. When a question comes up about deployment, setup, accounts or settings, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).

- [ ] **The rest of the Docker setup.** Secrets from files (`*_FILE`) and `APP_URL`, as BookOrbit has them, when something needs them. A guide for a reverse proxy.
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
- [ ] **Send to Kindle.** Not built, by a decision of the owner: it works by email, and the server sends none.
- [ ] **A shared bundle of a view.** Not built, by a decision of the owner. One document can have a public link to its highlights and notes (`server/src/shares.rs`).

### Platforms and sync

- [ ] **Windows and Linux builds.**
- [ ] **iOS and Android apps.** Bottom bar, swipes on rows, sheets.
- [ ] **Signed and notarised macOS build,** and an update channel.

## Fixes and improvements

Small things: bugs, gaps and polish. Most are a few lines to a few hours.

- [ ] Two quick resizes of one highlight that the server both refuses leave the first range, which was not saved, on the screen until the next list of highlights.
- [ ] A deleted highlight has no undo.
- [ ] Deleting a highlight that is already gone shows "Not found", though the result is right.
- [ ] An excerpt can be very long (one document of an import has 179,000 characters), and every list row carries it. Cut the excerpt of a row to the 2,000 characters that an edit allows, in a migration and at the import.
- [ ] A large import holds the counter of its user until it is stored, and the other changes of that user wait for it. Store it in parts if somebody notices.
- [ ] The time of the last fetch of a feed is old in a local copy: it does not count as a change, or every poll would wake every client.

### To check by hand with a real voice

No agent has heard a voice: the browser of an agent has voices, but no sound. All of "Listen" was tested with a simulated one. In this order:

1. [ ] In the console of Safari, `speechSynthesis.getVoices().filter(v => v.default).length`. More than 1 means that Safari calls several voices the default, as `voiceFor` expects.
2. [ ] Listen to a long article (`P`) in Chrome, Safari, Firefox, Margin.app and on an iPhone. It starts at once, in a voice of the right language, and nothing is cut off or said twice. Try the speeds 0.75, 2 and 3, another voice, "Pages" (a page turns at the right word), and a scroll with a push while it speaks. The voice stops when the window closes.
3. [ ] Pause for 60 seconds and go on.
4. [ ] In Chrome, allow the online voices, and listen to a long sentence with a Google voice at 0.75. It must not fall silent after 15 seconds. Without a connection, the message about the voice shows.
5. [ ] Lock the phone while it speaks, and come back. Then put a tab in the background for 10 minutes.

### To check by hand in Margin.app

No agent can see the app window, so a person must check these.

- [ ] The app starts, and goes to lists, documents and Settings as before: the web app has the place in the address now, and the desktop app must not use it.
- [ ] The app works with a server from before `/api/v1` (it asks there once, then uses `/api`) and with a new one. An agent tested this only in a browser, with a small proxy that answered 404 for `/api/v1`.
- [ ] "Share highlights…" in the Info panel: the link starts with the address of the server, and "Copy" works.
- [ ] The app connects to a server, signs in and loads the library (requests go through the Tauri HTTP plugin). An invitation link works in the server address field.
- [ ] PDF text selection and highlights in the macOS WebKit engine. All tests so far were in Chromium.
- [ ] The handles and the frame of an image in the macOS WebKit engine, in Safari and in Firefox: the words change colour while a handle moves (the CSS Custom Highlight API), `Alt` with the mouse goes by characters, and Escape gives the old range back. On paper the frame of an image shows, and not in "Print without annotations".
- [ ] The text view of a PDF (`X`), also in Safari and Firefox: a highlight over the line "Page 12" does not have the label in its text, and the three layouts, the print and the switch at the same place work. On a phone: the hint, and a selection with a finger over such a line.
- [ ] The text view of real PDFs in the reader: a paper with two columns, a report with tables, a book and a slide deck. An agent compared the letters of 51 real ones (`reflow_measure.rs`) and read samples of the HTML, not in the browser.
- [ ] The stored images of an article show in the app, also when the original site is gone (they are fetched through the HTTP plugin).
- [ ] PDF upload and import file choice through the app (multipart upload through the HTTP plugin).
- [ ] A large import upload: the CSV and the ZIP file (hundreds of MB) of Readwise Reader. The HTTP plugin may hold all of it in memory.
- [ ] A file dropped on the app window reaches the page (PDF and import files).
- [ ] `confirm()` dialogs work in the app (Empty Trash, delete view, unsubscribe). If not, replace them with an in-app dialog.
- [ ] External links open in the system browser.
- [ ] The window drag region and the traffic light buttons look right.
- [ ] A pinned view can be dragged to a new place in the sidebar, Escape cancels the drag, and a click still opens the view.
- [ ] The Daily Digest card shows on Home, and an item is marked done after reading it in the app.
- [ ] `Shift+M` opens "Edit metadata" in a list and in the reader, the date field has a usable date picker, Enter saves from each field, and the keys work again after the dialog closes.
- [ ] In a dialog, Escape in an open list or picker closes only that, not the dialog: the date in "Edit metadata", the kind in "Edit summary and topics", the suggested tags in "Bulk actions". (The browser of an agent does not show them.)
- [ ] The dialogs in the macOS WebKit engine: Escape and Tab in each, the focus goes back to a field after `⌘K` and Escape, the text of a field is still selected when "Edit metadata" opens, Escape does not end the full screen of the window, and a file that is dropped on a dialog does not open in place of the app.
- [ ] `#` with Shift now deletes in a list and in the reader (on a US keyboard it did nothing before), and Undo (`Z`) brings the document back.
- [ ] The single-key shortcuts work in the macOS WebKit engine, also `?`. In Settings, Keyboard, a changed key works at once and after a restart, and `⌘K` during "Press a key" does not open the palette.
- [ ] `Shift+B` opens "Bulk actions" in a list. The arrow keys, Enter and Escape work in each step, the tag field suggests tags, Enter held down does not also confirm, and Undo (`Z`) brings everything back.
- [ ] Each theme (Settings, General) in the app: the area behind the traffic light buttons, the scrollbars, the date picker and the menus of fields fit the theme, and Automatic follows the system. At the start the window is dark for a moment, because `backgroundColor` in `tauri.conf.json` is fixed.
- [ ] A long list (more than 200 documents) loads on while you scroll with a trackpad and while `J` is held down, and does not jump.
- [ ] `Shift+J` and `Shift+K` open the next and the previous document in the reader.
- [ ] In light and sepia, the ring of a button after Tab shows in the macOS WebKit engine.
- [ ] "Download" in Settings, Export opens the system browser, and the browser saves the file (each of the four).
- [ ] `⌘F` in the reader, in the app and in Safari: the bar opens, the matches are marked in an article, on a highlight and in a PDF (WebKit has the CSS Custom Highlight API from Safari 17.2), and the underline shows. A second `⌘F` opens the find of the browser in Safari and does no harm in the app. Holding Enter down goes through the matches.
- [ ] On an older Safari or macOS, without that API, the current match is selected and the focus stays in the field of the find. Type a word slowly, with pauses: every letter reaches the field.
- [ ] `Ctrl+F` in the reader in Firefox (`⌘F` on a Mac): the matches are marked in an article and in a PDF, Enter and Escape work, and typing with pauses keeps every letter. Do it once in a Firefox before 140 too, which has no CSS Custom Highlight API and selects the match.
- [ ] `Shift+T` after a highlight opens its tags, and the arrow keys and Enter take a suggestion.
- [ ] "Print" in the reader and `⌘P` in the app open the print dialog of the system with the article alone, twice in a row too, and the title and the reading place are right after it. "Print without annotations" has none on the paper. In the app, `window.print()` is a command of Tauri that needs `core:webview:allow-print`. If it is refused, the reader says "Margin cannot print here". "Print" of a PDF shows a message with "Download" there, and that saves the file.
- [ ] The layouts "Pages" and "Columns" in the macOS WebKit engine: pages turn with the keys and with a trackpad (one page for each push), and highlights and their popover are in the right place in both columns.

- [ ] Files offline in the app and in Safari (WebKit): Settings, Offline counts the PDFs and images, and with the server stopped a PDF opens with its highlights and an article shows its images, also after a restart. WebKit has had errors with files in IndexedDB. The files come through the HTTP plugin in the app.
- [ ] A device that is really full: Margin says so in Settings, and a change made offline still waits and arrives. An agent only simulated the error of the browser.
- [ ] Offline in the app: with the server stopped, Margin.app starts and shows the library, a kept article opens, "Offline" is in the sidebar, a change waits (move, tag, highlight, note), and all goes back to normal and the changes arrive when the server runs again. The app has no service worker and needs none.
- [ ] Daily review: the keys (`⇧R`, `J`, `+`, `-`, `X`), Copy, and the way back from the document. Settings, Format of a notebook: the preview is the same as the downloaded file.

### To check by hand in Chrome

No agent has loaded the extension in a real Chrome. Its popup was tested in a normal page with a stub of `chrome.*`.

- [ ] The extension loads from `extension/` without errors, and its icon shows.
- [ ] Sign-in works, to a server on https and to one on plain http in the home network. The extension has no host permission, so this depends on the CORS headers of the server.
- [ ] A page behind a login is saved with its full text.
- [ ] `Alt+Shift+S` opens the popup and saves the page.
- [ ] A very large page (some MB) is saved, and one over 10 MB gets the plain message. So do a `chrome://` page, the Web Store and a PDF.
- [ ] "Open in Margin" opens a tab with the saved document.

- [ ] The sign-in page of a proxy in front of Margin (Cloudflare Access, for example) after its session has ended: the status line says "Server not reached", and Reload shows that page. Only a simulated 403 page was tested.
- [ ] Offline in Firefox and Safari: only the Browser pane (Chromium) was tested. Also a private window, where Settings must say why there is no copy.
- [ ] The real print dialog and paper, in Chrome, Safari and Firefox: "Print", "Print without annotations", `Cmd/Ctrl+P` and the menu of the browser. Look at an article with images, a wide table and code, and at a black-and-white print of the highlights. An agent saw the print styles on the screen, and a PDF that Chrome made of a copy of the page.
- [ ] "Print" of a PDF opens the print dialog with the file itself in Chrome, Safari and Firefox, and after the dialog the keys of the reader work. An agent only checked the call.
- [ ] In "Pages", click a link in an article, come back to Margin, read on some pages, go to another window and come back: the page stays. An agent only sent the event of the focus by script.
- [ ] The layouts "Pages" and "Columns" in Safari and Firefox, and with a real trackpad: one push turns one page, and two quick pushes turn two. An agent only sent events by script.

### To check by hand on a phone

The phone layout was only seen in a browser pane of 375 and 320 px that emulates a phone. Check it in Safari on an iPhone and in Chrome on an Android phone.

- [ ] Back and Forward with a swipe from the edge, and the Back button of Android: from a document to its list, and with the menu open. Also Back in Safari and Firefox on a computer. Only Chromium was tested.
- [ ] Select text in an article and in a PDF by a long press, move the ends, and tap "Highlight". The menu of the system must not cover the button, and the tap must not lose the selection.
- [ ] The on-screen keyboard with a dialog open (Add a link, the palette, Edit metadata): the field and the buttons stay in reach. Safari must not zoom in on a field.
- [ ] A tap beside a dialog closes it, and the list of a dialog scrolls with a finger while the page behind it stays.
- [ ] The notch and the home indicator: the top bar, the menu, the reader bar and the toasts stay clear of them, also when the bars of Safari come and go.
- [ ] The bars of Safari take the colour of the theme, also after a change of the theme and in the automatic mode.
- [ ] The menu: open it, scroll it, and close it with a tap beside it. The screen behind it must not scroll.
- [ ] The Shortcut from "Save from an iPhone" in the README works from Safari on the owner's iPhone. Not tried: sharing from another app.
- [ ] The Shortcut that sends the page ("Send the page itself" in the README) on a real iPhone. The iOS simulator refuses "Run JavaScript on Web Page" also with "Allow Running Scripts" on, so no agent ran the script there. Seen in the simulator (iOS 26): "Get Type" gives "Safari Web Page" for a page shared from Safari, a dictionary as the "File" body arrives as JSON with `Content-Type: application/json`, and iOS asks once if the Shortcut may send to the host. To check: the "If" on the type with "contains Safari" (also with the phone in another language than English), a link shared from another app takes the "Otherwise" branch, the result of the script is a dictionary that "Get Dictionary from Input" accepts, a page of 1 to 4 MB (does "Allow Sharing Large Amounts of Data" matter, and is there a time limit), a page behind a captcha (archive.today), a Hacker News thread, and what iOS asks for each new site. A text sent as the "File" body arrived empty in the simulator, so the script returns an object and not a JSON text.
- [ ] A real page of archive.today, sent from Safari on the phone or from the extension: title, address, "Read from" in the Info panel, links and images. No real page went through the server: an agent had a page made by hand after its structure, and compared that with one real page in a browser (`#CONTENT`, the `canonical` and `bookmark` links and the `base` as direct children of `head`, the field `q` in `#HEADER`, links under `/o/<id>/`, images under `/<id>/` on a host below the archive's). For the Wayback Machine it had only the copy of example.com. A toolbar of the Wayback Machine in a page that a browser sends was not seen either.
- [ ] Scroll a list, the pinned views and a wide table with a finger, and zoom in with two fingers.
- [ ] "Download" in Settings, Export: where Safari puts the file, and that it does not ask for the address twice (a link works once, so the second time gives an error).
- [ ] Scroll fast through a list of more than 200 documents with a finger: it loads on and does not jump.
- [ ] "Next document" and "Previous document" in the "More" menu of the reader, and "Bump to top", "Toggle seen" and "Edit metadata" in the menu of a row.
- [ ] "Find in document" in the "More" menu: the on-screen keyboard opens, the bar stays in view above the text, the current match is not behind the keyboard, and the buttons do not close the keyboard.
- [ ] The handles of a highlight with a real finger: they can be caught, the text does not scroll, no magnifier or selection of the phone comes, and the words follow the finger. All tests used a mouse. The same in "Pages" and "Columns".
- [ ] A tap on an image shows "Highlight", also on an image that is a link, and a long press still gives the menu of the browser.
- [ ] A public link ("Share highlights…" in the "More" menu): "Copy" puts it on the clipboard, and the page opens in a browser without a sign-in, in the light and the dark mode of the phone.
- [ ] The tags of a highlight in the Notebook: a tap on a suggestion adds it and keeps the keyboard open.
- [ ] The layout "Pages": a swipe and a tap at the edge turn the page, a long press selects text and does not turn it, the text fits when the bars of the browser come and go, and a note of a highlight can be typed with the keyboard open.

- [ ] Add to Home Screen in Safari on an iPhone, with a server on https: the icon (it has transparent corners, which iOS can fill with black), the start without a connection, and the status bar in each theme.
- [ ] Safari deletes the data of a site that was not used for 7 days, but not of one on the Home Screen. Check that a new sync brings the copy back.
- [ ] Daily review: the five buttons with a finger, a note with the on-screen keyboard open (the buttons must not cover the field), and `+` and `-` on a keyboard layout where they need Shift or AltGr. The menu "Daily review" in the menu of a highlight, opened with a finger and with the keyboard.

### Server

- [ ] An app or extension that is newer than its server does not recognise a server from before 27b3bf2: with the web app, that one answers an unknown address with the page and not with a 404. Update the server.
- [ ] A parameter or a body that the server cannot read gives plain text (400, 413, 415, 422), not JSON with `error`. `docs/API.md` says so.
- [ ] A feed that takes all the memory when it is read (`refresh_feed`) runs again after every hard stop of the server. The other jobs that read something from outside are given up after three (`JobKind::after_stops`), but `give_up_after_stops` looks only at jobs with a document.
- [ ] `POST /documents/bulk-move` (`bulk_move` in `documents.rs`) is not the same as the move of `POST /documents/bulk`: it does not make the documents seen, it also writes those that are there already (from = to), it can move a whole list to the Feed, and it answers only a number. So the two are not merged. The app still uses it (`bulkMove` in `api.ts`) and should use `/documents/bulk`. The old route stays for old clients.
- [ ] A page from the extension that is moved to the Trash before its job ran loses its HTML. After a restore, the server fetches the page from the web.
- [ ] Cover images in lists (`image_url`) still load from the original site. Copies need thumbnails.
- [ ] Only the `src` of an image is copied, not the variants in `srcset` and `<source>`.
- [ ] A feed item that waits for its full article behind a bulk move (low priority) does not move up in the queue when someone opens it.
- [ ] A feed item that goes back to the Feed with an undo keeps its job, so its text can still become the full article.
- [ ] Images of feed items are not copied while the items are in the Feed.
- [ ] Images with a `data:` address are removed when a page is saved: the sanitizer does not let them through.
- [ ] A Hacker News page that a client sends has only the comments of that page if the site does not answer at that moment. The text says so at its end, and the server does not try again. Discussions that were saved before stay without comments: delete and save them again. A poll does not show its options.
- [ ] Pages from a web archive (`archive.rs`): two addresses of the same copy (`archive.ph/kEUja` and `archive.ph/2021…/https://…`) are not known to be the same, so the second save makes a second document, which keeps the address of the archive. The Wayback Machine often has a page under `http://`, which is another address than `https://`. Pages that were saved before stay as they are.
- [ ] An archive copy fills in an original that failed, but not one that is still `processing` when the copy is stored: if that fails later, both stay. An original that is `ready` with only the teaser of a paywall is not replaced either.
- [ ] A copy from a web archive that goes into the original: a move to another list while it is read is lost if the copy was there before ("Try again", or a second save of a failed one). A change that waits on an offline device is lost too, and is shown as a problem.
- [ ] After the reader goes from such a copy to the original, next and previous are off until it closes (`fromList`), and the Info panel closes in a narrow window, also if a note there needs the user. Opening the copy from an old list after it is gone says "This document did not open", because `load()` has no address to look for.
- [ ] What the Wayback Machine answers for a page that it does not have, and for one that was a redirect when it was archived, was not seen. If that comes with the status 200, the document gets the address of the original with that text.
- [ ] An archived PDF (Wayback Machine) keeps the address of the archive, and an archived discussion on Hacker News is read as an ordinary page.
- [ ] The `Referer` of an image is right only until a redirect, because the HTTP client then sets it by itself. The next site gets the whole address of the image before the redirect, also on another origin. From https to http the header stays as it was, so an image on the origin of its page sends the whole address of the page on.
- [ ] A page that an API token sent before all images were copied stays without those of other sites and without its cover. "Copy images" in Settings takes only documents without any copy. Delete the page and send it again.
- [ ] `documents.from_token` is written with every text, and only `PDF_AS_TEXT` in `jobs/become_pdf.rs` reads it, which leaves such a page out of the repair of PDFs that were stored as text. Without that reader, the column and its writes can go.
- [ ] A save with a token takes longer for a new address than for one that is there, and more so with a large page. So whoever measures it can still guess what is in the library, at the price of a new document for each wrong guess.
- [ ] A token with the scope `add` can still bring in up to 120 PDFs of 100 MB in 15 minutes: the limits are those for one PDF and for saves. See "A quota per user".
- [ ] A feed item that links to a PDF keeps the text of the feed, also in the library. A way to turn it into a PDF.
- [ ] A PDF that was stored as an article is fetched again at each start until there is a final answer (`pdf_refetched_at`). One whose address has no PDF any more stays as it is, and so does one with a highlight. Nothing tells the user.
- [ ] A device that read such an article offline sends its place after the document became a PDF, where that place means nothing. The place is only wrong until the user reads on.
- [ ] A page with tens of thousands of elements inside each other, such as `<div>`, takes the HTML parser very long (40,000 took 35 seconds in a build without optimisation, and the time grows with the square). The one worker is busy for all users meanwhile. A limit on the depth before the page is parsed.
- [ ] A job with the content of an import (`import_content`) that stops the server runs again at each start. Jobs that read a page or a PDF are given up after three times (`give_up_after_stops`).
- [ ] The text of a PDF is extracted once for each document, also when another document has the same file.
- [ ] A quota per user, if one comes, has to decide how files that users share count. The admin list counts them in full for each user.
- [ ] A PDF is read into memory as a whole when someone opens it, up to 500 MB, also from the copy on the device. Uploads are not. From the copy, pdf.js could read parts of it (`PDFDataRangeTransport`).
- [ ] A device fetches its files also on a mobile connection, up to the limit in Settings. Browsers do not say reliably what kind of connection it is.
- [ ] The files that the server does not have (404) are asked for once more after each start of the app.
- [ ] When the server sends a whole library again (after a restored backup), the texts of opened documents outside of the lists go, as before, and now their files too.
- [ ] A backup that runs while the server moves old PDFs to `blobs` (once, after the update) can have a document without its file. Make it after the log says that the move is done.
- [ ] No memory limit on the PDF extraction child process. Only the time limit applies. `flatten.rs` has a budget of its own, but a page that is over it goes to `pdf-extract` as it is, which has none.
- [ ] Feed polling and the Subscribe button do not use the job queue.
- [ ] "Retry failed" on an import runs at low priority, so it can wait a long time behind a backlog.
- [ ] Import format details not confirmed against real exports: the newer Instapaper `Tags` column, the Raindrop menu path in the help text.
- [ ] Documents from the content ZIP of an import have no author and no publication date. The export does not have them.
- [ ] A PDF whose text view failed (`pdf_text` is `failed`), or that has no search text, is tried again only by a new `REFLOW_VERSION`, except when its file was missing. A button for it.
- [ ] A PDF with a highlight in its text view keeps the text of the version that made it, with its wrong letters too, and nothing tells the user. Only its search text gets better. The reader could say that a better text is there, and what happens to the highlights.
- [ ] A PDF whose new text has less than 80 % of the letters of the old one keeps the old one (`store_reflow`), also if the old one had each letter twice. Nothing in the log or the UI tells.
- [ ] The text view of a designed PDF (`reflow.rs`): a table whose cells have several lines is read line by line, or one column after the other. The labels of a chart are short paragraphs between the text. A formula falls apart into its lines. A line below the columns that is as short as one of them goes into the first column. The rules for columns need lines that start with a lower-case letter (`runs`), so they do nothing for scripts without case, such as Arabic, Hebrew or Chinese.
- [ ] `pdf-extract` reads the character map of each font again on every page. A report of 704 pages takes 31 seconds in a release build on a fast Mac, almost all because of it (the limit is 60). Leaving out the characters that the document does not use would make the maps small.
- [ ] The PDF reader (`pdf-extract`) gives no text for some fonts, seen with Chinese in a PDF of XeLaTeX. That text is missing in the search. The text view says "Page 2 has no text.", also for a page that is really blank.
- [ ] Running headers of a PDF that change often (a section of two pages), or that stand on few pages, can stay in the text view. A page number with no pattern too. The heading of a table that repeats on most pages goes.
- [ ] Listening to the text view of a PDF also speaks the numbers of its footnotes. The PDF does not say which small number is a footnote.
- [ ] No request log. Add a trace layer for debugging. It must leave out what is secret in an address: all after `/s/` (public links) and the ticket of `/exports/download`.
- [ ] Two servers on one database are not supported. The turns of the users (`db::Turns`) are in the memory of one server. With a second one, a change waits in the database with a connection, for up to 5 seconds, and then says "Try again in a moment". A second one could take jobs safely, but at its start it also queues the running jobs of the first again (`jobs::reset_running`).
- [ ] In documents of more than 16,000 words, a search for joined words such as `read-later` finds the words anywhere in the text.
- [ ] `scripts/backup.sh` and `scripts/restore.sh` were tested on macOS with Docker Desktop only. Try both once on a Linux server, until `image-test.yml` has passed once: it runs them on Linux.
- [ ] A filtered view with a wrong query shows the same error twice when you press Enter and then leave the field: both save it (`saveQuery` in `DocList.svelte`).
- [ ] Registration and invitations say when an email address has an account already. That cannot change without email.
- [ ] Ten wrong passwords block new sign-ins to that account for 15 minutes, so a stranger can keep someone from signing in. Sessions that exist still work.
- [ ] The limits on wrong passwords are in memory. A restart clears them, and they do not work across several servers.
- [ ] The address of a feed item is stored without a check that it is http or https (`feeds::entry_key`). No attack is known; the safety is in the clients.
- [ ] A feed with relative links (`<link>/posts/1</link>`, `href="/posts/1"`) stores them as they are, so "Open the original" and the full article do not work for its items. The parser can make them whole (`base_uri` of feed-rs), but then every such item that is there already comes a second time under its whole address: the known items must be found under both. `a_relative_link_is_kept_as_it_is` in `feeds_tests.rs` has what happens today.
- [ ] The Highlights screen shows at most 500 highlights. `/api/highlights` has `limit` and `offset`, but the app does not use them.
- [ ] Filtered views cannot use the tags of highlights. `filter.rs` needs a field for it (an `EXISTS` on `highlights`), a test and a row in the reference table.
- [ ] Two pages of a site that differ only after the `#` count as one address, except when that part starts with `/` or `!` (the pages of a single-page app), and except for the items of a feed. A single-page app with another form, such as `#page=2`, can have only one document.
- [ ] An import with two rows for one page (also with other tracking parameters or another fragment) keeps the first row only. The tags and the note of the second row are lost.
- [ ] A search with more than 2,000 matches ranks only the newest 2,000 (`lists::RANKED`). The older ones follow by date, so an old document with the word in its title can be far down.
- [ ] In languages with combining vowel signs, such as Hindi, a word of the title does not count more than a word of the text in a search. It is still found.
- [ ] An import of Margin's own CSV reads each page from the web again, so an edited title is lost, and the author and the publication date are not taken. Rows without an address (uploaded PDFs) are skipped, and highlights have no import.
- [ ] Articles and their images have no export. Only PDFs are in the ZIP of uploaded files.
- [ ] No limit on how many downloads of exports one user has running at the same time. Only the tickets that are not used have a limit.
- [ ] A download of an export that is running goes on after the user is turned off or signs out.
- [ ] An export that breaks off has to start from the beginning. The size of a ZIP is not known before, so the browser shows no progress in percent.
- [ ] `http` and `https`, and an address with and without `www.`, are still two documents.
- [ ] Copies of one page from before the address key stay two documents. Nothing finds or merges them.

- [ ] One user makes one change at a time: a change waits while a long one of the same user runs (a bulk action, Empty Trash, one part of an import). It never waits for another user. Reading, lists, sync and opening an article do not wait, and "opened" is stored when it is the turn of the user. If the server stops before that, or more than 1,000 documents wait for their mark, the mark is lost, so "Continue reading" can have an old place after a restart during an import.
- [ ] While a user has a long change, their jobs wait in the queue and those of the other users go on. A job that has its page already waits up to 10 seconds for its turn, and the jobs of all users wait with it. Only after that it goes back, and it asks the site again a minute later. Nothing limits how often that can happen to one job. Feed polling does wait for the user: it reads one feed after the other, so the feeds after it are late.
- [ ] A second import of a user is refused while the first is being stored, but only after its file has arrived. A ZIP of some GB is uploaded for nothing.
- [ ] The rest of an import that stops halfway comes only when the user imports the file again. The import history does not say that it stopped, only how many links it has.
- [ ] Each update of a document writes all its indexes, because `rev` changes with every update and has an index (`idx_documents_rev`), so PostgreSQL cannot use its short way (HOT). That is more dead rows for the autovacuum, most of all from the reading progress. A separate table for the progress would avoid it. Not measured over a long time.
- [ ] `restart-sync` is a step that a person has to remember after a restore that does not use `scripts/restore.sh`.

### UI

- [ ] In a list, Enter on a button that got the focus by Tab ("Add link", the sidebar, the header) opens the selected document and does not press the button. `onKey` in `DocList.svelte` has only a few places where Enter stays with the button. The space bar works.
- [ ] After a reload of a document that was opened from "Unseen", next and previous are off until it closes: the document is seen now, so it is not in that list.
- [ ] The address of a very long search (thousands of characters) can be more than a proxy takes, and then a reload shows the error of the proxy.
- [ ] A handle of a highlight does not turn the page at the edge of a page, and does not scroll the text at the edge of the view. The keys (`Shift+←/→`, `Alt+Shift+←/→`) go on to the next page.
- [ ] A highlight that is longer than the screen shows only the handle that is in view, because a scroll closes the popover. The keys move the other end too.
- [ ] In a figure with several images, the keyboard reaches only the first one. A click works on each.
- [ ] An old page (a tab that was not reloaded, or a desktop app that was not updated) takes the highlight of an image into a new highlight of text that touches it, and deletes it. Its note and its tags go to the new one, and the link to the image is lost. The server cannot tell this from a real delete. Accepted.
- [ ] An old page that sends the waiting changes leaves out the new range of a highlight and says nothing, so the highlight keeps its old range. The same with a new page and an older server, if the change waited. Without waiting, the app says that the server cannot do it. Accepted.
- [ ] In the paged layouts, a selection cannot go over the end of a page, so a highlight cannot either. Make it in the scroll layout, or make two. Accepted for now.
- [ ] In the paged layouts, a double click on a word in the outer 15 % of the text selects nothing. It turns one page, or two if its clicks are more than a quarter of a second apart. A wait for the second click would make each turn slow.
- [ ] Beside the panel, in a window of 900 to 1050 px, the bar has no room for the buttons "Listen" and "Print" (up to 1100 px for "Print"), and at 900 px the others are narrower than they should be. The key of "Listen" works. `Cmd/Ctrl+P` and the palette work there.
- [ ] Links to a place inside an article do nothing in any layout: the sanitizer takes the ids out. The direction of right-to-left text (`dir`) goes too.
- [ ] A server that hangs in place of being off makes a start without a connection take about 3.4 seconds. In an open app, a list waits for it for up to 19 seconds before the copy shows it: a shorter wait would call a slow server offline. A window in which nobody does anything sees up to 45 seconds late that the server is gone, if the connection ends without a word (the heartbeat of `GET /api/events` is missed for 40 seconds).
- [ ] Check in the window of the desktop app that a change on another device shows within a second (`GET /api/events`). By its source, `tauri-plugin-http` gives a body as it comes. If it did not, the app would ask every 30 seconds as before.
- [ ] While a link is processing, the app asks `GET /api/counts` every few seconds. Since the server tells of changes, this is needed only without a stream. Take it out, or let it wait while there is one.
- [ ] A device that loses its connection without a word can hold its place among the six streams of a user (`events.rs`) until the system of the server gives up the connection, at most an hour. More than six then means polling for ten minutes.
- [ ] Over plain http, a tab whose machine slept can lose its turn for the stream and still have it open, so for a while there are two in one browser.
- [ ] A view, a folder or its name that another device changes replaces what the user types in the field of its name, if they stop for more than 3 seconds. The query of a view keeps the text.
- [ ] The stream of changes uses one of the six connections that a browser opens to a server over HTTP/1.1. Behind a proxy with HTTP/2 this does not matter.
- [ ] Not tested: the stream of changes through a real reverse proxy or Cloudflare, and in Safari and Firefox.
- [ ] A change that waits for a server that hangs shows nothing until the answer or the end of the connection, which can take minutes.
- [ ] With 50,000 documents on the device (measured on the Mac of the owner in Chromium), an offline list takes 80 to 140 ms and the first search after a start 220 ms, all on the main thread. The next searches take 60 ms. A phone is slower, and was not measured.
- [ ] The offline lists compare text with `toLowerCase` of JavaScript, and the server with `lower()` of PostgreSQL. For unusual letters (the Turkish İ, for example) the results can differ.
- [ ] While the server is there, the order of changes counts inside one tab only. Two tabs that change the same document in the same second can go out in either order.
- [ ] While the copy is made again and changes wait, the lists of the server have the waiting changes on their rows, but the counts and the list of tags do not.
- [ ] A highlight that does not get through also holds up the deletion of those that it replaces, and the number in the sidebar counts only the first.
- [ ] A window that closes while the focus is still in the field of a note loses what was typed: the draft is stored when the user leaves the field.
- [ ] "Remove the copy from this device" also forgets a reading progress that was not sent yet, without a word. An invitation link that another person uses in a browser where somebody is signed in does the same, also with notes.
- [ ] If the browser cannot store what waited after it made a damaged or newer copy again, the changes are only in that tab, and the app says so. Nobody has seen this in a browser: only the normal cases were tried (an older and a newer database).
- [ ] A highlight made offline gets the time when it was sent, not when it was made. The queue has the time (`at`).
- [ ] A highlight that reached the server, whose answer was lost, and that another device then deleted, is made again when the queue is sent.
- [ ] A note with a conflict waits for the user, but only its own field and the number in Settings, Offline say so. A user who does not open the document again does not see it.
- [ ] Any open tab can send the queue, also a hidden one. Then the message "3 changes sent" shows in that tab, and the others only update. What could not be saved shows in all tabs.
- [ ] The first version of the offline copy (commits 6748b86 and d03abb1) deletes the rows of a newer database that it meets, so that the library is gone offline until the next sync. Nothing triggers this now, because the version of the database is still 1. Do not increase `VERSION` in `local.ts` while devices can still have that version in the cache of their service worker. If such a device starts offline after the new page was there, but before its worker was installed, the old page deletes the PDFs and images (not the rows). They come again with the next connection.
- [ ] The worker finds files of the app that are missing in its cache, but not one whose content is damaged there. A new version brings all of them again.
- [ ] The limits for a slow device (`getFile` in `files.ts`) were tested with a clock in a test, not on a slow phone with a PDF of 150 MB.
- [ ] An image on the device whose bytes are wrong, but of the right length, is found only when somebody opens the article online. Offline it shows as missing.
- [ ] The background download pauses until the browser is idle, or for one second at most. In a window that is open but not painted (behind another one) that is one second for every 20 texts and every 4 small files, so a first download takes minutes.
- [ ] A plain http address has no service worker, so the web UI cannot start there without a connection. Reading goes on while the page is open.
- [ ] Texts of opened documents stay on the device without a limit.
- [ ] A full disk was only simulated in a browser (an aborted transaction with `QuotaExceededError`), never with a disk that is really full.
- [ ] In the dark theme, the weakest text (`--faint`) has a contrast below 3:1 on the page background and on the focused row (2.7:1), and an article text on a yellow highlight under the mouse has 4.1:1. The other themes pass.
- [ ] Feed folders whose names differ only in capitals are two folders. Nothing warns about it.
- [ ] A slow answer to a feed list request can put an older list back for a moment (no sequence counter for `feeds`).
- [ ] A new subscription starts without a folder. Its folder is chosen in the list after that.
- [ ] A proxy in front of the server that refuses a large upload gives "Request failed (413)". Say that the limit is in the proxy, and write the guide for a reverse proxy.
- [ ] The desktop app has no content security policy (`tauri.conf.json`), and its HTTP plugin allows every host. This matters only if the HTML sanitiser fails.
- [ ] The reading progress of a PDF is not exactly stable across zoom levels.
- [ ] Somebody who reads a finished document again gets "Jump to furthest (100%)" each time, until "Set furthest place here" at the top. An action "Start over" could do both. The flag `furthest_here` of the PATCH is there for it.
- [ ] The import of a Margin CSV does not read the column `furthest_progress`. The furthest place starts at the progress of the file.
- [ ] A PDF selection that crosses a page which is not rendered skips that page.
- [ ] Zoom level of a PDF is not saved per document.
- [ ] Home reloads on each drop in the processing count during a large import.
- [ ] The sections of Home are moved with buttons only. Drag them too.
- [ ] The Daily Digest has no button for another selection, no choice of how many documents it has, and no email.
- [ ] A save sends all settings, so a window that was open before a change on another device puts the old settings back (also the layout of Home, the changed keys and the theme) when something is changed in it.
- [ ] Imported feeds have no live progress in the import history.
- [ ] Keyboard paragraph focus (arrow keys, then `H`) does not work in PDFs.
- [ ] A phone on its side is wider than 760 px, so it gets the sidebar and the wide layout, with little height left for the text.
- [ ] A touch tablet from 900 px has the panel of the reader beside the text and buttons for a finger, so the bar of the reader wraps to two or three rows. Only seen with changed media rules, not on a tablet.
- [ ] In a list, Enter on a button that has the focus (from Tab) opens the document instead of pressing the button. Only the menu button, "Bulk actions" and the actions button of a row are right.
- [ ] The setting "Highlight on selection" does nothing for a finger: a finger selection always waits for the "Highlight" button.
- [ ] The cover image of some documents is a low quality site logo. Prefer an image from the article.
- [ ] In light and sepia, the yellow dot and bar of a highlight are a brownish gold, so that they can be seen on paper. They do not look like the yellow of the highlight itself.
- [ ] The default letters do not work on a keyboard layout without Latin letters, such as Russian or Greek. A user can give each action a key of that layout in Settings. A fallback to the place of the key (`e.code`) would fix it.
- [ ] A sign that needs AltGr or Option, such as `]` or `#` on some layouts, is not seen as a key on macOS and Windows, because it comes with Alt. The user has to choose another key.
- [ ] A save of changed keys or of the theme that fails says nothing. The next save of any setting sends them again. Without one, the old keys and the old theme are back at the next start.
- [ ] Undo of an edit that was made before a retry, or before the full article of a feed item came, puts back the values from before that. The title can be the address again.
- [ ] A row stays where it is after an edit of its metadata, also when it does not match the view or the search any more. The next load of the list moves it.
- [ ] A row that is archived while a refresh of the list is still running can show again until the next refresh, because the older answer has it. Seen in the code only.
- [ ] A change of a kind that cannot wait, whose answer is lost (the connection breaks after the server did it), has no undo.
- [ ] The undo of a bulk action skips documents that were deleted for good in the meantime, and still says "Undone". It also moves back documents that were moved again after the action.
- [ ] The undo of a move of one document does not make it unseen again. The undo of a bulk move does.
- [ ] A publication date that is not a date (any text from a page) shows as an empty field in "Edit metadata". To remove it, save a date and then clear it.
- [ ] A list keeps every loaded row in the page, and a refresh loads all of them again. With many thousands of rows this gets slow.
- [ ] On a touch tablet, which has the wide bar of the reader, "Next document" and "Previous document" have no button.
- [ ] The keys for "Bump to top" and "Toggle seen" also work in the Trash, where they have no use. The buttons are not there.
- [ ] "Bump to top" and "Toggle seen" say nothing when they fail. "Toggle seen" shows only the dot of the row.
- [ ] A document that was opened from Home or Highlights has no next and previous one.

- [ ] "Find in document" does not search the title and the line below it, closed "details" of an article, or a match that goes from one page of a PDF to the next.
- [ ] "Find in document" in a PDF reads a hyphen at the end of a line as a divided word. So `read-later` that is broken after the hyphen is found as `readlater` only.
- [ ] "Find in document" has no button in the wide layout, so a touch tablet from 900 px without a keyboard cannot open it.
- [ ] After a look at the end of a text (the End key, a search and a scroll) the document opens at the end, and no button offers the way back to the furthest place. `G` and the command palette go there. The button shows only when the furthest place is further on.
- [ ] A jump to a highlight far down in an article with images stops too early when images on the way are not loaded yet: the browser takes the target of a smooth scroll at the start. Measured with ten images of 800 px: 5000 px short. The Home key can stop one image short for the same reason.
- [ ] The places in an article with images of an unknown size are an estimate until the images are there (`gapsIn` in `anchor.ts`). The size of a stored image could come from the server.
- [ ] A place that was stored before version 0017 of the schema was measured without the images that were not loaded. An article with images of an unknown size can open about a screen off once.
- [ ] Safari and the Mac app keep the paragraph in view only through `keepPlace`, because WebKit may not move the scroll position itself when an image above loads (not checked). `keepPlace` leaves it to the browser when an image is still to come between the top of the element and the top of the view (one long list item with images and no paragraphs in it), so there the text can move by the height of the image. Check in the Mac app: open an article with many images in the middle, and scroll with the trackpad while they load.
- [ ] The letters `ø`, `đ`, `ł` and `æ` are not the same as `o`, `d`, `l` and `ae` in "Find in document".
- [ ] A change of the tags, the note or the colour of a highlight has no undo.
- [ ] The text filter on the Highlights screen looks only in the highlights that are loaded (at most 500). The tag filter is done by the server.
- [ ] A tag of digits only, such as `2024`, is written as `#2024` in the Markdown, and Obsidian does not read that as a tag.

### Project

- [ ] Choose the final name. "Margin" is a working name.
- [ ] Confirm the licence. The Cargo files say `AGPL-3.0-or-later`; there is no LICENSE file yet.
- [ ] More tests of the screens. `app/e2e` has the main ways through the app in Chromium at one size: the first account, saving, a highlight with its note, moving, offline, a PDF, a dialog and the palette. Nothing tests the phone layout, the pages of the paged layouts, reading aloud, feeds, settings, Organize or another browser.
- [ ] The random sequences of the queue (`queue-model.mjs`, also against the real server) have no notes, no progress, no text of a feed item that was replaced (`feed_text`) and no change of another device in between.
- [ ] Publish the image for real, so that nobody has to build it. `.github/workflows/image.yml` builds it for amd64 and arm64, by hand or for a tag `v*`, and has not run yet. Left: a first run, the visibility of the package (public cannot be undone), `docker-compose.yml` with the published image as its default, a signature, and a release process (version numbers, notes, and tests that passed before a tag publishes).
- [ ] An administrator can still take over another administrator in two steps: make them a member, then make a reset link. The other one sees it (signed out, no longer an administrator). To close it, a reset would have to start with the user, or the next sign-in should say that an administrator reset the password.
