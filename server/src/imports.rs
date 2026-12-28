//! Imports: the handlers, the comparison with the library, and the rows that an import adds. The parsers of the files are in import.rs,
//! and the ZIP with content is in content.rs.

use crate::auth::{User, UserId};
use crate::blobs::remove_files;
use crate::db::time;
use crate::documents::{unknown_location, valid_location};
use crate::error::{ApiResult, AppError};
use crate::subscriptions::{clean_folder, MAX_FOLDER};
use crate::{address, content, db, import, jobs, parser, AppState};
use axum::extract::{Multipart, Path, State};
use axum::http::StatusCode;
use axum::Json;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::collections::{HashMap, HashSet};

/// The links and feeds of a parsed file that are not in Margin yet.
struct ImportPlan {
    /// The number of the last change of the library before the links were compared with it.
    rev: i64,
    parsed: import::Parsed,
    /// Indexes into `parsed.items` of the links to add.
    new_items: Vec<usize>,
    new_feeds: Vec<usize>,
    existing_links: usize,
    existing_feeds: usize,
}

async fn plan_import(conn: &mut PgConnection, user: &UserId, parsed: import::Parsed) -> sqlx::Result<ImportPlan> {
    let urls: Vec<&str> = parsed.items.iter().map(|i| i.url.as_str()).collect();
    let keys: Vec<String> = urls.iter().map(|url| address::key(url)).collect();
    // Before the links are read, so that nothing is missed in between. See `store_links`.
    let rev: Option<i64> =
        sqlx::query_scalar("SELECT rev FROM sync_state WHERE user_id = $1").bind(user).fetch_optional(&mut *conn).await?;
    let known = format!(
        "SELECT u.url FROM unnest($1::text[], $3::text[]) AS u (url, key)
         WHERE EXISTS (SELECT 1 FROM documents d WHERE {} AND d.user_id = $2 AND d.deleted_at IS NULL AND d.location != 'feed')",
        address::same("u.key", "u.url")
    );
    let known: Vec<String> = sqlx::query_scalar(AssertSqlSafe(known)).bind(&urls).bind(user).bind(&keys).fetch_all(&mut *conn).await?;
    let known: HashSet<String> = known.into_iter().collect();
    let new_items: Vec<usize> = (0..parsed.items.len()).filter(|&i| !known.contains(&parsed.items[i].url)).collect();

    let urls: Vec<&str> = parsed.feeds.iter().map(|f| f.url.as_str()).collect();
    let known: Vec<String> =
        sqlx::query_scalar("SELECT url FROM feeds WHERE url = ANY($1) AND user_id = $2").bind(&urls).bind(user).fetch_all(conn).await?;
    let known: HashSet<String> = known.into_iter().collect();
    let new_feeds: Vec<usize> = (0..parsed.feeds.len()).filter(|&i| !known.contains(&parsed.feeds[i].url)).collect();

    let (existing_links, existing_feeds) = (parsed.items.len() - new_items.len(), parsed.feeds.len() - new_feeds.len());
    Ok(ImportPlan { rev: rev.unwrap_or(0), parsed, new_items, new_feeds, existing_links, existing_feeds })
}

/// Where a link goes: the place from the file if the user's library has it, otherwise the chosen location.
fn import_location<'a>(place: import::Place, unread: &'a str, allowed: &[String]) -> &'a str {
    match place.location() {
        Some(loc) if allowed.is_empty() || allowed.iter().any(|a| a == loc) => loc,
        _ => unread,
    }
}

fn plan_summary(plan: &ImportPlan, filename: &str, unread: &str, allowed: &[String]) -> Value {
    let p = &plan.parsed;
    let format = p.format.unwrap_or(import::Format::Csv);
    let sample: Vec<Value> = plan
        .new_items
        .iter()
        .take(5)
        .map(|&i| {
            let it = &p.items[i];
            json!({
                "url": it.url, "title": it.title, "tags": it.tags,
                "location": import_location(it.place, unread, allowed),
                "saved_at": it.saved_at.map(|d| d.to_rfc3339()),
            })
        })
        .collect();
    let sample_feeds: Vec<Value> = plan
        .new_feeds
        .iter()
        .take(5)
        .map(|&i| json!({ "url": p.feeds[i].url, "title": p.feeds[i].title, "folder": p.feeds[i].folder }))
        .collect();
    let archived = plan.new_items.iter().filter(|&&i| import_location(p.items[i].place, unread, allowed) == "archive").count();
    json!({
        "format": format.id(),
        "label": format.label(),
        "filename": filename,
        "links": plan.new_items.len(),
        "archived": archived,
        "feeds": plan.new_feeds.len(),
        "existing_links": plan.existing_links,
        "existing_feeds": plan.existing_feeds,
        "invalid": p.invalid,
        "duplicates": p.duplicates,
        "ignored": p.ignored,
        "sample": sample,
        "sample_feeds": sample_feeds,
    })
}

