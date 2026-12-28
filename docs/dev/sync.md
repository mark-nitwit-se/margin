# Sync and push

Covers the number that each change gets, the turn of a user, new columns and tables that clients need, and the stream that tells clients of a change. These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `server/src/sync.rs` | What changed since a number (`GET /api/sync`), and the content of many documents for a local copy |
| `server/src/sync_tests.rs` | Which statement gives which row a new number, and a client that must end with what the lists say |
| `server/src/events.rs` | `GET /api/events`: tells the clients of a user that something changed, and the connection that hears it from the database |

## Rules

- **Sync.** Each user has a counter (`sync_state`). Triggers in `0015_sync.sql` give each changed row the next number in `rev`, so no code sets it. `content_rev` of a document changes only when what the reader shows is new. A transaction that changes the library of a user starts with `db::change(&state, &user)`, not `state.db.begin()`: it waits for the turn of the user and then locks the counter before any row, or two requests can stop each other. Never call it while you hold a connection or another change: the first takes the connections of all users, the second waits for ever. Keep such a transaction short, and store much in parts, as `store_import` does. A job uses `jobs::change`, which gives up after a second and puts the job back, so that one user does not hold up the worker, or `jobs::change_with_result` (10 seconds) when it has something from the web or from slow work in its hand. Without a turn both give `JobError::GaveWay`: hand it on with `?`, and never make a `Retry` of it, or a busy user uses up the attempts. A failure that is tried again, and the end of a job, change only `jobs` and need no turn. The exceptions are `import-sqlite` and `restart-sync`, processes of their own: they take `db::lock_counter` first in their own transaction.
  - A new column of a synced table goes in the trigger of that table, or in the list of columns that do not count in `sync_tests.rs`. Leave out what no client shows and what the server writes by itself all the time (`last_fetched_at`, `url_key`, `file_path`).
  - A new table of a user that clients need gets `user_id` and `rev`, the triggers for insert and update, one for delete that writes `sync_deleted`, and a part in `sync.rs`. A table that only adds to a document touches the document (`sync_touch_documents`).
  - A row that is deleted for good must leave a row in `sync_deleted`, which stays for 90 days. Highlights that go with their document do not.
- **Push.** `sync_next` sends a `NOTIFY` for each transaction and user, so a change needs no code for it. What changes a counter without `sync_next` sends it itself (see `restart_user`). `events.rs` tells the streams of that user, and a client answers `changed` with a normal round. Never put anything of the library in a stream. A stream is only a hint: every client must also work without one (polling every 30 seconds), and nothing about being offline follows from a stream that breaks. A handler that ends sessions calls `state.live.recheck(&user)` after its commit. In the UI one tab has the stream (the lock `…:push`, or a lease in the copy where the browser has no locks) and tells the others over the channel of the copy. What the server told is open until a pull that started later has worked (`asked` in `schedule.ts`): no rule may skip or replace a round before that. A change to the times or the reasons of rounds goes in `schedule.ts` with a test. A change elsewhere loads the lists through `reloads.ask()`, never with `loadDocs` directly.
