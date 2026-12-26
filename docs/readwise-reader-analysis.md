# Readwise Reader: features, UX and UI models

Dec 21, 2026 · @Mark Dixon

## Overview

Reader is a read later app (a place to save things now and read them properly afterwards) from Readwise, built around the idea that one app should hold everything you read and that highlighting should work the same way across all of it. The [product page](https://readwise.io/read) lists web articles, RSS feeds, email newsletters, PDFs, EPUBs, YouTube videos and X threads as the content it takes in.

It sits beside the original Readwise product (now usually called Readwise Highlights), which collects highlights from many sources and resurfaces them through a spaced repetition Daily Review (a review schedule that shows you things again at growing intervals). Anything you highlight in Reader flows into that system automatically, and from there on to note taking tools.

Reader runs as a web app, as desktop apps for Mac and Windows, as iOS and Android apps, and as browser extensions for Chrome, Firefox and Safari. There is also an E-ink mode aimed at Android e-readers such as BOOX and the Daylight Computer. Everything syncs across devices and works offline.

## Core mental model

Reader splits everything into two spaces, and most of the product follows from that split. The Library holds things you chose to save, while the Feed holds things that arrive by subscription (RSS and newsletters), which you skim and either promote into the Library or let go.

### Library locations and triage

Inside the Library every document sits in one location at a time, and reading is modelled as moving documents between locations, much like triaging email. The product page describes the inbox as game like and inspired by Superhuman (the keyboard driven email client). You pick one of three configurations, and Reader moves existing documents for you when you switch.

| Configuration | Flow | Suited to |
| --- | --- | --- |
| Triage (default) | Inbox, then Later, then Archive | Saving a lot and deciding afterwards what deserves time |
| Shortlist | Later, then Shortlist, then Archive | Saving freely and promoting a few favourites to read next |
| Classic | Later, then Archive | The traditional read later list with no triage step |

On web each location has a single key: L for Later, E for Archive, S for Shortlist and Shift+E back to Inbox. Within each location the Library is also sliced by document type (Articles, Books, Emails, PDFs, Tweets, Videos, Podcasts).

### Feed: seen and unseen

Feed items have no locations, only a seen or unseen state, and opening an item marks it seen. On mobile the Feed can be shown as a stack of cards, and a swipe marks everything above the current item as seen. Feeds refresh roughly every five minutes, and can be grouped into folders.

### Home and the Daily Digest

Home is the landing screen, made of pinned views such as Continue reading, Recently added, New in Feed, Quick reads and Long reads. The Daily Digest is a short scrollable selection drawn from the Feed and from Later, shown at the top of Home on mobile and available as an optional section on web.

### Document state at a glance

List rows carry small status dots (dark blue for unseen, teal for unseen RSS, green for something saved more than once) and a progress bar. Inside a document Reader remembers both your furthest reading progress and your last position, with a button to jump back.

## Getting content in

Reader offers many doors in, and the choice of door decides whether something lands in the Library or the Feed.

| Route | How it works | Lands in |
| --- | --- | --- |
| Browser extension | Click the icon or press Alt+R on any page, and the extension saves the page as your browser rendered it (which is why it copes with paywalled pages you can already see) | Library (Inbox) |
| Mobile share sheet | Share from any app, then optionally add tags, a note or a location, or tap Read Now | Library |
| Add URL | Press A on web and paste a link, or prefix any address with `wise.readwise.io/save?url=` | Library |
| Upload | Press U or drag and drop PDF, EPUB, Markdown or OPML files (up to 500 MB, or 10 MB for Markdown) | Library |
| Email | Two personal addresses, one that files into the Library and one into the Feed, for forwarding or subscribing to newsletters directly | Either |
| RSS | The Subscribe button, the Manage feeds page (Shift+A), an OPML import, or the Suggested tab | Feed |
| Import | Instapaper sync, a Pocket export ZIP, a Matter export, a Raindrop.io CSV, or any CSV with a URL column | Library |

### Document types

- **Articles** are parsed into clean text when saved.
- **Newsletters** keep both a clean text view and the original email layout, and Reader remembers your choice per sender.
- **PDFs and EPUBs** are uploaded files (ebooks locked with DRM, meaning store copy protection, cannot be imported).
- **YouTube videos** come in with their transcript, and whole channels can be followed as feeds.
- **X threads** are compiled into a single article, and lists can be followed.
- **Podcasts** from Spotify, Overcast and Apple Podcasts are saved as transcripts.

Two parsing rules are worth knowing: a saved document is never parsed again later, and duplicates are detected only when the URL matches exactly.

## Reading experience

Every document type opens in the same reading view, with the type specific controls layered on top of a shared core.

### Typography and themes

The Aa menu on web sets typeface, font size, line spacing and line width, each with its own shortcut, and there are light, dark and automatic modes. Mobile adds named reading themes (Crisp, Sepia, Soft, Slate, Ink and Night). Text direction can be flipped to right to left per document, and justified text is an option.

### Short form and long form

Reader treats articles and books differently. The long form reading view hides the triage bar and brings progress and appearance controls forward, and it is on by default for EPUBs along with paged scroll (page turns by tapping the margins, in place of continuous scrolling). Tablets in landscape can show two columns.

### PDFs

PDFs open in their original layout with zoom, plus a snapshot tool for capturing a region such as a figure. A text view reflows the PDF into ordinary text so that typography settings, auto highlighting and text to speech all work. Dark mode can invert PDF colours, and Shift+D downloads a copy with your annotations.

### Video

YouTube videos play beside a synced transcript. Clicking any line seeks the video, the transcript scrolls along as it plays, and the divider between the two can be dragged. An enhanced transcript option cleans up the raw captions.

### Text to speech

Any text view can be read aloud with AI voices, at adjustable speed and in many languages. Playback starts from the paragraph in the centre of the screen and the view follows along, pausing its follow when you scroll and offering a button to jump back. Headphone taps can be mapped to skipping or to highlighting what you just heard. It needs an internet connection.

### Progress, offline and E-ink

A progress bar tracks how far you have read and marks your last position. Documents are cached for offline reading on every platform, and on mobile you choose which sections to keep offline. E-ink mode reduces motion and animation, raises contrast, and can turn pages with the volume buttons on Android.

## Highlights, notes and tags

Highlighting is the feature the rest of Reader is arranged around, and it works on text, images, tables, PDFs and video transcripts alike.

### Making highlights

- **Keyboard:** the up and down arrows move a focus indicator one paragraph at a time, and H highlights the focused paragraph (keyboard highlighting is paragraph level only).
- **Auto highlighting:** selecting text turns it straight into a highlight with no confirmation step. Holding Alt or Option selects without highlighting, and Shift+H switches the behaviour off.
- **Adjusting:** dragging the handle at either end of a highlight resizes it or merges it with a neighbour.
- **On the open web:** the browser extension can highlight live pages, and those highlights map back onto the saved copy.
- **Stylus:** Apple Pencil and other styluses are supported on tablets.

### Notes and tags

Notes attach either to a highlight (N) or to the whole document (Shift+N). Tags likewise exist at two levels, document tags and highlight tags, and the two do not inherit from each other. On web, F applies a `favorite` tag in one keystroke.

Action tags are short codes typed at the start of a highlight note that change how the highlight is stored in Readwise: `.h1` and `.h2` turn it into a heading, `.c1` and `.c2` join separate highlights into one, and `.qa` makes a question and answer flashcard.

### The Notebook

Each document has a Notebook, a panel that gathers its highlights and notes in order under the document’s own headings. It can be copied, downloaded as Markdown, or exported through an editable template.

### Sharing

A highlight can be shared as an image. An annotated article can be published as a public link, and a whole filtered view can be shared as a Bundle (a landing page with a cover image whose documents recipients copy into their own account).

## Organising and finding

Reader has no folders for documents. Organisation comes from tags plus saved queries, which Reader calls filtered views.

### Filtered views

A filtered view is a saved search over the Library and Feed, written in a small query language with AND, OR, parentheses and operators such as `__contains`, `__gt` and `__not`. For example `tag:favorite` or `feed:true AND title__contains:"rust"`. Views can be pinned to the sidebar and to Home, given an emoji as an icon, shown with a count badge, and split into tabs by location or by seen state.

The built in views are themselves filtered views: Shortlist, Recently added, New in Feed, Continue reading, Quick reads, Long reads and Recently highlighted.

### Search

Full text search covers the text, titles and authors of everything in the Library. The default search runs on Readwise’s servers, with an older on device index as the offline fallback. Feed documents are not indexed until they are moved into the Library. Inside a document, Cmd/Ctrl+F finds text.

### Housekeeping

- **Bulk actions** (Shift+B) apply to every document in the current list, so the pattern is to filter first and then act. There is no multi select.
- **Feed folders** group RSS subscriptions.
- **Bump to top** (B) moves a document back to the head of its list.
- **Edit metadata** (Shift+M) fixes titles, authors and similar details.
- **Undo** (Z on web, shake on iOS) reverses recent actions, and deleted documents go to a Trash.

## AI features

Reader’s assistant is called Ghostreader, and it works at three scopes: a few words, a whole document, and the whole library.

| Scope | What it does | Where |
| --- | --- | --- |
| A word or phrase | Quick Lookup opens a bottom panel with Define, Lookup (meaning in context) and Translate tabs when you select one to three words, and the result can be saved as a highlight note | Mobile |
| A passage | Select text and press G to chat about it, or run a prompt such as simplify, expand or translate | All |
| A document | Shift+G opens preset prompts such as takeaways, thought provoking questions, and “pick up where I left off”, plus free chat with answers linked to passages | All |
| The library | Global Ghostreader is a chat across everything you have saved, with citations, slash command skills, and tools that can act on your library | Web and desktop |

### Automatic prompts

New Library documents get an automatic summary by default, which appears in lists and the Info panel. Auto tagging is an experimental option that is off by default. Summarising Feed documents needs your own API key.

### Customisation and control

Every prompt is an editable template written in Jinja2 (a templating language), with variables for the document’s title, author, content, highlights and current selection. You choose between a Fast and a Thinking model, and adding your own OpenAI key unlocks more. Global Ghostreader’s tools each carry a permission level (always allow, confirm each time, or disabled), and custom instructions apply across chats. Chat history is kept and searchable, and Ghostreader can be switched off entirely.

## Integrations

Reader’s main integration is with Readwise itself, and most other connections run through that or through the API.

- **Readwise Highlights:** every Reader highlight syncs automatically, joins the Daily Review, and is exported onward to Obsidian, Notion, Roam Research, Logseq and Evernote.
- **Kindle:** documents can be sent to a Kindle one at a time, or as a daily or weekly digest of new Library items.
- **Exports:** documents as CSV, feeds as OPML, uploaded files as a ZIP, and highlights as Markdown. On web, Cmd/Ctrl+P prints a document with its annotations.
- **Public API:** Reader has a documented [API](https://readwise.io/reader_api) for saving, listing and updating documents.
- **MCP server and CLI:** an MCP server (a connector that lets AI assistants such as Claude, ChatGPT or Cursor use a tool) gives an assistant access to your highlights and the full text of your documents, and lets it tag, shortlist, archive or delete on your behalf. A command line tool covers the same ground for terminal use.

## UI model by surface

The same concepts appear on every surface, but the web app is built for the keyboard and the mobile app for the thumb.

### Web and desktop

*Diagram: The web app keeps the same three panes for browsing and for reading (web app layout · two modes, three panes)*

Both side panels collapse so that only the reading column remains, and which panels open by default is a preference.

- **Navigation sidebar:** Home, Library, Feed and Search are fixed, pinned views sit below them and can be dragged into order, and Trash sits under the pinned section.
- **Right panel:** Info shows metadata and the summary, Notebook shows the document’s highlights and notes, and Chat is Ghostreader.
- **Command Palette:** Cmd/Ctrl+K opens a searchable list of nearly every action, and it doubles as the place to look up an action’s shortcut.
- **Preferences page:** holds settings such as the start screen, default panels, shortcut remapping and Ghostreader prompts.

The Mac and Windows desktop apps present the same interface as the web app.

### Mobile

- **Navigation:** a bottom bar switches between the main areas, the Library has a Browse panel that slides in from a menu at the top left, and a plus button adds content.
- **Lists:** rows respond to swipes, and what each swipe does is customisable. The Feed can be shown as a stack of cards.
- **Reading view:** an i button opens Info and Notebook, a three dot menu holds appearance and other actions, and a toolbar sits at the bottom.
- **Toolbar styles:** the modern toolbar has an ask anything field for Ghostreader, a single menu for changing location, and sideways swipes to move between documents. The classic toolbar shows a separate button per location.
- **Sheets:** tags, notes, search and Quick Lookup open as panels that slide up from the bottom.

### Tablet

Tablets get side panels that stay open beside the text, a two column reading view in landscape, and stylus support. The docs suggest using the web app on an iPad with a keyboard, since the native app’s keyboard support is more limited.

### Browser extension

On a live web page the extension shows a small bar with a link to open the page in Reader, a highlight count, the auto highlighting toggle, tags, a document note and the location control.

## UX model

Reader’s interaction design borrows more from keyboard driven productivity tools than from reading apps. The principles below are a reading of the docs and product page, not a list Readwise publishes.

1. **Keyboard first on web.** The docs describe the web app as fully shortcut driven, including while reading. Shortcuts are mostly single keys, appear in hover tooltips, are listed under the ? key, and can be remapped.
2. **A command palette as the universal entry point.** Anything without an obvious button is reachable by typing its name, which keeps the visible interface sparse.
3. **Triage as a quick loop.** One key moves a document to another location, the list either returns or advances to the next item (your choice), and Z undoes it. The aim is to make clearing a backlog feel light.
4. **The paragraph as a cursor.** Reading with the arrow keys moves a focus marker through the text, so highlighting, tagging and noting can all happen without a mouse or a text selection.
5. **Highlighting with the fewest steps.** Selecting text is highlighting, with no popup to confirm, and the same gesture works across articles, PDFs, books and transcripts.
6. **Queries in place of folders.** Structure comes from tags and saved filters, and bulk actions apply to a filtered list instead of a hand picked selection.
7. **Gestures and sheets on mobile.** The thumb equivalents of the web shortcuts are swipes on list rows, taps on margins for page turns, and bottom sheets for secondary tasks.
8. **Offline by default.** Documents are cached on each device and sync when a connection returns, though text to speech and the newer search need a connection.
9. **Configurable defaults.** Library configuration, swipes, shortcuts, toolbars, start screen, panels and prompts can all be changed, so the product can be as simple or as elaborate as the reader wants.

## Plans, limits and open questions

Reader is sold as part of the full Readwise subscription, which the [product page](https://readwise.io/read) lists at 9.99 US dollars a month billed annually or 12.99 billed monthly, after a 30 day trial that needs no card. Students, educators, non profits and some regions get 50 percent off. Third party reviews quote other figures, so the pricing page is the reference.

### Documented limits

- Keyboard highlighting works on whole paragraphs only.
- There is no multi select in lists.
- Feed documents are not covered by full text search.
- Public links are not available for PDFs or EPUBs, and Bundles need a manual refresh after changes.
- The Trash is specific to each device.
- Text to speech needs an internet connection.
- Quick Lookup is mobile only, and Global Ghostreader is web and desktop only.
- Saved documents are never parsed again, so a badly parsed article has to be saved afresh.

### Open questions

- The default action of each mobile swipe is not spelled out in the docs read for this summary.
- The store listings still carry a public beta label, and the docs do not say when that ends.

### Sources

- [Reader documentation](https://docs.readwise.io/reader/llms.txt) (the full docs in one file, read in three parts)
- [Reader product page](https://readwise.io/read)
