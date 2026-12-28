# The Margin API

With an API token, a script or an app can save links and pages to your library, read it if you allow that, and help to organize it. This document describes everything that a token opens. The [command line tool](CLI.md) uses it.

## Make a token

In Margin, go to Settings, Account, API tokens and choose "New token". Give it a name and choose what it can do. Margin shows the token once, so copy it then. You can have 20 tokens, and you can revoke each one in the same place.

| Scope | In Settings | What it opens |
| --- | --- | --- |
| `add` | Add only | Saves links, and pages that it sends itself, and nothing else. It cannot read the library, and no answer says if a link was there already (see "What a token can still find out"). |
| `read` | Read and add | The same, and reads the whole library: documents with their text and files, notes, highlights, tags, views and feeds. |
| `organize` | Organize | Reads the whole library as `read` does, and writes what a document is about: a summary, a kind, a language, a problem, topics and a better title. It cannot save links or pages. |

Choose `add` if you can, for example for a phone Shortcut: a token often lies somewhere as plain text. The scope of a token never changes. For another scope, make a new token.

No token can delete a document, move it, or change its tags, notes and highlights. Only a token with the scope `organize` changes a document that you can read, and you can take back what it wrote. The other scopes can give a page to a document that Margin could not read, and nothing more. Reading with a token does not mark a document as opened or seen.

A token has no end. A new password deletes your tokens with the scope `read` or `organize`, whether you change it in Settings or somebody resets it. Tokens with the scope `add` stay. Signing out your other devices changes no token. If an administrator turns your account off, your tokens are deleted.

## What a token can still find out

No answer says if a link was in the library already. Someone who holds a token with the scope `add` can still find out in these ways:

- They can see the requests that reach the site of the page: it is their own site, or one that they share with others and that the public suffix list does not divide. If they send a page with a picture on that site, the server fetches the picture only if it stored the page.
- They save a link to a page that has a picture from their server, for example in a comment. The server reads the page only if the link is new, and then fetches all its pictures.
- They measure the time until the answer. It takes longer for a new link.
- They send a page with pictures from their server, and you open it. Your browser then loads these pictures.
- They send a page whose cover is on the site of the page, at an address that leads on to their server. Your browser follows it when you look at a list.

## Send a request

All addresses start with the address of your server and `/api/v1`. Send the token in the `Authorization` header. It works nowhere else, also not in the address.

```bash
curl https://margin.example.com/api/v1/token \
  -H 'Authorization: Bearer margin_0000example'
```

Answers are JSON in UTF-8, except for files. Times are in UTC, such as `2026-12-26T09:30:00.000Z`. The date in `published_at`, and in `saved_at` of a feed item, can have another form, because it comes from the page or the feed. An answer can get new fields at any time, so ignore those that you do not know.

## What the server is

### `GET /api/v1`

Needs no token. `api` is the number in the address, and `version` is the version of the server.

```json
{ "name": "Margin", "api": 1, "version": "0.1.0" }
```

### `GET /api/v1/token`

Any scope. Tests a token: the answer has its name and its scope.

```json
{ "token": "My script", "scope": "read" }
```

## Save a link or a page

### `POST /api/v1/documents`

Scope: `add` or `read`, and not `organize`. The body is JSON, with the header `Content-Type: application/json`.

| Field | |
| --- | --- |
| `url` | The address of the page. Without `http://` or `https://` in front, Margin adds `https://`. |
| `location` | `inbox`, `later`, `shortlist` or `archive`. Optional, `inbox` without it. |
| `tags` | A list of names. Optional. |

```bash
curl -X POST https://margin.example.com/api/v1/documents \
  -H 'Authorization: Bearer margin_0000example' \
  -H 'Content-Type: application/json' \
  -d '{"url": "https://example.com/article", "location": "later", "tags": ["work"]}'
```

```json
{ "saved": true }
```

