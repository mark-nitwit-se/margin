# Margin

A self-hosted read-later app in the style of Readwise Reader: save links, PDFs and RSS feeds to your own server, then read and highlight them. "Margin" is a working name. The goal is an open source project where people run their own server and point the app at it.

## Scope

- No AI or LLM features. They are out of scope on purpose.
- No EPUB support in v1.
- macOS first. Windows, Linux, Android and iOS come later, so do not add macOS-only code to the UI or the server.
- The look follows BookOrbit: dark navy, cyan accent, glass cards, a serif face for reading and quotes. That is the dark theme, which is the default. There is also a light and a sepia theme. Every colour is a token in `app/src/app.css`, with a value for each theme.

## Direction

`docs/DECISIONS.md` has each decision with its reason and what was rejected. Read it before you propose a change to the architecture. `docs/readwise-reader-analysis.md` is the product reference. `docs/API.md` is the public API for tokens: what is in it must not change in a way that breaks a client. `TODO.md` has the work that is left.

- **BookOrbit is the model**, for the look and also for packaging, setup, accounts and settings. When such a question comes up, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).
- **PostgreSQL is the only database.** SQLite stays in `convert.rs` only, to bring in an old library.
- **One Docker image** (server plus web UI) with a Postgres container, started from `docker-compose.yml` and a `.env` file. The public server will run the same image.
- **Many users on each server,** self-hosted too. The owner invites others. Do not add code that assumes one user.
- **Clients keep a local copy** and sync, so people can read offline and change most things (see "Sync", "The local copy" and "Changes that wait").

## Layout

