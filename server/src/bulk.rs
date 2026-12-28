//! Bulk actions: one action on every document of a list, however many there are.
//!
//! The list is given by the parameters of `GET /api/documents`, and `lists::list_condition` makes the condition for both. The
//! answer says what really changed, so that the client can undo exactly that: it sends the same route the ids.
//!
//! Each action is a fixed number of statements for any number of documents. It changes nothing that the search index has
//! (title, author and text).

use crate::auth::{User, UserId};
use crate::error::{ApiResult, AppError};
use crate::filter::{self, push, Arg};
use crate::lists::{self, ListParams};
use crate::{db, documents, full_text, shares, AppState};
use axum::extract::rejection::JsonRejection;
use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Map, Value};
use sqlx::{AssertSqlSafe, PgConnection, Row};
use std::collections::BTreeMap;

/// The largest request. An undo sends the id of each document, and this is enough for 200,000 of them.
pub const MAX_BODY: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub struct BulkBody {
    select: Select,
    action: Action,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Select {
    /// The parameters of a list. Its limit and offset do not count.
    List(Map<String, Value>),
    /// For an undo. Ids that do not exist, or belong to someone else, are skipped.
    Ids(Vec<String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    /// Changes nothing.
    Count(bool),
    Move(String),
    AddTag(String),
    RemoveTag(String),
    Seen(bool),
    /// To the Trash.
    Delete(bool),
    /// Out of the Trash.
    Restore(bool),
}

/// The parameters of a list. A name that the list does not have, and a value that leaves no document out, are errors here:
/// without that condition, the action would change more documents than the client meant.
fn list_params(list: Map<String, Value>) -> ApiResult<ListParams> {
    let known = json!(ListParams::default());
    if let Some(name) = list.keys().find(|k| known.get(k).is_none()) {
        return Err(AppError::bad_request(format!("A list does not have the parameter \"{name}\".")));
    }
    if let Some((name, _)) = list.iter().find(|(_, v)| v.is_null()) {
        return Err(AppError::bad_request(format!("The parameter \"{name}\" of the list has no value.")));
    }
    let params: ListParams = serde_json::from_value(Value::Object(list))
        .map_err(|e| AppError::bad_request(format!("The parameters of the list are not valid: {e}")))?;
    if params.q.as_deref().is_some_and(|q| db::search_query(q).is_none()) {
        return Err(AppError::bad_request("This search has no words to search for, so it does not choose any documents."));
    }
    if params.filter.as_deref().is_some_and(|f| f.trim().is_empty()) {
        return Err(AppError::bad_request("The filter is empty."));
    }
    Ok(params)
}

pub async fn bulk(State(state): State<AppState>, user: User, body: Result<Json<BulkBody>, JsonRejection>) -> ApiResult<Json<Value>> {
    let Json(BulkBody { select, action }) = body.map_err(|e| match e.status() {
        StatusCode::PAYLOAD_TOO_LARGE => AppError::bad_request("These are too many documents for one request."),
        _ => AppError::bad_request("The request must have a \"select\" (list or ids) and one \"action\" (count, move, add_tag, remove_tag, seen, delete or restore)."),
    })?;
    let action = match action {
        Action::Count(false) | Action::Delete(false) | Action::Restore(false) => {
            return Err(AppError::bad_request("This action can only be true."))
        }
        // An undo puts documents back in the Feed. Otherwise only feeds put documents there.
        Action::Move(to) if !documents::valid_location(&to) || (to == "feed" && matches!(select, Select::List(_))) => {
            return Err(documents::unknown_location())
        }
        Action::AddTag(tag) => Action::AddTag(clean_tag(&tag)?),
        Action::RemoveTag(tag) => Action::RemoveTag(clean_tag(&tag)?),
        other => other,
    };

    let mut args = vec![];
    let selected = match select {
        Select::List(list) => lists::list_condition(&user.id, &list_params(list)?, &mut args)?,
        Select::Ids(ids) => format!("{} AND d.id = ANY ({})", filter::owned_by(&user.id, &mut args), push(&mut args, Arg::Texts(ids))),
    };
    if matches!(action, Action::Count(_)) {
        let row = filter::query(format!("SELECT count(*) FROM documents d WHERE {selected}"), args).fetch_one(&state.db).await?;
        return Ok(Json(json!({ "count": row.try_get::<i64, _>(0)?, "changed": [] })));
    }

    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
    // Only a restore touches the Trash. The documents stay locked until the end, so that a change of one of them at the
    // same time comes before or after all of this.
    let in_trash = if matches!(action, Action::Restore(_)) { "IS NOT NULL" } else { "IS NULL" };
    let sql =
        format!("SELECT d.id, d.location, d.seen FROM documents d WHERE {selected} AND d.deleted_at {in_trash} FOR NO KEY UPDATE OF d");
    let rows = filter::query(sql, args).fetch_all(&mut *tx).await?;
    let docs: Vec<Selected> = rows
        .iter()
        .map(|r| Ok(Selected { id: r.try_get("id")?, location: r.try_get("location")?, seen: r.try_get("seen")? }))
        .collect::<sqlx::Result<_>>()?;
    let ids = |docs: Vec<Selected>| docs.into_iter().map(|d| d.id).collect::<Vec<String>>();

    let answer = match action {
        Action::Count(_) => unreachable!("answered above"),
        Action::Move(to) => move_to(&mut tx, &user.id, docs, &to).await?,
        Action::AddTag(tag) => {
            // The statement says who got the tag, not the list above: it also sees a tag that was added just before the lock.
            let add = "INSERT INTO doc_tags (doc_id, name) SELECT unnest($1::text[]), $2 ON CONFLICT DO NOTHING RETURNING doc_id";
            list(change_tag(&mut tx, &user.id, add, ids(docs), tag).await?)
        }
        Action::RemoveTag(tag) => {
            let remove = "DELETE FROM doc_tags WHERE doc_id = ANY ($1) AND name = $2 RETURNING doc_id";
            list(change_tag(&mut tx, &user.id, remove, ids(docs), tag).await?)
        }
        Action::Seen(seen) => {
            let changed = ids(docs.into_iter().filter(|d| d.seen != seen).collect());
            sqlx::query("UPDATE documents SET seen = $1, updated_at = $2 WHERE id = ANY ($3) AND user_id = $4")
                .bind(seen)
                .bind(db::now())
                .bind(&changed)
                .bind(&user.id)
                .execute(&mut *tx)
                .await?;
            list(changed)
        }
        Action::Delete(_) => {
            let changed = ids(docs);
            sqlx::query("UPDATE documents SET deleted_at = $1 WHERE id = ANY ($2) AND user_id = $3")
                .bind(db::now())
                .bind(&changed)
                .bind(&user.id)
                .execute(&mut *tx)
                .await?;
            list_with_links(&mut tx, &user.id, changed).await?
        }
        Action::Restore(_) => {
            let changed = ids(docs);
            documents::restore(&mut tx, &user.id, &changed, true).await?;
            list_with_links(&mut tx, &user.id, changed).await?
        }
    };
    tx.commit().await?;
    // A move out of the Feed and a restore can add jobs.
    state.jobs.notify_one();
    Ok(Json(answer))
}

struct Selected {
    id: String,
    location: String,
    seen: bool,
}

fn clean_tag(tag: &str) -> ApiResult<String> {
    db::clean_tag(tag).ok_or_else(|| AppError::bad_request("The tag cannot be empty."))
}

fn list(changed: Vec<String>) -> Value {
    json!({ "count": changed.len(), "changed": changed })
}

/// For the way to the Trash and back: also how many of the documents have a public link. It does not work in the Trash, and
/// works again after it, so the client says so.
async fn list_with_links(tx: &mut PgConnection, user: &UserId, changed: Vec<String>) -> sqlx::Result<Value> {
    let shared = shares::among(tx, user, &changed).await?;
    Ok(json!({ "count": changed.len(), "changed": changed, "shared": shared }))
}

/// Changes a tag of these documents and answers which ones really changed. That also changes `updated_at`, as it does for one
/// document. It is one statement on purpose: the trigger on `doc_tags` runs at its end, and then finds that the documents
/// have their new number already. With two statements, each document is written twice. Lock the documents first.
async fn change_tag(
    tx: &mut PgConnection,
    user: &UserId,
    change: &'static str,
    ids: Vec<String>,
    tag: String,
) -> sqlx::Result<Vec<String>> {
    let sql = format!("WITH changed AS ({change}) UPDATE documents d SET updated_at = $3 FROM changed c WHERE d.id = c.doc_id AND d.user_id = $4 RETURNING d.id");
    sqlx::query_scalar(AssertSqlSafe(sql)).bind(ids).bind(tag).bind(db::now()).bind(user).fetch_all(tx).await
}

/// Moves the documents that are somewhere else. The answer has their ids by the location that they had. A move also makes a
/// document seen, as it does for one document, and `made_seen` has those that were not seen before.
async fn move_to(tx: &mut PgConnection, user: &UserId, docs: Vec<Selected>, to: &str) -> sqlx::Result<Value> {
    let mut changed: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut all, mut made_seen) = (vec![], vec![]);
    for doc in docs.into_iter().filter(|d| d.location != to) {
        if !doc.seen {
            made_seen.push(doc.id.clone());
        }
        all.push(doc.id.clone());
        changed.entry(doc.location).or_default().push(doc.id);
    }
    let now = db::now();
    sqlx::query("UPDATE documents SET location = $1, seen = TRUE, updated_at = $2 WHERE id = ANY ($3) AND user_id = $4")
        .bind(to)
        .bind(now)
        .bind(&all)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    // The same as for one feed item. These can be many, so they do not go before an import.
    if let Some(kept) = changed.get("feed") {
        full_text::enter_library(tx, user, kept, true, now).await?;
    }
    Ok(json!({ "count": all.len(), "changed": changed, "made_seen": made_seen }))
}