/// Reads an export of another app. With `dry_run=true` it only says what an import would add. Otherwise it
/// adds the links as placeholders and the feeds as subscriptions, in parts (see `store_import`), and the job queue
/// fetches them with low priority.
///
/// A Readwise Reader export has a second file, `content`: a ZIP with the saved pages and PDFs. It goes to the disk as
/// it arrives, and the jobs of the documents read it later. It is deleted here unless the import keeps it.
pub(crate) async fn import_file(State(state): State<AppState>, user: User, mut multipart: Multipart) -> ApiResult<Json<Value>> {
    let mut file: Option<(String, Vec<u8>)> = None;
    let mut stored: Option<content::StoredZip> = None;
    let mut unread = "inbox".to_string();
    let mut allowed: Vec<String> = vec![];
    let mut dry_run = false;
    // Also for the short fields: a `dry_run` that did not arrive must not become a real import.
    let broken = |e: axum::extract::multipart::MultipartError| AppError::bad_request(e.to_string());
    while let Some(mut field) = multipart.next_field().await.map_err(broken)? {
        match field.name() {
            Some("file") => {
                let name = field.file_name().unwrap_or("import").to_string();
                let mut bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(broken)? {
                    bytes.extend_from_slice(&chunk);
                    if bytes.len() > import::MAX_FILE {
                        if import::starts_like_content(&bytes) {
                            return Err(AppError::bad_request(import::CONTENT_ALONE));
                        }
                        return Err(AppError::bad_request(format!(
                            "This file is too large. Margin imports files up to {} MB.",
                            import::MAX_FILE / (1024 * 1024)
                        )));
                    }
                }
                file = Some((name, bytes));
            }
            // The preview is made from the CSV alone.
            Some("content") if dry_run => while field.chunk().await.map_err(broken)?.is_some() {},
            Some("content") => {
                let mut zip = content::StoredZip::create(&state.data_dir, &user.id).await?;
                while let Some(chunk) = field.chunk().await.map_err(broken)? {
                    zip.write(&chunk).await?;
                }
                zip.finish().await?;
                stored = Some(zip);
            }
            Some("location") => unread = field.text().await.map_err(broken)?.trim().to_string(),
            Some("locations") => {
                allowed = field.text().await.map_err(broken)?.split(',').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()
            }
            Some("dry_run") => dry_run = matches!(field.text().await.map_err(broken)?.trim(), "true" | "1"),
            _ => {}
        }
    }
    let Some((filename, bytes)) = file else { return Err(AppError::bad_request("the request has no file")) };
    if !valid_location(&unread) || unread == "feed" {
        return Err(unknown_location());
    }
    if allowed.iter().any(|l| !valid_location(l)) {
        return Err(unknown_location());
    }
    if bytes.is_empty() {
        return Err(AppError::bad_request("The file is empty."));
    }

    // Parsing is CPU work. It runs off the async threads.
    let name = filename.clone();
    let parsed = tokio::task::spawn_blocking(move || import::parse(&bytes, &name))
        .await
        .map_err(|e| anyhow::anyhow!("the import parser failed: {e}"))?
        .map_err(AppError::bad_request)?;
    let stored = stored.filter(|_| !dry_run);
    let entries = match &stored {
        Some(_) if parsed.format != Some(import::Format::Readwise) => {
            return Err(AppError::bad_request("A ZIP file with content only goes together with the CSV export of Readwise Reader."))
        }
        Some(zip) => {
            let path = zip.path();
            tokio::task::spawn_blocking(move || content::entries(&path))
                .await
                .map_err(|e| anyhow::anyhow!("the ZIP reader failed: {e}"))?
                .map_err(|_| AppError::bad_request("Margin could not open this ZIP file."))?
        }
        None => HashMap::new(),
    };
    if parsed.items.is_empty() && parsed.feeds.is_empty() && parsed.invalid == 0 && parsed.duplicates == 0 && parsed.ignored == 0 {
        return Err(AppError::bad_request("Margin found no links or feeds in this file."));
    }

    // Two at once would both count, and store, the same links. The mark goes away with the guard, however the import ends.
    let alone = match dry_run {
        true => None,
        false => Some(
            state.imports.try_take(&user.id).ok_or_else(|| AppError::bad_request("An import is still running. Wait until it is done."))?,
        ),
    };
    let plan = plan_import(&mut *state.db.acquire().await?, &user.id, parsed).await?;
    let mut summary = plan_summary(&plan, &filename, &unread, &allowed);
    let entry_of = |it: &import::Item| it.source_id.as_ref().and_then(|id| entries.get(id));
    let with_content = plan.new_items.iter().filter(|&&i| entry_of(&plan.parsed.items[i]).is_some()).count();
    if stored.is_some() {
        summary["with_content"] = json!(with_content);
    }
    // A file with nothing new leaves no import behind.
    if dry_run || (plan.new_items.is_empty() && plan.new_feeds.is_empty()) {
        return Ok(Json(summary));
    }
    let has_zip = stored.is_some();
    // A ZIP with nothing for the new links is not kept.
    let zip = stored.filter(|_| with_content > 0);
    let import = NewImport { user: user.id, plan, filename, unread, allowed, entries, zip };
    // In a task of its own: a client that goes away does not stop it halfway.
    let done = tokio::spawn(async move {
        let _alone = alone;
        store_import(state, import).await
    })
    .await
    .map_err(|e| anyhow::anyhow!("the import stopped: {e}"))??;
    summary["import_id"] = json!(done.id);
    summary["links"] = json!(done.links);
    summary["feeds"] = json!(done.feeds);
    if has_zip {
        summary["with_content"] = json!(done.with_content);
    }
    // Saved by somebody else after the plan was made.
    summary["existing_links"] = json!(summary["existing_links"].as_u64().unwrap_or(0) + done.late_links);
    summary["existing_feeds"] = json!(summary["existing_feeds"].as_u64().unwrap_or(0) + done.late_feeds);
    Ok(Json(summary))
}

