# Margin

Margin is a self-hosted read-later app. Save articles, PDFs and RSS feeds to a server that you run, then read and highlight them in the app.

"Margin" is a working name.

## Parts

| Path | What it is |
| --- | --- |
| `server/` | The Rust server (axum + PostgreSQL). It fetches and cleans pages, polls feeds, and stores everything. |
| `app/` | The UI (Svelte + TypeScript). |
| `app/src-tauri/` | The Tauri 2 shell that packages the UI as a desktop app. |
| `extension/` | The Chrome extension that saves the page you are looking at. |
| `cli/` | The command line tool `margin`. |
| `notebook/` | The Markdown of highlights, for the server and the command line tool. |

## Run it on your own server

You need Docker with Compose. Get the code, then:

```bash
cp .env.example .env      # set MARGIN_SETUP_TOKEN and POSTGRES_PASSWORD in it
docker compose up -d      # the first start builds the image, which takes some minutes
```

Open `http://<your server>:3030`. The first visit shows the setup screen. Type the value of `MARGIN_SETUP_TOKEN`, then your name, email address and a password. This makes the first account, which is an administrator. The token does nothing after that. `.env.example` explains the other settings, such as the port.

### Invite people

Each person has an account and a library of their own. Nobody can open the library of someone else, and that includes administrators. An administrator can make a password reset link for a member, and whoever has that link can sign in as that member, so it is a role for people you trust.

1. Open Margin at an address that the other person can reach, not at `localhost`. The link starts with that address.
2. Go to Settings, People, and make an invitation link.
3. Send the link to one person. It works once, for 7 days.

In the desktop app, the person pastes the link in the place of the server address.

Margin sends no email. If someone forgets their password, an administrator makes a reset link for them in the same place. It works once, for 24 hours. There is no reset link for another administrator: they reset their password on the server (see below). An administrator can also turn an account off, delete it, or let anyone make an account (Open registration).

To update: `git pull`, then `docker compose up -d --build`.

Margin speaks plain HTTP. Put a reverse proxy with HTTPS in front of it before you use it over the internet, and set `MARGIN_TRUST_PROXY=true`.

If the proxy has a sign-in page of its own, public links (addresses that start with `/s/`) need a rule that lets them through. The log of a proxy can have these addresses in it, and whoever reads one can open the page.

### Backups

Everything is in `./margin-data`: `app` has the uploaded files, `postgres` has the database. Do not copy the `postgres` folder while the database runs. Use the script, in the folder with `docker-compose.yml`:

```bash
./scripts/backup.sh                    # makes ./backups/margin-<UTC time>/ and keeps the 14 newest
./scripts/backup.sh --keep 30 /mnt/nas/margin
```

Margin keeps running during a backup. For a backup each night at 03:15, add this line with `crontab -e`, as a user who can use Docker:

```
15 3 * * * cd /home/you/margin && ./scripts/backup.sh >> backups.log 2>&1
```

- **A copy on the same disk is not a backup.** Copy the `backups` folder to another machine too, for example with `rsync`.
- **Keep a copy of `.env` somewhere safe, apart from the backups.** It has secrets, so a backup does not have it unless you add `--include-env`.
- A backup has the whole library and is not encrypted. Only the user who made it can read it.

To put a backup back:

```bash
./scripts/restore.sh backups/margin-20260131T031500Z
```

This replaces the library of all users with the one in the backup, and asks first. Margin stops for a moment. If something goes wrong before the new library is complete, the current one stays. It needs free space for a second copy of the library while it works. Passwords and API tokens are those from the time of the backup, so a token that you revoked after it works again. So does a public link that you turned off after it. On a new machine, get the code, put your `.env` in place, run `docker compose up -d`, then restore. Use the same version of Margin or a newer one.

The scripts are for the database in `docker-compose.yml`. With your own PostgreSQL, use its own tools.

