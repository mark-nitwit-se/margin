# Decisions

Why the project is the way it is. Read this before you propose a change to the architecture. Add an entry when a decision is made; do not delete old ones, mark them as replaced.

The product reference is `docs/readwise-reader-analysis.md`: an analysis of the features, UX and UI of Readwise Reader. Margin aims for those features, without anything AI or LLM, and without EPUB in v1.

## Product

| Decision | Why |
| --- | --- |
| A clone of Readwise Reader for links, articles, PDFs and feeds | The owner's goal. EPUB and books are BookOrbit's field, not ours. |
| No AI or LLM features | The owner's choice. This also rules out Reader's AI voices; text to speech is an open question. |
| Open source, self-hosted first | People run their own server and point the app at it. |
| The owner will also run a public server with sign-up | For people who do not want to host. It runs the same Docker image. |
| BookOrbit is the model | For the look, and for packaging, setup, accounts and settings. Check how BookOrbit does it before you design such a thing (`github.com/bookorbit/bookorbit`). |
| "Margin" is a working name | The final name is open. |

## Architecture

| Decision | Why | What was rejected |
| --- | --- | --- |
| Rust server (axum) | The owner asked for Rust. Low memory use suits small home servers. | BookOrbit's stack (TypeScript, NestJS). |
| Tauri 2 shell with a Svelte 5 + TypeScript UI | The owner chose a TypeScript UI. One shell covers macOS, Windows, Linux, iOS and Android. The same UI is the web app. | A UI in Rust. Native mobile apps (BookOrbit has them; more work). |
| The app is a client of the HTTP API only | The app, the web UI, a browser extension and mobile apps all use one API. No client talks to the database. | |
| Heavy work runs on the server: page fetch, article extraction, PDF text | One result for all clients, and highlights need one stored copy of the text. | Extraction in each client. |
| A saved document is never parsed again | A highlight is a pair of character offsets into the stored text. A second parse would move them. | |
| The text of a feed item is replaced by its full page at most once, and only while it has no highlights | Many feeds carry a summary only. The page is fetched when a user opens the item or moves it to the library, and it is used only if it has clearly more text. This is the one exception to the row above. | Fetching every item when a feed is polled: many requests for pages that nobody reads. Replacing text that has highlights. Only a button on each item. |
| A job queue in the database with one worker | No queue service to run. CPU and memory stay bounded on a small machine. | Work inside the request (the first version; saves were slow and could time out). |
| The content ZIP of an import is stored on the disk, and one job for each document reads its entry | The ZIP can be larger than the memory, and the request stays short. A restart loses nothing. The file is deleted after the last job. A document that the ZIP cannot give is fetched from the web. | Reading the ZIP in the request. |
| The images of a saved article are copied to the server, and the stored HTML is not rewritten | An article must survive when its site removes the images. Highlights are offsets into the stored HTML, so it stays as it is. A table says which copy belongs to which address, and the reader fetches the copy with the session of the user. | Rewriting the addresses in the HTML. A public image address that needs no session. Only linking to the original site (the first version). |
| Each user starts the copy of the images of older articles, in Settings | It asks many sites for files. On a server with many users, the server would do that for everyone at once, and nobody asked for it. | An automatic pass when the server starts. |
| Files are stored once by the hash of their content (`blobs`), for all users | The same image or PDF of many users takes the space once. PDFs from before this move there in the background when the server starts. Access comes from the document that points to the file, never from the hash. A periodic sweep deletes files that nothing points to. | One file per document. A move of the old PDFs before the server starts: with a large library, that is a long wait. |
| Sanitised HTML is the stored format of articles, not Markdown | Markdown loses tables, figures and embeds, and a conversion would move the offsets of highlights. Markdown stays a format for export and upload. | Markdown as the one format that everything is converted to. |
| The browser extension sends the HTML of the page to the server, which reads it in a job | Pages behind a login and pages built by scripts exist only in the browser. The server extracts the article, as for every page. The extension signs in like any client, holds only a session token, and can read a page only when the user clicks it (`activeTab`). | Sending only the address. A content script on all pages. An API key that the user types. |
| PDF text extraction in a child process with a time limit | A bad PDF cannot crash or block the server. | |
| PostgreSQL, through sqlx with runtime queries | Every server has many users, and a public server is planned. BookOrbit shows that self-hosters accept a Postgres container. The move was cheapest while the code was small. Runtime queries mean a build needs no database. | SQLite (the first version; still used by `import-sqlite`). MongoDB (the owner has Atlas; it meant a rewrite of all queries, search and the filter compiler). |
| Postgres full-text search, configuration `simple` | No search service. `simple` behaves like the old FTS5 search and works for any language. | A search service. |
| Numbered migrations that run at startup, forward only | Simple for self-hosters: a new image updates the database. | Guarded `ALTER TABLE` in code (the first version). |
| One Docker image (server plus web UI) and a Postgres container, with `docker-compose.yml` and `.env` | BookOrbit's pattern. The same image serves self-hosters and the public server. | Function hosting such as Vercel: the server needs a disk, a worker that always runs, and child processes. Vercel can still host a static site. |
| Development runs the server with `cargo run` against Postgres in Docker | A Rust build inside a container on a Mac is slow. The full image is built and tested at the end of an iteration. | The server in Docker for each edit. |
| Many users on each server, self-hosted too | The owner invites family and friends, as in BookOrbit. | One user and one token (the first version). |
| A setup token makes the first account, an admin | BookOrbit's pattern. No default password exists. Without a configured token the server prints one in its log. | |
| Sessions are random tokens stored as hashes, sent as `Authorization: Bearer` | They can be revoked, and the desktop app, web UI and a future extension all work the same way. | JWT (BookOrbit uses it). Cookies. |
| Sign-in by email address and password (argon2id) | The public server needs email addresses later. | User names. |
| Invitations and password resets are single-use links that an admin hands over | No email server is necessary on a home server. | Email from the server (planned, see TODO.md). |
| Each user has their own feeds | Simple and private. | Shared feed fetching between users (a later optimisation). |
| Another user's data answers 404, the same as an unknown id | Nothing leaks about what exists. Admins manage accounts, never libraries. | |
| No reset link for another administrator | With the link, an administrator could sign in as the other one, also one without access to the machine. They use Settings or the `reset-password` command. An administrator can still do this to a member, or to an administrator that they first make a member, which the other one sees. | A reset that the user starts and the administrator only approves (needs more UI). |
| Rows are dragged with pointer events | The desktop app takes the drags of HTML5 for file drops. Touch and keyboard use "Move up" and "Move down" on the Views screen. | The drag-and-drop API of HTML5. |
| Quick reads and Long reads on Home are views, not fixed cards | They were there twice under the same name. As views, the user can change or remove them. | Fixed cards next to the views. |
| The order of Home is a list of keys in the settings of the user, and `views.on_home` says which views are there | Built-in sections have no row in the database. One place says that a view is on Home, so the two cannot disagree, and a new section needs no migration. | A table of sections; a position column on views. |
| The Daily Digest is chosen on the server by a fixed rule and stored for the day | It must stay the same while the user works through it, on each device. The rule is simple: the newest unseen item of three feeds, and three documents from Later in the order of a hash of the id and the day, so that old ones come back. The client says which day it is. | A selection by AI (out of scope). A random choice at each request, or a rule without a stored row: done items would drop out and others take their place. A job at midnight: the server does not know the time zones. |
| Metadata that the user edited is never replaced by the server, and `documents.edited_fields` lists what was edited | Pages are read again after a failure, a feed item gets its full article later, and a feed can be renamed. One list of column names covers every field and every writer, also a field that the user cleared. | Comparing the title with the one that the job started with (it exists for older titles, but cannot see an edit from before a retry, or a cleared field). A second column for each field with the user's value: every query and the search would have to choose. |
| Users can change the single-key shortcuts, and a key is the character that the keyboard layout makes | `?` and `#` are the same key for the user on every layout, with or without Shift. Only letters tell Shift apart. Escape, Enter, Tab, Space, the arrows, Backspace, Delete and Cmd/Ctrl+K are fixed, so nobody can lock themselves out. The settings hold only what differs from the defaults, so a new default reaches everybody else. A key that the user chose always comes before a default, also before that of an action in a later version, which then has no key. If two chosen keys are the same, the first action in the registry has it. | The place of the key (`e.code`): it shows the wrong letter on other layouts. Combinations with Alt, Ctrl or Cmd: they belong to the browser and the system. Two actions with one key. |
| The fetcher refuses private network addresses | With several users, a user could point the server at the owner's network. `MARGIN_ALLOW_PRIVATE_FETCH` turns it off for development. | |
| The web UI is one responsive UI. Up to 760 px it has a phone layout, where the sidebar is a menu that opens over the screen | Every screen stays one component, so a new feature works on a phone with little extra work. The menu has the views, feeds and tags of the user, which can be many. Two more widths only fix what did not fit beside the sidebar: up to 899 px the panel of the reader opens over the text, and up to 1050 px some rows wrap. The smallest window of the desktop app is 900 px, so its reader stays as it was. | A separate mobile UI: every feature would be built twice. A tab bar at the bottom: it has room for five fixed places, so views, feeds and tags would still need a menu, and it takes height from the text. |

## Open

- Where the public server runs (a container host with managed Postgres is the likely answer).
- The licence. The Cargo files say `AGPL-3.0-or-later` (BookOrbit uses AGPL); the owner has not confirmed it and there is no LICENSE file.
- The final name.
- The commit author address. The history has the owner's work address. Decide before the repository becomes public.
- Offline sync: the design is not started. Clients will keep a local copy (SQLite on the device is the likely store).
- Text to speech without AI voices, and a daily review of highlights: in scope or not.
