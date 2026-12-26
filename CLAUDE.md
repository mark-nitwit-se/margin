# Margin

A self-hosted read-later app in the style of Readwise Reader: save links, PDFs and RSS feeds to your own server, then read and highlight them. "Margin" is a working name. The goal is an open source project where people run their own server and point the app at it.

## Scope

- No AI or LLM features. They are out of scope on purpose.
- No EPUB support in v1.
- macOS first. Windows, Linux, Android and iOS come later, so do not add macOS-only code to the UI or the server.
- The look follows BookOrbit: dark navy, cyan accent, glass cards, a serif face for reading and quotes. Reuse the tokens in `app/src/app.css`.

## Direction

These are decided. The first three are built. `TODO.md` (Architecture) has the rest of the work.

- **BookOrbit is the model**, for the look and also for packaging, setup, accounts and settings. When such a question comes up, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).
- **PostgreSQL is the only database.** SQLite stays in `convert.rs` only, to bring in an old library.
- **One Docker image** (server plus web UI) with a Postgres container, started from `docker-compose.yml` and a `.env` file. The public server will run the same image.
- **Many users on each server,** self-hosted too. Not built yet. The owner invites others. Do not add code that assumes one user.
- **Clients will keep a local copy** and sync, so they work offline. Not built yet.

## Layout

| Path | What it is |
| --- | --- |
| `server/` | Rust server: axum + PostgreSQL (sqlx). One binary, `margin-server`. |
| `server/src/api.rs` | All HTTP routes and handlers |
| `server/migrations/` | The schema, as numbered SQL files. They run when the server starts. |
| `server/src/db.rs` | Connection, first data, locks, the search index and search queries |
| `server/src/convert.rs` | `margin-server import-sqlite`: copies an old SQLite library into an empty database |
| `server/src/testdb.rs` | A database schema of its own for each test |
| `server/src/parser.rs` | Page fetch, article extraction (dom_smoothie), HTML sanitising (ammonia) |
| `server/src/feeds.rs` | RSS and Atom polling |
| `server/src/import.rs` | Import parsers (OPML, Pocket, Instapaper, Raindrop, CSV, text). Pure functions with tests. |
| `server/src/jobs.rs` | Background job queue and its one worker (page fetch, PDF text extraction) |
| `server/src/pdf.rs` | PDF text and title extraction. Runs in a child process (`margin-server extract-pdf`). |
| `server/src/auth.rs` | Who asks: sessions, tokens, password hashes, limits on attempts, and the gates in front of the routes |
| `server/src/accounts.rs` | Handlers for setup, sign-in, invitations, reset links, the own account, and the admin section |
| `server/src/net.rs` | The only HTTP client for addresses from users. It refuses private network addresses. |
| `server/src/isolation_tests.rs` | Tries every route as another user |
| `server/src/filter.rs` | Query language of filtered views, compiled to SQL |
| `scripts/` | Backup and restore of a Compose installation (bash, also works with the 3.2 of macOS) |
| `app/` | UI: Svelte 5 (runes) + TypeScript + Vite |
| `app/src/lib/state.svelte.ts` | The one app state object (`app`): navigation, lists, actions, undo |
| `app/src/lib/api.ts` | The only place that calls the server |
| `app/src/lib/highlight.ts` | Highlight offsets and painting |
| `app/src/components/` | Screens and widgets. `Reader.svelte` is the reading view. |
| `app/src-tauri/` | Tauri 2 shell. Thin: plugins only, no app logic. |

## Commands

```bash
docker compose -f docker-compose.dev.yml up -d --wait   # Postgres for development and tests, on port 54329
cargo run -p margin-server                       # server on 127.0.0.1:7878, uploaded files in ./data
cargo test -p margin-server                      # server tests, need the Postgres above
cd app && pnpm dev                               # UI in a browser on :5173
cd app && pnpm exec svelte-check --tsconfig ./tsconfig.json   # type check (0 errors expected)
cd app && pnpm tauri build --bundles app         # target/release/bundle/macos/Margin.app
```