/// How many links of an import go to the database in one statement.
const IMPORT_BATCH: usize = 500;

struct NewImport {
    user: UserId,
    plan: ImportPlan,
    filename: String,
    unread: String,
    allowed: Vec<String>,
    /// The names in the content ZIP, by the id of the document.
    entries: HashMap<String, String>,
    zip: Option<content::StoredZip>,
}

/// What of an import is stored.
#[derive(Default)]
struct StoredImport {
    id: i64,
    links: u64,
    feeds: u64,
    /// Links and feeds that were new in the plan, and were there when it was their turn.
    late_links: u64,
    late_feeds: u64,
    /// The links whose content is in the ZIP.
    with_content: u64,
    /// The number of the last change that this import knows, and the keys of the addresses that others added after the plan.
    rev: i64,
    added: HashSet<String>,
}

/// Stores an import in parts, each in a transaction of its own. The other changes of the user get their turn in between. The
/// row of the import always counts what is stored. If this stops halfway, what is there stays, and the same file again adds
/// the rest.
async fn store_import(state: AppState, mut import: NewImport) -> ApiResult<StoredImport> {
    // The jobs of the first part must not delete the ZIP when they are done.
    let _importing = state.importing.clone().read_owned().await;
    let mut done = StoredImport { rev: import.plan.rev, ..Default::default() };
    match store_parts(&state, &mut import, &mut done).await {
        Ok(()) => Ok(done),
        Err(e) if done.id == 0 => Err(e.into()),
        Err(e) => {
            let count = |n: u64, what: &str| if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") };
            let stored: Vec<String> =
                [(done.feeds, "feed"), (done.links, "link")].iter().filter(|(n, _)| *n > 0).map(|(n, what)| count(*n, what)).collect();
            // Everything in the first part was there already.
            let stored = if stored.is_empty() { count(0, "link") } else { stored.join(" and ") };
            tracing::error!("import {} stopped after {stored}: {e}", done.id);
            Err(AppError(StatusCode::INTERNAL_SERVER_ERROR, format!("The server had a problem with its database after {stored}. What was added is in your library. Import the file again to add the rest.")))
        }
    }
}