The server reads the page after that. The answer is the same if the link was in the library before, and then nothing changes: `location` and `tags` are ignored. A link that is only in the Trash or in the Feed does not count as in the library. It becomes a new document, and what is in the Trash or the Feed stays there. One token can save 120 links in 15 minutes.

### `POST /api/v1/documents/html`

Scope: `add` or `read`, and not `organize`. Saves a page from its HTML, as a browser shows it. This is for pages that the server cannot fetch by itself: behind a login or a captcha, or made by a script. The body is JSON, as for a link.

| Field | |
| --- | --- |
| `url` | The address of the page. It must start with `http://` or `https://`. |
| `html` | The HTML of the page. |
| `title` | The title that the document has until the server has read the page, and after that if the page has none. Optional. |
| `location` | As for a link. |
| `tags` | As for a link. |

```bash
curl -X POST https://margin.example.com/api/v1/documents/html \
  -H 'Authorization: Bearer margin_0000example' \
  -H 'Content-Type: application/json' \
  -d '{"url": "https://example.com/members/letter", "title": "The letter", "html": "<article><p>The old harbour was quiet in the morning.</p></article>"}'
```

```json
{ "saved": true }
```

- The server reads the article out of the HTML after that, and deletes the rest. It does not fetch the page itself. It fetches images, so an image that needs a login can be missing.
- The server copies only the images that are on the site of the page: the same registered domain, so `img.example.com` for a page of `www.example.com`. An address there that redirects to another site is not followed. The cover (`image_url`) is kept only if it is on that site too, else the document has none. All other images stay in the text, and the browser of the user loads them from the web when the document is opened.
- The answer is always the same, also if the page was in the library before. Then nothing changes, with one exception: if Margin could not read the page before, it reads the one that you send now. The document keeps its place, its date and its tags, so `location` and `tags` are ignored. The page also sets its title, author, site name, excerpt, image and date, except what the user edited. If the document has a public link, the page of that link shows the new title, author, site and date. A PDF is never read from a page. The Trash and the Feed count as they do for a link.
- For a discussion on Hacker News (`https://news.ycombinator.com/item?id=…`), the server asks the site for the whole discussion, as for a link. It uses the HTML only if the site does not give it, and does not try the site again then. If the server has the discussion and cannot store it at that moment, it asks the site again later.
- For a page of a web archive, send the address of the archive. The document gets the address of the original article after that, see `read_from` below. A later save of either address finds it. The images come from the site of the archive. A page of archive.today that has no archived article in it, such as a captcha, gives a document that failed. Send the page again when the browser shows the article, and it is filled in.
- One token can send 30 pages in 15 minutes, also counting those that are refused. Each one counts as one of the 120 links too. After that the server answers without reading the page, so with a large page a client can see a closed connection in place of the 429.
- A page can have at most 5 MB, together with its address, its title and its tags. For a larger one the answer is 400. Here every error of the body is a 400 with a text in JSON.

## Read the library

All of these need the scope `read` or `organize`.

### `GET /api/v1/documents`

A list of documents, without their text. All parameters are optional, and together they all have to match.

| Parameter | |
| --- | --- |
| `location` | `inbox`, `later`, `shortlist`, `archive`, `feed`, `library` (all but the Feed) or `trash`. Without it: all but the Trash. |
| `category` | `article`, `pdf` or `rss` (an item of a feed). |
| `tag` | The name of a tag. |
| `feed_id` | The items of this feed. |
| `folder` | The items of all feeds in this folder. |
| `seen` | `true` or `false`. |
| `id_prefix` | Documents whose id starts with this, such as the short ids of the command line tool. It has 6 to 36 characters: `0` to `9`, `a` to `f` and dashes. Anything else is an error. |
| `q` | Words to search for, in the title, the author, the summary, the topics and the text. |
| `filter` | A query, see "Filters". |
| `sort` | `saved` (the newest first), `oldest`, `updated`, `opened`, `highlighted`, `longest`, `shortest`, `continue` (only what you are reading) or `relevance`. Without it: `relevance` for a search, else `saved`. With `q`, every other order works too, on the documents that match. `relevance` puts the best of the newest 2,000 matches first and older matches after them, by date. Without `q` it is the same as `saved`. |
| `limit` | How many documents, from 1 to 1,000. Without it: 200. |
| `offset` | How many to leave out at the start. |

