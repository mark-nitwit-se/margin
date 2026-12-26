# Margin

A self-hosted read-later app in the style of Readwise Reader: save links, PDFs and RSS feeds to your own server, then read and highlight them. "Margin" is a working name. The goal is an open source project where people run their own server and point the app at it.

## Scope

- No AI or LLM features. They are out of scope on purpose.
- No EPUB support in v1.
- macOS first. Windows, Linux, Android and iOS come later, so do not add macOS-only code to the UI or the server.
- The look follows BookOrbit: dark navy, cyan accent, glass cards, a serif face for reading and quotes. Reuse the tokens in `app/src/app.css`.

## Direction

These are decided, but not built yet. `TODO.md` (Architecture) has the work.

- **BookOrbit is the model**, for the look and also for packaging, setup, accounts and settings. When such a question comes up, check how BookOrbit does it first (`github.com/bookorbit/bookorbit`).
- **PostgreSQL will replace SQLite on the server.** Until that move, keep new SQL plain and avoid new SQLite-only features.
- **One Docker image** (server plus web UI) with a Postgres container, started from a compose file and a `.env` file. The public server runs the same image.
- **Many users on each server,** self-hosted too. The owner invites others. Do not add code that assumes one user.
- **Clients will keep a local copy** and sync, so they work offline.

## Layout

| Path | What it is |
| --- | --- |
| `server/` | Rust server: axum + SQLite (rusqlite, bundled). One binary, `margin-server`. |
| `server/src/api.rs` | All HTTP routes and handlers |
| `server/src/db.rs` | Schema, migrations, seed data |
| `server/src/parser.rs` | Page fetch, article extraction (dom_smoothie), HTML sanitising (ammonia) |
| `server/src/feeds.rs` | RSS and Atom polling |
| `server/src/import.rs` | Import parsers (OPML, Pocket, Instapaper, Raindrop, CSV, text). Pure functions with tests. |
| `server/src/jobs.rs` | Background job queue and its one worker (page fetch, PDF text extraction) |
| `server/src/pdf.rs` | PDF text and title extraction. Runs in a child process (`margin-server extract-pdf`). |
| `server/src/filter.rs` | Query language of filtered views, compiled to SQL |
| `app/` | UI: Svelte 5 (runes) + TypeScript + Vite |
| `app/src/lib/state.svelte.ts` | The one app state object (`app`): navigation, lists, actions, undo |
| `app/src/lib/api.ts` | The only place that calls the server |
| `app/src/lib/highlight.ts` | Highlight offsets and painting |
| `app/src/components/` | Screens and widgets. `Reader.svelte` is the reading view. |
| `app/src-tauri/` | Tauri 2 shell. Thin: plugins only, no app logic. |

## Commands

```bash
cargo run -p margin-server                       # server on 127.0.0.1:7878, data in ./data
cargo test -p margin-server                      # server tests
cd app && pnpm dev                               # UI in a browser on :5173
cd app && pnpm exec svelte-check --tsconfig ./tsconfig.json   # type check (0 errors expected)
cd app && pnpm tauri build --bundles app         # target/release/bundle/macos/Margin.app
```

`.claude/launch.json` defines `margin-server` and `margin-app` for the preview tools. Restart the server after a Rust change; Vite reloads the UI by itself.

On this machine a hook blocks type checks, tests and builds unless the Bash timeout is 600000. Run them one at a time, never in parallel.

## How things work

- **One user, one server.** Auth is an optional bearer token (`MARGIN_TOKEN`). There are no accounts.
- **Database.** A single `Mutex<Connection>`. Never hold the lock across an `.await`. Do network and CPU work first, then lock.
- **Schema changes.** The schema is `CREATE TABLE IF NOT EXISTS` in `db.rs`. Existing databases must keep working, so add a guarded `ALTER TABLE` for each new column.
- **Slow work goes through the job queue.** A request handler inserts a placeholder document with status `processing`, calls `enqueue`, and returns. One worker runs one job at a time. Do not fetch pages or parse files in a handler. Jobs have a priority: a hand save is 0, imported feeds are 5, imported links are 10, and a lower number runs first.
- **Documents** have one `location` (`inbox`, `later`, `shortlist`, `archive`, `feed`) and a `category` (`article`, `pdf`, `rss`). Delete is soft (`deleted_at`) until the Trash is emptied.
- **A saved document is never parsed again.** Highlights depend on this: an article highlight is a pair of character offsets into the text content of the stored HTML.
- **Stored HTML is always sanitised** with `parser::sanitize` before it goes in the database. The UI inserts it as raw HTML.
- **Filtered views** are saved queries (`tag:favorite AND words__lt:1500`). New fields and operators go in `filter.rs` with a test, and in the reference table in `ViewsScreen.svelte`.
- **In the Tauri app**, requests go through `tauri-plugin-http` and external links through `tauri-plugin-opener`. `api.ts` and `util.ts` pick the right path; components must not call `fetch` or `window.open` themselves.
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

Commit locally only. Do not push and do not add a remote unless the user asks.
