# The command line tool

`margin` saves links to your Margin server, reads your library and exports your highlights, from a terminal or a script. It uses only the [public API](API.md), so it can do what an API token can do: nothing that is in the library changes or goes away.

## Install

There are no ready programs yet. With [Rust](https://rustup.rs), in the folder of this repository:

```bash
cargo install --locked --path cli
```

## Sign in

Make a token in Margin first: Settings, Account, API tokens. "Add only" is enough for `margin save`. All other commands need "Read and add".

```bash
margin login
```

It asks for the address of the server and the token, tests both, and stores them. The token does not show while you type. In a script, the token is the first line of the input:

```bash
margin login --server https://margin.example.com < token.txt
```

`margin logout` deletes what is stored. The token itself works until you revoke it in Settings.

### Where the token is

In a file, as plain text:

- Linux and macOS: `~/.config/margin/config.toml`, or `margin/config.toml` in `$XDG_CONFIG_HOME`. Only you can read it (mode 0600).
- Windows: `%APPDATA%\margin\config.toml`. It has the permissions of that folder.
- `MARGIN_CONFIG_DIR` names another folder.

```toml
server = "https://margin.example.com"
token = "margin_0000example"
```

Without `margin login`, give both in another way. The first one that is there counts:

1. The flags `--server <address>` and `--token-file <file>` (the token is on the first line of the file).
2. The variables `MARGIN_SERVER` and `MARGIN_API_TOKEN`.
3. The file above. Its token goes only to its own server.

There is no flag for the token itself, because other programs and the history of the shell would see it. The tool never prints the token in its own messages, in errors or with `--verbose`, which shows the method, the path and the status of each request. If a token is refused, the message says where it came from. On Linux and macOS the tool warns you if others on the computer can read the file.

The tool does not read `MARGIN_TOKEN`, which is an old name of the setup token of the server.

An address with `http://` works, but others in the network can then read the token. `margin login` warns you, and so does each command that gets the address from a flag or a variable. It does not for your own computer. The tool uses the certificates of your system, so a certificate authority of your own works if the system knows it. It also uses the proxy in `HTTPS_PROXY` and `HTTP_PROXY`, if you have one, but not for your own computer. It follows no redirect: use the address where your server really is.

## Commands

`margin help` lists them, and `margin help <command>` shows the flags.

### `margin save`

```bash
margin save https://example.com/article --tag work --to later
pbpaste | margin save -
cat links.txt | margin save - --tag import
```

With `-` it reads links from the input, one on each line. `--tag` can be there several times. `--to` is `inbox` (without it), `later`, `shortlist` or `archive`. It prints one line for each link: `saved: …`, or `not saved: …` with the reason on the standard error. A link that is in the library already counts as saved, and nothing changes: its place and tags stay.

The server takes 120 links in 15 minutes from one token. After that the tool says how long it waits, and then goes on. It stops and lists the links that are left if waiting does not help (3 times for one link, 6 times in a row without a saved one), if the wait is longer than an hour, or at once with `--no-wait`.

It saves all links also when nobody reads its output any more, as in `margin save - | head -3`.

### `margin list`

```bash
margin list                                    # the newest 50
margin list --in later --sort oldest --limit 10
margin list --search "harbour" --tag work
margin list --filter "words__lt:1500 AND saved__gt:2w" --all
```

Each line has a short id, the title, the site and the reading time. `--in` is `inbox`, `later`, `shortlist`, `archive`, `feed`, `library` (all but the Feed) or `trash`. Without it you see all but the Trash. `--filter` takes the language of filtered views ([Filters](API.md#filters)), and `--sort` an order from [the API](API.md#get-apiv1documents).

### `margin show`

```bash
margin show 1a2b3c4d           # title, address, tags and so on
margin show 1a2b3c4d --text    # the article as plain text
margin show 1a2b3c4d --html    # the article as HTML
```

The id is the short one from the list, or the whole one. For a short id the tool has to read the whole list first, because the server knows only whole ids. In a script, use the whole one from `--json`.

### `margin highlights`

```bash
margin highlights                # the newest of the library
margin highlights 1a2b3c4d       # of one document
margin highlights --tag idea
```

The server gives at most the newest 500 of the library, and the tool says so. For all of them, use `margin export`.

### `margin tags`, `margin views`, `margin feeds`

```bash
margin tags
margin views
margin feeds
```

The tags of documents with their numbers, your filtered views with their queries, and your feeds with the number of items that you have not seen.

### `margin export`

```bash
margin export ~/notes/margin
margin export ~/notes/work --tag work --filter "saved__gt:4w"
```

Writes a Markdown file for each document that has highlights, in the same format as the export in Settings. A document with only a note gets no file. `--in`, `--tag` and `--filter` choose documents as in `margin list`.

Run it again to bring the folder up to date. The name of a file is the title and the short id, and it stays the same when the title changes, so links to it still work.

- **Your own files are safe.** The tool replaces a file only if it wrote the file and nobody changed it since. It lists the others as "not written". `--force` replaces them too. The file `.margin-export.json` in the folder says which files are its own. You can stop an export at any time: the next one goes on. A file that cannot be written does not stop the others.
- It deletes nothing: the file of a document without highlights stays as it was.
- **Your own format.** The tool cannot read the template in your settings, because a token does not open the settings. Copy it from Settings, General to a file and use `--template <file>`.

### `margin login`, `margin logout`, `margin help`

```bash
margin login --server https://margin.example.com
margin logout
margin help export
margin --version
```

## In scripts

With `--json`, `list`, `highlights`, `tags`, `views` and `feeds` print one JSON object on each line, and `show` prints one. The fields are those of [the API](API.md). With [jq](https://jqlang.org):

```bash
# The addresses of everything in Later
margin list --in later --all --json | jq -r '.url // empty'

# How many words wait in the inbox
margin list --in inbox --all --json | jq -s 'map(.word_count) | add'

# The text of the oldest document in Later
margin show "$(margin list --in later --sort oldest --limit 1 --json | jq -r .id)" --text
```

The results go to the standard output, and everything else to the standard error. There are no colours when the output is not a terminal, or if `NO_COLOR` is set.

| Exit code | |
| --- | --- |
| 0 | It worked. |
| 1 | An error of the server, the network or a file. Also if one of several links or files did not work. |
| 2 | The command was wrong. |