**If you restore in another way, run one more command.** This is for `pg_restore --clean`, a snapshot of the disk, a copy of the `postgres` folder, or a restore to a point in time. Margin cannot see such a restore, and a device that keeps a copy of the library would keep what the restore took away. Start Margin, then run:

```bash
docker compose exec app margin-server restart-sync
```

Every device then gets its library again at its next sync. Nothing in the library changes. `scripts/restore.sh` does not need this.

### Forgot your password

An administrator can make a reset link for a member in Settings, People. If you are an administrator yourself, run this on the server:

```bash
docker compose exec app margin-server list-users                       # if you forgot the email address
docker compose exec app margin-server reset-password you@example.com
```

It prints a new password and signs out all your devices. API tokens that only add links and pages keep working, and the others are deleted. Sign in with it, then choose your own password in Settings. If the account is turned off, add `--enable`. Without Docker: `cargo run -p margin-server reset-password you@example.com`.

### Update from a version without accounts

Make a backup first. The database is changed at the next start, and an older version cannot use it after that.

1. In `.env`, change the name `MARGIN_TOKEN` to `MARGIN_SETUP_TOKEN`. The old name still works.
2. Update as above.
3. Open Margin. It shows the setup screen. Use the token to make your account. Your library is in it.

Until you do that, anyone with the token can take the library, so do it soon. With your own PostgreSQL, you need version 15 or newer.

### Bring in a library from the SQLite version

Older versions kept the library in `margin.db`. Copy it into a library that is still empty. That can be before the setup: the first account then gets it.

```bash
docker compose run --rm -v /path/to/old/data:/old:ro app import-sqlite /old/margin.db
cp -R /path/to/old/data/files margin-data/app/
docker compose restart app
```

If the server has more than one user, add `--user <email>` after the file. Without Docker: `cargo run -p margin-server import-sqlite path/to/margin.db`. The old file is only read.

### Take your library with you

Settings, General, Export has four downloads for each person:

- **Documents** as CSV, with tags, notes, location and progress. Without the Feed and the Trash.
- **Feeds** as OPML, with folders.
- **Highlights** and notes as a ZIP file with one Markdown file for each document.
- **Uploaded files** as a ZIP file with the PDFs.

The Import screen of Margin reads the CSV and the OPML. It reads each page from the web again. The export has no article text and no images, so it is not a backup: use the script above for that.

## Run it for development

```bash
docker compose -f docker-compose.dev.yml up -d --wait    # PostgreSQL only, on port 54329
cargo run -p margin-server                               # uses that database when nothing else is set
cargo test -p margin-server                              # needs that database too
cargo test -p margin-notebook -p margin-cli              # the command line tool, no database
```

Settings are environment variables:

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

### Checks on GitHub

`.github/workflows/ci.yml` runs on each push to `master` and on each pull request: the server tests with PostgreSQL, and the type check, the tests and the build of the app. It does not build the Docker image.

### Publish the image

`.github/workflows/image.yml` builds the image for amd64 and arm64. It never runs on a plain push.

- **By hand** (Actions, Image, Run workflow) it only builds, to show that both platforms work. With "publish" ticked, it also puts the image on `ghcr.io`, with the short commit as its tag.
- **A tag that starts with `v`**, such as `v1.0.0`, builds and publishes the image with that tag and as `latest`. A tag with a hyphen, such as `v1.0.0-rc1`, does not become `latest`.

After the first time, look at who can see the package: on GitHub, open the package, then Package settings, Change visibility. An image that others can use must be public. **A public package cannot be made private again.**

Then nobody has to build the image. The setting is one line in `.env`:

```
APP_IMAGE=ghcr.io/<owner>/<repository>:latest
```

To start or update such an installation: `docker compose pull`, then `docker compose up -d`, without `--build`.

## Run the app

```bash
cd app
pnpm install
pnpm tauri dev        # development
pnpm tauri build      # builds target/release/bundle/macos/Margin.app
```

On first start, type the server address or paste an invitation link. Then sign in.