An unknown `location` or `category` gives an empty list, and an unknown `sort` is ignored. An unknown field in `filter` is an error.

The answer does not say how many there are in all. To read page by page, ask for one more than you need: if it comes, there is a next page. With pages of 50, ask for `limit=51&offset=0`, use the first 50, and go on with `limit=51&offset=50`.

```bash
curl 'https://margin.example.com/api/v1/documents?location=later&sort=oldest&limit=51' \
  -H 'Authorization: Bearer margin_0000example'
```

```json
[
  {
    "id": "00000000-0000-4000-8000-000000000001",
    "url": "https://example.com/harbour",
    "read_from": null,
    "title": "The old harbour",
    "author": null,
    "site_name": "example.com",
    "excerpt": "The old harbour was quiet in the morning.",
    "image_url": null,
    "word_count": 228,
    "category": "article",
    "location": "later",
    "seen": true,
    "reading_progress": 0.25,
    "furthest_progress": 0.6,
    "note": null,
    "feed_id": null,
    "published_at": null,
    "edited_fields": [],
    "saved_at": "2026-12-26T11:44:05.008Z",
    "updated_at": "2026-12-26T12:09:22.753Z",
    "last_opened_at": "2026-12-26T12:31:28.176Z",
    "deleted_at": null,
    "tags": ["work"],
    "highlight_count": 1,
    "status": "ready",
    "error": null,
    "full_text": null,
    "pdf_text": null,
    "text_size": null,
    "shared_at": null,
    "summary": "A short walk through the harbour before the boats leave.",
    "kind": "essay",
    "language": "en",
    "problem": null,
    "topics": ["travel/coast"],
    "found_title": null,
    "rev": 1042,
    "content_rev": 1017
  }
]
```

- `status` is `processing` while the server reads the page, then `ready`, or `failed` with the reason in `error`.
- `read_from` is the address that the text was read from, if that is not `url`. A page that was saved from a web archive (archive.today and its other names, or the Wayback Machine) has the address of the original article in `url` and that of the archive here. It is null for every other document, and also if the original was in the library already: then the copy keeps the address of the archive in `url`.
- `reading_progress` is where you are and `furthest_progress` how far you read, both from 0 to 1.
- `full_text` of a feed item says if the full page replaced the text of the feed: `pending`, `done`, `kept` or `failed`. It is null if nobody asked for it.
- `pdf_text` of a PDF says if its text is there: `done`, `truncated`, `none` (a scan) or `failed`. It is null while it is not made.
- `shared_at` says when the public link of the document was made. It is null if there is none. The link itself is not in any answer here.
- `summary`, `kind`, `language`, `problem` and `topics` are what a job wrote with an `organize` token, or the user. They are null, or an empty list, until then. See "Organize the library" for the values. **Show `summary` as text, never as HTML:** a program wrote it that read a page from a stranger, and it can have anything in it.
- `found_title` is the title from before a token with the scope `organize` changed it. It is null if the title is not from a token.
- `rev`, `content_rev`, `text_size` and `edited_fields` are for the apps of Margin. They may change or go away.

### `GET /api/v1/documents/{id}`

One document, with two more fields. `content_html` is the text as clean HTML. `images` lists the images that the server has a copy of: the address in the HTML, the hash for the address below, and the size in bytes.

```bash
curl https://margin.example.com/api/v1/documents/00000000-0000-4000-8000-000000000001 \
  -H 'Authorization: Bearer margin_0000example'
```

This is only a part of the answer. The other fields are the same as in a list.