/// The row of an import, made with its first part.
async fn import_row(tx: &mut PgConnection, import: &NewImport, done: &StoredImport) -> sqlx::Result<i64> {
    if done.id != 0 {
        return Ok(done.id);
    }
    let plan = &import.plan;
    sqlx::query_scalar(
        "INSERT INTO imports (format, filename, created_at, existing, invalid, duplicates, user_id, content_path)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING id",
    )
    .bind(plan.parsed.format.unwrap_or(import::Format::Csv).id())
    .bind(db::clean(&import.filename))
    .bind(db::now())
    .bind((plan.existing_links + plan.existing_feeds) as i64)
    .bind(plan.parsed.invalid as i64)
    .bind(plan.parsed.duplicates as i64)
    .bind(&import.user)
    .bind(import.zip.as_ref().map(|z| z.rel()))
    .fetch_one(tx)
    .await
}

async fn store_parts(state: &AppState, import: &mut NewImport, done: &mut StoredImport) -> sqlx::Result<()> {
    let now = db::now();
    // The feeds first: their jobs go before those of the links.
    for feeds in import.plan.new_feeds.chunks(IMPORT_BATCH) {
        let mut tx = db::change(state, &import.user).await?;
        let id = import_row(&mut tx, import, done).await?;
        let added = store_feeds(&mut tx, import, feeds, now).await?;
        let late = feeds.len() as u64 - added;
        sqlx::query("UPDATE imports SET feeds = feeds + $1, existing = existing + $2 WHERE id = $3")
            .bind(added as i64)
            .bind(late as i64)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        (done.id, done.feeds, done.late_feeds) = (id, done.feeds + added, done.late_feeds + late);
        // The row that was just stored points to the ZIP.
        if let Some(zip) = &mut import.zip {
            zip.keep();
        }
        state.jobs.notify_one();
    }
    for batch in 0..import.plan.new_items.len().div_ceil(IMPORT_BATCH) {
        let mut tx = db::change(state, &import.user).await?;
        // The check for links that are here already and the inserts belong together.
        db::lock(&mut tx, db::Lock::AddLinks, &import.user).await?;
        let id = import_row(&mut tx, import, done).await?;
        let indexes = import.plan.new_items.iter().copied().enumerate().skip(batch * IMPORT_BATCH).take(IMPORT_BATCH).collect();
        let part = store_links(&mut tx, import, done, id, indexes, now).await?;
        sqlx::query("UPDATE imports SET links = links + $1, existing = existing + $2 WHERE id = $3")
            .bind(part.links as i64)
            .bind(part.late as i64)
            .bind(id)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        (done.id, done.links, done.late_links, done.with_content) =
            (id, done.links + part.links, done.late_links + part.late, done.with_content + part.with_content);
        if let Some(zip) = &mut import.zip {
            zip.keep();
        }
        state.jobs.notify_one();
    }
    Ok(())
}

/// How many links of one part were stored, how many were there already, and how many of the stored ones are in the ZIP.
struct Part {
    links: u64,
    late: u64,
    with_content: u64,
}