To work on the UI in a browser, run `pnpm dev` and open http://localhost:5173.

## Save from Chrome

The extension in `extension/` saves the page in the current tab as the browser shows it, also when the page is behind a login. Load the folder in Chrome (`chrome://extensions`, Developer mode, Load unpacked), click the icon and sign in to your server. After that, a click or `Alt+Shift+S` saves the page. See `extension/README.md`.

## Save from an iPhone

A Shortcut in the share sheet sends the address of a page to your server, or from Safari the page itself. The phone must reach the server: use its public address with HTTPS, or your home network or a VPN.

First make a key for it. In Margin, go to Settings, Account, API tokens and choose "New token". Leave it at "Add only", which is all that a Shortcut needs. Copy the token, because Margin shows it only once. You can revoke it in the same place.

The token is in the Shortcut as plain text, so it can do very little. With it, someone can:

- add a link to your library, with a location and tags, at most 120 in 15 minutes
- in that way, make your server read a page at a public address
- add a page with content of their choice, under any address, at most 30 in 15 minutes and 5 MB each. Your server then also loads pictures, but only from the site of that address. For an address on Hacker News it also reads the discussion there
- in that way, replace the page of a link that failed to load. It keeps its place, its tags and your note, but the page also sets its title, author, site name, excerpt, image and date, except what you edited. If the link has a public link, that page shows the new title, author, site and date
- see the name that you gave the token

Nothing else. Such a token cannot read or delete what is in your library, it cannot change a document that Margin has read, and no answer says if a link was there already.

Someone with the token can still find that out in these ways:

- They can see the requests that reach the site of the page: it is their own site, or one that they share with others. If they send a page with a picture on that site, your server loads the picture only if it stored the page.
- They add a link to a page that has a picture from their server, for example in a comment. Your server reads the page only if the link is new, and then loads all its pictures.
- They measure the time until the answer. It takes longer for a new link.
- They send a page with pictures from their server, and you open it. Your browser then loads these pictures.
- They send a page whose picture for lists is on the site of the page, at an address that leads on to their server. Your browser follows it when you look at a list.

To leave no easier way, Margin keeps copies only of the pictures from the site of the page when a page is sent with a token. Pictures from other sites need a connection when you read, and such a page can be without a picture in lists.

Then build the Shortcut on the phone. The names can differ a little between versions of iOS.

1. Open the Shortcuts app and make a new shortcut. Name it "Save to Margin".
2. Open its details (the "i" button) and turn on "Show in Share Sheet". The shortcut now starts with "Receive ... input from Share Sheet". Choose URLs only.
3. Add the action "Get Contents of URL". As the URL, type `https://your-server/api/v1/documents`. A Shortcut with the older address `/api/documents` keeps working.
4. Open the options of that action (the arrow) and set:
   - Method: `POST`
   - Headers: `Authorization` with the value `Bearer <token>` (the word Bearer, a space, then your token), and `Content-Type` with the value `application/json`
   - Request Body: `JSON`, with one text field. Its key is `url` and its value is the variable "Shortcut Input".
5. Optional: add the action "Show Notification" with the variable "Contents of URL", to see the answer of the server.

To save a page, tap Share in Safari or another app and choose "Save to Margin". The answer is `{"saved":true}`, also when the page was in your library before. In that case nothing changes: the page keeps its place, and a page that Margin could not read is not tried again. For that, save it in the app or choose Retry there. "This API token does not work" means that the token is wrong or revoked.

### Send the page itself

Some pages show your server a captcha or a sign-in, and show you the article. From Safari, the Shortcut can send the page as Safari has it, so the server does not have to fetch it. From other apps it still sends the address. The page goes to your server as you see it, also what only you can see when you are signed in to a site.

Once on the phone: Settings, Apps, Shortcuts, Advanced, and turn on "Allow Running Scripts". Without it, the Shortcut stops with "this action is a scripting action".