```json
{
  "id": "00000000-0000-4000-8000-000000000001",
  "title": "The old harbour",
  "content_html": "<div><p>The old harbour was quiet in the morning.</p></div>",
  "images": [{ "url": "https://example.com/map.png", "hash": "0000000000000000000000000000000000000000000000000000000000000000", "size": 20480 }]
}
```

### `GET /api/v1/documents/{id}/file`

The PDF of a document, as `application/pdf`. A document without a file gives 404.

```bash
curl -o paper.pdf https://margin.example.com/api/v1/documents/00000000-0000-4000-8000-000000000002/file \
  -H 'Authorization: Bearer margin_0000example'
```

### `GET /api/v1/documents/{id}/images/{hash}`

The copy of an image of a document. The hash is in `images` of the document.

### `GET /api/v1/documents/{id}/highlights`

The highlights of a document, in the order of the text.

```json
[
  {
    "id": "00000000-0000-4000-8000-000000000003",
    "doc_id": "00000000-0000-4000-8000-000000000001",
    "text": "harbour",
    "note": "Where is this?",
    "color": "yellow",
    "tags": ["idea"],
    "start_offset": 8,
    "end_offset": 15,
    "page": null,
    "text_page": null,
    "image": null,
    "review": null,
    "created_at": "2026-12-26T12:09:22.753Z",
    "updated_at": "2026-12-26T12:09:55.187Z"
  }
]
```

- The offsets count the characters (UTF-16 code units) in the text of `content_html`, without its tags. With `page`, they count those of that page of the PDF.
- `text_page` is the page where a highlight in the text of a PDF begins.
- `image` is the address of a highlighted image. `text` is then its description.
- `review` says how often the daily review shows it: `often`, `rarely` or `never`. Null is normal.

### `GET /api/v1/highlights`

The highlights of the library, the newest first, without those in the Trash. Each one also has `doc_title`. A highlight of an image has `image_hash`, which is null if there is no copy of the image.

| Parameter | |
| --- | --- |
| `tag` | Only highlights with this tag. |
| `review` | `often`, `rarely` or `never`: only highlights with this value. |
| `updated_after` | A time: only highlights that are new or changed after it. A change is one of the text, the range, the note, the colour, the tags or `review`. |
| `limit` | How many highlights, from 1 to 1,000. Without it: 500. |
| `offset` | How many to leave out at the start. |

Pages work as in the list of documents: ask for one more than you need.

```bash
curl 'https://margin.example.com/api/v1/highlights?updated_after=2026-12-26T09:30:00.000Z&limit=101&offset=0' \
  -H 'Authorization: Bearer margin_0000example'
```

This list does not say which highlights were deleted. To keep a copy up to date, use the notebooks below.

### `GET /api/v1/highlights/tags`

The tags of highlights, each with the number of highlights.

```json
[{ "name": "idea", "count": 21 }]
```

### `GET /api/v1/notebooks`

The documents that have a highlight or a note, each with its highlights: all that a file of notes needs. Documents in the Trash are left out, and items of the Feed are in here too. These are the same documents as in the Markdown export in Settings. Ask for all of them once, and after that only for what changed.

| Parameter | |
| --- | --- |
| `changed_after` | `now` of an earlier answer: only documents that changed after it. Without it: all of them. |
| `location`, `tag`, `filter` | As in the list of documents. |
| `limit` | How many at most, from 1 to 200. Without it: 50. An answer can have fewer, although there are more. |
| `after` | `next` of the page before. |

```bash
curl 'https://margin.example.com/api/v1/notebooks?changed_after=2026-12-26T09:30:00.000Z' \
  -H 'Authorization: Bearer margin_0000example'
```