/// Stores these links, each with its place in the import.
async fn store_links(
    tx: &mut PgConnection,
    import: &NewImport,
    done: &mut StoredImport,
    import_id: i64,
    mut links: Vec<(usize, usize)>,
    now: DateTime<Utc>,
) -> sqlx::Result<Part> {
    let NewImport { user, plan, unread, allowed, entries, .. } = import;
    // What came to the library since the last part has a higher number. That is little, and the links of the import itself
    // are not in it. To compare each part with the whole library again takes seconds in a large one. Both addresses of a document
    // count, as in `address::same`.
    let added: Vec<String> =
        sqlx::query_scalar("SELECT a FROM documents, unnest(ARRAY[url, read_from]) AS a WHERE user_id = $1 AND rev > $2 AND a IS NOT NULL AND deleted_at IS NULL AND location != 'feed'")
            .bind(user)
            .bind(done.rev)
            .fetch_all(&mut *tx)
            .await?;
    done.added.extend(added.iter().map(|url| address::key(url)));
    done.rev = sqlx::query_scalar("SELECT sync_next($1)").bind(user).fetch_one(&mut *tx).await?;
    let all = links.len();
    links.retain(|&(_, i)| !done.added.contains(&address::key(&plan.parsed.items[i].url)));
    let (mut ids, mut urls, mut keys, mut titles, mut sites) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut images, mut notes, mut locations, mut saved) = (vec![], vec![], vec![], vec![]);
    let (mut progress, mut seen) = (vec![], vec![]);
    // The documents whose content is in the ZIP, and those to fetch from the web.
    let (mut from_zip, mut zip_payloads, mut from_web, mut web_payloads) = (vec![], vec![], vec![], vec![]);
    let (mut tag_docs, mut tag_names) = (vec![], vec![]);
    for &(place, i) in &links {
        let it = &plan.parsed.items[i];
        let id = uuid::Uuid::new_v4().to_string();
        let title = it.title.clone().map(db::clean);
        match it.source_id.as_ref().and_then(|id| entries.get(id)) {
            Some(entry) => {
                from_zip.push(id.clone());
                zip_payloads.push(Some(jobs::content_payload(entry, title.as_deref())));
            }
            None => {
                from_web.push(id.clone());
                web_payloads.push(title.as_deref().map(jobs::title_payload));
            }
        }
        titles.push(title.unwrap_or_else(|| it.url.clone()));
        urls.push(it.url.clone());
        keys.push(address::key(&it.url));
        sites.push(parser::host_of(&it.url));
        images.push(it.image.clone().map(db::clean));
        notes.push(it.note.clone().and_then(db::clean_or_none));
        locations.push(import_location(it.place, unread, allowed).to_string());
        progress.push(it.progress.unwrap_or(0.0));
        seen.push(it.seen.unwrap_or(true));
        // A link with no date keeps its place in the file: the first line is the newest.
        saved.push(it.saved_at.unwrap_or_else(|| now - chrono::Duration::milliseconds(place as i64)));
        for tag in it.tags.iter().filter_map(|t| db::clean_tag(t)) {
            tag_docs.push(id.clone());
            tag_names.push(tag);
        }
        ids.push(id);
    }
    sqlx::query(
        "INSERT INTO documents (id, url, title, site_name, image_url, note, location, saved_at, reading_progress, seen, url_key, category, status, updated_at, import_id, user_id, furthest_progress)
         SELECT n.*, 'article', 'processing', $1, $2, $13, n.progress
         FROM unnest($3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::timestamptz[], $11::float8[], $12::bool[], $14::text[])
            AS n (id, url, title, site_name, image_url, note, location, saved_at, progress, seen, url_key)",
    )
    .bind(now)
    .bind(import_id)
    .bind(&ids)
    .bind(&urls)
    .bind(&titles)
    .bind(&sites)
    .bind(&images)
    .bind(&notes)
    .bind(&locations)
    .bind(&saved)
    .bind(&progress)
    .bind(&seen)
    .bind(user)
    .bind(&keys)
    .execute(&mut *tx)
    .await?;
    sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT * FROM unnest($1::text[], $2::text[]) ON CONFLICT DO NOTHING")
        .bind(&tag_docs)
        .bind(&tag_names)
        .execute(&mut *tx)
        .await?;
    db::index_titles(tx, &ids, &titles).await?;
    jobs::enqueue_many(tx, user, jobs::JobKind::ImportContent, &from_zip, &zip_payloads, jobs::PRIORITY_LOW, now).await?;
    jobs::enqueue_articles(tx, user, &from_web, &web_payloads, now).await?;
    Ok(Part { links: links.len() as u64, late: (all - links.len()) as u64, with_content: from_zip.len() as u64 })
}