Then change the Shortcut from above:

1. In its first action, "Receive", choose "Safari web pages" and "URLs".
2. Add "Get Type" as the second action. It reads "Get type of Shortcut Input".
3. Add "If" below it, with the variable "Type", the condition "contains" and the text `Safari`. "Otherwise" and "End If" come with it.
4. Between "If" and "Otherwise", add "Run JavaScript on Web Page" with "Shortcut Input" as the web page, and this script in place of the example:

   ```js
   var d = document.documentElement.cloneNode(true);
   d.querySelectorAll('script:not([type="application/ld+json"]),style,svg,iframe,link[rel=stylesheet]').forEach(function (e) { e.remove(); });
   completion({ url: location.href, title: document.title, html: '<!DOCTYPE html>' + d.outerHTML });
   ```

5. Below it, add "Get Dictionary from Input". It reads "Get dictionary from JavaScript Result".
6. Below that, add a second "Get Contents of URL", with the URL `https://your-server/api/v1/documents/html` and these options:
   - Method: `POST`
   - Headers: `Authorization` with the value `Bearer <token>`, as in the first one
   - Request Body: `File`, and as the file the variable "Dictionary"
7. Drag the "Get Contents of URL" from before, the one that sends the address, between "Otherwise" and "End If".

The first time, iOS asks if the Shortcut may send the page to your server: choose "Always Allow". It also asks for each new site if the Shortcut may run its script there.

What to know:

- The answer is `{"saved":true}` here too. A page that Margin has read stays as it is. If Margin stored a captcha page as the article before, move that document to the Trash first, then share the page again. A link that failed to load is filled in with the page that you send, and keeps its place and its tags.
- A page from archive.today or the Wayback Machine becomes the article with the address of the original. The address of the archive is in the Info panel as "Read from", and saving either address again finds the same document. If the archive shows you its captcha and you share that, the document fails. Pass the captcha and share the page again: it is filled in.
- A page can have 5 MB after the script took out its scripts and styles. For a larger one the answer is "This page is too large".
- For a discussion on Hacker News the server still asks the site, so that it has all comments and not only those that the phone loaded.
- Margin copies only the pictures from the site of the page (see above). The others load from the web when you read.

Checked in the iOS simulator: that "Get Type" says "Safari Web Page" for a page shared from Safari, and that a dictionary sent as "File" arrives as JSON. The simulator does not run the script action, so the whole Shortcut was not run there.

When it does not work:

- **"Your session has ended. Sign in again."** The header did not arrive. Most often the key has a space after `Authorization`, which the keyboard adds when you tap a suggestion, and iOS then leaves the header out without a word. Delete the space. The server log has a line for each refused request that says what the header looked like, without its value.
- **"The network connection was lost."** The request did not reach the server. If the server is behind Cloudflare, turn off "HTTP/3 (with QUIC)" for the domain there.

If a proxy with its own sign-in page is in front of the server, such as Cloudflare Access, the Shortcut cannot pass it without a rule for that.

The same from a script:

```bash
curl -X POST https://your-server/api/v1/documents \
  -H 'Authorization: Bearer <token>' \
  -H 'Content-Type: application/json' \
  -d '{"url": "https://example.com/article"}'
```

`location` (`inbox`, `later`, `shortlist` or `archive`) and `tags` (a list of names) are optional fields. To test a token without saving anything, send `GET /api/v1/token` with the same `Authorization` header: the answer has the name of the token and what it can do.

## Use the API

A script or an app of your own can save links with an API token, and read your library if you make the token with "Read and add". With "Organize", a job of yours can write summaries, topics and better titles. The server itself uses no language model. [docs/API.md](docs/API.md) has all routes with examples, and says what stays the same between versions.

The command line tool `margin` does this for you: it saves links, lists and shows documents, and writes your highlights to a folder as Markdown. See [docs/CLI.md](docs/CLI.md).

