//! What a client asks for to keep a local copy: the changes since a number, and the content of documents.
//!
//! Each user has a counter (`sync_state.rev`), and each change takes the next number. The triggers of `0015_sync.sql` do
//! that, not this code. A number becomes visible only after all numbers below it, so a client that has everything up to
//! `upto` misses nothing when it asks for what came after that.
//!
//! One sync can have many pages. The first page fixes `upto`, and `next` carries it to the others. A row that changes
//! between two pages gets a higher number: it can be missing in the pages that are left, and it comes in the next sync.
//!
//! The rules for a client:
//! - Apply `deleted` before the rows of the same page. A deleted document means "drop every highlight with this `doc_id`",
//!   also when the client never had the document. A deleted feed leaves the `feed_id` of its documents to the changes of
//!   these documents.
//! - A highlight can come before its document: if the document changed between two pages, it comes in the next sync. Keep
//!   the highlight, and do not show it until the document is there.
//! - Store `upto` as the new `since` after the last page, not before.
//! - `reset`: forget the local copy and start without `since`.

use crate::auth::{User, UserId};
use crate::documents::{self, Doc};
use crate::error::{ApiResult, AppError};
use crate::highlights::{self, Highlight};
use crate::{db, subscriptions, views, AppState};
use axum::extract::{Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, PgPool, Postgres, Row, Transaction};
use std::collections::BTreeMap;

/// The most rows in one page, of all kinds together.
const MAX_ROWS: i64 = 1000;
/// The most documents in one request for content.
const MAX_IDS: usize = 100;
/// The most text in one answer with content, in bytes. A document that is larger comes alone.
const MAX_CONTENT: i64 = 4 * 1024 * 1024;
/// How long a deletion is remembered. A client that was away for longer starts again.
const REMEMBER_DAYS: i32 = 90;

/// The parts of a sync, in the order in which they come. Deletions are first, so that a row that was added again after its
/// deletion stays. A feed comes before its documents, and a document before its highlights.
#[derive(Clone, Copy, PartialEq)]
enum Part {
    Deleted,
    Settings,
    Feeds,
    Views,
    Documents,
    Highlights,
}

const PARTS: [Part; 6] = [Part::Deleted, Part::Settings, Part::Feeds, Part::Views, Part::Documents, Part::Highlights];

/// A place between two rows. Many rows can have the same number (a bulk action), so the id is part of it.
struct Place {
    /// An index in `PARTS`.
    part: usize,
    rev: i64,
    /// Of a deletion: the kind and the id, as `kind:id`.
    id: String,
}

/// The rest of a sync, which a client gets as `next` and sends back as it is. Nothing in it is secret, and one that somebody
/// made up only gives other rows of the same user.
struct Rest {
    since: Option<i64>,
    upto: i64,
    from: Place,
}

impl Rest {
    fn parse(text: &str) -> Option<Rest> {
        let mut parts = text.splitn(5, '.');
        let since = match parts.next()? {
            "" => None,
            since => Some(since.parse().ok()?),
        };
        let upto = parts.next()?.parse().ok()?;
        let part = parts.next()?.parse().ok().filter(|p| *p < PARTS.len())?;
        Some(Rest { since, upto, from: Place { part, rev: parts.next()?.parse().ok()?, id: db::clean(parts.next()?) } })
    }

    fn text(&self) -> String {
        let (since, from) = (self.since.map(|s| s.to_string()).unwrap_or_default(), &self.from);
        format!("{since}.{}.{}.{}.{}", self.upto, from.part, from.rev, from.id)
    }
}

