# Margin

A self-hosted read-later app in the style of Readwise Reader: save links, PDFs and RSS feeds to your own server, then read and highlight them. "Margin" is a working name. The goal is an open source project where people run their own server and point the app at it.

## Scope

- The server calls no model. Help from an LLM comes from outside, through the API with an `organize` token.
- No EPUB support in v1.
- macOS first. Windows, Linux, Android and iOS come later, so do not add macOS-only code to the UI or the server.
- The look follows BookOrbit: dark navy, cyan accent, glass cards, a serif face for reading and quotes. That is the dark theme, which is the default. There is also a light and a sepia theme. Every colour is a token in `app/src/app.css`, with a value for each theme.

## Direction

`docs/DECISIONS.md` has each decision with its reason and what was rejected. Read it before you propose a change to the architecture. `docs/readwise-reader-analysis.md` is the product reference. `README.md` is for people who run a server, and `CONTRIBUTING.md` for those who send a change. `docs/API.md` is the public API for tokens: what is in it must not change in a way that breaks a client. `TODO.md` has the work that is left, and `docs/KNOWN-LIMITS.md` what stays as it is.

- **BookOrbit is the model**, for the look and also for packaging, setup, accounts and settings. When such a question comes up, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).
- **PostgreSQL is the only database.** SQLite stays in `convert.rs` only, to bring in an old library.
- **One Docker image** (server plus web UI) with a Postgres container, started from `docker-compose.yml` and a `.env` file. The public server will run the same image.
- **Many users on each server,** self-hosted too. The owner invites others. Do not add code that assumes one user.
- **Clients keep a local copy** and sync, so people can read offline and change most things (see `docs/dev/sync.md` and `docs/dev/local-copy.md`).

## Before you touch X, read Y

The files in `docs/dev/` are rules, not background. Each one has what the code of its area depends on and does not show. A change in an area without reading its file breaks things: read the file first, all of it. If a task touches two areas, read both. Each file begins with the list of its source files.

| Before you touch | Read |
| --- | --- |
| `Reader.svelte`, `place.ts`, `pages.ts`, `find.ts`, `player.svelte.ts`, reading progress, scrolling, paged layouts, print, find, reading aloud | `docs/dev/reader.md`, and `highlights.md` or `pdf.md` there if the change touches one of them |
| `highlights.rs`, `HighlightPopover.svelte`, `marks.ts`, `highlight.ts`, `words.ts`, `range.ts`, `review.rs`, highlights, their notes, tags and images, the daily review | `docs/dev/highlights.md` |
| `pdf.rs`, `flatten.rs`, `reflow.rs`, `jobs/pdf.rs`, `textplace.ts`, the two views of a PDF, its search text | `docs/dev/pdf.md` |
| `documents.rs`, `text.rs`, `refetch.rs`, `movemarks.ts`, `VersionBar.svelte`, "Fetch again", `types.ts`, `fields.ts`, `row_fields.json`, the text or the metadata of a document, a new field of any row | `docs/dev/documents.md` |
| `save.rs`, `fetch.rs`, `net.rs`, `address.rs`, `parser.rs`, `hackernews.rs`, `archive.rs`, `feeds.rs`, `full_text.rs`, `import*.rs`, `images.rs`, `blobs.rs`, `extension/`, anything that fetches or stores a page or a file | `docs/dev/capture.md` |
| `server/src/jobs/`, a new kind of job, priorities, attempts | `docs/dev/jobs.md` |
| `sync.rs`, `events.rs`, `db::change`, `rev`, a new column or table that clients need, push, `push.ts`, `schedule.ts` | `docs/dev/sync.md` |
| `api.ts`, `requests.ts`, `queue.ts`, `order.ts`, `copy.ts`, `local.ts`, `files.ts`, `fill.ts`, `sync.svelte.ts`, `reach.ts`, `drafts.ts`, `sw.js`, `web.rs`, any write from the app, anything offline | `docs/dev/local-copy.md` |
| `lists.rs`, `bulk.rs`, `views.rs`, `filter.rs`, `listing.ts`, `lists.ts`, `filter.ts`, `views.ts`, `home.ts`, `digest.rs`, a list, a sort, a filter, Home | `docs/dev/lists-and-views.md`, and `docs/dev/local-copy.md` for the offline side |
| `App.svelte`, `Dialog.svelte`, `address.ts`, `history.ts`, `shortcuts.ts`, `theme.ts`, `app.css`, a new screen, dialog, key or colour | `docs/dev/ui-shell.md` |
| `api.rs`, `auth.rs`, `accounts.rs`, a new route, scopes of tokens, `notebooks.rs`, `docs/API.md` | `docs/dev/tokens-and-api.md` |
| `organize.rs`, `organize.ts`, the Topics screen, `organize_run.rs`, `organize_prompt.md`, `model.rs` | `docs/dev/organize.md` |
| `cli/` | `docs/dev/cli.md` |
| `shares.rs`, `exports.rs`, `notebook/`, `template.ts`, the Markdown of highlights | `docs/dev/sharing-and-export.md` |
| `testdb.rs`, `app/e2e/`, `app/tests/`, `docker/`, `.github/workflows/`, any test, any scratch server or container | `docs/dev/testing.md` |

