# Testing

Covers how to run and write each kind of test, how to try a change by hand, and what GitHub runs. These are rules: they keep a test away from a real library.

## Files

| Path | What it is |
| --- | --- |
| `server/src/testdb.rs` | A database schema of its own for each test, and a server on it: `TestServer`, or `Api` with its owner signed in. Also what waits for the worker or for a lock |
| `app/e2e/` | The browser tests (`pnpm e2e`). `server.mjs` starts a real server with a database of its own, `site.mjs` has the pages and the PDF to save, `test.mjs` the fixtures and how to find a list or a row. |
| `app/tests/queue-model.mjs` | The server of the queue as a model in memory, and the random sequences of changes, for `queue.test.mjs` and `e2e/queue.spec.mjs` |
| `docker/test-image.mjs` | Starts an image with Compose and tries the backup scripts on it, for `image-test.yml` and by hand |

## How to test

- **Server tests** need the dev Postgres. Each test gets a schema of its own (`testdb.rs`), so they run in parallel and leave nothing.
  - Do not wait with a sleep. `TestServer::work()` runs the worker until no job waits, and `until(sql, n)` until a count is `n`. `TestDb::until_blocked(words)` waits until a statement with these words waits for a lock, and `TestServer::until_turn_is_wanted(&user)` until a request or a job waits for the turn of a user.
- **Browser tests** (`app/e2e`, Playwright with Chromium, one after the other). Once on a new machine: `pnpm exec playwright install --only-shell chromium` in `app/`. Each test gets its own server, database (`margin_e2e_…` in the dev Postgres) and site, and all of it goes at the end. It builds first, so it replaces `app/dist` and `target/debug/margin-server` (not with `MARGIN_E2E_BUILT=1`). They have the main ways through the app and no more: a rule of a pure function belongs in `app/tests`.
  - A new test takes `app` (signed in), `margin` (the server: `api`, `sql`, `save`, `down`, `up`) and `site` from `test.mjs`. Find elements by role and label. Wait for what the user sees, or with `until` for what the server has, never for a time. An error in the console or in the page fails each test: what a test causes on purpose goes in `allowed`.
  - After a failure, `pnpm exec playwright show-trace` with the file that the output names shows each step.
  - A hard kill (`kill -9`) can leave things. A database: `DROP DATABASE margin_e2e_<random> WITH (FORCE)` in the dev Postgres. A folder `margin-e2e-…` in the temp folder of the system: delete it. A `margin-server` without its test: stop it by its process id, after a look at its port, because the dev server has the same program.
  - `lists.spec.mjs` runs `compare-lists.mjs` on a library that sorts badly: a new field or sort of a list needs a value there. `queue.spec.mjs` sends the random sequences of `app/tests/queue-model.mjs` to the real server and compares it with the model after each sync: a new kind of change goes in `act` there, and its route in the model.
- **A feature test by hand** goes on a scratch database, not on the dev library: `CREATE DATABASE margin_scratch` in the dev Postgres container, then start `scratch-server` from `.claude/launch.json` with the preview tools. It listens on 127.0.0.1:7879, keeps its files in `target/scratch/data` (PDFs and images in `blobs` there), and its setup token is `scratch-setup-token`. Afterwards stop the server, drop the database and remove `target/scratch`.
- **Pages to save in a test** come from a small local HTTP server that you start and stop: `scratch-site` in `.claude/launch.json` serves `target/scratch/site` on 127.0.0.1:8765. This needs `MARGIN_ALLOW_PRIVATE_FETCH=true`, which `scratch-server` sets. Do not fetch real sites in bulk.
- **The first account.** A server with no users needs the setup. Without `MARGIN_SETUP_TOKEN` it prints a new token in its log at each start.
- **The UI** is checked in the Browser pane: against the Vite dev server on 5173, or against the built UI that the server serves (build the UI in `app/`, then open the server's own port).
- **Offline** needs the built UI: `pnpm build` in `app/`, then `http://localhost:7879` of `scratch-server`. Stop `scratch-server` to take the connection away, and start it again to bring it back. Use a tab of your own, because the start reloads the tab of the server. The service worker does not install in the Browser pane on a port that no preview server has.
- **A container test**: `node docker/test-image.mjs <image> <port>` tries an image from the start to a restored backup, in a project of its own (`margin-image-test-<random>`, printed at the start) and a folder `margin-image-…` in the temp folder, and removes both, also after Ctrl-C. After a hard kill, or if it says that the clean-up is not complete: `docker compose -p margin-image-test-<random> down --volumes`, then delete the folder (on Linux with `sudo`). Build the image with a tag of your own. A test by hand uses its own project and image: `docker compose -p margin-test`, the image tag `margin:test`, a `.env` and a data folder in the scratchpad, and a free port. Never the tag `margin:local` or the project `margin`.
- **The desktop app window** cannot be seen by an agent. Build it, say that it is not checked, and add what a person must check to `docs/MANUAL-CHECKS.md`.

## What GitHub runs

GitHub runs shellcheck, `svelte-check`, `pnpm test`, `pnpm build`, `cargo fmt --check`, clippy, the Rust tests of the server, the shared Markdown and the tool, and `pnpm e2e` on each push (`.github/workflows/ci.yml`). `image-test.yml` builds the image for amd64, starts it with Compose, and makes and restores a backup (`docker/test-image.mjs`), when the Docker files, the scripts, the packages or the migrations change, and once a week. It publishes nothing. `image.yml` builds the image for amd64 and arm64, only by hand or for a tag `v*`. Never push such a tag or start that workflow without the owner: it can publish the image. The version of pnpm is `packageManager` in `app/package.json`, that of Rust is in `rust-toolchain.toml` and the `Dockerfile`, and Node and Postgres are in `ci.yml`, the `Dockerfile` and the Compose files. `app/tests/versions.test.mjs` fails if they differ.
