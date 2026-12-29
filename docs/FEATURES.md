# What Margin can do

- Many users on one server: invitations, administrators and members, password reset links, open registration, a list of signed-in devices
- A Chrome extension that saves the page as the browser shows it
- API tokens, to save links from an iPhone Shortcut or a script, or to read the library ([docs/API.md](API.md))
- A command line tool to save, list and export ([docs/CLI.md](CLI.md)), and to organize the library with Claude Code ([docs/ORGANIZE.md](ORGANIZE.md))
- Save links (clean article text, PDFs, and Hacker News discussions with their comments), upload PDFs, subscribe to RSS and Atom feeds
- Library locations with three configurations: Triage, Shortlist, Classic
- Feed with seen and unseen states, and folders for feeds
- Home with a Daily Digest (a few feed items and documents from Later, new each day), Continue reading, Recently added, New in Feed, Quick reads, Long reads and your own views. You choose the sections and their order.
- Reading view with typography controls and reading progress, and a jump to the furthest place that you read, which a search or a look at the end does not move
- Read a PDF as pages or as text, with your font, size and layout. A scan has no text view.
- Listen to an article, or to the text of a PDF, with the voices of your device. The spoken sentence is marked, and the text follows. It uses only voices that the browser says are on the device, and they work offline. You can allow online voices too.
- Three layouts for articles and for the text of a PDF: scroll, pages, and two columns side by side. Print an article with its highlights and notes, or without them.
- "Fetch again" for a saved article: Margin gets the page once more, you compare the new version with the old one, and keep one of them. Your highlights move along.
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

## Use the API and the command line

A script or an app of your own can save links with an API token, and read your library if you make the token with "Read and add". With "Organize", a job of yours can write summaries, topics and better titles. The server itself uses no language model. [docs/API.md](API.md) has all routes with examples, and says what stays the same between versions.

The command line tool `margin` does this for you: it saves links, lists and shows documents, and writes your highlights to a folder as Markdown. See [docs/CLI.md](CLI.md).

It can also organize the library while you sleep: `margin organize run` asks Claude Code on your own computer, with your own Claude subscription, about each new document, and stores a summary, topics and a better title where the old one is broken. The text of these documents goes to Anthropic, and only if you run this. See [docs/ORGANIZE.md](ORGANIZE.md).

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