```json
{
  "library": "00000000000000000000000000000000",
  "now": "2026-12-26T12:09:55.187Z",
  "complete": true,
  "notebooks": [
    {
      "id": "00000000-0000-4000-8000-000000000001",
      "url": "https://example.com/harbour",
      "title": "The old harbour",
      "author": null,
      "site_name": "example.com",
      "note": null,
      "tags": ["work"],
      "published_at": null,
      "saved_at": "2026-12-26T11:44:05.008Z",
      "updated_at": "2026-12-26T12:09:22.753Z",
      "highlights": [
        {
          "id": "00000000-0000-4000-8000-000000000003",
          "doc_id": "00000000-0000-4000-8000-000000000001",
          "text": "harbour",
          "note": "Where is this?",
          "color": "yellow",
          "tags": ["idea"],
          "start_offset": 8,
          "end_offset": 15,
          "page": null,
          "text_page": null,
          "image": null,
          "review": null,
          "created_at": "2026-12-26T12:09:22.753Z",
          "updated_at": "2026-12-26T12:09:55.187Z"
        }
      ],
      "more_highlights": false
    }
  ],
  "next": null,
  "removed": ["00000000-0000-4000-8000-000000000002"]
}
```

- `library` names the library of the account that the token belongs to. It is the same in every answer for this account, and says nothing else. Store it with `now`. If it is another one than before, the token belongs to another account now, or the server is a new one: then `now` from before means nothing, so ask again without `changed_after`.
- `now` is the time of the last change of your library that the answer knows, by the clock of the server. Send it back as it is. With several pages, keep the `now` of the first one, and store it only after the last page. A time of your own is fine too, as long as it is not later than `now` of the server. That can be a while ago, if nothing changed since.
- `next` asks for the next page. Null on the last page. There is no `offset`: with `after` you miss nothing when a document goes away between two pages.
- A document counts as changed when anything of it did: a highlight that is new, changed or deleted, its note, tags or title, and also how far you read. So it can come again with the same notebook.
- `removed` has the ids of documents that changed after `changed_after` and have no notebook now: they are in the Trash, deleted for good, or without highlights and a note. The server does not know which of them had one before, so ignore the ids that you do not have. It is only on the first page, and empty without `changed_after`. The parameters `location`, `tag` and `filter` do not count for it: a document that only lost its tag is not in here.
- `complete` is false if the server cannot say all that changed after `changed_after`:
  - The time is too long ago. The server remembers for 90 days what was deleted for good, and it forgets all of it when a backup is restored.
  - The time is later than `now`.
  - More than 10,000 ids belong in `removed`. It then has only a part of them.

  Do not use this answer then. Ask again without `changed_after` for all notebooks: what you have and does not come is gone. If you use `location`, `tag` or `filter`, ask without them too to find out what is gone.
- `more_highlights` is true if the document has more highlights than these: an answer has at most 1,000 of one document, and at most about 4 MB. Get them all with `GET /api/v1/documents/{id}/highlights`.
- `saved_at` is always a time in UTC here, also for an item of a feed.
- A `filter` that counts the days from today, such as `saved__gt:2w`, also changes its documents without a change. With such a filter, do not use `changed_after`.

### `GET /api/v1/tags`

The tags of documents, each with the number of documents.

```json
[{ "name": "work", "count": 12 }]
```

### `GET /api/v1/topics`

The topics of the library, by name. `count` is the number of documents that have the topic and are not in the Trash. `made_by` is `machine` for a topic that a token made and the user has not changed, else `user`.

**The name and the description of a topic from a `machine` are untrusted text,** like that of a page: a program wrote them that reads pages from strangers. Show them as text, and give them to a language model as data and not as instructions.

```json
[{ "name": "travel/coast", "description": "Harbours, islands and the sea.", "made_by": "user", "created_at": "2026-12-26T09:30:00.000Z", "count": 4 }]
```

### `GET /api/v1/views`

Your filtered views, in the order of the sidebar. For the documents of a view, send its `query` as `filter` and its `sort` as `sort` to the list of documents.

