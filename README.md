# Margin

Margin is a self-hosted read-later app. Save articles, PDFs and RSS feeds to a server that you run, then read and highlight them in the app.

"Margin" is a working name.

## Parts

| Path | What it is |
| --- | --- |
| `server/` | The Rust server (axum + PostgreSQL). It fetches and cleans pages, polls feeds, and stores everything. |
| `app/` | The UI (Svelte + TypeScript). |
| `app/src-tauri/` | The Tauri 2 shell that packages the UI as a desktop app. |

## Run it on your own server

You need Docker with Compose. Get the code, then:

```bash
cp .env.example .env      # set MARGIN_TOKEN and POSTGRES_PASSWORD in it
docker compose up -d      # the first start builds the image, which takes some minutes
```

Open `http://<your server>:3030`. Type that same address as the server address, and the value of `MARGIN_TOKEN` as the token. `.env.example` explains the other settings, such as the port.

Everything is in `./margin-data`: `app` has the uploaded files, `postgres` has the database. To back up while Margin runs:

```bash
docker compose exec -T postgres sh -c 'pg_dump -U "$POSTGRES_USER" "$POSTGRES_DB"' > margin.sql
cp -R margin-data/app margin-files
```

To update: `git pull`, then `docker compose up -d --build`.

Margin speaks plain HTTP. Put a reverse proxy with HTTPS in front of it before you use it over the internet.

### Bring in a library from the SQLite version

Older versions kept the library in `margin.db`. Copy it into the new, empty database before you save anything:

```bash
docker compose run --rm -v /path/to/old/data:/old:ro app import-sqlite /old/margin.db
cp -R /path/to/old/data/files margin-data/app/
docker compose restart app
```

Without Docker: `cargo run -p margin-server import-sqlite path/to/margin.db`. The old file is only read.

## Run it for development

```bash
docker compose -f docker-compose.dev.yml up -d --wait    # PostgreSQL only, on port 54329
cargo run -p margin-server                               # uses that database when nothing else is set
cargo test -p margin-server                              # needs that database too
```

Settings are environment variables:

| Variable | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | the development database | Address of the PostgreSQL database: `postgres://user:password@host:5432/name` |
| `POSTGRES_HOST`, `_PORT`, `_USER`, `_PASSWORD`, `_DB` | not set | The same in parts. `DATABASE_URL` wins. |
| `MARGIN_BIND` | `127.0.0.1:7878` | Address to listen on |
| `MARGIN_DATA_DIR` | `data` | Folder for uploaded files |
| `MARGIN_TOKEN` | not set | Access token. If set, the app must send it. Set it when the server is reachable from a network. |
| `MARGIN_WEB_DIR` | `app/dist` | If this folder has a built UI, the server also serves it as a web app |
| `MARGIN_SEARCH_CONFIG` | `simple` | PostgreSQL text search configuration. A language such as `english` also finds other forms of a word. |
| `MARGIN_PDF_TIMEOUT_SECS` | `60` | Time limit to read the text of one uploaded PDF. After it, the reader stops and the PDF stays readable without search text. |

## Run the app

```bash
cd app
pnpm install
pnpm tauri dev        # development
pnpm tauri build      # builds target/release/bundle/macos/Margin.app
```

On first start, type the server address and the token.

To work on the UI in a browser, run `pnpm dev` and open http://localhost:5173.

## What works

- Save links (clean article text), upload PDFs, subscribe to RSS and Atom feeds
- Library locations with three configurations: Triage, Shortlist, Classic
- Feed with seen and unseen states
- Home with Continue reading, Recently added, New in Feed, Quick reads, Long reads
- Reading view with typography controls and reading progress
- Highlights by selection or by keyboard, notes, colours, a Notebook with Markdown export
- Document tags, document notes, favourites, full text search, Trash, undo
- Filtered views: saved queries such as `tag:favorite AND words__lt:1500`, pinned to the sidebar or to Home. The app has a query reference on the Views screen.
- Command palette and single-key shortcuts (press `?` in the app)
