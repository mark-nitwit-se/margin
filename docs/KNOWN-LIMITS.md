# Known limits

What Margin does not do, or does in a way that can surprise, and why. For the people who use it, and for who changes the code. Nobody plans to work on these: an entry that becomes work goes to `TODO.md`.

## Not built, by decision

- **Send to Kindle.** Not built, by a decision of the owner: it works by email, and the server sends none.
- **A shared bundle of a view.** Not built, by a decision of the owner. One document can have a public link to its highlights and notes (`server/src/shares.rs`).

## For who runs a server

- A backup that runs while the server moves old PDFs to `blobs` (once, after the update) can have a document without its file. Make it after the log says that the move is done.
- `restart-sync` is a step that a person has to remember after a restore that does not use `scripts/restore.sh`.
- An app or extension that is newer than its server does not recognise a server from before 27b3bf2: with the web app, that one answers an unknown address with the page and not with a 404. Update the server.
- A parameter or a body that the server cannot read gives plain text (400, 413, 415, 422), not JSON with `error`. `docs/API.md` says so.
- Two servers on one database are not supported. The turns of the users (`db::Turns`) are in the memory of one server. With a second one, a change waits in the database with a connection, for up to 5 seconds, and then says "Try again in a moment". A second one could take jobs safely, but at its start it also queues the running jobs of the first again (`jobs::reset_running`).
- Registration and invitations say when an email address has an account already. That cannot change without email.
- Ten wrong passwords block new sign-ins to that account for 15 minutes, so a stranger can keep someone from signing in. Sessions that exist still work.
- The limits on wrong passwords are in memory. A restart clears them, and they do not work across several servers.
- While a user has a long change, their jobs wait in the queue and those of the other users go on. A job that has its page already waits up to 10 seconds for its turn, and the jobs of all users wait with it. Only after that it goes back, and it asks the site again a minute later. Nothing limits how often that can happen to one job. Feed polling does wait for the user: it reads one feed after the other, so the feeds after it are late.
- One user makes one change at a time: a change waits while a long one of the same user runs (a bulk action, Empty Trash, one part of an import). It never waits for another user. Reading, lists, sync and opening an article do not wait, and "opened" is stored when it is the turn of the user. If the server stops before that, or more than 1,000 documents wait for their mark, the mark is lost, so "Continue reading" can have an old place after a restart during an import.
- A large import holds the counter of its user until it is stored, and the other changes of that user wait for it. Store it in parts if somebody notices.
- Each update of a document writes all its indexes, because `rev` changes with every update and has an index (`idx_documents_rev`), so PostgreSQL cannot use its short way (HOT). That is more dead rows for the autovacuum, most of all from the reading progress. A separate table for the progress would avoid it. Not measured over a long time.
- A token with the scope `add` can still bring in up to 120 PDFs of 100 MB in 15 minutes: the limits are those for one PDF and for saves. See "A quota per user".
- A quota per user, if one comes, has to decide how files that users share count. The admin list counts them in full for each user.

## Saving pages