/// Subscribes to these feeds. Returns how many are new.
async fn store_feeds(tx: &mut PgConnection, import: &NewImport, feeds: &[usize], now: DateTime<Utc>) -> sqlx::Result<u64> {
    let NewImport { user, plan, .. } = import;
    let mut added = 0;
    for &i in feeds {
        let f = &plan.parsed.feeds[i];
        let id = uuid::Uuid::new_v4().to_string();
        let title = f.title.clone().or_else(|| parser::host_of(&f.url)).unwrap_or_else(|| f.url.clone());
        // A name that is too long is cut. It must not stop the import.
        let folder = f.folder.as_deref().and_then(|n| clean_folder(&n.trim().chars().take(MAX_FOLDER).collect::<String>()));
        let done = sqlx::query(
            "INSERT INTO feeds (id, url, title, folder, created_at, user_id) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
        )
        .bind(&id)
        .bind(&f.url)
        .bind(db::clean(title))
        .bind(folder)
        .bind(now)
        .bind(user)
        .execute(&mut *tx)
        .await?;
        if done.rows_affected() == 1 {
            added += 1;
            jobs::enqueue_with(tx, user, jobs::JobKind::RefreshFeed, jobs::Target::Feed(&id), None, jobs::PRIORITY_FEED, now).await?;
        }
    }
    Ok(added)
}