#[derive(Deserialize)]
pub struct SyncParams {
    /// The client has everything up to this number. Without it, the answer has the whole library.
    since: Option<i64>,
    /// `next` of the page before. `since` does not count then.
    next: Option<String>,
    /// At most `MAX_ROWS`, which is also the default.
    limit: Option<i64>,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Answer {
    Reset { reset: bool },
    Page(Box<Page>),
}

#[derive(Serialize, Default)]
pub struct Page {
    /// Always false.
    reset: bool,
    upto: i64,
    /// Asks for the next page. Null on the last page.
    next: Option<String>,
    /// The ids by the name of the table: documents, highlights, feeds, views.
    deleted: BTreeMap<String, Vec<String>>,
    /// Null if they did not change.
    settings: Option<Value>,
    feeds: Vec<Value>,
    views: Vec<Value>,
    documents: Vec<Doc>,
    highlights: Vec<Highlight>,
}

/// The last number of a user, and the highest number of a deletion that is forgotten.
pub async fn state_of(conn: impl sqlx::PgExecutor<'_>, user: &UserId) -> sqlx::Result<(i64, i64)> {
    let state = sqlx::query_as("SELECT rev, pruned_rev FROM sync_state WHERE user_id = $1").bind(user).fetch_optional(conn).await?;
    // Nothing was ever there for this user.
    Ok(state.unwrap_or((0, 0)))
}

/// A transaction that sees the library as it is now until the end, also when it changes in the meantime.
pub async fn snapshot(pool: &PgPool) -> sqlx::Result<Transaction<'static, Postgres>> {
    pool.begin_with("BEGIN ISOLATION LEVEL REPEATABLE READ READ ONLY").await
}

pub async fn sync(State(state): State<AppState>, user: User, Query(p): Query<SyncParams>) -> ApiResult<Json<Answer>> {
    let rest =
        p.next.as_deref().map(|n| Rest::parse(n).ok_or_else(|| AppError::bad_request("This is not a page of a sync."))).transpose()?;
    let since = rest.as_ref().map_or(p.since, |r| r.since);
    // Clients ask often, and most of the time there is nothing. That takes this one query.
    if rest.is_none() && since.is_some() {
        let (rev, _) = state_of(&state.db, &user.id).await?;
        if since == Some(rev) {
            return Ok(Json(Answer::Page(Box::new(Page { upto: rev, ..Page::default() }))));
        }
    }
    let mut tx = snapshot(&state.db).await?;
    let (rev, pruned_rev) = state_of(&mut *tx, &user.id).await?;
    let upto = rest.as_ref().map_or(rev, |r| r.upto);
    // A number that this server never gave out comes from a different database. The check of the deletions is made for each
    // page, because they can go away between two pages.
    if since.is_some_and(|since| since > rev || since < pruned_rev) || upto > rev {
        return Ok(Json(Answer::Reset { reset: true }));
    }
    // Rows from before there were numbers have 0. No id is empty, so this place is before the first row.
    let rest = rest.unwrap_or(Rest { since, upto, from: start_of(0, since) });
    let limit = p.limit.unwrap_or(MAX_ROWS).clamp(1, MAX_ROWS);
    Ok(Json(Answer::Page(Box::new(read_page(&mut tx, &user.id, rest, limit as usize).await?))))
}

/// The place before the first row of a part that is new for the client.
fn start_of(part: usize, since: Option<i64>) -> Place {
    Place { part, rev: since.map_or(0, |s| s.saturating_add(1)), id: String::new() }
}

async fn read_page(conn: &mut PgConnection, user: &UserId, mut rest: Rest, limit: usize) -> sqlx::Result<Page> {
    let mut page = Page { upto: rest.upto, ..Page::default() };
    let mut room = limit;
    loop {
        let part = PARTS[rest.from.part];
        // A client without a copy has nothing to delete.
        if part != Part::Deleted || rest.since.is_some() {
            // One more than there is room for says if there is another page.
            let mut rows = read_part(conn, user, part, &rest.from, rest.upto, room as i64 + 1).await?;
            let more = rows.len() > room;
            rows.truncate(room);
            room -= rows.len();
            page.add(part, &rows)?;
            if more {
                if let Some(last) = rows.last() {
                    rest.from = Place { part: rest.from.part, rev: last.try_get("rev")?, id: last.try_get("id")? };
                }
                page.next = Some(rest.text());
                return Ok(page);
            }
        }
        if rest.from.part + 1 == PARTS.len() {
            return Ok(page);
        }
        rest.from = start_of(rest.from.part + 1, rest.since);
    }
}