- Two pages of a site that differ only after the `#` count as one address, except when that part starts with `/` or `!` (the pages of a single-page app), and except for the items of a feed. A single-page app with another form, such as `#page=2`, can have only one document.
- `http` and `https`, and an address with and without `www.`, are still two documents.
- Copies of one page from before the address key stay two documents. Nothing finds or merges them.
- A page from the extension that is moved to the Trash before its job ran loses its HTML. After a restore, the server fetches the page from the web.
- Images with a `data:` address are removed when a page is saved: the sanitizer does not let them through.
- Images of feed items are not copied while the items are in the Feed.
- A feed item that goes back to the Feed with an undo keeps its job, so its text can still become the full article.
- A Hacker News page that a client sends has only the comments of that page if the site does not answer at that moment. The text says so at its end, and the server does not try again. Discussions that were saved before stay without comments: open them and use "Fetch again". A poll does not show its options.
- "Fetch again" is for articles only, not for PDFs and not for items of feeds. The server fetches the page itself, so a page that came from the extension because it needs a login gives the public page. An article that was saved from a web archive is fetched from its original address. The user sees the new version before it takes the place of the old one, and there is no way back after that.
- "Fetch again" moves a highlight only if all its words are in the new text in the same order and with the same letters. If the same words are there several times, it takes the place with the same text around it, or else the nearest one in the old order, which can be another one than the user meant. A highlight of fewer than 12 letters, such as "yes", also needs 8 of the same letters next to it, before and after together (or the same end of the article). Without them it counts as not found, although the word is in the new text, because it is likely to be in another sentence.
- If another device discards a new version and fetches the next one, a reader that is open can go on showing the first one. The server refuses to keep or discard that one, and then the reader shows the version that is there now.
- An app that was not updated does not say which text it shows. If it has a highlight that waits, and a new version was kept meanwhile, that highlight is stored at the old offsets. An update of the web app comes with the server, so this is for the desktop app.
- Pages from a web archive (`archive.rs`): two addresses of the same copy (`archive.ph/kEUja` and `archive.ph/2021…/https://…`) are not known to be the same, so the second save makes a second document, which keeps the address of the archive. The Wayback Machine often has a page under `http://`, which is another address than `https://`. Pages that were saved before stay as they are.
- An archive copy fills in an original that failed, but not one that is still `processing` when the copy is stored: if that fails later, both stay. An original that is `ready` with only the teaser of a paywall is not replaced either.
- A copy from a web archive that goes into the original: a move to another list while it is read is lost if the copy was there before ("Try again", or a second save of a failed one). A change that waits on an offline device is lost too, and is shown as a problem.
- After the reader goes from such a copy to the original, next and previous are off until it closes (`fromList`), and the Info panel closes in a narrow window, also if a note there needs the user. Opening the copy from an old list after it is gone says "This document did not open", because `load()` has no address to look for.
- What the Wayback Machine answers for a page that it does not have, and for one that was a redirect when it was archived, was not seen. If that comes with the status 200, the document gets the address of the original with that text.
- An archived PDF (Wayback Machine) keeps the address of the archive, and an archived discussion on Hacker News is read as an ordinary page.
- A page that an API token sent before all images were copied stays without those of other sites and without its cover. "Copy images" in Settings takes only documents without any copy. Delete the page and send it again.
- A save with a token takes longer for a new address than for one that is there, and more so with a large page. So whoever measures it can still guess what is in the library, at the price of a new document for each wrong guess.
- Documents from the content ZIP of an import have no author and no publication date. The export does not have them.

## PDFs

- A PDF whose new text has less than 80 % of the letters of the old one keeps the old one (`store_reflow`), also if the old one had each letter twice. Nothing in the log or the UI tells.
- The text view of a designed PDF (`reflow.rs`): a table whose cells have several lines is read line by line, or one column after the other. The labels of a chart are short paragraphs between the text. A formula falls apart into its lines. A line below the columns that is as short as one of them goes into the first column. The rules for columns need lines that start with a lower-case letter (`runs`), so they do nothing for scripts without case, such as Arabic, Hebrew or Chinese.
- The PDF reader (`pdf-extract`) gives no text for some fonts, seen with Chinese in a PDF of XeLaTeX. That text is missing in the search. The text view says "Page 2 has no text.", also for a page that is really blank.
- Running headers of a PDF that change often (a section of two pages), or that stand on few pages, can stay in the text view. A page number with no pattern too. The heading of a table that repeats on most pages goes.
- Listening to the text view of a PDF also speaks the numbers of its footnotes. The PDF does not say which small number is a footnote.
- A PDF that was stored as an article is fetched again at each start until there is a final answer (`pdf_refetched_at`). One whose address has no PDF any more stays as it is, and so does one with a highlight. Nothing tells the user.
- A device that read such an article offline sends its place after the document became a PDF, where that place means nothing. The place is only wrong until the user reads on.
- The reading progress of a PDF is not exactly stable across zoom levels.
- A PDF selection that crosses a page which is not rendered skips that page.

