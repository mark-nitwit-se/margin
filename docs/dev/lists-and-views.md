# Lists, views and Home

Covers the lists and their pages, bulk actions, filtered and saved views, Home, and the Daily Digest. These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `server/src/lists.rs` | The lists of documents and the search, the condition that a bulk action shares with them (`list_condition`), the counts and the tags |
| `server/src/bulk.rs` | `POST /api/documents/bulk`: one action on every document of a list, and its undo by ids |
| `server/src/views.rs` | The handlers of filtered views |
| `server/src/filter.rs` | Query language of filtered views, compiled to SQL. `filter_cases.json` has the cases that `filter.ts` is tested with too. |
| `server/src/digest.rs` | The Daily Digest: the rule of the selection, and its route |
| `app/src/lib/listing.ts` | The list on the screen: which list a view asks for, its pages, what a refresh keeps, and where the focus goes. No browser code. |
| `app/src/lib/views.ts` | The saved views: one change at a time, an order or "on Home" that shows at once and goes back if it fails, and an answer from before a change is not used. No browser code. |
| `app/src/lib/home.ts` | The sections of Home: the built-in ones, and their order from the settings and the views. Pure functions. |
| `app/src/lib/drag.svelte.ts` | Moves a row of a list with the mouse (the pinned views in the sidebar) |

## Rules

- **Lists and bulk actions** share one condition, `lists::list_condition`, so a bulk action changes exactly what the list shows. A new parameter of a list that leaves documents out goes in there. A bulk action answers which ids really changed, and the undo sends those ids to the same route.
- **Lists load in pages.** `GET /api/documents` takes `limit` and `offset`, and the client asks for one row more than it shows to know if there are more. Every sort ends with the id, so that the pages fit together: keep that in a new sort. A bulk action ignores both. In the UI, only `Listing` (`listing.ts`) writes the state of the list, through `app.loadDocs`, `app.loadMore` and its other methods. The one exception is `sync.onNote` in `state.svelte.ts`, which puts a sent note in its row. `loaded`, private in `Listing`, says which list `app.docs` is: the view can be another one already. A refresh (`loadDocs(true)`) loads as many rows as there were. A change there needs a test in `listing.test.mjs`.
- **Saved views in the UI** change only through `savedViews` (`Views` in `views.ts`), which sends one change after the other. Every change goes through `savedViews.change`, and one that shows at once needs a way back after an error and a test in `views.test.mjs`.
- **Filtered views** are saved queries (`tag:favorite AND words__lt:1500`). A query has at most 4,000 characters and 64 levels of parentheses and NOT (`LONGEST`, `DEEPEST`, the same in `filter.rs` and `filter.ts`): what calls itself in the parser goes through `nested`, because a full stack ends the server. New fields and operators go in `filter.rs` with a test, and in the reference table in `ViewsScreen.svelte`.
- **Home** is a list of sections: the built-in ones (`BUILT_IN` in `home.ts`) and the views with `on_home`. The setting `home` has the order of the keys and the hidden built-in keys, nothing else. Keys that do not exist are ignored and missing ones get a default place, so a new section needs no migration. Put a view on Home with `app.showOnHome`, not `updateView`.
- **The Daily Digest** is chosen once for each user and day and stored in `digests`, so it stays the same all day. The day comes from the client, because the server does not know the time zone. An empty selection is not stored. Each item says which part chose it (`from`), because its location can change.
