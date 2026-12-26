# Margin

Margin is a self-hosted read-later app. Save articles, PDFs and RSS feeds to a server that you run, then read and highlight them in the app.

"Margin" is a working name.

## Parts

| Path | What it is |
| --- | --- |
| `server/` | The Rust server (axum + SQLite). It fetches and cleans pages, polls feeds, and stores everything. |
| `app/` | The UI (Svelte + TypeScript). |
| `app/src-tauri/` | The Tauri 2 shell that packages the UI as a desktop app. |

## Run the server

```bash
cargo run -p margin-server
```

Settings are environment variables:

| Variable | Default | Purpose |
| --- | --- | --- |
| `MARGIN_BIND` | `127.0.0.1:7878` | Address to listen on |
| `MARGIN_DATA_DIR` | `data` | Folder for the database and uploaded files |
| `MARGIN_TOKEN` | not set | Access token. If set, the app must send it. Set it when the server is reachable from a network. |
| `MARGIN_WEB_DIR` | `app/dist` | If this folder has a built UI, the server also serves it as a web app |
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
