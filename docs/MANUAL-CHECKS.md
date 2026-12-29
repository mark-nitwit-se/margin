# Checks by hand

What a person must check, because an agent cannot: it does not see the window of the desktop app, has no sound, no phone, no Safari or Firefox, cannot hold a key down, and cannot open a date picker of the system. Delete a line when it was checked and works. What does not work goes to `TODO.md`.

An entry that names more than one device is under the first one where it matters.

## Margin.app (the desktop window)

No agent can see the app window, so a person must check these.

- [ ] The app starts, and goes to lists, documents and Settings as before: the web app has the place in the address now, and the desktop app must not use it.
- [ ] The app works with a server from before `/api/v1` (it asks there once, then uses `/api`) and with a new one. An agent tested this only in a browser, with a small proxy that answered 404 for `/api/v1`.
- [ ] "Share highlights…" in the Info panel: the link starts with the address of the server, and "Copy" works.
- [ ] The app connects to a server, signs in and loads the library (requests go through the Tauri HTTP plugin). An invitation link works in the server address field.
- [ ] PDF text selection and highlights in the macOS WebKit engine. All tests so far were in Chromium.
- [ ] The handles and the frame of an image in the macOS WebKit engine, in Safari and in Firefox: the words change colour while a handle moves (the CSS Custom Highlight API), `Alt` with the mouse goes by characters, and Escape gives the old range back. On paper the frame of an image shows, and not in "Print without annotations".
- [ ] The text view of a PDF (`X`), also in Safari and Firefox: a highlight over the line "Page 12" does not have the label in its text, and the three layouts, the print and the switch at the same place work. On a phone: the hint, and a selection with a finger over such a line.
- [ ] The text view of real PDFs in the reader: a paper with two columns, a report with tables, a book and a slide deck. An agent compared the letters of 51 real ones (`reflow_measure.rs`) and read samples of the HTML, not in the browser.
- [ ] "Fetch again" in the reader, also in Safari, in Firefox and on a phone: "Show new" scrolls with a finger and with the keys, "Show old" is at the old place, and after "Keep new" the highlights are on the same words. Once with a real discussion on Hacker News that was saved without its comments: an agent used only stored pages.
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
- [ ] Check in the window of the desktop app that a change on another device shows within a second (`GET /api/events`). By its source, `tauri-plugin-http` gives a body as it comes. If it did not, the app would ask every 30 seconds as before.
- [ ] Safari and the Mac app keep the paragraph in view only through `keepPlace`, because WebKit may not move the scroll position itself when an image above loads (not checked). `keepPlace` leaves it to the browser when an image is still to come between the top of the element and the top of the view (one long list item with images and no paragraphs in it), so there the text can move by the height of the image. Check in the Mac app: open an article with many images in the middle, and scroll with the trackpad while they load.

## A real voice

No agent has heard a voice: the browser of an agent has voices, but no sound. All of "Listen" was tested with a simulated one. In this order:

1. [ ] In the console of Safari, `speechSynthesis.getVoices().filter(v => v.default).length`. More than 1 means that Safari calls several voices the default, as `voiceFor` expects.
2. [ ] Listen to a long article (`P`) in Chrome, Safari, Firefox, Margin.app and on an iPhone. It starts at once, in a voice of the right language, and nothing is cut off or said twice. Try the speeds 0.75, 2 and 3, another voice, "Pages" (a page turns at the right word), and a scroll with a push while it speaks. The voice stops when the window closes.
3. [ ] Pause for 60 seconds and go on.
4. [ ] In Chrome, allow the online voices, and listen to a long sentence with a Google voice at 0.75. It must not fall silent after 15 seconds. Without a connection, the message about the voice shows.
5. [ ] Lock the phone while it speaks, and come back. Then put a tab in the background for 10 minutes.

## The extension in Chrome

No agent has loaded the extension in a real Chrome. Its popup was tested in a normal page with a stub of `chrome.*`.

- [ ] The extension loads from `extension/` without errors, and its icon shows.
- [ ] Sign-in works, to a server on https and to one on plain http in the home network. The extension has no host permission, so this depends on the CORS headers of the server.
- [ ] A page behind a login is saved with its full text.
- [ ] `Alt+Shift+S` opens the popup and saves the page.
- [ ] A very large page (some MB) is saved, and one over 10 MB gets the plain message. So do a `chrome://` page, the Web Store and a PDF.
- [ ] "Open in Margin" opens a tab with the saved document.