/// The rows of one part after `place`, in the order of `rev` and `id`. Each row has these two.
async fn read_part(conn: &mut PgConnection, user: &UserId, part: Part, place: &Place, upto: i64, limit: i64) -> sqlx::Result<Vec<PgRow>> {
    let changed =
        |t: &str| format!("WHERE {t}.user_id = $1 AND {t}.rev <= $2 AND ({t}.rev, {t}.id) > ($3, $4) ORDER BY {t}.rev, {t}.id LIMIT $5");
    let sql = match part {
        // With the name of the table, `id` is the column. Without it, ORDER BY takes the `id` of the answer.
        Part::Deleted => "SELECT x.rev, x.kind || ':' || x.id AS id FROM sync_deleted x
             WHERE x.user_id = $1 AND x.rev <= $2 AND (x.rev, x.kind, x.id) > ($3, split_part($4, ':', 1), substr($4, strpos($4, ':') + 1))
             ORDER BY x.rev, x.kind, x.id LIMIT $5"
            .to_string(),
        Part::Settings => "SELECT rev, key AS id, value FROM user_settings
             WHERE user_id = $1 AND key = 'client' AND rev <= $2 AND (rev, key) > ($3, $4) LIMIT $5"
            .to_string(),
        Part::Feeds => format!("{} {}", subscriptions::SELECT_FEED, changed("f")),
        Part::Views => format!("{} {}", views::SELECT_VIEW, changed("v")),
        Part::Documents => format!("{} {}", documents::SELECT_DOC, changed("d")),
        Part::Highlights => format!("{} {}", highlights::SELECT_HL, changed("h")),
    };
    sqlx::query(AssertSqlSafe(sql)).bind(user).bind(upto).bind(place.rev).bind(&place.id).bind(limit).fetch_all(conn).await
}

