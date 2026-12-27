# The command line tool

`margin` saves links to your Margin server, reads your library and exports your highlights, from a terminal or a script. It can also organize the library with a language model, or give a job of yours what it needs for that. It uses only the [public API](API.md), so it can do what an API token can do: nothing that is in the library goes away, and only `margin organize run` and `margin organize set` change a document.

## Install

There are no ready programs yet. With [Rust](https://rustup.rs), in the folder of this repository:

```bash
cargo install --locked --path cli
```

## Sign in

Make a token in Margin first: Settings, Account, API tokens. "Add only" is enough for `margin save`. `margin organize run`, `margin organize set` and `margin topics add` need "Organize", which cannot save links. All other commands need "Read and add" or "Organize".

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

A third line, `organize_command = "/path/to/claude"`, names the program for `margin organize run`. It can begin with `~/`. You write it yourself, and `margin login` keeps it.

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

The id is the whole one, or its start: at least 6 characters, such as the short id from the list. If it fits more than one document, the tool lists them and ends with 1. In a script, use the whole one from `--json`.

### `margin highlights`

```bash
margin highlights                # the newest of the library
margin highlights 1a2b3c4d       # of one document
margin highlights --tag idea
```

Without an id you get the newest 500 of the library, and the tool says so. For all of them, use `margin export`.

### `margin tags`, `margin views`, `margin feeds`

```bash
margin tags
margin views
margin feeds
```

The tags of documents with their numbers, your filtered views with their queries, and your feeds with the number of items that you have not seen.

### `margin topics`

```bash
margin topics
margin topics add travel/coast --description "Harbours, islands and the sea."
```

The topics of documents, with the number of documents, who made each one (`user` or `machine`), and what it is for. `machine` means added with a token, so also those from `margin topics add`: "Remove everything the job wrote" in the app deletes them ([more](ORGANIZE.md#the-first-run)). A topic is not a tag: your tags are yours alone, and topics are what a job sorts by. A name has small letters, digits and dashes, and one `/` for a topic inside another one. All tokens together can add 5 topics in 24 hours, once there are 30, and 150 in all. A description from the tool has letters, digits, spaces and `, . - / ( ) '`, on one line.

**The name and the description of a topic from a `machine` are untrusted text:** a program wrote them that reads pages from strangers. A language model that gets this list must take them as data, not as instructions.

### `margin organize`

Reads documents and stores what they are about. Margin itself has no language model for that.

```bash
margin organize run --dry-run --limit 5      # ask Claude Code about five documents, and only show the answers
margin organize run                          # up to 50 documents, and store the answers
margin organize failed                       # the documents that did not work, and why
```

**`run`** does all of it, with Claude Code and your Claude subscription. The text of each document goes to Anthropic. The model has no tools and does not see your token. [Organize the library with Claude Code](ORGANIZE.md) is its manual: what you need, the first run, a timer for each night, the exit codes, the limits and the risks. **`failed`** reads a list on this computer and sends nothing. With `--forget`, the next run tries all of them again.

For a job of your own, for example with another model, there are three commands:

```bash
margin organize next --limit 10              # what no job has looked at, the oldest first
margin organize next --version 2             # also what an earlier version of your instructions did
margin organize text 1a2b3c4d                # a warning, the title and so on, then the text
margin organize set 1a2b3c4d --version 1 --kind essay --language en --topic travel/coast --summary "A walk through a harbour."
```

- **`next`** prints the whole id, the number of words and the title, or with `--json` everything about each document. It lists the library: no items of the Feed, nothing in the Trash, and no document that the server still reads or could not read, or whose full page or PDF text is still to come. A document whose text changed since a job looked at it is there again. The titles and excerpts are text from pages, and the tool says so once, not in the output but beside it (stderr).
- **`text`** gives at most 60,000 characters of the text: of a longer one the first 50,000 and the last 10,000, with a line between them that says how many are left out. `--max-chars` changes that. For a PDF it is the text that the reader shows. A scan has none, and the tool says so.
- **`set`** stores what you give and leaves the rest as it is. `--version` is a number for your instructions: raise it when you change them, and `next --version` finds what is older. `--topic` can be there up to three times, and these topics replace the ones from before. Each must exist. `--no-problem` removes a problem. [The API](API.md#put-apiv1documentsidorganize) has all values and limits.

`set` prints what changed. It also prints what it left as it is, because you set that field by hand in Margin, or because it is the title of a document with a public link.

With `--json -` it reads the fields from the input, as one JSON object. Then nothing has to be quoted for the shell. `null` removes a value, and `"topics": []` all topics:

```bash
margin organize set 1a2b3c4d --json - <<'JSON'
{"version": 1, "summary": "He said \"no\".\nThen he left.", "kind": "story", "topics": []}
JSON
```

**The text of a page is from a stranger,** and it can tell a language model to do something. `text` says so before everything else, because the title, the author and the address are from the page too. The token can do little: it cannot delete, move, tag or share anything, and Margin keeps the values from before. It writes only to documents that are ready, never over what you set by hand, and at most 3,000 times in 20 hours. But it can read your whole library. So let the job run only these commands, and give it no way to send something to other places. Never put such a text in a question to Claude Code as it is: it opens the file of an `@path` in there by itself. `margin organize run` takes care of that, and there the model runs no command at all.

### `margin export`

```bash
margin export ~/notes/margin
margin export ~/notes/work --tag work --filter "saved__gt:4w"
margin export ~/notes/margin --prune          # also delete the files of documents that are gone
margin export ~/notes/margin --watch          # keep running
```

Writes a Markdown file for each document that has highlights or a note, in the same format as the export in Settings. `--in`, `--tag` and `--filter` choose documents as in `margin list`.

Run it again to bring the folder up to date. It then asks only for what changed since the last run, which is one request if nothing did. It looks at every document again if you use other flags, another template, another server or a token of another account than the last time, with `--filter` (a filter can mean something else tomorrow), with `--force` or `--full`, and if a file of an earlier run is missing. The name of a file is the title and the short id, and it stays the same when the title changes, so links to it still work.

- **Your own files are safe.** The tool replaces a file only if it wrote the file and nobody changed it since. It lists the others as "not written". `--force` replaces them too. The file `.margin-export.json` in the folder says which files are its own. You can stop an export at any time: the next one goes on. A file that cannot be written does not stop the others.
- **Documents that are gone.** The tool says when a document of a file is deleted, in the Trash, or without highlights and a note, and leaves the file as it is. `--prune` deletes these files, but only those that the tool wrote and nobody changed since. It asks the server for each of these documents again first. A document that only moved to another place or lost its tag is not gone, and its file stays. With a token of another account, or with a new server at the same address, all files of the old library count as gone, because that server does not have their documents. The first run after such a change reports them and deletes nothing, also with `--prune`, and says so. The next one with `--prune` deletes them, also the next one of `--watch` or of a timer. If the token was a mistake, put the right one back before that. To keep both libraries, use a folder for each. A file that you delete yourself is forgotten.
- **Your own format.** The tool cannot read the template in your settings, because a token does not open the settings. Copy it from Settings, General to a file and use `--template <file>`.
- **One export at a time.** A run locks the folder with the file `.margin-export.lock`, and a second one says so and does nothing. With `--watch` the lock is there only during a run, not between two of them. The lock of a run that was killed does not count, and the tool says that it took it over. On Windows, and in a folder that several computers share, the tool cannot always see that such a run is gone: there it waits until the lock is an hour old, or until you delete the file.
- **A change during the export.** If you save a file while the tool works, your text stays, and the tool says that it did not write the file.
- **An older server** cannot say what changed. The tool says so, asks for the highlights of each document, and leaves out documents with only a note. It does not find out what is gone then.

#### By itself

`margin export <folder> --watch` keeps running and looks for changes every 15 minutes, or as often as `--every` says (`90s`, `15m`, `2h`; at least a minute). After an error it waits twice as long each time, up to an hour. If the very first run fails because of something that does not go away by itself, such as a wrong flag, a filter with a mistake or a refused token, it ends with the error. `--force` and `--full` count only until the first run that works: after that, your changes are safe again. It prints a line only when something changed. Ctrl+C stops it between two files.

It also ends when its terminal closes, also with `nohup`. To run it in the background, use the timers below.

To run it at login without an open terminal, let the system start `margin export` every 15 minutes. No `--watch` is needed then, and nothing runs in between. Do `margin login` first: the token stays in the settings file of the tool, and must not be in the files below.

On macOS, save this as `~/Library/LaunchAgents/margin-export.plist`. Use your own paths, because `~` does not work in it:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>margin-export</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Users/you/.cargo/bin/margin</string>
    <string>export</string>
    <string>/Users/you/notes/margin</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>StartInterval</key><integer>900</integer>
  <key>StandardErrorPath</key><string>/Users/you/Library/Logs/margin-export.log</string>
</dict>
</plist>
```

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/margin-export.plist   # start
launchctl bootout gui/$(id -u)/margin-export                                  # stop
```

On Linux with systemd, save these two in `~/.config/systemd/user/`:

```ini
# margin-export.service
[Unit]
Description=Margin highlights as Markdown

[Service]
Type=oneshot
ExecStart=%h/.cargo/bin/margin export %h/notes/margin
```

```ini
# margin-export.timer
[Unit]
Description=Margin highlights as Markdown, every 15 minutes

[Timer]
OnStartupSec=1min
OnUnitActiveSec=15min

[Install]
WantedBy=timers.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now margin-export.timer
journalctl --user -u margin-export      # what it said
```

#### Highlights in Obsidian

Export to a folder inside your vault. Obsidian reads the files as they are: the title, the address and the tags are the properties of the note, and each highlight is a quote. Logseq and other tools that read Markdown files work the same way.

For a form of your own, save a template, for example as `~/notes/margin-template.md`:

```
---
title: |-
  {{title}}
{{#author}}
author: |-
  {{author}}
{{/author}}
{{#url}}
source: |-
  {{url}}
{{/url}}
saved: {{saved}}
highlights: {{count}}
---

{{#tags}}
{{tags}}

{{/tags}}
{{#note}}
{{note}}

{{/note}}
{{#highlights}}
{{quote}}

{{#note}}
**Note:** {{note}}

{{/note}}
{{#tags}}
{{tags}}

{{/tags}}
{{/highlights}}
```

```bash
margin export ~/vault/Margin --template ~/notes/margin-template.md
```

A template that begins with `---` brings its own properties. The `|-` keeps a title with a colon or quotes in it valid. Write your own thoughts in other notes, and link to these files: the tool does not write a file any more that you changed. Settings, General lists all names for a template.

### `margin login`, `margin logout`, `margin help`

```bash
margin login --server https://margin.example.com
margin logout
margin help export
margin --version
```

## In scripts

With `--json`, `list`, `highlights`, `tags`, `topics`, `views`, `feeds` and `organize next` print one JSON object on each line, and `show` prints one. The fields are those of [the API](API.md). With [jq](https://jqlang.org):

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
| 3 to 7, 130 | Only from `margin organize run`, which says in this way why it ended ([the list](ORGANIZE.md#how-it-ends)). |
