# Margin

Margin is a self-hosted read-later app. Save articles, PDFs and RSS feeds to a server that you run, then read and highlight them in the app.

"Margin" is a working name.

- Many people can use one server, each with a library of their own. Nobody can open the library of someone else, and that includes administrators.
- You can read and highlight without a connection.
- **The server uses no language model.** You can let a program of your own organize the library, through the API.
- **It does not read EPUB files.**
- It is made for macOS first. The web app works in a browser on any system, also on a phone. The desktop app for macOS must be [built from the code](docs/DEVELOPMENT.md#run-the-app). There are no apps yet for Windows, Linux, iOS and Android.

[docs/FEATURES.md](docs/FEATURES.md) has the whole list, and [docs/KNOWN-LIMITS.md](docs/KNOWN-LIMITS.md) what Margin does not do.

## Quick start

You need git, and Docker with Compose. The 4 GB of memory that Docker Desktop has by default are enough for the build. Get the code, then, in its folder:

```bash
cp .env.example .env      # set MARGIN_SETUP_TOKEN and POSTGRES_PASSWORD in it
docker compose up -d      # the first start builds the image, which takes some minutes
```

`openssl rand -hex 32` makes a good value for each of the two. `.env.example` explains the other settings, such as the port.

### The first account

Open `http://<your server>:3030`. The first visit shows the setup screen. Type the value of `MARGIN_SETUP_TOKEN`, then your name, email address and a password. This makes the first account, which is an administrator. The token does nothing after that.

To let others in, make an invitation link in Settings, People. See [docs/ADMINISTRATION.md](docs/ADMINISTRATION.md).

### HTTPS

Margin speaks plain HTTP. Put a reverse proxy with HTTPS in front of it before you use it over the internet, and set `MARGIN_TRUST_PROXY=true`. The web app also needs `https` to start without a connection. [docs/REVERSE-PROXY.md](docs/REVERSE-PROXY.md) has examples for Caddy, nginx and a Cloudflare tunnel.

## Update

Run this in the folder with `docker-compose.yml`:

```bash
git rev-parse --short HEAD      # the version that you have now. Write it down
./scripts/backup.sh             # makes ./backups/margin-<UTC time>/
git pull
docker compose up -d --build --wait
```

The new version changes the database when it starts, and an older version cannot use it after that. So do not leave out the backup. If you use a published image (`APP_IMAGE` in `.env`), run `docker compose pull` and then `docker compose up -d --wait`, without `--build`.

**Variables in your shell win over `.env`.** If `POSTGRES_USER`, `POSTGRES_HOST`, `POSTGRES_PASSWORD` or `POSTGRES_PORT` is set in your shell, for example for another project, Compose uses that value, and Margin starts with the wrong database settings. The same is true for the scripts, and for every other name in `.env`. This shows the names that are set, without their values:

```bash
env | grep -oE '^(POSTGRES|MARGIN|APP|DATABASE|PUID|PGID)[A-Z_]*'
unset POSTGRES_USER POSTGRES_HOST POSTGRES_PASSWORD POSTGRES_PORT      # in fish: set -e, for each name
```

**Check it.** `--wait` ends with an error if Margin does not start. After that:

```bash
docker compose ps                           # both containers say "healthy"
curl http://localhost:3030/api/health       # {"name":"margin-server", ...}, with your port
docker compose logs --tail 50 app           # if something is wrong
```

With `https` (or `localhost`), a tab that is open says "A new version is ready".

**Go back.** Take the code from before, build it, then restore the backup. What was added after the backup is lost.

```bash
git checkout <the version that you wrote down>
docker compose build
./scripts/restore.sh backups/margin-20260131T031500Z
```

`git checkout master` brings you back to the newest version, for the next update. With a published image, set `APP_IMAGE` to the tag from before in place of the first two lines.

**PostgreSQL.** `docker-compose.yml` has the major version fixed, `postgres:18-trixie`, and each major version keeps its data in a folder of its own (`margin-data/postgres/18`). A newer major version does not read that folder: it would start with an empty database beside it. So do not change the number yourself. If an update of Margin changes it, the library is not in the new database until you restore the backup that you made before the update. Keep the old folder until you have seen your library. Small updates of PostgreSQL 18 come with `docker compose pull postgres`, then `docker compose up -d --wait`.

If your version has no accounts yet, or keeps its library in `margin.db`, read [docs/ADMINISTRATION.md](docs/ADMINISTRATION.md#update-from-a-version-without-accounts) first.

## Backup and restore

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

### Restore

To put a backup back:

```bash
./scripts/restore.sh backups/margin-20260131T031500Z
```

This replaces the library of all users with the one in the backup, and asks first. Margin stops for a moment. If something goes wrong before the new library is complete, the current one stays. It needs free space for a second copy of the library while it works. Passwords and API tokens are those from the time of the backup, so a token that you revoked after it works again. So does a public link that you turned off after it. On a new machine, get the code, put your `.env` in place, run `docker compose up -d`, then restore. Use the same version of Margin or a newer one.

The scripts are for the database in `docker-compose.yml`. With your own PostgreSQL, use its own tools.

If you restore in another way, for example from a snapshot of the disk, run one more command: see [docs/ADMINISTRATION.md](docs/ADMINISTRATION.md#a-restore-without-the-script).

## Save pages

- **Chrome:** the extension in `extension/` saves the page in the current tab as the browser shows it, also when the page is behind a login. See [extension/README.md](extension/README.md).
- **iPhone:** a Shortcut in the share sheet sends the address of a page to your server, or from Safari the page itself. See [docs/IPHONE.md](docs/IPHONE.md).
- **A script or an app of your own:** the API, with a token. See [docs/API.md](docs/API.md).
- **A terminal:** the command line tool `margin`. See [docs/CLI.md](docs/CLI.md).

## All documents

| For | Document |
| --- | --- |
| What Margin can do, and reading offline | [docs/FEATURES.md](docs/FEATURES.md) |
| What it does not do, and why | [docs/KNOWN-LIMITS.md](docs/KNOWN-LIMITS.md) |
| Invitations, passwords, settings, older versions, exports | [docs/ADMINISTRATION.md](docs/ADMINISTRATION.md) |
| HTTPS with Caddy, nginx or a Cloudflare tunnel | [docs/REVERSE-PROXY.md](docs/REVERSE-PROXY.md) |
| Save from an iPhone | [docs/IPHONE.md](docs/IPHONE.md) |
| Save from Chrome | [extension/README.md](extension/README.md) |
| The API for scripts | [docs/API.md](docs/API.md) |
| The command line tool | [docs/CLI.md](docs/CLI.md) |
| Organize the library with Claude Code, on your own computer | [docs/ORGANIZE.md](docs/ORGANIZE.md) |
| Build Margin and the desktop app, and publish the image | [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md) |
| Help with the code | [CONTRIBUTING.md](CONTRIBUTING.md) |
| Report a security problem | [SECURITY.md](SECURITY.md) |
| Why it is built this way | [docs/DECISIONS.md](docs/DECISIONS.md) |
| Work that is left | [TODO.md](TODO.md), [docs/MANUAL-CHECKS.md](docs/MANUAL-CHECKS.md) |

There is no licence yet: see [CONTRIBUTING.md](CONTRIBUTING.md#licence).