impl Page {
    fn add(&mut self, part: Part, rows: &[PgRow]) -> sqlx::Result<()> {
        for r in rows {
            match part {
                Part::Deleted => {
                    let key: String = r.try_get("id")?;
                    if let Some((kind, id)) = key.split_once(':') {
                        self.deleted.entry(kind.into()).or_default().push(id.into());
                    }
                }
                Part::Settings => self.settings = Some(r.try_get("value")?),
                // Without the numbers that depend on documents (`unseen` and `count`): a client counts its own copy. With
                // what it needs to put them in the order of the lists.
                Part::Feeds => {
                    let mut feed = subscriptions::feed_json(r)?;
                    feed["created_at"] = json!(db::time(r, "created_at")?);
                    self.feeds.push(feed);
                }
                Part::Views => {
                    let mut view = views::view_json(r)?;
                    view["position"] = json!(r.try_get::<i64, _>("position")?);
                    view["created_at"] = json!(db::time(r, "created_at")?);
                    self.views.push(view);
                }
                Part::Documents => self.documents.push(documents::row_to_doc(r)?),
                Part::Highlights => self.highlights.push(highlights::row_to_highlight(r)?),
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- content

#[derive(Deserialize)]
pub struct ContentBody {
    ids: Vec<String>,
    /// Some of `ids`, whose text the client has no room for. It gets everything else of them.
    #[serde(default)]
    without_text: Vec<String>,
}

#[derive(Serialize)]
pub struct Content {
    documents: Vec<DocContent>,
    /// The ids that did not fit in this answer. Ask for them again.
    rest: Vec<String>,
}

/// What the reader shows of a document.
#[derive(Serialize)]
struct DocContent {
    id: String,
    /// The number of this content. The copy is current while the document has the same one.
    content_rev: i64,
    /// As in the document. A client can have a newer text than its row and its highlights, and this says if they still belong together.
    replaced_rev: Option<i64>,
    content_html: String,
    images: Vec<documents::DocImage>,
    /// Which text this is, as in the document: `done` is the full article of a feed item.
    full_text: Option<String>,
    /// Of a PDF: if `content_html` has its text, as in the document.
    pdf_text: Option<String>,
    /// Of a PDF. The file itself is at `/api/documents/{id}/file`.
    file: Option<DocFile>,
}

#[derive(Serialize)]
struct DocFile {
    /// In bytes, if it is known.
    size: Option<i64>,
    /// Says if a copy that the client has is still this file: `content_rev` also changes without a new file. Null for an old file
    /// that is not in the store yet. It opens nothing: a client asks for the file of a document, never for a hash.
    hash: Option<String>,
}

/// The content of several documents, for a client that fills its local copy. It does not count as opening them. An id that
/// is not in the library of the user is left out, whatever the reason is.
pub async fn content(State(state): State<AppState>, user: User, Json(body): Json<ContentBody>) -> ApiResult<Json<Content>> {
    if body.ids.len() > MAX_IDS {
        return Err(AppError::bad_request(format!("Ask for at most {MAX_IDS} documents at a time.")));
    }
    let ids: Vec<String> = body.ids.into_iter().map(db::clean).collect();
    let without: Vec<String> = body.without_text.into_iter().take(MAX_IDS).map(db::clean).collect();
    // The number, the text and the images belong together, so they all come from the same moment.
    let mut tx = snapshot(&state.db).await?;
    let sizes: Vec<(String, i64)> = sqlx::query_as(
        "SELECT id, CASE WHEN id = ANY ($3) THEN 0 ELSE octet_length(content_html)::bigint END FROM documents WHERE id = ANY ($1) AND user_id = $2 ORDER BY array_position($1, id)",
    )
    .bind(&ids)
    .bind(&user.id)
    .bind(&without)
    .fetch_all(&mut *tx)
    .await?;
    let mut total = 0;
    let fits = sizes.iter().take_while(|(_, size)| {
        let first = total == 0;
        total += size;
        first || total <= MAX_CONTENT
    });
    let fits = fits.count();
    let mut ids: Vec<String> = sizes.into_iter().map(|(id, _)| id).collect();
    let rest = ids.split_off(fits);

    let mut images: BTreeMap<String, Vec<documents::DocImage>> = BTreeMap::new();
    let rows = sqlx::query(
        "SELECT i.doc_id, i.url, i.hash, b.size FROM document_images i JOIN blobs b ON b.hash = i.hash
         WHERE i.doc_id = ANY ($1) AND i.user_id = $2 ORDER BY i.doc_id, i.url",
    )
    .bind(&ids)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    for r in rows {
        images.entry(r.try_get("doc_id")?).or_default().push(documents::DocImage {
            url: r.try_get("url")?,
            hash: r.try_get("hash")?,
            size: r.try_get("size")?,
        });
    }
    let rows = sqlx::query(
        "SELECT id, content_rev, replaced_rev, CASE WHEN id = ANY ($3) THEN '' ELSE content_html END AS content_html, full_text, pdf_text, file_size, file_hash, category = 'pdf' AND (file_hash IS NOT NULL OR file_path IS NOT NULL) AS has_file
         FROM documents WHERE id = ANY ($1) AND user_id = $2 ORDER BY array_position($1, id)",
    )
    .bind(&ids)
    .bind(&user.id)
    .bind(&without)
    .fetch_all(&mut *tx)
    .await?;
    let mut documents = vec![];
    for r in rows {
        let id: String = r.try_get("id")?;
        documents.push(DocContent {
            images: images.remove(&id).unwrap_or_default(),
            id,
            content_rev: r.try_get("content_rev")?,
            replaced_rev: r.try_get("replaced_rev")?,
            content_html: r.try_get("content_html")?,
            full_text: r.try_get("full_text")?,
            pdf_text: r.try_get("pdf_text")?,
            file: if r.try_get("has_file")? {
                Some(DocFile { size: r.try_get("file_size")?, hash: r.try_get("file_hash")? })
            } else {
                None
            },
        });
    }
    Ok(Json(Content { documents, rest }))
}

// ---------------------------------------------------------------- upkeep

/// Forgets deletions that are older than `REMEMBER_DAYS`. Returns how many.
pub async fn prune(state: &AppState) -> sqlx::Result<u64> {
    let users: Vec<UserId> =
        sqlx::query_scalar("SELECT DISTINCT user_id FROM sync_deleted WHERE deleted_at < now() - make_interval(days => $1)")
            .bind(REMEMBER_DAYS)
            .fetch_all(&state.db)
            .await?;
    let mut total = 0;
    for user in users {
        let mut tx = db::change(state, &user).await?;
        let gone: Vec<i64> = sqlx::query_scalar(
            "DELETE FROM sync_deleted WHERE user_id = $1 AND deleted_at < now() - make_interval(days => $2) RETURNING rev",
        )
        .bind(&user)
        .bind(REMEMBER_DAYS)
        .fetch_all(&mut *tx)
        .await?;
        sqlx::query("UPDATE sync_state SET pruned_rev = greatest(pruned_rev, $1) WHERE user_id = $2")
            .bind(gone.iter().max())
            .bind(&user)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        total += gone.len() as u64;
    }
    Ok(total)
}

/// Makes every client start again if this database is a copy, which is what a restored backup is. Its counters are those of
/// the backup: the numbers after them were given out once already, for changes that are gone now, and clients have seen
/// them. The time in milliseconds is higher than any number from before. Call this when the server starts.
/// The note is written last, so a start that breaks off in between does it again.
pub async fn notice_a_copy(pool: &PgPool) -> sqlx::Result<()> {
    // A restore makes a new database, which has another number. The id of the PostgreSQL installation tells two machines
    // apart, if this role may read it. That is a query of its own: PostgreSQL checks the right even in a CASE that skips it.
    let mut this: String =
        sqlx::query_scalar("SELECT oid::text FROM pg_database WHERE datname = current_database()").fetch_one(pool).await?;
    if sqlx::query_scalar("SELECT has_function_privilege('pg_control_system()', 'execute')").fetch_one(pool).await? {
        let machine: String = sqlx::query_scalar("SELECT system_identifier::text FROM pg_control_system()").fetch_one(pool).await?;
        this = format!("{machine}/{this}");
    }
    let this = json!(this);
    let known: Option<Value> = sqlx::query_scalar("SELECT value FROM settings WHERE key = 'sync_database'").fetch_optional(pool).await?;
    if known.as_ref() == Some(&this) {
        return Ok(());
    }
    if known.is_some() {
        tracing::info!("this database is a copy or a restored backup: clients get their library again");
        restart(pool).await?;
    }
    db::set_setting(&mut *pool.acquire().await?, "sync_database", &this).await
}

/// How often `restart` tries again for a user whose counter somebody holds. Each attempt waits up to the lock timeout.
const RESTART_TRIES: u32 = 12;

/// Makes every client start again. Returns the number of users. Each user has a transaction of their own, so nobody waits
/// for the change of somebody else. The counter is locked before it is read: a change that ends in the meantime can have
/// taken it further, and it must never go back below the numbers of the rows.
async fn restart(pool: &PgPool) -> sqlx::Result<usize> {
    let users: Vec<UserId> = sqlx::query_scalar("SELECT user_id FROM sync_state ORDER BY user_id").fetch_all(pool).await?;
    for user in &users {
        let mut tries = 1;
        while let Err(e) = restart_user(pool, user).await {
            if !db::waited_too_long(&e) || tries == RESTART_TRIES {
                return Err(e);
            }
            tries += 1;
        }
    }
    Ok(users.len())
}

async fn restart_user(pool: &PgPool, user: &UserId) -> sqlx::Result<()> {
    let mut tx = db::begin(pool).await?;
    db::lock_counter(&mut tx, user).await?;
    let sql = "UPDATE sync_state s SET rev = n.rev, pruned_rev = n.rev
        FROM (SELECT greatest(rev + 1, (extract(epoch FROM clock_timestamp()) * 1000)::bigint) AS rev FROM sync_state WHERE user_id = $1) n WHERE s.user_id = $1";
    sqlx::query(sql).bind(user).execute(&mut *tx).await?;
    // For the clients that listen. This does not go through `sync_next`.
    sqlx::query("SELECT pg_notify('margin_changed', $1)").bind(user).execute(&mut *tx).await?;
    tx.commit().await
}

/// `margin-server restart-sync`, for a database that was put back in its own place: `notice_a_copy` cannot see that. The
/// server can run at the same time.
pub async fn restart_cli(pool: &PgPool) -> anyhow::Result<String> {
    let users = restart(pool).await.map_err(|e| anyhow::Error::from(e).context("Not every device starts again. Run this again"))?;
    Ok(format!("Every device gets its library again at its next sync ({users} {}).", if users == 1 { "user" } else { "users" }))
}