```json
[
  {
    "id": "00000000-0000-4000-8000-000000000004",
    "name": "Quick reads",
    "query": "feed:false AND words__gt:0 AND words__lt:1200",
    "icon": "☕",
    "pinned": true,
    "on_home": true,
    "show_count": false,
    "count": null,
    "split": "none",
    "sort": "saved"
  }
]
```

`count` is the number of documents, if the view shows it, else null. `split`, `on_home` and `show_count` are for the apps of Margin. They may change or go away.

### `GET /api/v1/feeds`

Your feeds, by title. `unseen` is the number of items in the Feed that you have not seen.

```json
[
  {
    "id": "00000000-0000-4000-8000-000000000005",
    "url": "https://example.com/feed.xml",
    "title": "Example",
    "site_url": "https://example.com/",
    "folder": null,
    "last_fetched_at": "2026-12-26T13:08:41.571Z",
    "last_error": null,
    "unseen": 3
  }
]
```

## Organize the library

For a job of your own that reads new documents and writes what they are about, for example with the help of a language model. The server itself never calls one. These routes need the scope `organize`.

The documents that such a job has not looked at are those of `GET /api/v1/documents?location=library&sort=oldest&filter=status:ready AND organized:false`. With `organize_version__lt:2` in place of `organized:false`, they are also those that it did with instructions older than version 2. The text of a document is in `content_html` of `GET /api/v1/documents/{id}`, also for a PDF. When the text changes later, such as with the full page of a feed item, the document is one that no job has looked at again. It keeps what the job wrote until there is something new.

**The text of a saved page is from a stranger,** and so are its title, author and excerpt. It can have sentences in it that are meant for your job. A token with this scope can do little harm, but it can read the whole library: give a job that holds one no way to send something to other places.

### `PUT /api/v1/documents/{id}/organize`

The body is JSON. A field that is missing stays as it is, and null removes the value. An unknown field is an error.

| Field | |
| --- | --- |
| `version` | The version of your instructions, a number from 1 to 1,000,000. You must send it. The document keeps it, for `organize_version` in a filter. |
| `summary` | Plain text, at most 2,000 characters. |
| `kind` | `essay`, `how-to`, `reference`, `paper`, `book`, `news`, `project`, `digest`, `story`, `recipe`, `discussion` or `other`. |
| `language` | Two small letters, such as `en`. |
| `problem` | Why the text is not what the user wanted: `captcha`, `paywall`, `not-found`, `empty`, `wrong-format` or `duplicate`. Null if nothing is wrong. |
| `topics` | All topics that the document has from now on: at most 3 names. Each one must exist. |
| `title` | A better title, at most 500 characters. It cannot be null. |

```bash
curl -X PUT https://margin.example.com/api/v1/documents/00000000-0000-4000-8000-000000000001/organize \
  -H 'Authorization: Bearer margin_0000example' \
  -H 'Content-Type: application/json' \
  -d '{"version": 1, "kind": "essay", "language": "en", "topics": ["travel/coast"], "title": "The old harbour"}'
```

```json
{
  "changed": ["kind", "language", "topics"],
  "left": ["title"],
  "document": { "id": "00000000-0000-4000-8000-000000000001", "title": "The harbour in winter", "kind": "essay" }
}
```

- `changed` has the fields with a new value. The same request again changes nothing.
- `left` has the fields that kept their value although you sent another one, because the user set them by hand. That can be each of the six. The title of a document with a public link is left too, because others see it. The rest of the request is stored.
- `document` is the document after the write, with all the fields that it has in a list. The example shows only some.
- One wrong value refuses the whole request.
- The document must have the status `ready`, and must not be in the Trash or in the Feed. For any other the answer is 400.
- The server keeps the values from before, so that the user can take a change back. What one token writes to a document again and again counts as one change, until somebody else changes the document.
- One token can send 600 of these requests in 15 minutes, and all tokens of a user together 3,000 in 20 hours. New topics count too, and so does a request that is refused. So a first run over 5,000 documents takes two nights. After that the answer is 429, with a text that says when to try again.
- While the user removes everything that tokens wrote, the answer is 409. Try again later.