## Feeds and imports

- The time of the last fetch of a feed is old in a local copy: it does not count as a change, or every poll would wake every client.
- Feed folders whose names differ only in capitals are two folders. Nothing warns about it.

## Search, filters and lists

- In documents of more than 16,000 words, a search for joined words such as `read-later` finds the words anywhere in the text.
- A search with more than 2,000 matches ranks only the newest 2,000 (`lists::RANKED`). The older ones follow by date, so an old document with the word in its title can be far down.
- In languages with combining vowel signs, such as Hindi, a word of the title does not count more than a word of the text in a search. It is still found.
- The offline lists compare text with `toLowerCase` of JavaScript, and the server with `lower()` of PostgreSQL. For unusual letters (the Turkish İ, for example) the results can differ.
- A row stays where it is after an edit of its metadata, also when it does not match the view or the search any more. The next load of the list moves it.
- A row that is archived while a refresh of the list is still running can show again until the next refresh, because the older answer has it. Seen in the code only.
- A list keeps every loaded row in the page, and a refresh loads all of them again. With many thousands of rows this gets slow.
- After a reload of a document that was opened from "Unseen", next and previous are off until it closes: the document is seen now, so it is not in that list.
- The address of a very long search (thousands of characters) can be more than a proxy takes, and then a reload shows the error of the proxy.

## The reader

- A highlight that is longer than the screen shows only the handle that is in view, because a scroll closes the popover. The keys move the other end too.
- In the paged layouts, a selection cannot go over the end of a page, so a highlight cannot either. Make it in the scroll layout, or make two. Accepted for now.
- In the paged layouts, a double click on a word in the outer 15 % of the text selects nothing. It turns one page, or two if its clicks are more than a quarter of a second apart. A wait for the second click would make each turn slow.
- Beside the panel, in a window of 900 to 1050 px, the bar has no room for the buttons "Listen" and "Print" (up to 1100 px for "Print"), and at 900 px the others are narrower than they should be. The key of "Listen" works. `Cmd/Ctrl+P` and the palette work there.
- A touch tablet from 900 px has the panel of the reader beside the text and buttons for a finger, so the bar of the reader wraps to two or three rows. Only seen with changed media rules, not on a tablet.
- The setting "Highlight on selection" does nothing for a finger: a finger selection always waits for the "Highlight" button.
- In light and sepia, the yellow dot and bar of a highlight are a brownish gold, so that they can be seen on paper. They do not look like the yellow of the highlight itself.
- Undo of an edit that was made before a retry, or before the full article of a feed item came, puts back the values from before that. The title can be the address again.
- A publication date that is not a date (any text from a page) shows as an empty field in "Edit metadata". To remove it, save a date and then clear it.
- "Find in document" does not search the title and the line below it, closed "details" of an article, or a match that goes from one page of a PDF to the next.
- "Find in document" in a PDF reads a hyphen at the end of a line as a divided word. So `read-later` that is broken after the hyphen is found as `readlater` only.
- After a look at the end of a text (the End key, a search and a scroll) the document opens at the end, and no button offers the way back to the furthest place. `G` and the command palette go there. The button shows only when the furthest place is further on.
- A place that was stored before version 0017 of the schema was measured without the images that were not loaded. An article with images of an unknown size can open about a screen off once.
- The letters `ø`, `đ`, `ł` and `æ` are not the same as `o`, `d`, `l` and `ae` in "Find in document".
- A tag of digits only, such as `2024`, is written as `#2024` in the Markdown, and Obsidian does not read that as a tag.
- An old page (a tab that was not reloaded, or a desktop app that was not updated) takes the highlight of an image into a new highlight of text that touches it, and deletes it. Its note and its tags go to the new one, and the link to the image is lost. The server cannot tell this from a real delete. Accepted.
- An old page that sends the waiting changes leaves out the new range of a highlight and says nothing, so the highlight keeps its old range. The same with a new page and an older server, if the change waited. Without waiting, the app says that the server cannot do it. Accepted.