## Layout

The files of each area, with what each one is for, are at the top of its file in `docs/dev/`.

| Path | What it is |
| --- | --- |
| `server/` | Rust server: axum + PostgreSQL (sqlx). One binary, `margin-server`. |
| `server/src/api.rs` | All HTTP routes with who can use each one, and the settings of the app. The handlers are in the other modules. |
| `server/src/db.rs` | Connection, first data, locks, the search index and search queries |
| `server/src/jobs/` | The background jobs. Other modules use only `jobs::…`, never a file in the folder. |
| `server/migrations/` | The schema, as numbered SQL files. They run when the server starts. |
| `notebook/` | The Markdown of a Notebook (`margin-notebook`), for the server and the command line tool |
| `cli/` | The command line tool `margin` (`margin-cli`) |
| `scripts/` | Backup and restore of a Compose installation (bash, also works with the 3.2 of macOS) |
| `app/` | UI: Svelte 5 (runes) + TypeScript + Vite |
| `app/src/lib/state.svelte.ts` | The one app state object (`app`): navigation, actions, undo. Its list and its views are thin members over `listing.ts` and `views.ts`. |
| `app/src/lib/api.ts` | The only place that calls the server |
| `app/src/components/` | Screens and widgets. `Reader.svelte` is the reading view, `Dialog.svelte` the shell of every dialog. |
| `app/tests/`, `app/e2e/` | The tests of `app/src/lib` without a browser, and those of the app and a real server in a browser |
| `app/public/` | The web app manifest and its icons |
| `app/src-tauri/` | Tauri 2 shell. Thin: plugins only, no app logic. |
| `extension/` | Chrome extension (Manifest V3, plain JavaScript, no build) |
| `docker/` | The entry point of the image, and the test of an image |

## Commands

```bash
docker compose -f docker-compose.dev.yml up -d --wait   # Postgres for development and tests, on port 54329
cargo run -p margin-server                       # server on 127.0.0.1:7878, uploaded files in ./data/blobs
cargo test -p margin-server                      # server tests, need the Postgres above
cargo test -p margin-notebook -p margin-cli      # the shared Markdown and the command line tool, no database
cargo fmt --all                                  # format, 140 columns (rustfmt.toml)
cargo clippy --workspace --all-targets -- -D warnings   # lints, 0 warnings expected
cargo run -p margin-cli -- help                  # the tool, target/debug/margin. Set MARGIN_CONFIG_DIR in tests
cd app && pnpm dev                               # UI in a browser on :5173
cd app && pnpm exec svelte-check --tsconfig ./tsconfig.json --fail-on-warnings   # type check (0 errors and 0 warnings expected)
cd app && pnpm test                              # tests of app/src/lib without a browser (Node 22.18 or later)
cd app && pnpm e2e                               # the app and the real server in Chromium, needs the Postgres above. It builds both first
node docker/test-image.mjs margin:<tag>           # starts an image that you built, and tries the backup and the restore on it
cd app && pnpm tauri build --bundles app         # target/release/bundle/macos/Margin.app
```

