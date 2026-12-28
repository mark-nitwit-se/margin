# Development

How to build and run Margin from the code. How to test a change, and where the rules are, is in [CONTRIBUTING.md](../CONTRIBUTING.md).

## Parts

| Path | What it is |
| --- | --- |
| `server/` | The Rust server (axum + PostgreSQL). It fetches and cleans pages, polls feeds, and stores everything. |
| `app/` | The UI (Svelte + TypeScript). |
| `app/src-tauri/` | The Tauri 2 shell that packages the UI as a desktop app. |
| `extension/` | The Chrome extension that saves the page you are looking at. |
| `cli/` | The command line tool `margin`. |
| `notebook/` | The Markdown of highlights, for the server and the command line tool. |

You need Rust (rustup takes the version from `rust-toolchain.toml`), Node 24 with pnpm (the version is `packageManager` in `app/package.json`), and Docker for PostgreSQL.

## Run the server

```bash
docker compose -f docker-compose.dev.yml up -d --wait    # PostgreSQL only, on port 54329
cargo run -p margin-server                               # uses that database when nothing else is set
cargo test -p margin-server                              # needs that database too
cargo test -p margin-notebook -p margin-cli              # the command line tool, no database
```

The server listens on `127.0.0.1:7878`. Its settings are environment variables: [ADMINISTRATION.md](ADMINISTRATION.md#settings) has all of them.

## Run the app

```bash
cd app
pnpm install
pnpm tauri dev        # development
pnpm tauri build      # builds target/release/bundle/macos/Margin.app
```

On first start, type the server address or paste an invitation link. Then sign in.

To work on the UI in a browser, run `pnpm dev` and open http://localhost:5173.

## Checks on GitHub

`.github/workflows/ci.yml` runs on each push to `master` and on each pull request: the server tests with PostgreSQL, the type check, the tests and the build of the app, and the tests of both together in a browser (`pnpm e2e` in `app/`). It does not build the Docker image.

`.github/workflows/image-test.yml` builds the image when something changes that only the image has, and once a week. It starts it with `docker-compose.yml`, makes a backup and restores it. It publishes nothing.

## Publish the image

`.github/workflows/image.yml` builds the image for amd64 and arm64. It never runs on a plain push.

- **By hand** (Actions, Image, Run workflow) it only builds, to show that both platforms work. With "publish" ticked, it also puts the image on `ghcr.io`, with the short commit as its tag.
- **A tag that starts with `v`**, such as `v1.0.0`, builds and publishes the image with that tag and as `latest`. A tag with a hyphen, such as `v1.0.0-rc1`, does not become `latest`.

After the first time, look at who can see the package: on GitHub, open the package, then Package settings, Change visibility. An image that others can use must be public. **A public package cannot be made private again.**

Then nobody has to build the image. The setting is one line in `.env`:

```
APP_IMAGE=ghcr.io/<owner>/<repository>:latest
```

To start or update such an installation: `docker compose pull`, then `docker compose up -d`, without `--build`.