## Safari, Firefox and Chrome on a computer

- [ ] Offline in Firefox and Safari: only the Browser pane (Chromium) was tested. Also a private window, where Settings must say why there is no copy.
- [ ] The real print dialog and paper, in Chrome, Safari and Firefox: "Print", "Print without annotations", `Cmd/Ctrl+P` and the menu of the browser. Look at an article with images, a wide table and code, and at a black-and-white print of the highlights. An agent saw the print styles on the screen, and a PDF that Chrome made of a copy of the page.
- [ ] "Print" of a PDF opens the print dialog with the file itself in Chrome, Safari and Firefox, and after the dialog the keys of the reader work. An agent only checked the call.
- [ ] In "Pages", click a link in an article, come back to Margin, read on some pages, go to another window and come back: the page stays. An agent only sent the event of the focus by script.
- [ ] The layouts "Pages" and "Columns" in Safari and Firefox, and with a real trackpad: one push turns one page, and two quick pushes turn two. An agent only sent events by script.

## A phone

The phone layout was only seen in a browser pane of 375 and 320 px that emulates a phone. Check it in Safari on an iPhone and in Chrome on an Android phone.

- [ ] Back and Forward with a swipe from the edge, and the Back button of Android: from a document to its list, and with the menu open. Also Back in Safari and Firefox on a computer. Only Chromium was tested.
- [ ] Select text in an article and in a PDF by a long press, move the ends, and tap "Highlight". The menu of the system must not cover the button, and the tap must not lose the selection.
- [ ] The on-screen keyboard with a dialog open (Add a link, the palette, Edit metadata): the field and the buttons stay in reach. Safari must not zoom in on a field.
- [ ] A tap beside a dialog closes it, and the list of a dialog scrolls with a finger while the page behind it stays.
- [ ] The notch and the home indicator: the top bar, the menu, the reader bar and the toasts stay clear of them, also when the bars of Safari come and go.
- [ ] The bars of Safari take the colour of the theme, also after a change of the theme and in the automatic mode.
- [ ] The menu: open it, scroll it, and close it with a tap beside it. The screen behind it must not scroll.
- [ ] The Shortcut from `docs/IPHONE.md` works from Safari on an iPhone. Not tried: sharing from another app.
- [ ] The Shortcut that sends the page ("Send the page itself" in `docs/IPHONE.md`) on a real iPhone. The iOS simulator refuses "Run JavaScript on Web Page" also with "Allow Running Scripts" on, so no agent ran the script there. Seen in the simulator (iOS 26): "Get Type" gives "Safari Web Page" for a page shared from Safari, a dictionary as the "File" body arrives as JSON with `Content-Type: application/json`, and iOS asks once if the Shortcut may send to the host. To check: the "If" on the type with "contains Safari" (also with the phone in another language than English), a link shared from another app takes the "Otherwise" branch, the result of the script is a dictionary that "Get Dictionary from Input" accepts, a page of 1 to 4 MB (does "Allow Sharing Large Amounts of Data" matter, and is there a time limit), a page behind a captcha (archive.today), a Hacker News thread, and what iOS asks for each new site. A text sent as the "File" body arrived empty in the simulator, so the script returns an object and not a JSON text.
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
- [ ] The limits for a slow device (`getFile` in `files.ts`) were tested with a clock in a test, not on a slow phone with a PDF of 150 MB.

## A proxy in front of the server

- [ ] The sign-in page of a proxy in front of Margin (Cloudflare Access, for example) after its session has ended: the status line says "Server not reached", and Reload shows that page. Only a simulated 403 page was tested.
- [ ] Not tested: the stream of changes through a real reverse proxy or Cloudflare, and in Safari and Firefox.

## A full disk

- [ ] A full disk was only simulated in a browser (an aborted transaction with `QuotaExceededError`), never with a disk that is really full.

## Linux, Windows and timers

- [ ] `scripts/backup.sh` and `scripts/restore.sh` were tested on macOS with Docker Desktop only. Try both once on a Linux server, until `image-test.yml` has passed once: it runs them on Linux.
- [ ] `margin organize run`: not tested yet with a real usage limit (its message is taken from the documentation of Claude Code), from a real launchd or systemd timer, and on Windows. There, only the program itself is ended after the time limit, not what it started.

## Real exports of other apps

- [ ] Import format details not confirmed against real exports: the newer Instapaper `Tags` column, the Raindrop menu path in the help text.