| Path | What it is |
| --- | --- |
| `server/` | Rust server: axum + PostgreSQL (sqlx). One binary, `margin-server`. |
| `server/src/api.rs` | All HTTP routes and handlers |
| `server/src/bulk.rs` | `POST /api/documents/bulk`: one action on every document of a list, and its undo by ids |
| `server/migrations/` | The schema, as numbered SQL files. They run when the server starts. |
| `server/src/db.rs` | Connection, first data, locks, the search index and search queries |
| `server/src/address.rs` | The key of an address (`url_key`): which addresses are the same page, and the keys for older documents |
| `server/src/convert.rs` | `margin-server import-sqlite`: copies an old SQLite library into an empty database |
| `server/src/testdb.rs` | A database schema of its own for each test |
| `server/src/parser.rs` | Page fetch, article extraction (dom_smoothie), HTML sanitising (ammonia) |
| `server/src/feeds.rs` | RSS and Atom polling |
| `server/src/import.rs` | Import parsers (OPML, Pocket, Instapaper, Raindrop, CSV, text). Pure functions with tests. |
| `server/src/content.rs` | The content ZIP of a Readwise Reader import: storing, reading and deleting it |
| `server/src/blobs.rs` | Files (PDFs and images) stored once by the hash of their content, the sweep that deletes unused ones, and the move of old PDFs from `files` |
| `server/src/images.rs` | The `fetch_images` job: copies the images of an article |
| `server/src/jobs.rs` | Background job queue and its one worker (page fetch, `read_html` for a page that a client sent, PDF text extraction, `reflow_pdf` for the text view of old PDFs, `import_content`, `fetch_images`) |
| `server/src/exports.rs` | The exports (CSV, OPML, two ZIPs), written while the client reads them, and the tickets that download them |
| `server/src/digest.rs` | The Daily Digest: the rule of the selection, and its route |
| `server/src/review.rs` | The daily review of highlights: the rule of the selection, and its routes |
| `server/src/template.rs` | The template language for the Markdown of a Notebook. Pure functions. `template_cases.json` has the cases that `template.ts` is tested with too. |
| `server/src/full_text.rs` | The full page of a feed item (job `fetch_full_text`), asked for when a user opens the item or moves it to the library |
| `server/src/pdf.rs` | PDF text and title extraction. Runs in a child process (`margin-server extract-pdf`). |
| `server/src/reflow.rs` | The text view of a PDF: makes paragraphs, headings and lists from the places of its characters. Pure functions, run in the same child process. |
| `server/src/auth.rs` | Who asks: sessions, tokens, password hashes, limits on attempts, and the gates in front of the routes |
| `server/src/accounts.rs` | Handlers for setup, sign-in, invitations, reset links, the own account, and the admin section |
| `server/src/net.rs` | The only HTTP client for addresses from users. It refuses private network addresses. |
| `server/src/api_token_tests.rs` | What an API token can do, and that every other route refuses it |
| `server/src/metadata_tests.rs` | Edits of metadata, and that no job overwrites them |
| `server/src/highlight_tests.rs` | Another range for a highlight, and highlights of images |
| `server/src/progress_tests.rs` | What each request does to the current and the furthest place |
| `server/src/isolation_tests.rs` | Tries every route as another user |
| `server/src/sync.rs` | What changed since a number (`GET /api/sync`), and the content of many documents for a local copy |
| `server/src/sync_tests.rs` | Which statement gives which row a new number, and a client that must end with what the lists say |
| `server/src/events.rs` | `GET /api/events`: tells the clients of a user that something changed, and the connection that hears it from the database |
| `server/src/filter.rs` | Query language of filtered views, compiled to SQL. `filter_cases.json` has the cases that `filter.ts` is tested with too. |
| `server/src/web.rs` | The files of the web app, and how long a browser may keep them |
| `scripts/` | Backup and restore of a Compose installation (bash, also works with the 3.2 of macOS) |
| `app/` | UI: Svelte 5 (runes) + TypeScript + Vite |
| `app/src/lib/state.svelte.ts` | The one app state object (`app`): navigation, lists, actions, undo |
| `app/src/lib/api.ts` | The only place that calls the server |
| `app/src/lib/local.ts` | The local copy in IndexedDB. The only file that uses `indexedDB`. |
| `app/src/lib/requests.ts` | How a request goes to the server: the session, what a failure means, and when the copy answers. No browser code, so `node --test` runs it. |
| `app/src/lib/answers.ts` | Which answer comes from Margin, and which only from a proxy. Pure functions. |
| `app/src/lib/files.ts` | Which PDFs and images a device keeps: the plan, the limit, the order, the waits after a failure, and what goes when the device is full. Pure functions. |
| `app/src/lib/copy.ts` | The open copy of the user, the answers that it gives offline, and the queue of changes that wait |
| `app/src/lib/queue.ts` | The changes that wait: what goes in, the lists with them on top, the requests they become, and what each answer means. Pure functions. |
| `app/src/lib/order.ts` | The order between changes that go out at once and those that wait. No browser code. |
| `app/src/lib/round.ts` | The order of one round of the sync. No browser code. |
| `app/src/lib/lists.ts`, `filter.ts` | The lists, counts and search of the server, and its query language, on the rows of the copy. Pure functions. |
| `app/src/lib/syncrules.ts` | How a sync goes into the copy, which texts it keeps, and the rule for reading progress. Pure functions. |
| `app/src/lib/sync.svelte.ts` | The loop that keeps the copy current, and the choice of this device |
| `app/src/lib/push.ts` | Keeps the stream of `GET /api/events` open: when, how long to wait after each kind of end, and when a regular sync is not needed. No browser code. |
| `app/src/lib/schedule.ts` | When the next round of the sync starts, and what may put it off. No browser code. |
| `app/src/lib/reload.ts` | How often the lists load again because of changes elsewhere, and not while the user types or has a dialog open. No browser code. |
| `app/src/lib/reach.ts`, `connection.svelte.ts` | Knows if the server can be reached, and refuses changes that cannot wait when it cannot. The rules are in `reach.ts`. The other file makes the one `connection` of the app. |
| `app/src/lib/drafts.ts`, `app/src/components/NoteField.svelte` | The rules for a note that the server does not have yet (pure functions), and the one field for notes |
| `app/src/lib/fill.ts` | Brings the texts and then the files that a device keeps. `sync.svelte.ts` gives it what it needs, so `node --test` runs it. |
| `app/src/sw.js`, `app/src/swparts.js`, `app/src/lib/worker.svelte.ts` | The service worker (only its events), what it does (with the browser as arguments, so `node --test` runs it), and its registration. `vite.config.ts` puts the parts and the lists of files in `sw.js`. |
| `app/public/` | The web app manifest and its icons |
| `app/src/lib/place.ts`, `anchor.ts` | Where the reader is and what counts as read (pure functions), and which paragraph is at the top of the view |
| `app/src/lib/pages.ts` | The paged layouts: the sizes of a page, page of a place and place of a page, and what the wheel, a tap and a swipe mean. Pure functions. |
| `app/src/lib/textplace.ts` | One place for the pages and the text view of a PDF. Pure functions. |
| `app/src/lib/highlight.ts` | Highlight offsets and painting, the article as text with the places of its blocks and images (`flatText`), and which highlights a new one takes in (`textMarksIn`) |
| `app/src/lib/words.ts` | Where the ends of a highlight can go: words, characters, blocks, and the next highlight, also for an undo (`rangeBack`). Pure functions. |
| `app/src/lib/range.ts` | Shows a highlight while one of its ends moves, and finds the character at a point |
| `app/src/lib/template.ts` | The same template language as `template.rs`, the built-in format as a template, and `notebook`, which gives the text in the format of the user. Pure functions. |
| `app/src/lib/review.ts` | The daily review on this device: a change shows at once and goes back if it fails, and an answer from before a change is not used. No browser code. |
| `app/src/lib/notes.ts` | Sends a note and keeps its draft until the server has it, for the reader and the daily review |
| `app/src/lib/find.ts` | Find in document: folds the text for the comparison, and marks the matches in an article or a PDF |
| `app/src/lib/speech.ts` | Reading aloud: divides an article into sentences with their offsets, and chooses the voice. Pure functions. |
| `app/src/lib/language.ts` | Guesses the language of an article that does not say it, for the choice of the voice. A pure function. |
| `app/src/lib/speaker.ts` | Says one sentence after the other, and gets on when the speech of a browser fails. No browser code. |
| `app/src/lib/player.svelte.ts` | The one `player` of the app, and the only file that uses `speechSynthesis` |
| `app/src/lib/spoken.ts` | Reads the nodes of an article for the voice, and marks the spoken sentence |
| `app/src/lib/drag.svelte.ts` | Moves a row of a list with the mouse (the pinned views in the sidebar) |
| `app/src/lib/home.ts` | The sections of Home: the built-in ones, and their order from the settings and the views. Pure functions. |
| `app/src/lib/shortcuts.ts` | The registry of keyboard shortcuts, and which key means which action for this user. Pure functions. |
| `app/src/lib/layout.svelte.ts` | The widths of the layout for code (`phone`, `narrow`, `shortBar`). The styles have the same widths. |
| `app/src/lib/theme.ts` | Shows the theme (`data-theme` on `<html>`), and keeps it on this device for the next start |
| `app/src/lib/images.ts` | Puts the stored copies of images in an article |
| `app/src/components/` | Screens and widgets. `Reader.svelte` is the reading view. |
| `app/src-tauri/` | Tauri 2 shell. Thin: plugins only, no app logic. |
| `extension/` | Chrome extension (Manifest V3, plain JavaScript, no build). `api.js` is the only file that calls the server, `browser.js` the only one that uses `chrome.*`. `popup.html?stub=1` shows the popup in a normal tab. |

## Commands

```bash
docker compose -f docker-compose.dev.yml up -d --wait   # Postgres for development and tests, on port 54329
cargo run -p margin-server                       # server on 127.0.0.1:7878, uploaded files in ./data/blobs
cargo test -p margin-server                      # server tests, need the Postgres above
cd app && pnpm dev                               # UI in a browser on :5173
cd app && pnpm exec svelte-check --tsconfig ./tsconfig.json   # type check (0 errors expected)
cd app && pnpm test                              # tests of pure functions in app/src/lib (Node 22.18 or later)
cd app && pnpm tauri build --bundles app         # target/release/bundle/macos/Margin.app
```