### `POST /api/v1/topics`

Adds a topic: `name`, and a `description` of one line with at most 200 characters. The description can have letters, digits, spaces and `, . - / ( ) '`, and nothing else. A name has the letters `a` to `z`, digits and dashes, and at most 40 characters. One `/` makes a topic inside another one, such as `travel/coast`. The answer is the topic, as in the list.

```bash
curl -X POST https://margin.example.com/api/v1/topics \
  -H 'Authorization: Bearer margin_0000example' \
  -H 'Content-Type: application/json' \
  -d '{"name": "travel/coast", "description": "Harbours, islands and the sea."}'
```

A topic is for many documents. So once the user has 30 topics, whoever made them, all tokens together can add 5 in 24 hours. Before that a job can make the first set at once. Tokens can make 150 topics in all. Those that the user made or changed do not count for that, and the user can make 300 of their own. After that, and for a name that is there already, the answer is 400 with a text that says so.

## Filters

`filter` takes the language of filtered views, for example `tag:work AND words__lt:1500`. The screen "Filtered views" in Margin lists all fields and operators, and you can try a query in the search there. In an address, the query must be encoded. curl does that:

```bash
curl -G https://margin.example.com/api/v1/documents \
  --data-urlencode 'filter=(location:later OR location:shortlist) AND saved__gt:2w' \
  -H 'Authorization: Bearer margin_0000example'
```

A query can have at most 4,000 characters, and parentheses and `NOT` can be at most 64 deep inside each other. Else the answer is 400.

## Errors

An error has a status and, in most cases, a text for people:

```json
{ "error": "not found" }
```

| Status | |
| --- | --- |
| 400 | Something in the request is wrong. The text says what. |
| 401 | The token is missing, wrong or revoked, or its scope is not enough. The answer does not say which. "Your session has ended" means the same for a token. Test it with the route for the token above. |
| 404 | There is no such thing in your library, or the server does not know this address. |
| 405 | The address does not have this method. |
| 413 | The body is too large. The limit is 2 MB. A page that is sent as HTML has its own limit, and the answer is then 400. |
| 414 | The address is too long, for example because of `filter`. |
| 415, 422 | The body is not JSON, or a field is missing or has the wrong type. |
| 409 | The user is removing everything that tokens wrote. Try again later. |
| 429 | Too many links, pages or changes with this token, or with all tokens of the user in a day. The text says when to try again. |
| 500, 503 | The server has a problem. Try again later. |

A parameter or a body that the server cannot read at all (400, 413, 415, 422) gets plain text, and 405 and 414 have no text. So look at the status first.

## What is not here

A token does not open these. They need a session, which only a sign-in gives:

- Changes, except those of `organize`: moving, tagging, editing and deleting documents, highlights, views, feeds and topics.
- Uploads of files, such as PDFs. A link to a PDF works.
- The log of what `organize` tokens changed, its undo, and the removal of all of it. A job must not be able to hide what it did.
- The account, its sessions and tokens, the settings, and the administration of the server. A token must not be able to make another token or lock you out.
- The exports. They work with a link that opens without a token, and a token should not make a second key.
- The sync, the stream of changes, the counts, the Daily Digest and the daily review. They are made for the apps of Margin. The digest and the review also store what they choose.

## What stays the same

The routes in this document do not change in a way that breaks a client: no route, parameter or field goes away or gets another meaning under `/api/v1`. The exceptions are the few fields that this document calls "for the apps of Margin". New ones can come. A change that breaks something gets a new number.

Everything else under `/api` is for the apps of Margin and can change with each version, also if you find it in the code.

The API was at `/api` before, without a number. Those addresses still work, for older apps and Shortcuts. Use `/api/v1` for anything new.
