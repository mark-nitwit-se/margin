# Administration

For the person who runs a server: people, passwords, settings, older versions, and exports. The start, the update and the backups are in the [README](../README.md).

## Invite people

Each person has an account and a library of their own. Nobody can open the library of someone else, and that includes administrators. An administrator can make a password reset link for a member, and whoever has that link can sign in as that member, so it is a role for people you trust.

1. Open Margin at an address that the other person can reach, not at `localhost`. The link starts with that address.
2. Go to Settings, People, and make an invitation link.
3. Send the link to one person. It works once, for 7 days.

In the desktop app, the person pastes the link in the place of the server address.

Margin sends no email. If someone forgets their password, an administrator makes a reset link for them in the same place. It works once, for 24 hours. There is no reset link for another administrator: they reset their password on the server (see below). An administrator can also turn an account off, delete it, or let anyone make an account (Open registration).

An API token is a key that a user makes for a script or a phone, in Settings, Account. An administrator sees no tokens of others. What a token can do is in [API.md](API.md#make-a-token).

## Forgot your password

An administrator can make a reset link for a member in Settings, People. If you are an administrator yourself, run this on the server:

```bash
docker compose exec app margin-server list-users                       # if you forgot the email address
docker compose exec app margin-server reset-password you@example.com
```

It prints a new password and signs out all your devices. API tokens that only add links and pages keep working, and the others are deleted. Sign in with it, then choose your own password in Settings. If the account is turned off, add `--enable`. Without Docker: `cargo run -p margin-server reset-password you@example.com`.

## Settings

Set them in `.env`: `.env.example` has those that matter with Compose. Compose sets `MARGIN_BIND`, `MARGIN_DATA_DIR` and `MARGIN_WEB_DIR` itself, whatever `.env` says. After a change, run `docker compose up -d`. Without Docker they are environment variables of the server.

| Variable | Default | Purpose |
| --- | --- | --- |
| `DATABASE_URL` | the development database | Address of the PostgreSQL database: `postgres://user:password@host:5432/name`. Use a direct connection. Behind a pooler in transaction mode, such as PgBouncer, changes on other devices show only after up to 30 seconds. |
| `POSTGRES_HOST`, `_PORT`, `_USER`, `_PASSWORD`, `_DB` | not set | The same in parts. `DATABASE_URL` wins. |
| `MARGIN_BIND` | `127.0.0.1:7878` | Address to listen on |
| `MARGIN_DATA_DIR` | `data` | Folder for uploaded files |
| `MARGIN_SETUP_TOKEN` | a new one at each start, in the log | The token that makes the first account. The old name `MARGIN_TOKEN` still works. |
| `MARGIN_OPEN_REGISTRATION` | `false` | Let anyone make an account. Counts until an administrator changes it in Settings. |
| `MARGIN_TRUST_PROXY` | `false` | Take the address of a visitor from the last entry of `X-Forwarded-For`. Only for a server behind exactly one proxy. |
| `MARGIN_ALLOW_PRIVATE_FETCH` | `false` | Let users save pages and feeds from private network addresses |
| `MARGIN_WEB_DIR` | `app/dist` | If this folder has a built UI, the server also serves it as a web app |
| `MARGIN_SEARCH_CONFIG` | `simple` | PostgreSQL text search configuration. A language such as `english` also finds other forms of a word. |
| `MARGIN_PDF_TIMEOUT_SECS` | `60` | Time limit to read the text of one uploaded PDF. After it, the reader stops and the PDF stays readable, but without search text and without a text view. |

## A restore without the script

**If you restore in another way, run one more command.** This is for `pg_restore --clean`, a snapshot of the disk, a copy of the `postgres` folder, or a restore to a point in time. Margin cannot see such a restore, and a device that keeps a copy of the library would keep what the restore took away. Start Margin, then run:

```bash
docker compose exec app margin-server restart-sync
```

Every device then gets its library again at its next sync. Nothing in the library changes. `scripts/restore.sh` does not need this.

## Update from a version without accounts

Make a backup first. The database is changed at the next start, and an older version cannot use it after that.

1. In `.env`, change the name `MARGIN_TOKEN` to `MARGIN_SETUP_TOKEN`. The old name still works.
2. Update as in the [README](../README.md#update).
3. Open Margin. It shows the setup screen. Use the token to make your account. Your library is in it.

Until you do that, anyone with the token can take the library, so do it soon. With your own PostgreSQL, you need version 15 or newer.

## Bring in a library from the SQLite version

Older versions kept the library in `margin.db`. Copy it into a library that is still empty. That can be before the setup: the first account then gets it.

```bash
docker compose run --rm -v /path/to/old/data:/old:ro app import-sqlite /old/margin.db
cp -R /path/to/old/data/files margin-data/app/
docker compose restart app
```

If the server has more than one user, add `--user <email>` after the file. Without Docker: `cargo run -p margin-server import-sqlite path/to/margin.db`. The old file is only read.

## Take your library with you

Settings, General, Export has four downloads for each person:

- **Documents** as CSV, with tags, notes, location and progress. Without the Feed and the Trash.
- **Feeds** as OPML, with folders.
- **Highlights** and notes as a ZIP file with one Markdown file for each document.
- **Uploaded files** as a ZIP file with the PDFs.

The Import screen of Margin reads the CSV and the OPML. It reads each page from the web again. The export has no article text and no images, so it is not a backup: use the [backup script](../README.md#backup-and-restore) for that.