`.claude/launch.json` defines `margin-server` and `margin-app` for the preview tools, and `scratch-server` and `scratch-site` for tests (see "How to test"). Restart the server after a Rust change; Vite reloads the UI by itself. With no `DATABASE_URL` and no `POSTGRES_*` variable, the server uses the development database (`docker-compose.dev.yml`).

GitHub runs the server tests, `svelte-check`, `pnpm test` and `pnpm build` on each push (`.github/workflows/ci.yml`). `image.yml` builds the image for amd64 and arm64, only by hand or for a tag `v*`. Never push such a tag or start that workflow without the owner: it can publish the image. The versions of pnpm, Node and Postgres are in these files too: change them together with `Dockerfile` and the Compose files.

On this machine a hook blocks type checks, tests and builds unless the Bash timeout is 600000. Run them one at a time, never in parallel.

## The machine you work on

A developer can have their own library and a real installation on the same machine as your tests. What runs where, and what you must never touch, is in `CLAUDE.local.md`, which is not in the repository. Read it before you start a server or a container. Without that file, ask before you touch a database, a container or a Compose project that you did not start.

- The dev server (`cargo run`, port 7878, database `margin` in the dev Postgres) can hold a real library. Take a `pg_dump` before a new migration first runs on it. Start and stop it with the preview tools.
- Your tests use their own names (see "How to test") and are removed afterwards.
- Never run a global Docker clean-up (`docker system prune` and the like), and never touch a container that you did not start.
- Docker Desktop may have only 4 GB of memory. The image build uses 2 build jobs for that reason.
- The preview servers stop when the app closes the Browser pane. Check that the server runs before you test.

## How to test