It can also organize the library while you sleep: `margin organize run` asks Claude Code on your own computer, with your own Claude subscription, about each new document, and stores a summary, topics and a better title where the old one is broken. The text of these documents goes to Anthropic, and only if you run this. See [docs/ORGANIZE.md](docs/ORGANIZE.md).

```bash
cargo install --locked --path cli
margin login
pbpaste | margin save - --to later
```

## Read offline

Margin keeps a copy of your library on each device where you sign in. Without a connection you see your lists, tags, views and highlights, and you can read the articles and PDFs in Inbox, Later and Shortlist, and all that you opened on this device. In Settings, General, Offline you can keep the whole library, choose how much space PDFs and images may take (250 MB at the start), or remove the copy. If not all files fit, those of the documents that you opened or saved last are kept. A file over 200 MB is not kept. The copy is not encrypted, and it is deleted when you sign out. If something has not reached the server yet, Margin asks first.

You can also change things without a connection: move documents, tag them, edit their metadata, write notes, highlight, mark feed items as seen, and use the Trash. The changes wait on the device, and Margin sends them when the server is there again. If the same tags changed on another device, both changes count. If a note changed there, Margin shows you both. A change that could not be saved, for example because the document was deleted, is listed with its text.

What needs a connection: adding links, files and feeds, bulk actions, views, settings, deleting for good, files that are not on the device, the Daily Digest, the daily review, and search in the full text.

The web app can start without a connection only if the address of your server starts with `https` (or is `localhost`). Browsers demand this. On an iPhone, open your server in Safari and choose Share, Add to Home Screen. In Chrome, choose Install in the menu.

## What works

- Many users on one server: invitations, administrators and members, password reset links, open registration, a list of signed-in devices
- A Chrome extension that saves the page as the browser shows it
- API tokens, to save links from an iPhone Shortcut or a script, or to read the library ([docs/API.md](docs/API.md))
- A command line tool to save, list and export ([docs/CLI.md](docs/CLI.md)), and to organize the library with Claude Code ([docs/ORGANIZE.md](docs/ORGANIZE.md))
- Save links (clean article text, PDFs, and Hacker News discussions with their comments), upload PDFs, subscribe to RSS and Atom feeds
- Library locations with three configurations: Triage, Shortlist, Classic
- Feed with seen and unseen states, and folders for feeds
- Home with a Daily Digest (a few feed items and documents from Later, new each day), Continue reading, Recently added, New in Feed, Quick reads, Long reads and your own views. You choose the sections and their order.
- Reading view with typography controls and reading progress, and a jump to the furthest place that you read, which a search or a look at the end does not move
- Read a PDF as pages or as text, with your font, size and layout. A scan has no text view.
- Listen to an article, or to the text of a PDF, with the voices of your device. The spoken sentence is marked, and the text follows. It uses only voices that the browser says are on the device, and they work offline. You can allow online voices too.
- Three layouts for articles and for the text of a PDF: scroll, pages, and two columns side by side. Print an article with its highlights and notes, or without them.
- Highlights of text and images, by selection or by keyboard, with handles to change where they begin and end, notes, colours, a Notebook with Markdown export
- A daily review: a few old highlights each day, the ones that you have not seen for the longest time first. You say which come back more often, less often or never.
- A public link for a document, if you make one: it shows your highlights and notes to anyone who has it, but not the text of the article
- Your own format for a Notebook in Markdown, with a template and a preview in Settings
- Document tags, document notes, favourites, full text search, Trash, undo
- Filtered views: saved queries such as `tag:favorite AND words__lt:1500`, pinned to the sidebar or to Home. The app has a query reference on the Views screen.
- A layout for phones in the web UI, which can be added to the Home Screen
- Reading, highlighting and sorting offline, with a copy on the device
- Exports: documents as CSV, feeds as OPML, highlights as Markdown, uploaded files as a ZIP
- Command palette and single-key shortcuts (press `?` in the app), which can be changed in Settings