`.claude/launch.json` defines `margin-server` and `margin-app` for the preview tools. Restart the server after a Rust change; Vite reloads the UI by itself. With no `DATABASE_URL` and no `POSTGRES_*` variable, the server uses the development database (`docker-compose.dev.yml`).

On this machine a hook blocks type checks, tests and builds unless the Bash timeout is 600000. Run them one at a time, never in parallel.

## How things work

- **Many users, one server.** A user signs in with an email address and a password and gets a session token, which the client sends as `Authorization: Bearer`. There are no cookies. The database has only the hashes of tokens. `MARGIN_SETUP_TOKEN` is only for the first account. Until then the server has one unclaimed owner (a user without an email address), and the setup claims it with its library.
- **Every query takes the user.** A query on something that belongs to a user has `user_id` in it, also when an earlier query checked the id. Something of another user is "not found" (404), exactly like an id that does not exist. Administrators have no exception: they manage accounts, never libraries.
- **Routes** are added in `api::routes` with `Access::Public`, `User` or `Admin`. The gate comes from there. A new route also needs a case in `isolation_tests.rs`, and the tests fail until it has one.
- **Fetching an address from a user** goes through `state.http` (`net::Fetcher`), never through a client of its own. It checks each redirect and the address that it connects to.
- **Never log** a password, a token or a link with a token in it.
- **Database.** `state.db` is a connection pool, and requests run at the same time. Put changes that belong together in one transaction. When you read a row and then change it, lock it first (`FOR NO KEY UPDATE`, see `lock_doc`). A statement that changes many documents takes `db::lock(.., ManyDocuments)`, and adding links takes `AddLinks`. Lock a document before its job.
- **SQL** uses `sqlx::query` with `$1` parameters, never the `query!` macros: a build must not need a database.
- **Schema changes** are a new numbered file in `server/migrations/`. Never edit a file that is committed.
- **Text from outside** goes through `db::clean` before it is stored: PostgreSQL cannot store the NUL character.
- **Search.** `db::index_doc` keeps `document_search` current. Call it (or `reindex_doc`) in the same transaction when a title, author or text changes.
- **Slow work goes through the job queue.** A request handler inserts a placeholder document with status `processing`, calls `jobs::enqueue` for the user in the same transaction, wakes the worker after the commit (`state.jobs.notify_one()`), and returns. One worker runs one job at a time. Do not fetch pages or parse files in a handler. Jobs have a priority: a hand save is 0, imported feeds are 5, imported links are 10, and a lower number runs first. Users take turns inside the same priority.
- **Documents** have one `location` (`inbox`, `later`, `shortlist`, `archive`, `feed`) and a `category` (`article`, `pdf`, `rss`). Delete is soft (`deleted_at`) until the Trash is emptied.
- **A saved document is never parsed again.** Highlights depend on this: an article highlight is a pair of character offsets into the text content of the stored HTML.
- **Stored HTML is always sanitised** with `parser::sanitize` before it goes in the database. The UI inserts it as raw HTML.
- **Filtered views** are saved queries (`tag:favorite AND words__lt:1500`). New fields and operators go in `filter.rs` with a test, and in the reference table in `ViewsScreen.svelte`.
- **In the Tauri app**, requests go through `tauri-plugin-http` and external links through `tauri-plugin-opener`. `api.ts` and `util.ts` pick the right path; components must not call `fetch` or `window.open` themselves.
- **Sign-in in the UI.** `app.screen` says what the window shows. A 401 for a session goes to the sign-in screen by itself. `reset()` in `state.svelte.ts` forgets everything of the user, so new state about a user must be cleared there too.
- **Keyboard first.** Each action has a single-key shortcut. A new one goes in the handler (`App.svelte`, `DocList.svelte` or `Reader.svelte`), in `Help.svelte`, and in the command palette when it fits.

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

## TODO.md

`TODO.md` holds what we want to build (Features) and the known gaps (Fixes and improvements). When you finish an item, delete it. When you find a gap that you do not fix, or leave a part untested, add it.

## Git

The remote `origin` is the private repository `mark-nitwit-se/margin` on GitHub. Commit locally. Push only when the user asks.
