# The background jobs

Covers the queue, its one worker, priorities, attempts, and what a new kind of job needs. The turn that a job takes to change a library is in [sync.md](sync.md). These are rules, not background.

## Files

| Path | What it is |
| --- | --- |
| `server/src/jobs/mod.rs` | The background jobs: their priorities, `Job`, and the turn of a job to change a library (`change`). Other modules use only `jobs::…`, never a file in the folder. |
| `server/src/jobs/kind.rs` | `JobKind`: the kinds of jobs, what a last failure and a hard stop mean for each, and the payloads |
| `server/src/jobs/error.rs` | `JobError`: how a job ends if it does not do its work |
| `server/src/jobs/queue.rs` | The rows of the queue: what adds a job, takes one, and records how it ended |
| `server/src/jobs/worker.rs` | The one worker, which job runs which code (`run_job`), and what a job that failed for good or stopped the server leaves behind |
| `server/src/jobs/article.rs` | `fetch_article`, and `read_html` for a page that a client sent |
| `server/src/refetch.rs` | `fetch_again`: the page of an article once more, as a version that waits for the user (see [documents.md](documents.md)) |
| `server/src/jobs/import_content.rs`, `feed.rs` | `import_content` (a document from the ZIP of its import), and `refresh_feed` (the first fetch of an imported feed) |

## Rules

- **Slow work goes through the job queue.** A request handler inserts a placeholder document with status `processing`, calls `jobs::enqueue` for the user in the same transaction, wakes the worker after the commit (`state.jobs.notify_one()`), and returns. One worker runs one job at a time. Do not fetch pages or parse files in a handler. HTML that a client sends (`POST /api/documents/html`) waits in `supplied_html` until its `read_html` job ends. Jobs have a priority: a hand save is 0, its images are 2, imported feeds are 5, imported links are 10, their images are 12, and a lower number runs first. Users take turns inside the same priority. A job that was running when the server stopped without warning runs again, but one that reads a page or a PDF (`JobKind::after_stops`, also one from the ZIP of an import) only until that happened three times (`MOST_STOPS`). Then its document fails with a plain error, a PDF stays readable, and a feed item keeps its text. A new kind is a line in the table of `JobKind` and an answer in each `match` there: one that only adds to a document has `OnFailure::Nothing`, and one that parses something from outside is given up after hard stops. It also needs a row in the test `a_job_of_an_older_version_still_runs`. Names of kinds and keys of payloads never change, because jobs wait in the database during an update. A job of a kind that this version does not know fails, but leaves a document that is ready as it is. A job returns `JobResult`. Use `?` for an error of the database: the log gets the detail, and the user one plain sentence. Never put the text of a `sqlx::Error` in a `JobError`, because it can end in `documents.error`.