`.claude/launch.json` defines `margin-server` and `margin-app` for the preview tools, and `scratch-server` and `scratch-site` for tests (see "How to test"). Restart the server after a Rust change; Vite reloads the UI by itself. With no `DATABASE_URL` and no `POSTGRES_*` variable, the server uses the development database (`docker-compose.dev.yml`).

`docs/dev/testing.md` has what GitHub runs. Never push a tag `v*` or start the workflow `image.yml` without the owner: it can publish the image.

On this machine a hook blocks type checks, tests and builds unless the Bash timeout is 600000. Run them one at a time, never in parallel.

## The machine you work on

A developer can have their own library and a real installation on the same machine as your tests. What runs where, and what you must never touch, is in `CLAUDE.local.md`, which is not in the repository. Read it before you start a server or a container. Without that file, ask before you touch a database, a container or a Compose project that you did not start.

- The dev server (`cargo run`, port 7878, database `margin` in the dev Postgres) can hold a real library. Take a `pg_dump` before a new migration first runs on it. Start and stop it with the preview tools.
- Your tests use their own names (see "How to test") and are removed afterwards.
- Never run a global Docker clean-up (`docker system prune` and the like), and never touch a container that you did not start.
- Docker Desktop may have only 4 GB of memory. The image build uses 2 build jobs for that reason.
- The preview servers stop when the app closes the Browser pane. Check that the server runs before you test.

## How to test

`docs/dev/testing.md` has the details of each kind of test. Read it before you write one or start a scratch server.

- **Server tests** need the dev Postgres. Each test has a schema of its own.
- **Browser tests** (`pnpm e2e`) have the main ways through the app and no more: a rule of a pure function belongs in `app/tests`.
- **By hand:** never on the dev library. Use `scratch-server` (port 7879) with the database `margin_scratch`, and `scratch-site` for pages to save. Remove both afterwards.
- **A container test** never uses the tag `margin:local` or the project `margin`.
- **The desktop app window** cannot be seen by an agent. Build it, say that it is not checked, and add what a person must check to `docs/MANUAL-CHECKS.md`.

## How things work: the rules for every change

- **Many users, one server.** A user signs in and gets a session token, sent as `Authorization: Bearer`. There are no cookies, and the database has only the hashes of tokens.
- **Every query takes the user.** A query on something that belongs to a user has `user_id` in it, also when an earlier query checked the id. Something of another user is "not found" (404), exactly like an id that does not exist. Administrators have no exception: they manage accounts, never libraries.
- **Routes** are added in one place, `api::routes`, with who can use them (`Access`). A new route needs a case in `isolation_tests.rs`. One that is open to API tokens goes in its list in `api_token_tests.rs` (`ADD_OPENS`, `READ_OPENS` or `ORGANIZE_OPENS`) and in `docs/API.md`. Each route is at `/api/v1` and at `/api`: where a doc or a comment says `/api/x`, it means both. See `docs/dev/tokens-and-api.md`.
- **SQL** uses `sqlx::query` with `$1` parameters, never the `query!` macros: a build must not need a database.
- **Schema changes** are a new numbered file in `server/migrations/`. Never edit a file that is committed. Each migration has a line in `server/migrations.lock`, and a test compares them. A new one adds its line: `cd server/migrations && shasum -a 384 NNNN_*.sql >> ../migrations.lock`.
- **Text from outside** goes through `db::clean` before it is stored: PostgreSQL cannot store the NUL character.
- **Search.** `db::index_doc` keeps `document_search` current. Call it (or `reindex_doc`) in the same transaction when a title, author or text changes.
- **Stored HTML is always sanitised** with `parser::sanitize` before it goes in the database (the text of a PDF with `sanitize_pdf_text`, which lets less through). Both give a `SafeHtml`, which nothing else can make and which needs no `db::clean`. Code that stores HTML takes that type, not a `String`. The UI inserts it as raw HTML.
- **Database.** `state.db` is a connection pool, and requests run at the same time. Put changes that belong together in one transaction. When you read a row and then change it, lock it first (`FOR NO KEY UPDATE`, see `lock_doc`). A statement that changes many documents takes `db::lock(.., ManyDocuments)`, and adding links takes `AddLinks`. Lock a document before its job.
- **Sync.** Triggers give each changed row the next number of its user (`rev`), so no code sets it. A transaction that changes the library of a user starts with `db::change(&state, &user)`, not `state.db.begin()`, and never while you hold a connection or another change. A job uses `jobs::change`. A new column or table that clients need has rules of its own: see `docs/dev/sync.md`.
- **Slow work goes through the job queue.** A handler inserts a placeholder, calls `jobs::enqueue` in the same transaction, wakes the worker after the commit, and returns. It never fetches a page or parses a file. See `docs/dev/jobs.md`.
- **Documents** have one `location` (`inbox`, `later`, `shortlist`, `archive`, `feed`) and a `category` (`article`, `pdf`, `rss`). Delete is soft (`deleted_at`) until the Trash is emptied.
- **A saved document is never parsed again,** because a highlight is a pair of offsets into its stored text. The four exceptions, and the one way to store another text, are in `docs/dev/documents.md`.
- **Every write of the app** goes through `change` in `requests.ts`, and each kind either waits without a connection or is refused. See `docs/dev/local-copy.md`.
- **Never log** a password, a token, or a link with a token or a ticket in it.
- **In the Tauri app**, requests go through `tauri-plugin-http` and external links through `tauri-plugin-opener`. `api.ts` and `util.ts` pick the right path; components must not call `fetch` or `window.open` themselves.
- **A new crate in the workspace** needs its `Cargo.toml` and an empty source file in the `Dockerfile` too, or the image does not build.

