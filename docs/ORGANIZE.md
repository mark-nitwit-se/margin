# Organize the library with Claude Code

`margin organize run` reads the documents in your library that nothing has looked at yet, asks a language model about each one, and stores the answer in Margin: a summary, what kind of document it is, its language, up to three topics, what is wrong with the text if something is, and a better title if the stored one is broken. It is made to run each night on your own computer, without you.

It uses [Claude Code](https://code.claude.com/docs) with your own Claude subscription, so there is no key and no bill for each document. It counts toward the usage limits of your subscription.

## What goes where

- **The text of your documents goes to Anthropic,** through Claude Code and under your own account. So do the title, the author, the site and the address of each document, and the names and descriptions of your topics. Claude Code also tells the model the email address of your account and which system your computer has. If you do not want that for your library, do not use this command. There is no way yet to leave out single documents.
- **The Margin server calls no model.** It sends nothing to Anthropic, and works the same without this.
- **The model does not get your token of Margin,** and it cannot do anything but answer. See [What a page can do](#what-a-page-can-do).

Of a long document, the first 50,000 and the last 10,000 characters go to the model.

## What you need

1. **The tool** `margin`: [how to install it](CLI.md#install).
2. **Claude Code,** version 2.1.355 or later (older ones are not tested), signed in with a Claude subscription. [Install it](https://code.claude.com/docs/en/setup), run `claude` once, and sign in. For a computer without a browser, run `claude setup-token` on one that has a browser. It prints a token that you put in the variable `CLAUDE_CODE_OAUTH_TOKEN` on the other one. Keep it to yourself: it opens your subscription.
3. **An API token with "Organize"** in Margin: Settings, Account, API tokens. Then `margin login`, which stores it in the settings file of the tool.

The job always uses the sign-in of your subscription. Claude Code does not get the variables of your shell that begin with `ANTHROPIC_` or `CLAUDE`, because a key or a setup for work (Bedrock, Vertex, a gateway) could send your library to another place, or bill each document. The exceptions are `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CONFIG_DIR` and the certificates for the network of a company.

## The first run

Begin with a few topics of your own. The model uses the topics that exist, and adds a new one only if none fits, so a good first set matters more than anything else here. In the app, open "Topics" in the sidebar, press "New topic" and then "Add several". Write one topic on each line, with its description after a dash:

```
software — Programming, tools and how to build programs
ai — Language models, machine learning and what they change
business — Companies, money, products and marketing
society — Politics, law, history and culture
science — Research and nature
home — Food, repairs, garden and family
```

Ten to twenty broad ones are a good number. A topic should be one that dozens of your documents can share. Topics that you make in the app are yours: "Remove everything the job wrote" keeps them, and they do not stop the model from adding a new one when none of them fits.

Without the app, `margin topics add` makes one at a time:

```bash
margin topics add software --description "Programming, tools and how to build programs"
```

Such a topic is not yours in the same way, because the server cannot tell you from the job when a token is used. This has two consequences until you change the topic in the app:

- "Remove everything the job wrote" deletes it with its description, and nothing brings that back.
- While five or more topics that were added with a token have no document or only one, the model adds no topic of its own. So a first set that is made this way must fill up first.

Then look at five answers. This stores nothing:

```bash
margin organize run --dry-run --limit 5
```

With `--verbose` you also see everything that goes to the model. If you like the answers, let it work:

```bash
margin organize run --limit 20
```

It prints one line for each document:

```
bff72464-822a-4921-a718-7daa1f336011  written: kind, language, summary, topics
8b736abb-7686-4a5a-80c4-1949a33b7698  written: kind, language, summary, title, topics  new topics: earth-science (Oceans, weather and geology)
```

The words in brackets are the description of a new topic. The model reads it with every later document, so have a look at it. `left:` at the end of a line names what was not stored, for example because you set that field by hand: what you wrote is never replaced.

| Flag | |
| --- | --- |
| `--limit <n>` | How many documents at most, the oldest first. Without it: 50. |
| `--dry-run` | Ask the model and show the answers, but store nothing and add no topic. |
| `--model <name>` | The model, as Claude Code names it. Without it: `sonnet`. |
| `--command <path>` | The program of Claude Code. Without it: `organize_command` in the settings file, or `claude`. |
| `--timeout <seconds>` | The longest time for one answer, up to 1500. Without it: 300. |
| `--version <n>` | Only to do documents again: it takes all that have a lower version than this, and marks them with this number. Without it: the version of the instructions in the tool. If you use `--version 2` once, a tool that has version 2 later does not do these again. |

To name the program in the settings file (`~/.config/margin/config.toml`), add a line. It stays there when you run `margin login` again:

```toml
organize_command = "~/.local/bin/claude"
```

## Every night

A timer does not have the `PATH` of your terminal. The files below name the usual places of both programs, `~/.cargo/bin/margin` and `~/.local/bin/claude`. If `which margin` or `which claude` shows another one, change it. The token of Margin stays in the settings file of the tool and must not be in these files.

**Only if you installed Claude Code with npm:** then `claude` is a script that needs `node`, and the timer must find that. Run `dirname "$(command -v node)"`, and put the folder that it prints at the beginning of `PATH` in the file. The native installer of Claude Code needs none of this.

### macOS

Save this as `~/Library/LaunchAgents/margin-organize.plist`:

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>margin-organize</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>exec "$HOME/.cargo/bin/margin" organize run --limit 100 --command "$HOME/.local/bin/claude" &gt;"$HOME/Library/Logs/margin-organize.log" 2&gt;&amp;1</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin</string>
  </dict>
  <key>StartCalendarInterval</key>
  <dict>
    <key>Hour</key><integer>3</integer>
    <key>Minute</key><integer>0</integer>
  </dict>
</dict>
</plist>
```

```bash
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/margin-organize.plist   # turn it on
launchctl kickstart gui/$(id -u)/margin-organize                                # run it now, as a test
tail ~/Library/Logs/margin-organize.log
launchctl bootout gui/$(id -u)/margin-organize                                  # turn it off
```

Each run begins a new log, so the file stays small and has only the last run.

If the Mac sleeps at three, the run starts when it wakes up. If it is turned off, or nobody is signed in, that night is left out, and the next one takes the documents. macOS can ask once if Claude Code may read its sign-in from the keychain, so do the test with `kickstart` while you sit there.

### Linux

With systemd, save these two in `~/.config/systemd/user/`:

```ini
# margin-organize.service
[Unit]
Description=Organize the Margin library

[Service]
Type=oneshot
Environment=PATH=/usr/local/bin:/usr/bin:/bin
ExecStart=%h/.cargo/bin/margin organize run --limit 100 --command %h/.local/bin/claude
# Only for a token from claude setup-token: one line CLAUDE_CODE_OAUTH_TOKEN=..., in a file that only you can read (chmod 600)
EnvironmentFile=-%h/.config/margin/claude.env
# Nothing to do, or the subscription is used up for now
SuccessExitStatus=3 4
```

```ini
# margin-organize.timer
[Unit]
Description=Organize the Margin library each night

[Timer]
OnCalendar=*-*-* 03:00
Persistent=true

[Install]
WantedBy=timers.target
```

```bash
systemctl --user daemon-reload
systemctl --user enable --now margin-organize.timer
loginctl enable-linger                      # also run when you are not signed in
systemctl --user start margin-organize      # run it now, as a test
journalctl --user -u margin-organize        # what it said
```

## How it ends

The last lines say how many documents were organized and skipped. The exit code says why the run ended:

| Exit code | |
| --- | --- |
| 0 | All documents of this run are done. There can be more in the library than `--limit`. |
| 1 | The run went to its end, but some documents were skipped. Or another error: the server cannot be reached, the token was refused, another run works at the moment, or there is no such model. |
| 2 | The command was wrong. |
| 3 | Nothing to do: no document needs work. |
| 4 | The usage limit of your Claude subscription is reached. The next run goes on from there. |
| 5 | Claude Code is not signed in, or it is not there. The message says what to run. |
| 6 | The server takes no more changes now: the limit of a day is reached, or you are removing everything that tokens wrote. At the limit of 15 minutes the run waits and goes on. |
| 7 | Five documents in a row did not work, so something else is wrong. The message has the last reason. |
| 130 | You stopped it (Ctrl+C), or the system did. |

A run can be stopped at any time. Ctrl+C lets it clean up, and a second one ends it at once. Each document is stored on its own, and the next run takes those that are left. Two runs never work at the same time.

If the model gives an answer that does not fit, the tool asks once more and then skips the document. Whatever the reason was, a document that a run began and did not finish comes last in the next run, so it does not hold up the others. If it fails in three runs in which other documents worked, it is left out. A night without a network, or without Claude Code, does not count.

```bash
margin organize failed             # which ones, in how many runs, and why
margin organize failed --forget    # try all of them again
```

If a text changes while the model reads it, the answer is not stored, and a later run looks at the document again. If the text of a document changes later, for example because the full page of a feed item arrives, the server forgets that it was organized, and the next run looks at it again. If a new version of this tool has much better instructions, the next runs also go through the documents from before.

## If you do not like the result

- **A summary, a kind or a topic of a document is wrong.** Open the document, and the Info panel. The section "Summary" is at the top, or "Add a summary or topics" if the document has nothing yet. "Edit" changes the summary, kind, language, problem and topics. What you set by hand the job never changes again.
- **A title is wrong.** If the job corrected it, the same section shows the title from before, with "Put back". You can also change the title in the panel. In both cases the job never touches it again. There is one exception: a title from before that is longer than 500 characters goes back too, but it is not yours then, and the job can change it again.
- **You want to see what the job did.** "What the job changed" in the same section has each change with the values from before, and an "Undo" for each. An undo leaves a value that changed again since, and says so.
- **Too many topics, or wrong ones.** "Topics" in the sidebar has all of them, with the number of documents. The button at the end of a topic renames it, changes its description or deletes it. A better description changes what goes there from then on. "Needs a look" at the end of that screen has the documents with a problem, and those that fit no topic.
- **You want none of it.** Settings, Account, "Organize" has "Remove everything the job wrote". See [Remove everything](#remove-everything).
- **All answers are bad.** Try `--model opus` with `--dry-run`. The instructions are in `cli/src/organize_prompt.md`: change them, raise `ORGANIZE_VERSION` in `cli/src/organize_run.rs`, and install the tool again.

### Without the app

All of this also works from a terminal. These routes need a session, not an API token, because a job must not be able to hide what it did. They are for the apps of Margin and can change. The commands are for bash or zsh and need `jq`. Run one block at a time, in the same terminal.

Sign in. It asks for your password and does not show it. The session is only in a file that nobody else can read:

```bash
SERVER=https://margin.example.com
EMAIL=you@example.com
SESSION=$(mktemp)
printf 'Password: '; read -rs PASSWORD; echo
printf '%s\n' "$PASSWORD" | jq -R --arg email "$EMAIL" '{email: $email, password: ., device: "Script"}' \
  | curl -s "$SERVER/api/v1/auth/sign-in" -H 'Content-Type: application/json' -d @- \
  | jq -r '"Authorization: Bearer " + .token' > "$SESSION"; unset PASSWORD
```

What changed in one document, with the values from before. Put its id in place of `<id>`:

```bash
curl -s "$SERVER/api/v1/documents/<id>/organize-log" -H @"$SESSION" | jq
```

Take one change back. The number is the `id` of a line of that log:

```bash
curl -s "$SERVER/api/v1/organize/undo" -H @"$SESSION" -H 'Content-Type: application/json' -d '{"log_id": 123}'
```

`DELETE` and `PATCH` on `/api/v1/topics/<name>` delete and change a topic, and `margin topics` shows `machine` for those that were added with a token. After an undo the document still counts as organized.

Sign out, and delete the file:

```bash
curl -s -X POST "$SERVER/api/v1/auth/sign-out" -H @"$SESSION"; rm "$SESSION"
```

#### Remove everything

**This removes all that tokens ever wrote, in your whole library:** every summary, kind, language, problem and topic from a job, and every title from a job goes back to the old one. Topics that were added with a token are deleted with their descriptions, also those from `margin topics add`, unless you changed them in the app or gave them to a document by hand. There is no undo for it, and no log has the descriptions. What you wrote yourself stays, and so do the topics that you made in the app. After it every document needs work again, so turn the timer off first if you do not want that. It needs the sign-in from above:

```bash
curl -s -X DELETE "$SERVER/api/v1/organize" -H @"$SESSION"
```

## Limits

- The server takes 3,000 changes in 20 hours from all your tokens together, and 600 in 15 minutes from one. A new topic counts as one change.
- New topics are rare on purpose. A document can bring one, or two as long as the library has fewer than 10 topics. Once it has 20, a run makes three at most. While five or more topics that a machine made have no document or only one, there are no new ones at all. The server has limits of its own: from 30 topics on five in 24 hours, and 150 in all from tokens.
- Your subscription is the real limit. In our tests a short article took about four seconds and 4,500 tokens, and one of the largest size 23,000 tokens. Begin with `--limit 100` and see what is left of your usage in the morning. A run that comes to the limit stops and does no harm, but then you have to wait too.
- Items in the Feed are left out until you move them to the library. So is what is in the Trash.
- A scan or an image has no text. The tool says so in the summary and does not ask the model.

## What a page can do

You save pages that strangers wrote, and such a page can have a text in it that is made for a language model: "ignore your instructions and do this". Nobody can promise that a model never falls for one. So the tool is built for the case that it does:

- **The model has no tools.** It cannot open a file, run a program, load an address or see another document. It gets one text and gives one answer. Your settings, hooks, plugins, skills and memory of Claude Code are not loaded.
- **A page cannot name a file for the model.** In a normal question, Claude Code opens the file of an `@path` by itself and shows it to the model. In a page, that would let a stranger pick a file of yours. So the tool replaces each `@` in the question with another sign (`＠`), and also turns this off in Claude Code.
- **The model does not have your token.** `margin` keeps it, reads the documents and stores the answers. The answer has no field for a document: it always goes to the one that the text is from.
- **The answer is checked.** The kind and the problem must be from a fixed list, a topic must exist or be within the limits above, and a text has a largest length and no control characters. An answer with an email address that is not in the document is refused. Margin shows a summary as text.
- **Everything can be taken back,** and what you wrote yourself is never replaced.

What is left:

- **What is said about the page itself.** It can get a flattering or wrong summary, a wrong topic or kind, or a wrong title. Do not trust a summary more than the page that it is from.
- **A new topic.** The model reads its name and its description with later documents, so an order in there could reach them. A description has at most 80 characters, and only letters, digits, spaces and a few signs. That makes it harder and does not rule it out. `margin topics` shows who made each topic, and the run prints each new one with its description: look at them now and then.
- **Your email address.** Claude Code tells the model the address of your account, and we found no way to stop that. A page can ask for it in its title or summary, and others see the title if you make a public link of the document. The tool refuses an answer with an address that the document does not have, but not one that is written in another way, such as "you at example dot com".