pub(crate) async fn list_imports(State(state): State<AppState>, user: User) -> ApiResult<Json<Vec<Value>>> {
    let counts: Vec<(i64, String, i64)> = sqlx::query_as(
        "SELECT import_id, status, count(*) FROM documents WHERE user_id = $1 AND import_id IS NOT NULL AND deleted_at IS NULL GROUP BY import_id, status",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let mut live: HashMap<i64, (i64, i64, i64)> = HashMap::new();
    for (id, status, n) in counts {
        let e = live.entry(id).or_default();
        match status.as_str() {
            "ready" => e.0 += n,
            "processing" => e.1 += n,
            _ => e.2 += n,
        }
    }
    let rows = sqlx::query(
        "SELECT id, format, filename, created_at, links, feeds, existing, invalid, duplicates FROM imports WHERE user_id = $1 ORDER BY id DESC LIMIT 50",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    let row = |r: &PgRow| {
        let id: i64 = r.try_get("id")?;
        let format: String = r.try_get("format")?;
        let (ready, processing, failed) = live.get(&id).copied().unwrap_or_default();
        let label = import::Format::of(&format).unwrap_or(import::Format::Csv).label();
        let n = |col: &str| r.try_get::<i64, _>(col);
        Ok(json!({
            "id": id, "format": format, "label": label, "filename": r.try_get::<Option<String>, _>("filename")?,
            "created_at": time(r, "created_at")?, "links": n("links")?, "feeds": n("feeds")?,
            "existing": n("existing")?, "invalid": n("invalid")?, "duplicates": n("duplicates")?,
            "ready": ready, "processing": processing, "failed": failed,
        }))
    };
    Ok(Json(rows.iter().map(row).collect::<sqlx::Result<_>>()?))
}

async fn check_import(conn: &mut PgConnection, user: &UserId, id: i64) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM imports WHERE id = $1 AND user_id = $2").bind(id).bind(user).fetch_one(conn).await?;
    Ok(())
}

/// Queues the failed documents of an import again, with low priority. One that has its file, a PDF from the content ZIP, is
/// read from the file. The others are fetched from the web.
pub(crate) async fn retry_import_failed(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    check_import(&mut tx, &user.id, id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let docs: Vec<(String, String, Option<String>, bool)> = sqlx::query_as(
        "UPDATE documents SET status = 'processing', error = NULL, updated_at = $1
         WHERE import_id = $2 AND user_id = $3 AND status = 'failed' AND deleted_at IS NULL
         RETURNING id, title, url, file_hash IS NOT NULL OR file_path IS NOT NULL",
    )
    .bind(db::now())
    .bind(id)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    let retried = docs.len();
    let (files, pages): (Vec<_>, Vec<_>) = docs.into_iter().partition(|(.., has_file)| *has_file);
    let now = Utc::now();
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) =
        files.into_iter().map(|(id, title, url, _)| (id, Some(jobs::imported_pdf_payload(&title, url.as_deref())))).unzip();
    jobs::enqueue_many(&mut tx, &user.id, jobs::JobKind::ExtractPdf, &ids, &payloads, jobs::PRIORITY_LOW, now).await?;
    let (ids, payloads): (Vec<String>, Vec<Option<Value>>) =
        pages.into_iter().map(|(id, title, ..)| (id, Some(jobs::title_payload(&title)))).unzip();
    jobs::enqueue_articles(&mut tx, &user.id, &ids, &payloads, now).await?;
    tx.commit().await?;
    state.jobs.notify_one();
    Ok(Json(json!({ "retried": retried })))
}

/// Deletes the failed documents of an import for good, with their files. Dead links are common in an old library.
/// These are the documents that `list_imports` counts as failed, so one in the Trash stays there.
pub(crate) async fn delete_import_failed(State(state): State<AppState>, user: User, Path(id): Path<i64>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    check_import(&mut tx, &user.id, id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    let files: Vec<Option<String>> = sqlx::query_scalar(
        "DELETE FROM documents WHERE import_id = $1 AND user_id = $2 AND status = 'failed' AND deleted_at IS NULL RETURNING file_path",
    )
    .bind(id)
    .bind(&user.id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    let deleted = files.len();
    remove_files(&state, files).await;
    Ok(Json(json!({ "deleted": deleted })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::{Api, TestDb};

    /// No format of today has feeds and links in one file, so this makes the plan by hand.
    #[tokio::test]
    async fn an_import_stores_its_feeds_first() {
        let t = Api::new().await;
        let mut parsed = import::parse(b"https://x.example.com/1\nhttps://x.example.com/2", "links.txt").unwrap();
        parsed.feeds.push(import::FeedItem { url: "https://x.example.com/feed".into(), title: None, folder: None });
        let plan = plan_import(&mut t.db.pool.acquire().await.unwrap(), &t.db.owner, parsed).await.unwrap();
        let import = NewImport {
            user: t.db.owner.clone(),
            plan,
            filename: "f".into(),
            unread: "inbox".into(),
            allowed: vec![],
            entries: HashMap::new(),
            zip: None,
        };
        let done = store_import(t.state.clone(), import).await.unwrap();
        assert_eq!((done.feeds, done.links), (1, 2));
        let kinds: Vec<String> = sqlx::query_scalar("SELECT kind FROM jobs ORDER BY id").fetch_all(&t.db.pool).await.unwrap();
        assert_eq!(kinds, ["refresh_feed", "fetch_article", "fetch_article"]);
        assert_eq!(t.db.count("SELECT count(*) FROM imports WHERE feeds = 1 AND links = 2").await, 1);
    }

    /// A document that got the address of its original after the links of an import were compared with the library.
    #[tokio::test]
    async fn an_import_finds_both_addresses_of_a_late_document() {
        let t = Api::new().await;
        let parsed = import::parse(b"https://archive.ph/kEUja\nhttps://x.example.com/1\nhttps://x.example.com/2", "links.txt").unwrap();
        let plan = plan_import(&mut t.db.pool.acquire().await.unwrap(), &t.db.owner, parsed).await.unwrap();
        t.doc("late", "Late", "").await;
        t.db.run("UPDATE documents SET url = 'https://x.example.com/1', url_key = url, read_from = 'https://archive.ph/kEUja'").await;
        let import = NewImport {
            user: t.db.owner.clone(),
            plan,
            filename: "f".into(),
            unread: "inbox".into(),
            allowed: vec![],
            entries: HashMap::new(),
            zip: None,
        };
        let done = store_import(t.state.clone(), import).await.unwrap();
        assert_eq!((done.links, done.late_links), (1, 2));
    }

    #[tokio::test]
    async fn an_import_cuts_the_long_name_of_a_folder() {
        let s = crate::testdb::TestServer::new(TestDb::new().await);
        let token = s.session(&s.db.user("a").await).await;
        let opml = format!(
            r#"<opml version="2.0"><body><outline text="{}"><outline type="rss" text="F" xmlUrl="https://x.example.com/rss"/></outline></body></opml>"#,
            "x".repeat(150)
        );
        let form = crate::testdb::Send::Form(vec![("file", Some("f.opml"), opml)]);
        assert_eq!(s.send(Some(&token), "POST", "/api/import", form).await.0, 200);
        assert_eq!(s.db.count("SELECT count(*) FROM feeds WHERE length(folder) = 100").await, 1);
    }
}