## Conventions

- Svelte 5 runes (`$state`, `$derived`, `$props`). A class with a condition is `class={['row', focused && 'focused']}` or `class={{ on: chosen }}`, never `class:`. A constant in the markup is `{const x = $derived(…)}`, never `{@const}`. A warning of the compiler fails CI: a `svelte-ignore` or an `#[allow]` needs a reason beside it.
- `app/tests/rules.test.mjs` checks which file may use `fetch`, `window.open`, `indexedDB`, `speechSynthesis` and the history, and that no component has a colour of its own. A new exception goes in its list with a reason.
- Server errors that the user can fix return 400 with `{ "error": "..." }` in plain words. The UI shows the text as it is. An `anyhow` error that becomes an `AppError` is logged, and the user sees only a general sentence. A message for the user is an `AppError` from the start (`AppError::disk` for a failed write). A text that can be empty goes through `db::clean_or_none`.
- UI text is short and plain. No exclamation marks.
- Do not use `window.prompt`. It does not work in the Tauri webview.

## Before you say a change is done

1. `cargo test -p margin-server -p margin-notebook -p margin-cli` passes, `pnpm test` and `pnpm e2e` pass, `cargo fmt --all -- --check` and clippy are clean, and `svelte-check` reports 0 errors and 0 warnings.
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

`docs/dev/workflow.md` has what made this loop work better: the review by a second sub-agent, fixes, the scratch setup, and the traps of the environment. Read it before you write a brief.

## TODO.md

Three files hold what is not done. When you find a gap that you do not fix, or leave a part untested, add it to the right one.

- `TODO.md`: work that somebody can pick up, fixes and features, the most important first. When you finish an item, delete it.
- `docs/KNOWN-LIMITS.md`: what is as it is, and why, for users and contributors. A limit that somebody wants to remove moves to `TODO.md`.
- `docs/MANUAL-CHECKS.md`: what a person must check because an agent cannot, by device. Delete a line when it was checked and works.

## How the owner works

- The owner decides the scope and the order of work. Give a recommendation with reasons and the cost, then let the owner choose. Record a decision in `docs/DECISIONS.md` and the work in `TODO.md`.
- Work in iterations: one feature, reviewed, tested and committed, then the next.
- Say plainly what is not tested, what a sub-agent tested and you did not, and when you were wrong before.

## Git

The repository is public on GitHub. The branch is `master`. Push to `origin` after each commit. Never commit `.env`, `./data`, `./margin-data` or `./backups`; `.gitignore` covers them.