## Offline and other devices

- A plain http address has no service worker, so the web UI cannot start there without a connection. Reading goes on while the page is open.
- A device fetches its files also on a mobile connection, up to the limit in Settings. Browsers do not say reliably what kind of connection it is.
- The files that the server does not have (404) are asked for once more after each start of the app.
- When the server sends a whole library again (after a restored backup), the texts of opened documents outside of the lists go, as before, and now their files too.
- A server that hangs in place of being off makes a start without a connection take about 3.4 seconds. In an open app, a list waits for it for up to 19 seconds before the copy shows it: a shorter wait would call a slow server offline. A window in which nobody does anything sees up to 45 seconds late that the server is gone, if the connection ends without a word (the heartbeat of `GET /api/events` is missed for 40 seconds).
- A device that loses its connection without a word can hold its place among the six streams of a user (`events.rs`) until the system of the server gives up the connection, at most an hour. More than six then means polling for ten minutes.
- Over plain http, a tab whose machine slept can lose its turn for the stream and still have it open, so for a while there are two in one browser.
- The stream of changes uses one of the six connections that a browser opens to a server over HTTP/1.1. Behind a proxy with HTTP/2 this does not matter.
- With 50,000 documents on the device (measured on a Mac in Chromium), an offline list takes 80 to 140 ms and the first search after a start 220 ms, all on the main thread. The next searches take 60 ms. A phone is slower, and was not measured.
- While the server is there, the order of changes counts inside one tab only. Two tabs that change the same document in the same second can go out in either order.
- While the copy is made again and changes wait, the lists of the server have the waiting changes on their rows, but the counts and the list of tags do not.
- A highlight that does not get through also holds up the deletion of those that it replaces, and the number in the sidebar counts only the first.
- If the browser cannot store what waited after it made a damaged or newer copy again, the changes are only in that tab, and the app says so. Nobody has seen this in a browser: only the normal cases were tried (an older and a newer database).
- A highlight that reached the server, whose answer was lost, and that another device then deleted, is made again when the queue is sent.
- Any open tab can send the queue, also a hidden one. Then the message "3 changes sent" shows in that tab, and the others only update. What could not be saved shows in all tabs.
- The first version of the offline copy (commits 6748b86 and d03abb1) deletes the rows of a newer database that it meets, so that the library is gone offline until the next sync. Nothing triggers this now, because the version of the database is still 1. Do not increase `VERSION` in `local.ts` while devices can still have that version in the cache of their service worker. If such a device starts offline after the new page was there, but before its worker was installed, the old page deletes the PDFs and images (not the rows). They come again with the next connection.
- The worker finds files of the app that are missing in its cache, but not one whose content is damaged there. A new version brings all of them again.
- An image on the device whose bytes are wrong, but of the right length, is found only when somebody opens the article online. Offline it shows as missing.
- The background download pauses until the browser is idle, or for one second at most. In a window that is open but not painted (behind another one) that is one second for every 20 texts and every 4 small files, so a first download takes minutes.
- Texts of opened documents stay on the device without a limit.
- A change of a kind that cannot wait, whose answer is lost (the connection breaks after the server did it), has no undo.

## Shortcuts

- A sign that needs AltGr or Option, such as `]` or `#` on some layouts, is not seen as a key on macOS and Windows, because it comes with Alt. The user has to choose another key.

## Exports

- An export that breaks off has to start from the beginning. The size of a ZIP is not known before, so the browser shows no progress in percent.

## Organize

- A title that the job corrected before the server had `found_title` in the row: a client with an older copy shows "Title corrected" offline only after something else in that document changes. Online the reader gets it with the document.
- Two `organize` tokens that write to one document in turn get a row in the log each time, up to the limit of a day. Old rows of the log are never deleted. They go with their document.
- A token can change a title between the moment the user looks at the preview of a public link and makes the link. After that it cannot.