- **Server tests** need the dev Postgres. Each test gets a schema of its own (`testdb.rs`), so they run in parallel and leave nothing.
- **A feature test by hand** goes on a scratch database, not on the dev library: `CREATE DATABASE margin_scratch` in the dev Postgres container, then start `scratch-server` from `.claude/launch.json` with the preview tools. It listens on 127.0.0.1:7879, keeps its files in `target/scratch/data` (PDFs and images in `blobs` there), and its setup token is `scratch-setup-token`. Afterwards stop the server, drop the database and remove `target/scratch`.
- **Pages to save in a test** come from a small local HTTP server that you start and stop: `scratch-site` in `.claude/launch.json` serves `target/scratch/site` on 127.0.0.1:8765. This needs `MARGIN_ALLOW_PRIVATE_FETCH=true`, which `scratch-server` sets. Do not fetch real sites in bulk.
- **The first account.** A server with no users needs the setup. Without `MARGIN_SETUP_TOKEN` it prints a new token in its log at each start.
- **The UI** is checked in the Browser pane: against the Vite dev server on 5173, or against the built UI that the server serves (build the UI in `app/`, then open the server's own port).
- **Offline** needs the built UI: `pnpm build` in `app/`, then `http://localhost:7879` of `scratch-server`. Stop `scratch-server` to take the connection away, and start it again to bring it back. Use a tab of your own, because the start reloads the tab of the server. The service worker does not install in the Browser pane on a port that no preview server has.
- **A container test** uses its own project and image: `docker compose -p margin-test`, the image tag `margin:test`, a `.env` and a data folder in the scratchpad, and a free port. Never the tag `margin:local` or the project `margin`.
- **The desktop app window** cannot be seen by an agent. Build it, say that it is not checked, and add what a person must check to `TODO.md`.

## How things work

- **Many users, one server.** A user signs in with an email address and a password and gets a session token, which the client sends as `Authorization: Bearer`. There are no cookies. The database has only the hashes of tokens. `MARGIN_SETUP_TOKEN` is only for the first account. Until then the server has one unclaimed owner (a user without an email address), and the setup claims it with its library.
- **Every query takes the user.** A query on something that belongs to a user has `user_id` in it, also when an earlier query checked the id. Something of another user is "not found" (404), exactly like an id that does not exist. Administrators have no exception: they manage accounts, never libraries.
- **Routes** are added in `api::routes` with `Access::Public`, `User`, `UserOrToken(scope)` or `Admin`. The gate comes from there. A route is declared once, without the start of its address, and is at both `PREFIXES`: `/api/v1`, which all our clients use, and `/api`, for old clients and phone Shortcuts. Where this file or a comment says `/api/x`, it means both. An address in an answer starts like that of the request (`exports::create`). Every route is closed to API tokens, except those with `UserOrToken`: their handler takes a `Caller` in place of a `User`. With `Scope::Add` it must show a token nothing of the library and change nothing that exists. With `Scope::Read` it can show the library of the user, and for a token it must change nothing at all: no mark, no job, no stored selection. The route goes in the list `ADD_OPENS` or `READ_OPENS` in `api_token_tests.rs` and in `docs/API.md`, and one with `Read` in `a_token_that_reads_changes_nothing`. A new route also needs a case in `isolation_tests.rs`, and the tests fail until it has one.
- **The local copy.** Online the server answers, and offline the copy, in `read` of `requests.ts`. A new parameter or sort of a list goes in `api.rs` and in `lists.ts`, and a new field of a query in `filter.rs`, in `filter.ts` and in `filter_cases.json`. A field that a sync does not have throws `NeedsServer`, never a wrong list. `app/tests/compare-lists.mjs` compares both sides on a real library. Every write goes through `change` in `requests.ts`, which asks `connection.mayChange()`. Code that shows a change before it is sent asks that first, with `mayChange(true)` for a kind that can wait. Only a sync writes rows in the copy. An error that Margin itself sends (JSON with `error`) is an answer. Any other 5xx, 401, 403, 404 or 429 is none: the rule is in `answers.ts`. So every 404 of the server must have the JSON `error` (`AppError`), or a change that waits is sent again and again until it is given up. A write that was sent is never given up by a timeout. `connection.away` means that the copy answers, and `connection.offline` that a change that cannot wait is refused too: a slow start is away, but not offline. In both, a change of a kind that can wait goes in the queue. A slow server is never called offline (`reach.ts`). A request that ends after a sign-out throws a session error, whatever became of it: catch it with `isSessionError` and touch nothing. A note is a draft in `copy.drafts` before it is sent, with the note of the server that the user saw, so use `NoteField` for every note. A sync replaces the objects of `app` (views, feeds, documents), so an effect that resets a field must depend on the text and not on the object. Settings from the copy can be old: until those of the server come, `updateSettings` holds the changes (`held`). A document that is missing in the copy is not deleted: only the ids in `changed.deleted` are. `reset()` in `state.svelte.ts` deletes the copy.
- **Changes that wait.** Every change of a kind in `Change` (`queue.ts`) goes through `canWait` in `api.ts`, which is `run` of `order.ts`. It goes out at once if the server is there and nothing waits, and else in the queue of the copy. So does a change that got no answer, with the time when the user made it. Two changes of one document never overtake each other. A kind may only go in if its request is safe to send twice. An entry has only what the user changed (tags as `add_tags` and `remove_tags`), never a whole row, and is sent without looking at the rows.
  - **What cannot wait** and works on documents that the server chooses, or deletes for good, goes through `after` in `api.ts`: it first sends the changes in its `Scope` (`queue.ts`: kinds, documents), or throws `NOT_YET` or a `StuckError`. Its caller must show the error with `app.error`, which adds the button "Show". Decide the scope for each new route that changes documents, as small as is safe. A new parameter of a list or field of a filter goes in `scopeOfList` too. What only reads is never refused: use `must = false`.
  - **Reads.** The lists are the rows of the last sync with `apply(rows, queue)` on top. While `copy.leads` (something is not sent; an entry that is `sent` only waits for its row) they come from the copy also online (`readLibrary`), except a search: use it for each new read that a waiting change is part of. `copy.ready` says that the copy can answer, and `copy.able` that changes can wait.
  - **A new kind** needs a case in `enqueue`, `apply`, `requestsOf`, `valuesOf` and `describe`, a look at `needs` (which entries hold up which), one in the random test of `queue.test.mjs`, and a rule in `docs/DECISIONS.md`.
  - **Sending.** One tab sends, under the lock of the sync: pull, send, pull, notes, progress. `round.ts` has this order. A pull that fails does not stop the send, only the notes and the progress. A request that is sent again anyway goes through `sendWhileThere`, which ends it when the app goes away. The time of a change comes from `order.time()`, never from the clock. Notes do not go in the queue: their draft is what waits. An entry that fails while the server is there is `stuck`, and the others go on. What the server refuses, or what is given up (`givesUp`), is a `Problem` with all that the user needs to do it again.
  - An undo that works offline passes `canWait` to `pushUndo`. A new version of the app must read the queue, drafts, problems and progress (`OWN` in `local.ts`) of the one before.
  - A check of metadata on the server is also in `metadataProblem` (`queue.ts`). `server/src/metadata_cases.json` has the cases for both.
- **Files on the device** (PDFs and image copies) are in a database of their own, so that a large one does not hold up a change of the user. Its stores are `files` (the content) and `marks` (what is known of it), by document and name (`file`, or the hash of the image). Which ones a document has comes with its text (`kept.files`), so the texts come first. `planFiles` (`files.ts`) alone decides what stays: never delete or fetch a file by another rule. A file whose document is gone stays until the next plan, so code that deletes documents for good must make one due (`Filler.changed`). In `fill.ts`, whoever takes work out of `toPlan` or `filesDue` does it to the end or puts it back. `getFile` (`files.ts`) decides if the device or the server gives a file, and `api.fileData` and `api.image` are the only ones that ask it. It reads the bytes and compares them with the size in the mark: a browser can lose the content and keep the entry. Only a wrong length deletes a file. After an error of the browser it stays until the one of the server is here. Nothing that a change or a sync needs may wait for the database of the files without a limit. Every write that is not a file goes through `withRoom` in `local.ts`, which deletes files when the device is full.
- **Do not increase `VERSION` in `local.ts`** without need: the page from before can start offline with the newer database. See the comment there and `TODO.md`.
- **The service worker** has the files of one build in its cache, installed all or nothing, and nothing else. pdf.js is in a second cache (`margin-viewer`) that can be incomplete: it is filled after the start, and a file whose hash is not that of the build stays only for this version. Whatever fails in the worker, the request must go to the server: nothing in `answer` may reject or hang while the server is there, and only an install, a repair or a fill makes a cache. A cache can go while the worker stays, so each start of the page asks for a repair. It never answers or stores a request to `/api/` or one with an `Authorization` header. The page comes from the server first. A new build installs beside the old one, and the app shows "A new version is ready". It never reloads by itself. It is not there in `pnpm dev` and in the desktop app. The server sends `no-cache` for all files but those in `assets` and `pdfjs`.
- **Lists and bulk actions** share one condition, `api::list_condition`, so a bulk action changes exactly what the list shows. A new parameter of a list that leaves documents out goes in there. A bulk action answers which ids really changed, and the undo sends those ids to the same route.
- **One page is one document.** `address::key` makes the key of an address: no tracking parameters, no trailing slash, no fragment (except one that starts with `/` or `!`, the page of a single-page app). `documents.url_key` has it, and `url` stays as it was saved. Every lookup of "does this user have this address" uses `address::same`, and every insert of a document with a `url` sets `url_key`. Items of a feed use `address::item_key`, where every fragment counts.
- **Lists load in pages.** `GET /api/documents` takes `limit` and `offset`, and the client asks for one row more than it shows to know if there are more. Every sort ends with the id, so that the pages fit together: keep that in a new sort. A bulk action ignores both. In the UI, only `loadDocs` and `loadMore` fill `app.docs`, and `loaded` says which list that is: the view can be another one already. A refresh (`loadDocs(true)`) loads as many rows as there were.
- **Fetching an address from a user** goes through `state.http` (`net::Fetcher`), never through a client of its own. It checks each redirect and the address that it connects to.
- **API tokens** (`api_tokens`, made in Settings) are not sessions. The scope is chosen when the token is made and never changes. `add`, the default, opens two routes: `POST /documents` and `GET /token`. `read` opens these and the GET routes in `READ_OPENS`. A scope that is not enough gets the answer of a closed route, so it does not show that the token is real. A save with a token answers the same for a new address and an existing one, and leaves an existing document as it is (`Again::Leave`). Tokens have no end. Every new password goes through `set_password` (`accounts.rs`), which deletes the tokens with `read` and keeps those with `add`. Signing out other sessions touches no token. Turning the user off deletes them.
- **Downloads go by ticket.** A browser cannot send the session with a download, so `POST /api/exports` gives an address with a ticket: for one export of one user, once, and only when it starts within 60 seconds. `export_tickets` has only the hash. A new export goes through this too: add it to `What` in `exports.rs`, stream it in batches, and have `user_id` in each query. In the UI: `api.exportUrl`, then `download` in `util.ts`. The format of the Markdown is in `exports.rs` and in `notebookMarkdown` (`highlight.ts`): change both, and the template `BUILT_IN_TEMPLATE` (`template.ts`) with them.
- **The address of the API in a client.** The paths in `api.ts` and `queue.ts` are those of the routes (`/documents`), and only `requests.ts` puts `API` in front (`extension/api.js` has the same for the extension). A client can be newer than its server: after a 404 it asks the health check, and uses `OLD_API` for a server that knows only that one (`isOldServer`). So a 404 costs one more request, and it is no answer if Margin is at neither address.
- **Never log** a password, a token, or a link with a token or a ticket in it.
- **Database.** `state.db` is a connection pool, and requests run at the same time. Put changes that belong together in one transaction. When you read a row and then change it, lock it first (`FOR NO KEY UPDATE`, see `lock_doc`). A statement that changes many documents takes `db::lock(.., ManyDocuments)`, and adding links takes `AddLinks`. Lock a document before its job.
- **Sync.** Each user has a counter (`sync_state`). Triggers in `0015_sync.sql` give each changed row the next number in `rev`, so no code sets it. `content_rev` of a document changes only when what the reader shows is new. A transaction that changes the library of a user starts with `db::change(&state, &user)`, not `state.db.begin()`: it waits for the turn of the user and then locks the counter before any row, or two requests can stop each other. Never call it while you hold a connection or another change: the first takes the connections of all users, the second waits for ever. Keep such a transaction short, and store much in parts, as `store_import` does. A job uses `jobs::change`, which gives up after a second and puts the job back, so that one user does not hold up the worker, or `jobs::change_with_result` (10 seconds) when it has something from the web or from slow work in its hand. A failure that is tried again, and the end of a job, change only `jobs` and need no turn. The exceptions are `import-sqlite` and `restart-sync`, processes of their own: they take `db::lock_counter` first in their own transaction.
  - A new column of a synced table goes in the trigger of that table, or in the list of columns that do not count in `sync_tests.rs`. Leave out what no client shows and what the server writes by itself all the time (`last_fetched_at`, `url_key`, `file_path`).
  - A new table of a user that clients need gets `user_id` and `rev`, the triggers for insert and update, one for delete that writes `sync_deleted`, and a part in `sync.rs`. A table that only adds to a document touches the document (`sync_touch_documents`).
  - A row that is deleted for good must leave a row in `sync_deleted`, which stays for 90 days. Highlights that go with their document do not.
- **Push.** `sync_next` sends a `NOTIFY` for each transaction and user, so a change needs no code for it. What changes a counter without `sync_next` sends it itself (see `restart_user`). `events.rs` tells the streams of that user, and a client answers `changed` with a normal round. Never put anything of the library in a stream. A stream is only a hint: every client must also work without one (polling every 30 seconds), and nothing about being offline follows from a stream that breaks. A handler that ends sessions calls `state.live.recheck(&user)` after its commit. In the UI one tab has the stream (the lock `…:push`, or a lease in the copy where the browser has no locks) and tells the others over the channel of the copy. What the server told is open until a pull that started later has worked (`asked` in `schedule.ts`): no rule may skip or replace a round before that. A change to the times or the reasons of rounds goes in `schedule.ts` with a test. A change elsewhere loads the lists through `reloads.ask()`, never with `loadDocs` directly.
- **SQL** uses `sqlx::query` with `$1` parameters, never the `query!` macros: a build must not need a database.
- **Schema changes** are a new numbered file in `server/migrations/`. Never edit a file that is committed.
- **Text from outside** goes through `db::clean` before it is stored: PostgreSQL cannot store the NUL character.
- **Search.** `db::index_doc` keeps `document_search` current. Call it (or `reindex_doc`) in the same transaction when a title, author or text changes.
- **Slow work goes through the job queue.** A request handler inserts a placeholder document with status `processing`, calls `jobs::enqueue` for the user in the same transaction, wakes the worker after the commit (`state.jobs.notify_one()`), and returns. One worker runs one job at a time. Do not fetch pages or parse files in a handler. HTML that a client sends (`POST /api/documents/html`) waits in `supplied_html` until its `read_html` job ends. Jobs have a priority: a hand save is 0, its images are 2, imported feeds are 5, imported links are 10, their images are 12, and a lower number runs first. Users take turns inside the same priority.
- **Documents** have one `location` (`inbox`, `later`, `shortlist`, `archive`, `feed`) and a `category` (`article`, `pdf`, `rss`). Delete is soft (`deleted_at`) until the Trash is emptied.
- **A saved document is never parsed again.** Highlights depend on this: an article highlight is a pair of character offsets into the text content of the stored HTML. The first exception: the text of a feed item is replaced by its full page at most once, and only while the document has no highlights (`full_text.rs`). The second: the text view of a PDF is made again by a newer `REFLOW_VERSION`, only while the document has no highlight in the text (`store_reflow` in `jobs.rs`). A client that shows the text of the feed says so with `feed_text` when it sends a highlight or the progress.
- **The text view of a PDF** is its `content_html`, made by `extract_pdf`, or by `reflow_pdf` for old PDFs. `pdf_text` says what is there (`done`, `truncated`, `none` for a scan, `failed`, NULL while it is not made), and `pdf_text_version` which version tried it. `failed` without a version means that nobody tried, because the file was missing: the next start looks again (`not_tried`). Only `store_reflow` writes a text, under the lock of the document. Raise `REFLOW_VERSION` when the text of existing PDFs changes: each version tries a PDF once. Empty `<span data-page>` elements mark where the pages begin (`data-empty`: no text on it, `data-last`: the text was cut here). They have no text, so nothing may put a character in them.
  - **The child process** prints two lines of JSON: the search text and the title, then the text view. What came before a kill counts. All work on a page has a limit (`Limits`, `MOST_GLYPHS`), because the PDF decides how much there is.
  - **Highlights.** With `page` the offsets are into the text of that page, without it into `content_html`. `text_page` is only for the order and the label. The order is in `HL_ORDER` (`api.rs`) and in `byPosition` (`highlight.ts`): change both. A view marks only its own kind (`textMarks` in `Reader.svelte`).
  - **The place** that is stored is always that of the pages. In `Reader.svelte` every place is a stored one, and only `stored` and `inText` translate where it meets pixels. The end of a `truncated` text is not the end of the PDF (`PlaceMap.end`).
  - In `Reader.svelte`, `pdfPages` asks if the pages show. Do not ask for the category `pdf` there: in its text view a PDF is an article.
  - While a text is made, the reader asks `POST /api/documents/{id}/pdf-text`, never `api.doc`: that marks the document as opened, and every device syncs. It stops when `job` in the answer is not `waits`.
  - A device keeps 100 MB of PDF texts (`PDF_TEXTS` in `syncrules.ts`). `planContent` alone decides which.
- **An edit of the metadata by the user wins** over every later write of the server. `documents.edited_fields` has the names of the columns that the user edited (`title`, `author`, `site_name`, `excerpt`, `image_url`, `published_at`), and `PATCH /api/documents/{id}` sets it. Code that writes one of these columns after the insert uses `db::unless_edited`, and takes the title and author for the search index from `RETURNING`. An undo sends `as_found`, which takes the mark away.
- **Two places.** `reading_progress` is where the reader is, `furthest_progress` how far the user read. The furthest can be less: a look further on is not reading. The rules are in `place.ts`: `readUpTo` says what is read (5 seconds within one screen, scrolled by hand). A PATCH with `reading_progress` alone counts it as read, for older clients, so always send `furthest_progress` too (0 changes nothing). Only `furthest_here` sets it back. A visit that begins with a jump to a highlight before any reading is only a look (`glance` in `Reader.svelte`): `placeToSave` lets it move the place on, never back. Code that replaces the text of a document sets both to 0. In the UI, ask `furthestOf` (`syncrules.ts`), because an old row of a copy has no furthest place. A progress that waits from the text of the feed (`feed_text`) means nothing in the full article. Listening is reading too (`heardPlace` and `spokenPlace`): what was heard for 5 seconds in a row is read if that began at most one screen after the furthest place, else it is a look ahead. From the start of the voice until the next scroll by hand after it (`spoken` in `Reader.svelte`), the view says nothing about the place.
- **Code that scrolls the reader** calls `jumping()` in `Reader.svelte` first, or `onInput()` if it is a scroll of the user by a key, or it goes through `putAt`. Else its scroll counts as one of the user. What breaks the lines of an article in a new way must not count either: `keepPlace` puts the paragraph at the top of the view back (`anchor.ts`).
- **Paged layouts.** `s.layout` is `scroll`, `paged` or `columns`, for articles only (`paged` in `Reader.svelte`). They are CSS columns, and the DOM of the article is the same in each. Every place, box and gap is one of the scroll layout, also while pages show: `layPages` measures both, and `way()`, `gaps()` and `boxAt()` give the right ones. The user turns with `turnTo`, and code goes to a page with `jumping()` and then `landOn(pageOf(element))`, never with `scrollIntoView` or `scrollLeft`. What changes the height of the text calls `reflowed()`. Code that uses `sheet`, `pages` or `starts` calls `fitPages()` first, because the pages can be those of the old text or width. The last page is read after 5 seconds too, and until then its place is below the end of "Continue reading" (`unread`, not in a text of more than 50 pages). `watchEnd` counts these 5 seconds, because nobody turns away from that page. `turnTo` does nothing while the user writes a note in the text (`writing()`). An element can have parts on two pages, so ask `partsInView` and not `getBoundingClientRect`. The CSS of the pages stays in `@media screen`.
- **Print.** An open article prints alone through the stylesheet: `data-print` on `<html>` (`article`, or `plain` without highlights and notes), with the colours and what is hidden in `app.css` and the rest in `Reader.svelte`. Only `printPage` and `printPdf` (`util.ts`) print. `data-print` stays as it is when a print ends, because the end can come while the dialog is open: the next print sets it (`printBegins`). `afterprint` does not come everywhere, so the next input or focus ends a print too. The margins of the sheet are a style that `Reader.svelte` adds, so that lists print as before. What is only for paper has the class `paper`, and what is only for the screen inside the article page has `screen-only`.
- **Find in document** marks the matches with the CSS Custom Highlight API (`::highlight(find)` in `app.css`) and never changes the nodes of the article or of the text layer of a PDF, because the offsets of highlights come from them. Code that makes these nodes again calls `finder.refresh()`. `Cmd/Ctrl+F` is a fixed key, and a second one goes to the browser.
- **Reading aloud** uses the voices of the device, for articles only. Components use `player`, never `speechSynthesis`. The browser gets one sentence at a time, a pause is a `cancel`, and an `end` that comes too early is no end (`speaker.ts`): test a change there with the fake synthesizer in `speech.test.mjs`. A voice with `localService` false sends the text away, so it is used only with the setting `onlineVoices`. `default` of a voice means nothing if more than one has it. The mark is `::highlight(speech)`. Code that makes the nodes of the article again calls `readAgain()`, and a new text calls `dropListening()`. The view follows with `followTo`, never while `busy()` or within a second of a scroll by hand, and stops when the user goes away from the sentence.
- **The range of a highlight** changes with `PATCH /api/highlights/{id}`: `start_offset`, `end_offset` and `text` together, not for a page of a PDF and not for an image. In the queue it is the field `range` of a `mark`. In `Reader.svelte`, `ranging` is the range that the user moves to and `grab` the handle that is held. While they are set, the nodes of the article stay, and `::highlight(range-…)` shows the range. Everything goes through `moveSide`, and `endRange` saves it or gives it up. A new highlight merges with those that it touches, but a resize never merges: it stops at the next highlight (`roomFor`), and its undo stops at one that was made since (`rangeBack`). Two devices can still make an overlap: `partsOf` gives it to the inner highlight, or to the one that starts later. A resize by the keys is saved after a short wait, so what closes or hides the reader calls `endRange(true)`. The text of a highlight comes from `textOf`, which puts a space between two blocks. `textNow()` is the article as text: code that makes its nodes again sets `flat = null`.
- **Highlights of images** have an empty range (both offsets at the place of the image) plus `image`, the address as in the stored HTML (`addressOfImage`, never `src`, which can be a copy). Code that merges or resizes highlights of text, or finds them by a paragraph, must leave them out: use `textMarksIn`, or `!h.image`. Select marks with `[data-hid]`, not `mark[data-hid]`. Its frame is an outline, because it may not move the text. Lists show it with `HighlightImage.svelte`, which takes the stored copy and asks the original site only if there is none. In Markdown, `markdown_image` (`exports.rs`) and `markdownImage` (`highlight.ts`) must give the same text; `server/src/markdown_images.json` has the cases.
- **Tags of a highlight** follow the rules of document tags (`db::clean_tags`). In Markdown, `markdown_tag` (`exports.rs`) and `markdownTag` (`highlight.ts`) must give the same text; `server/src/markdown_tags.json` has the cases, and the tests of both read it.
- **Images of an article** are copied by a `fetch_images` job. The stored HTML does not change: `document_images` has the copy for each address, and the reader swaps the copies in (`images.ts`). A failed image never makes a document `failed`. Items in the Feed get their images when they move to the library.
- **Blobs.** A PDF or an image is stored once for all users. `blobs::put` takes small content from memory, and `blobs::Incoming` takes a file of any size in pieces. Commit the row that points to a blob right after. `documents.file_hash` points to the PDF. `file_path` is only for old files that are not moved yet, so ask `blobs::document_file` where a file is. An answer never says that a file was there already. A PDF goes out with `blobs::stream`, never from memory. Access always comes from a row of the user that points to it. Only the sweep deletes a blob. A new table that points to blobs must go in the query of `blobs::sweep`.
- **The Daily Digest** is chosen once for each user and day and stored in `digests`, so it stays the same all day. The day comes from the client, because the server does not know the time zone. An empty selection is not stored. Each item says which part chose it (`from`), because its location can change.
- **The daily review** is chosen once for each user and day and stored in `reviews`, like the digest: the earliest of `coalesce(reviewed_at, created_at)` plus 7, 30 or 120 days (`highlights.review`: `often`, NULL, `rarely`), at most two from one document. What is not due fills the day up, but nothing that was reviewed in the last 3, 7 or 30 days, so a review can be short or empty. `reviewed_at` gives no `rev`. `review` is a field of `mark` in the queue, and "done" needs the server. `never` is left out, and found again with the filter "Not in the review" on the Highlights screen and in the menu of a highlight. In the UI, change the frequency only with `app.setFrequency` and other values with `app.patchReview`, and open a document at a highlight with `app.openAt`. With the setting `dailyReview` off it is nowhere: pass `without` to the functions of `home.ts`. No streaks or counts of days (see `docs/DECISIONS.md`).
- **The template of a Notebook** (`notebookTemplate`) is a second format beside the built-in one, which must stay the same to the byte. The engines in `template.rs` and `template.ts` must agree: a change starts with a case in `template_cases.json`. Measure and read a template only after `unix_lines` / `unixLines`, and ask `is_blank` / `isBlank`, never `trim`. A template with a mistake, or a result over the limit, gives the built-in format and never fails an export. Every text of a Notebook goes through `notebook` (`template.ts`) or `highlights` (`exports.rs`).
- **Stored HTML is always sanitised** with `parser::sanitize` before it goes in the database (the text of a PDF with `sanitize_pdf_text`, which lets less through). The UI inserts it as raw HTML.
- **Filtered views** are saved queries (`tag:favorite AND words__lt:1500`). A query has at most 4,000 characters and 64 levels of parentheses and NOT (`LONGEST`, `DEEPEST`, the same in `filter.rs` and `filter.ts`): what calls itself in the parser goes through `nested`, because a full stack ends the server. New fields and operators go in `filter.rs` with a test, and in the reference table in `ViewsScreen.svelte`.
- **Home** is a list of sections: the built-in ones (`BUILT_IN` in `home.ts`) and the views with `on_home`. The setting `home` has the order of the keys and the hidden built-in keys, nothing else. Keys that do not exist are ignored and missing ones get a default place, so a new section needs no migration. Put a view on Home with `app.showOnHome`, not `updateView`.
- **In the Tauri app**, requests go through `tauri-plugin-http` and external links through `tauri-plugin-opener`. `api.ts` and `util.ts` pick the right path; components must not call `fetch` or `window.open` themselves.
- **Sign-in in the UI.** `app.screen` says what the window shows. A 401 for a session goes to the sign-in screen by itself. `reset()` in `state.svelte.ts` forgets everything of the user, so new state about a user must be cleared there too.
- **Narrow windows.** Three widths. Up to 760 px: the phone layout, with the sidebar as a menu (`phone` in `layout.svelte.ts`). Up to 899 px, which is narrower than the smallest window of the desktop app: the panel of the reader opens over the text (`narrow`). Up to 1050 px: rows that do not fit beside the sidebar wrap (the search header, feeds, people). From 900 px the reader does not change, because nobody can look at the desktop window. Rules that several components need are at the end of `app.css` (dialogs, sizes for a finger, `.scroll-x` for a row that scrolls sideways, `.screen-title` for a heading that the top bar already shows). A rule for one component is in that component. No control may need hover: on a touch screen a visible button must reach it. Check each new screen at 375x812 and 320x640 with `resize_window`, and reload after the switch: the page must not scroll sideways (`document.documentElement.scrollWidth <= innerWidth`).
- **Themes.** No component has a hard-coded colour, also not black or white: use a token of `app.css`, and give a new token a value in each theme. The setting `theme` belongs to the user. `margin.theme` in `localStorage` has a copy for this device: the script in `index.html` reads it before the first paint, and it stays after a sign-out. That script has a copy of `--bg` of each theme, so change both. Check a new screen in all three themes. Text needs a contrast of 4.5:1, and `--faint` 3:1.
- **Keyboard first.** Each action has a single-key shortcut, and the user can change it. A new shortcut is a new entry in `shortcuts.ts`, and its handler (`App.svelte`, `DocList.svelte` or `Reader.svelte`) asks for the action with `app.actionFor`. No handler compares letters. Help and Settings show it by themselves. Text that names a key takes it from `app.keyOf` or `app.withKey`, because it can be another key or none. Add the action to the command palette when it fits.

## Conventions

- Svelte 5 runes (`$state`, `$derived`, `$props`). The compiler warns that `class:` and `{@const}` are deprecated. Existing code uses them; avoid them in new code, and do not mass-migrate.
- Server errors that the user can fix return 400 with `{ "error": "..." }` in plain words. The UI shows the text as it is.
- UI text is short and plain. No exclamation marks.
- Do not use `window.prompt`. It does not work in the Tauri webview.

## Before you say a change is done

1. `cargo test -p margin-server` passes, and `svelte-check` reports 0 errors.
2. You used the feature in a browser against the running server, not only compiled it.
3. You say plainly what you did not test. The packaged app window cannot be seen by an agent, so say so.

## Workflow: Fable plans, Opus codes

The main chat (Fable) does the high level work: discussion, design, the brief, review and evaluation. A sub-agent that runs Opus writes the code.

1. The main chat agrees the design with the user and writes a full brief: what to build, the files to read, the constraints, and how to verify.
2. It starts a sub-agent with the Agent tool and `model: "opus"`. The sub-agent implements and tests, and does not commit.
3. The main chat reviews the diff, tests the feature itself, and sends small fixes back to the same sub-agent.
4. The main chat commits when the work passes review.

The main chat can still make trivial edits itself, such as a doc change or a one-line fix.

A brief that worked well has these parts:

- **Read first:** the files and docs to read, by path.
- **Design:** the decisions that are made, numbered, and where the sub-agent may choose (it must report each choice).
- **Hard limits:** what it must not touch (see `CLAUDE.local.md`), no commit, no push.
- **Verify:** the exact checks, with numbers to measure, and what to do in the browser.
- **Report:** files changed, choices, what was verified and how, what was not verified, and what is left running. Ask it to be exact about failures.

When the report comes back, do not trust it alone: run the tests, read the risky parts of the diff (migrations, deletes, auth, SQL), and repeat the main flow yourself on a scratch server. Then tell the owner what you checked and what only the sub-agent checked.

What made this loop work better (learned over six features in a row):

- **A second sub-agent reviews the diff, read-only,** before the commit. It gets the diff and the rules, not the report of the first one, and one question to look at hardest (for example "what can a client store with this flag" or "does every old key do the same"). It ranks findings as must fix, should fix and nit. Each of the six reviews found real problems that the tests and the browser check had missed.
- **Fixes go back to the sub-agent that wrote the code** (`SendMessage`), as a numbered list. It keeps its context, so this is fast.
- **Keep the scratch setup running until the fixes are in,** and tell the sub-agent that it may use it and must not stop it. Keep the sign-in of the browser until your last check. Restart the scratch server yourself after a Rust change, and make the scratch database again if a migration that is not committed has changed.
- **The brief says what the existing controls do in the new view,** and lists the edge cases to report on. For a change to existing behaviour it asks for a table of every case before the work starts, checked row by row at the end.
- **The brief asks the sub-agent to read its own diff as a reviewer** before it reports, and to end with what in the brief was unclear. Use that for the next brief.
- **Fix a cheap problem in a migration before its first commit.** After the commit it needs a new file.
- **Environment:** the shell is zsh (a variable is not split into words) and `date` is the GNU one. The Browser pane paints no frames while a script runs, so take a screenshot in a separate step. Use real key presses for keyboard checks: a scripted event skips the path that breaks. The pane cannot hold a key down or open a native date picker; such checks go in `TODO.md` for a person.
- **A first account for a scratch server** takes a few lines of shell: wait for the port, call the setup with the token `scratch-setup-token` and a random password that is never printed, and give the session token to the page on 5173. Delete any file with the token at once.

## TODO.md

`TODO.md` holds what we want to build (Features) and the known gaps (Fixes and improvements). When you finish an item, delete it. When you find a gap that you do not fix, or leave a part untested, add it.

## How the owner works

- The owner decides the scope and the order of work. Give a recommendation with reasons and the cost, then let the owner choose. Record a decision in `docs/DECISIONS.md` and the work in `TODO.md`.
- Work in iterations: one feature, reviewed, tested and committed, then the next.
- Say plainly what is not tested, what a sub-agent tested and you did not, and when you were wrong before.

## Git

The repository is public on GitHub. The branch is `master`. Push to `origin` after each commit. Never commit `.env`, `./data`, `./margin-data` or `./backups`; `.gitignore` covers them.
