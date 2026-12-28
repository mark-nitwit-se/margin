//! What a job outside the server says about the documents: a summary, a kind, topics, a language, a problem, and a better title.
//!
//! The server calls no model. A program with an API token of the scope `organize` reads the library and writes here. It reads pages that
//! strangers wrote, and such a page can try to give it orders. So everything here takes the worst case: the token can write only these
//! fields, each value has a limit, nothing that the user set by hand is overwritten, and each change is in `organize_log` with the values
//! from before, so that the user can take it back. A token cannot bury a row of the log: what it writes again goes into the same row.
//!
//! Who has a field: a field in `edited_fields` is from the user, and one that is not is from a token or empty. The title is the exception.
//! A title from a token has to be in `edited_fields` too, because that keeps the jobs of the server away from it. `found_title` then has
//! the title from before, and says that it is not from the user.

use crate::auth::{self, ApiToken, Caller, User, UserId};
use crate::error::{ApiResult, AppError};
use crate::{db, documents, AppState};
use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{json, Map, Value};
use sqlx::{PgConnection, Row};
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

pub const KINDS: [&str; 12] =
    ["essay", "how-to", "reference", "paper", "book", "news", "project", "digest", "story", "recipe", "discussion", "other"];
pub const PROBLEMS: [&str; 6] = ["captcha", "paywall", "not-found", "empty", "wrong-format", "duplicate"];

/// In characters.
const MOST_SUMMARY: usize = 2000;
const MOST_NAME: usize = 40;
const MOST_DESCRIPTION: usize = 200;
/// Topics of one document.
const MOST_TOPICS: usize = 3;
/// Topics that a user can make. Those of tokens do not count.
const USER_TOPICS: i64 = 300;
/// Topics that tokens can make for a user, in all.
const MACHINE_TOPICS: i64 = 150;
/// Topics that tokens can make for a user in 24 hours. A topic is for many documents, not for one.
const NEW_TOPICS: i64 = 5;
/// That limit begins when the user has so many topics, whoever made them: the first run of a job has to make the first set.
const FIRST_TOPICS: i64 = 30;
/// The highest version of the instructions of a job.
const LAST_VERSION: i64 = 1_000_000;
/// The rows of the log in one answer.
const LOG_ROWS: i64 = 200;
/// The documents in one transaction, when many change. Each one makes a search entry again.
const BATCH: usize = 50;

// ---------------------------------------------------------------- values

/// A field that is there, also with null.
fn given<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<Option<T>>, D::Error> {
    Option::deserialize(d).map(Some)
}

/// A missing field stays as it is, and null removes the value. An unknown field is an error, so that nobody believes that it was stored.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Body {
    #[serde(default, deserialize_with = "given")]
    title: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    summary: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    kind: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    language: Option<Option<String>>,
    #[serde(default, deserialize_with = "given")]
    problem: Option<Option<String>>,
    /// All topics that the document has from now on.
    #[serde(default, deserialize_with = "given")]
    topics: Option<Option<Vec<String>>>,
    /// The version of the instructions of the job. A token must send it. For a user it means nothing.
    version: Option<i64>,
}

/// The values of a request by the names of the fields, clean and checked. Texts are strings or null, topics a sorted list.
type Values = Map<String, Value>;

fn bad(text: impl Into<String>) -> AppError {
    AppError::bad_request(text)
}

/// `topicProblem` in the app has the same rule, and `topic_cases.json` the cases for both.
pub fn is_topic(name: &str) -> bool {
    let part = |p: &str| {
        !p.is_empty()
            && !p.starts_with('-')
            && !p.ends_with('-')
            && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    };
    name.len() <= MOST_NAME && name.split('/').count() <= 2 && name.split('/').all(part)
}

fn topic_name(name: &str) -> ApiResult<&str> {
    let bad_name = || {
        bad(format!("A topic has small letters a to z, digits and dashes, with at most one / for a topic inside another one, and at most {MOST_NAME} characters. Such as ai/agents."))
    };
    Some(name).filter(|n| is_topic(n)).ok_or_else(bad_name)
}

/// On one line: the descriptions are made for lists.
fn description(text: &str) -> ApiResult<String> {
    let text = db::clean(text).split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > MOST_DESCRIPTION {
        return Err(bad(format!("The description is too long. It can have {MOST_DESCRIPTION} characters.")));
    }
    Ok(text)
}

/// A description from a token is shown to the job again, for each document. So it has no characters that an instruction or a piece of
/// markup needs: no quotes, no colons, no lines.
fn plain_description(text: &str) -> ApiResult<String> {
    if !text.chars().all(|c| c.is_alphanumeric() || " ,.-/()'".contains(c)) {
        return Err(bad("A description from an API token is one line of letters, digits, spaces and , . - / ( ) '"));
    }
    description(text)
}

impl Body {
    fn values(self) -> ApiResult<Values> {
        let mut values = Values::new();
        if let Some(title) = self.title {
            values.insert("title".into(), documents::checked_title(&title.unwrap_or_default())?.into());
        }
        if let Some(summary) = self.summary {
            let summary = summary.and_then(db::clean_or_none);
            if summary.as_ref().is_some_and(|s| s.chars().count() > MOST_SUMMARY) {
                return Err(bad("The summary is too long. It can have 2,000 characters."));
            }
            values.insert("summary".into(), summary.into());
        }
        for (name, value, allowed) in [("kind", self.kind, &KINDS[..]), ("problem", self.problem, &PROBLEMS)] {
            let Some(value) = value else { continue };
            if value.as_deref().is_some_and(|v| !allowed.contains(&v)) {
                return Err(bad(format!("The {name} must be one of: {}.", allowed.join(", "))));
            }
            values.insert(name.into(), value.into());
        }
        if let Some(language) = self.language {
            if language.as_deref().is_some_and(|l| l.len() != 2 || !l.bytes().all(|b| b.is_ascii_lowercase())) {
                return Err(bad("The language must be a code of two small letters, such as en."));
            }
            values.insert("language".into(), language.into());
        }
        if let Some(topics) = self.topics {
            let mut topics = topics.unwrap_or_default();
            topics.sort();
            topics.dedup();
            if topics.len() > MOST_TOPICS {
                return Err(bad(format!("A document can have at most {MOST_TOPICS} topics.")));
            }
            for name in &topics {
                topic_name(name)?;
            }
            values.insert("topics".into(), topics.into());
        }
        Ok(values)
    }
}

/// The names in a value of the field `topics`.
fn names(topics: &Value) -> Vec<String> {
    topics.as_array().into_iter().flatten().filter_map(|t| t.as_str().map(str::to_string)).collect()
}

/// Those of these topics that the user has, in the same order.
async fn known(conn: &mut PgConnection, user: &UserId, names: &[String]) -> sqlx::Result<Vec<String>> {
    let found: Vec<String> =
        sqlx::query_scalar("SELECT name FROM topics WHERE user_id = $1 AND name = ANY ($2)").bind(user).bind(names).fetch_all(conn).await?;
    Ok(names.iter().filter(|n| found.contains(n)).cloned().collect())
}

// ---------------------------------------------------------------- a document

/// What a document has now.
struct Doc {
    id: String,
    /// Every field, by its name.
    values: Values,
    edited: Vec<String>,
    found_title: Option<String>,
    organized_at: Option<DateTime<Utc>>,
    version: Option<i32>,
    /// It has a public link, and the page of that link shows the title.
    shared: bool,
    /// Its text is there, and it is in the library: not in the Trash and not in the Feed.
    ready: bool,
}

impl Doc {
    /// Reads a document of this user, and locks it. One of another user is not found.
    async fn lock(tx: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<Doc> {
        documents::lock_doc(tx, user, id).await?;
        let r = sqlx::query(
            "SELECT title, summary, kind, language, problem, edited_fields, found_title, organized_at, organize_version,
                status = 'ready' AND deleted_at IS NULL AND location <> 'feed' AS ready,
                ARRAY(SELECT name FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id ORDER BY name COLLATE \"C\") AS topics,
                EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id AND s.user_id = d.user_id) AS shared
             FROM documents d WHERE id = $1 AND user_id = $2",
        )
        .bind(id)
        .bind(user)
        .fetch_one(tx)
        .await?;
        let mut values = Values::new();
        for name in ["title", "summary", "kind", "language", "problem"] {
            values.insert(name.into(), r.try_get::<Option<String>, _>(name)?.into());
        }
        values.insert("topics".into(), r.try_get::<Vec<String>, _>("topics")?.into());
        Ok(Doc {
            id: id.into(),
            values,
            edited: r.try_get("edited_fields")?,
            found_title: r.try_get("found_title")?,
            organized_at: r.try_get("organized_at")?,
            version: r.try_get("organize_version")?,
            shared: r.try_get("shared")?,
            ready: r.try_get("ready")?,
        })
    }

    /// True if the user set this field by hand.
    fn held(&self, field: &str) -> bool {
        self.edited.iter().any(|f| f == field) && (field != "title" || self.found_title.is_none())
    }

    /// The document with these changes on top. Nothing is stored yet.
    fn plan(&self) -> Plan {
        Plan { set: Values::new(), edited: self.edited.clone(), found_title: self.found_title.clone() }
    }
}

/// What a write makes of a document.
struct Plan {
    /// Only values that are other ones than now.
    set: Values,
    edited: Vec<String>,
    found_title: Option<String>,
}

impl Plan {
    /// Says if a field counts as edited, for `edited_fields`.
    fn mark(&mut self, field: &str, edited: bool) {
        if edited != self.edited.iter().any(|f| f == field) {
            self.edited.retain(|f| f != field);
            self.edited.extend(edited.then(|| field.to_string()));
        }
    }

    /// Stores the changes, their row in the log and the search entry. Returns the names of the fields that changed. The document must be
    /// locked, in a transaction from `db::change`.
    async fn store(self, tx: &mut PgConnection, user: &UserId, doc: &Doc, token: Option<&str>) -> sqlx::Result<Vec<String>> {
        let changed: Vec<String> = self.set.keys().cloned().collect();
        if changed.is_empty() && self.edited == doc.edited && self.found_title == doc.found_title {
            return Ok(changed);
        }
        let text = |field: &str| self.set.get(field).unwrap_or(&doc.values[field]).as_str().map(str::to_string);
        // Not `updated_at`: a job that goes through the library would turn the order "last changed" around.
        sqlx::query(
            "UPDATE documents SET title = $1, summary = $2, kind = $3, language = $4, problem = $5, edited_fields = $6, found_title = $7
             WHERE id = $8 AND user_id = $9",
        )
        .bind(text("title"))
        .bind(text("summary"))
        .bind(text("kind"))
        .bind(text("language"))
        .bind(text("problem"))
        .bind(&self.edited)
        .bind(&self.found_title)
        .bind(&doc.id)
        .bind(user)
        .execute(&mut *tx)
        .await?;
        if let Some(topics) = self.set.get("topics").map(names) {
            sqlx::query("DELETE FROM doc_topics WHERE doc_id = $1 AND user_id = $2 AND name != ALL ($3)")
                .bind(&doc.id)
                .bind(user)
                .bind(&topics)
                .execute(&mut *tx)
                .await?;
            sqlx::query("INSERT INTO doc_topics (doc_id, user_id, name) SELECT $1, $2, unnest($3::text[]) ON CONFLICT DO NOTHING")
                .bind(&doc.id)
                .bind(user)
                .bind(&topics)
                .execute(&mut *tx)
                .await?;
        }
        if changed.is_empty() {
            return Ok(changed);
        }
        let merged = match token {
            Some(token) => merge(tx, user, doc, token, &self.set, self.found_title.as_deref()).await?,
            None => false,
        };
        if !merged {
            let before: Values = changed.iter().map(|f| (f.clone(), doc.values[f].clone())).collect();
            let held: Vec<&String> = changed.iter().filter(|f| doc.held(f)).collect();
            sqlx::query(
                "INSERT INTO organize_log (user_id, doc_id, at, token_id, before, after, held_before, found_title_before, found_title_after) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
            )
            .bind(user)
            .bind(&doc.id)
            .bind(db::now())
            .bind(token)
            .bind(Value::Object(before))
            .bind(Value::Object(self.set))
            .bind(held)
            .bind(&doc.found_title)
            .bind(&self.found_title)
            .execute(&mut *tx)
            .await?;
        }
        if changed.iter().any(|f| matches!(f.as_str(), "title" | "summary" | "topics")) {
            db::reindex_doc(tx, &doc.id).await?;
        }
        Ok(changed)
    }
}

/// Puts these changes of a token in the newest row of the log, if that row is from the same token. The row keeps the values from before
/// its first change, so its undo gives them back however often the token writes. A field that is back at that value leaves the row, and a
/// row without fields goes. False if the changes need a row of their own.
async fn merge(
    tx: &mut PgConnection,
    user: &UserId,
    doc: &Doc,
    token: &str,
    set: &Values,
    found_after: Option<&str>,
) -> sqlx::Result<bool> {
    let row = sqlx::query("SELECT id, token_id, before, after, found_title_before, found_title_after FROM organize_log WHERE doc_id = $1 AND user_id = $2 ORDER BY id DESC LIMIT 1")
        .bind(&doc.id)
        .bind(user)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(row) = row.filter(|r| r.try_get::<Option<String>, _>("token_id").is_ok_and(|t| t.as_deref() == Some(token))) else {
        return Ok(false);
    };
    let (id, mut found_title): (i64, Option<String>) = (row.try_get("id")?, row.try_get("found_title_before")?);
    // An edit of the title in between has no row. So a write without a title says nothing new about it.
    let found_after = if set.contains_key("title") { found_after.map(str::to_string) } else { row.try_get("found_title_after")? };
    let (Value::Object(mut before), Value::Object(mut after)) = (row.try_get("before")?, row.try_get("after")?) else { return Ok(false) };
    // Something changed a value without a row in the log, such as an edit of the title or a new name of a topic. The values from before
    // the row are not those from before this change then.
    if set.keys().any(|f| after.get(f).is_some_and(|v| *v != doc.values[f])) {
        return Ok(false);
    }
    // A token never changes a field that the user holds, so `held_before` is empty in its rows.
    for (field, value) in set {
        if !before.contains_key(field) {
            before.insert(field.clone(), doc.values[field].clone());
            if field == "title" {
                found_title = doc.found_title.clone();
            }
        }
        after.insert(field.clone(), value.clone());
    }
    before.retain(|field, old| after.get(field) != Some(old));
    after.retain(|field, _| before.contains_key(field));
    if before.is_empty() {
        sqlx::query("DELETE FROM organize_log WHERE id = $1 AND user_id = $2").bind(id).bind(user).execute(tx).await?;
    } else {
        sqlx::query("UPDATE organize_log SET at = $1, before = $2, after = $3, found_title_before = $4, found_title_after = $5 WHERE id = $6 AND user_id = $7")
            .bind(db::now())
            .bind(Value::Object(before))
            .bind(Value::Object(after))
            .bind(found_title)
            .bind(found_after)
            .bind(id)
            .bind(user)
            .execute(tx)
            .await?;
    }
    Ok(true)
}

/// The title that Margin found, if this title is the last one in the log and was one of a token then. An edit of the user that puts it back, such
/// as the undo of an edit in the app, then gives it back to the token. The document must be locked.
pub async fn found_before(tx: &mut PgConnection, user: &UserId, id: &str, title: &str) -> sqlx::Result<Option<String>> {
    let found: Option<Option<String>> = sqlx::query_scalar(
        "SELECT CASE WHEN after->>'title' = $3 THEN found_title_after END FROM organize_log WHERE doc_id = $1 AND user_id = $2 AND after ? 'title' ORDER BY id DESC LIMIT 1",
    )
    .bind(id)
    .bind(user)
    .bind(title)
    .fetch_optional(tx)
    .await?;
    Ok(found.flatten())
}

/// Counts a write of a token, also one that is refused later.
fn count(state: &AppState, token: &ApiToken, user: &UserId) -> Result<(), AppError> {
    state.auth.attempt(&auth::TOKEN_ORGANIZE, &token.id)?;
    state.auth.attempt(&auth::ORGANIZE_DAY, user.as_str())
}

/// What a write did.
#[derive(Serialize)]
pub struct Done {
    /// The fields that have another value now.
    changed: Vec<String>,
    /// The fields that kept their value, because it is from the user. A token also leaves the title of a document with a public link.
    left: Vec<String>,
    /// The document as a list gives it, without its text. A client shows this row, also the parts that it did not ask to change.
    document: documents::Doc,
}

/// `PUT /documents/{id}/organize`
pub async fn write(State(state): State<AppState>, caller: Caller, Path(id): Path<String>, Json(body): Json<Body>) -> ApiResult<Json<Done>> {
    let token: Option<&ApiToken> = caller.api_token.as_ref();
    let version = body.version;
    if let Some(token) = token {
        count(&state, token, &caller.id)?;
        if !version.is_some_and(|v| (1..=LAST_VERSION).contains(&v)) {
            return Err(bad("The version is missing or wrong. It is the number of your instructions, from 1 on."));
        }
    }
    let wanted = body.values()?;
    let mut tx = db::change(&state, &caller.id).await?;
    if token.is_some() {
        state.removals.check(&caller.id)?;
    }
    let doc = Doc::lock(&mut tx, &caller.id, &id).await?;
    if token.is_some() && !doc.ready {
        return Err(bad("Only a document that is ready, and not in the Trash or the Feed, can be organized."));
    }
    if let Some(topics) = wanted.get("topics").map(names) {
        let known = known(&mut tx, &caller.id, &topics).await?;
        if let Some(missing) = topics.iter().find(|t| !known.contains(t)) {
            return Err(bad(format!("There is no topic {missing}. Add it first.")));
        }
    }
    let (mut plan, mut left) = (doc.plan(), vec![]);
    for (field, value) in wanted {
        let same = doc.values[&field] == value;
        if token.is_none() {
            // The user says it, so it is theirs, also if a token said the same before.
            plan.mark(&field, true);
            if field == "title" {
                plan.found_title = None;
            }
        } else if same {
            continue;
        } else if doc.held(&field) || (field == "title" && doc.shared) {
            left.push(field);
            continue;
        } else if field == "title" {
            let found = doc.found_title.clone().or_else(|| doc.values["title"].as_str().map(str::to_string));
            // Back to the title that Margin found: then nothing is left of the token.
            plan.found_title = found.filter(|f| value != f.as_str());
            plan.mark("title", plan.found_title.is_some());
        } else {
            plan.mark(&field, false);
        }
        if !same {
            plan.set.insert(field, value);
        }
    }
    let changed = plan.store(&mut tx, &caller.id, &doc, token.map(|t| t.id.as_str())).await?;
    if let Some(version) = version.filter(|_| token.is_some()) {
        if !changed.is_empty() || doc.organized_at.is_none() || doc.version.map(i64::from) != Some(version) {
            sqlx::query("UPDATE documents SET organized_at = $1, organize_version = $2 WHERE id = $3 AND user_id = $4")
                .bind(db::now())
                .bind(version as i32)
                .bind(&id)
                .bind(&caller.id)
                .execute(&mut *tx)
                .await?;
        }
    }
    let document = documents::load_doc(&mut tx, &caller.id, &id, false).await?;
    tx.commit().await?;
    Ok(Json(Done { changed, left, document }))
}

// ---------------------------------------------------------------- the log

#[derive(Deserialize)]
pub struct LogParams {
    /// Only the rows before this one: the last id of the answer before.
    before_id: Option<i64>,
}

/// `GET /documents/{id}/organize-log`: the newest first.
pub async fn log(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Query(p): Query<LogParams>,
) -> ApiResult<Json<Vec<Value>>> {
    let mut conn = state.db.acquire().await?;
    sqlx::query("SELECT 1 FROM documents WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).fetch_one(&mut *conn).await?;
    let rows = sqlx::query(
        "SELECT l.id, l.at, l.token_id, t.name, l.before, l.after FROM organize_log l LEFT JOIN api_tokens t ON t.id = l.token_id AND t.user_id = l.user_id
         WHERE l.doc_id = $1 AND l.user_id = $2 AND ($4::bigint IS NULL OR l.id < $4) ORDER BY l.id DESC LIMIT $3",
    )
    .bind(&id)
    .bind(&user.id)
    .bind(LOG_ROWS)
    .bind(p.before_id)
    .fetch_all(&mut *conn)
    .await?;
    let row = |r: &sqlx::postgres::PgRow| {
        let by = if r.try_get::<Option<String>, _>("token_id")?.is_some() { "token" } else { "user" };
        // The name is null too if the token is gone.
        Ok(json!({
            "id": r.try_get::<i64, _>("id")?, "at": db::ts(r.try_get("at")?), "by": by, "token": r.try_get::<Option<String>, _>("name")?,
            "before": r.try_get::<Value, _>("before")?, "after": r.try_get::<Value, _>("after")?,
        }))
    };
    Ok(Json(rows.iter().map(row).collect::<sqlx::Result<_>>()?))
}

#[derive(Deserialize)]
pub struct UndoBody {
    log_id: i64,
}

/// `POST /organize/undo`: gives the fields of one row of the log the values from before it. A field that has another value by now is left.
/// So is the field `topics` if one of the topics from before is gone. The undo is a write too, with a row of its own.
pub async fn undo(State(state): State<AppState>, user: User, Json(body): Json<UndoBody>) -> ApiResult<Json<Done>> {
    let mut tx = db::change(&state, &user.id).await?;
    // The values from before can be from a token, and the removal may be past this document.
    state.removals.check(&user.id)?;
    let row = sqlx::query("SELECT doc_id, before, after, held_before, found_title_before FROM organize_log WHERE id = $1 AND user_id = $2")
        .bind(body.log_id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    let (Value::Object(before), Value::Object(after)) = (row.try_get("before")?, row.try_get("after")?) else {
        return Err(AppError::not_found());
    };
    let held: Vec<String> = row.try_get("held_before")?;
    let doc = Doc::lock(&mut tx, &user.id, &row.try_get::<String, _>("doc_id")?).await?;
    let (mut plan, mut left) = (doc.plan(), vec![]);
    for (field, old) in before {
        let mut possible = after.get(&field) == doc.values.get(&field);
        if possible && field == "topics" {
            let topics = names(&old);
            possible = known(&mut tx, &user.id, &topics).await?.len() == topics.len();
        }
        if !possible {
            left.push(field);
            continue;
        }
        let mut edited = held.contains(&field);
        if field == "title" {
            plan.found_title = row.try_get("found_title_before")?;
            edited |= plan.found_title.is_some();
        }
        plan.mark(&field, edited);
        plan.set.insert(field, old);
    }
    let changed = plan.store(&mut tx, &user.id, &doc, None).await?;
    let document = documents::load_doc(&mut tx, &user.id, &doc.id, false).await?;
    tx.commit().await?;
    Ok(Json(Done { changed, left, document }))
}

// ---------------------------------------------------------------- everything back

/// The users whose machine output is being removed. Only in memory: a removal ends with the server, and so does its mark.
#[derive(Clone, Default)]
pub struct Removals(Arc<Mutex<HashSet<String>>>);

/// Takes the mark away, however the removal ends.
pub struct Removal(Removals, UserId);

impl Drop for Removal {
    fn drop(&mut self) {
        self.0.users().remove(self.1.as_str());
    }
}

impl Removals {
    fn users(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn running() -> AppError {
        AppError::conflict("The removal of all machine output is running. Try again when it is done.")
    }

    /// Refuses what must not run beside a removal. Ask in the turn of the user (`db::change`): what had its turn before the mark was
    /// there is stored when the removal gets its first turn, and what comes later sees the mark.
    fn check(&self, user: &UserId) -> Result<(), AppError> {
        if self.users().contains(user.as_str()) {
            Err(Self::running())
        } else {
            Ok(())
        }
    }

    /// One removal at a time for each user.
    pub fn begin(&self, user: &UserId) -> Result<Removal, AppError> {
        if self.users().insert(user.as_str().into()) {
            Ok(Removal(self.clone(), user.clone()))
        } else {
            Err(Self::running())
        }
    }
}

/// `DELETE /organize`: removes all that tokens wrote, and gives the titles from before back. What the user set by hand stays, and so does
/// the log. It works in parts, so that other changes of the user can go in between, but no write
/// of a token (`Removals`). If the server stops halfway, tokens can write again after the start, and the next removal does the rest.
pub async fn remove_all(State(state): State<AppState>, user: User) -> ApiResult<Json<Value>> {
    // In a task of its own: it goes on when the client goes away.
    let removal = state.removals.begin(&user.id)?;
    let work = tokio::spawn(async move {
        let _removal = removal;
        let (mut documents, mut last) = (0, String::new());
        loop {
            let mut tx = db::change(&state, &user.id).await?;
            db::lock(&mut tx, db::Lock::ManyDocuments, &user.id).await?;
            let ids: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM documents d WHERE user_id = $1 AND id > $2 AND (organized_at IS NOT NULL OR found_title IS NOT NULL
                    OR (summary IS NOT NULL AND NOT 'summary' = ANY (edited_fields)) OR (kind IS NOT NULL AND NOT 'kind' = ANY (edited_fields))
                    OR (language IS NOT NULL AND NOT 'language' = ANY (edited_fields)) OR (problem IS NOT NULL AND NOT 'problem' = ANY (edited_fields))
                    OR (NOT 'topics' = ANY (edited_fields) AND EXISTS (SELECT 1 FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id)))
                 ORDER BY id LIMIT $3",
            )
            .bind(&user.id)
            .bind(&last)
            .bind(BATCH as i64)
            .fetch_all(&mut *tx)
            .await?;
            for id in &ids {
                let doc = Doc::lock(&mut tx, &user.id, id).await?;
                let mut plan = doc.plan();
                for (field, value) in &doc.values {
                    let none = if field == "topics" { json!([]) } else { Value::Null };
                    if field != "title" && !doc.held(field) && *value != none {
                        plan.set.insert(field.clone(), none);
                    }
                }
                if let Some(title) = plan.found_title.take() {
                    plan.mark("title", false);
                    plan.set.insert("title".into(), title.into());
                }
                plan.store(&mut tx, &user.id, &doc, None).await?;
            }
            sqlx::query("UPDATE documents SET organized_at = NULL, organize_version = NULL WHERE user_id = $1 AND id = ANY ($2)")
                .bind(&user.id)
                .bind(&ids)
                .execute(&mut *tx)
                .await?;
            documents += ids.len();
            let done = ids.len() < BATCH;
            let topics = if done {
                // One that a document still has is there because the user chose it for that document.
                sqlx::query("DELETE FROM topics t WHERE user_id = $1 AND made_by = 'machine' AND NOT EXISTS (SELECT 1 FROM doc_topics d WHERE d.user_id = t.user_id AND d.name = t.name)")
                    .bind(&user.id)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected()
            } else {
                0
            };
            tx.commit().await?;
            if done {
                return Ok::<Value, AppError>(json!({ "documents": documents, "topics": topics }));
            }
            last = ids.into_iter().last().unwrap_or_default();
        }
    });
    work.await.map_err(|e| anyhow::Error::from(e).context("the work stopped"))?.map(Json)
}

// ---------------------------------------------------------------- topics

/// The topics of a user, or one of them. `documents` counts those that are not in the Trash.
async fn topics(conn: &mut PgConnection, user: &UserId, name: Option<&str>) -> sqlx::Result<Vec<Value>> {
    let rows: Vec<(String, String, String, DateTime<Utc>, i64)> = sqlx::query_as(
        "SELECT t.name, t.description, t.made_by, t.created_at,
            (SELECT count(*) FROM doc_topics x JOIN documents d ON d.id = x.doc_id AND d.user_id = x.user_id WHERE x.user_id = t.user_id AND x.name = t.name AND d.deleted_at IS NULL)
         FROM topics t WHERE t.user_id = $1 AND ($2::text IS NULL OR t.name = $2) ORDER BY t.name COLLATE \"C\"",
    )
    .bind(user)
    .bind(name)
    .fetch_all(conn)
    .await?;
    let row = |(name, description, made_by, created_at, count)| json!({ "name": name, "description": description, "made_by": made_by, "created_at": db::ts(created_at), "count": count });
    Ok(rows.into_iter().map(row).collect())
}

async fn topic(conn: &mut PgConnection, user: &UserId, name: &str) -> ApiResult<Json<Value>> {
    topics(conn, user, Some(name)).await?.pop().map(Json).ok_or_else(AppError::not_found)
}

pub async fn list_topics(State(state): State<AppState>, caller: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(topics(&mut *state.db.acquire().await?, &caller.id, None).await?))
}

#[derive(Deserialize)]
pub struct TopicBody {
    name: String,
    #[serde(default)]
    description: String,
}

fn there_already(name: &str) -> AppError {
    bad(format!("There is a topic {name} already."))
}

pub async fn add_topic(State(state): State<AppState>, caller: Caller, Json(body): Json<TopicBody>) -> ApiResult<Json<Value>> {
    if let Some(token) = &caller.api_token {
        count(&state, token, &caller.id)?;
    }
    let name = topic_name(&body.name)?;
    let about = if caller.api_token.is_some() { plain_description(&body.description)? } else { description(&body.description)? };
    // One change of a user at a time, so the counts are right.
    let mut tx = db::change(&state, &caller.id).await?;
    if caller.api_token.is_some() {
        state.removals.check(&caller.id)?;
    }
    if !known(&mut tx, &caller.id, &[name.to_string()]).await?.is_empty() {
        return Err(there_already(name));
    }
    let (machine, new, all): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE made_by = 'machine'), count(*) FILTER (WHERE made_by = 'machine' AND created_at > $2), count(*) FROM topics WHERE user_id = $1",
    )
    .bind(&caller.id)
    .bind(db::now() - chrono::Duration::hours(24))
    .fetch_one(&mut *tx)
    .await?;
    if caller.api_token.is_none() {
        if all - machine >= USER_TOPICS {
            return Err(bad(format!("You can make at most {USER_TOPICS} topics.")));
        }
    } else if machine >= MACHINE_TOPICS {
        return Err(bad(format!("API tokens can make at most {MACHINE_TOPICS} topics. Use one that is there.")));
    } else if all >= FIRST_TOPICS && new >= NEW_TOPICS {
        return Err(bad(format!("API tokens can add at most {NEW_TOPICS} topics in 24 hours. Use one that is there.")));
    }
    sqlx::query("INSERT INTO topics (user_id, name, description, made_by, created_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(&caller.id)
        .bind(name)
        .bind(about)
        .bind(if caller.api_token.is_some() { "machine" } else { "user" })
        .bind(db::now())
        .execute(&mut *tx)
        .await?;
    let answer = topic(&mut tx, &caller.id, name).await?;
    tx.commit().await?;
    Ok(answer)
}

#[derive(Deserialize)]
pub struct TopicPatch {
    name: Option<String>,
    description: Option<String>,
}

/// The documents with a topic, before its name changes or goes away.
async fn documents_with(tx: &mut PgConnection, user: &UserId, name: &str) -> sqlx::Result<Vec<String>> {
    db::lock(tx, db::Lock::ManyDocuments, user).await?;
    sqlx::query_scalar("SELECT doc_id FROM doc_topics WHERE user_id = $1 AND name = $2 ORDER BY doc_id")
        .bind(user)
        .bind(name)
        .fetch_all(tx)
        .await
}

/// Makes the search entries of these documents again after the commit, in parts. The topic itself has changed already, so an error here
/// is no error of the request: a search still finds these documents by the old name, until something else of them changes.
async fn reindex(state: AppState, user: UserId, ids: Vec<String>) {
    let work = async {
        for part in ids.chunks(BATCH) {
            let mut tx = db::change(&state, &user).await?;
            db::lock(&mut tx, db::Lock::ManyDocuments, &user).await?;
            let there: Vec<String> =
                sqlx::query_scalar("SELECT id FROM documents WHERE id = ANY ($1) AND user_id = $2 ORDER BY id FOR NO KEY UPDATE")
                    .bind(part)
                    .bind(&user)
                    .fetch_all(&mut *tx)
                    .await?;
            for id in there {
                db::reindex_doc(&mut tx, &id).await?;
            }
            tx.commit().await?;
        }
        Ok::<(), sqlx::Error>(())
    };
    if let Err(e) = work.await {
        tracing::warn!("could not make the search entries again after a change of a topic: {e}");
    }
}

/// `PATCH /topics/{name}`. The topic belongs to the user from now on. Topics inside this one keep their names.
pub async fn update_topic(
    State(state): State<AppState>,
    user: User,
    Path(name): Path<String>,
    Json(body): Json<TopicPatch>,
) -> ApiResult<Json<Value>> {
    let new = body.name.as_deref().map(topic_name).transpose()?.unwrap_or(&name);
    let about = body.description.as_deref().map(description).transpose()?;
    let mut tx = db::change(&state, &user.id).await?;
    let ids = if new == name { vec![] } else { documents_with(&mut tx, &user.id, &name).await? };
    let there = known(&mut tx, &user.id, &[name.clone(), new.to_string()]).await?;
    if !there.contains(&name) {
        return Err(AppError::not_found());
    }
    if new != name && there.iter().any(|t| t == new) {
        return Err(there_already(new));
    }
    // The documents get the new name by the foreign key.
    sqlx::query("UPDATE topics SET name = $1, description = coalesce($2, description), made_by = 'user' WHERE user_id = $3 AND name = $4")
        .bind(new)
        .bind(about)
        .bind(&user.id)
        .bind(&name)
        .execute(&mut *tx)
        .await?;
    let answer = topic(&mut tx, &user.id, new).await?;
    tx.commit().await?;
    let _ = tokio::spawn(reindex(state, user.id, ids)).await;
    Ok(answer)
}

/// `DELETE /topics/{name}`: takes it from its documents too.
pub async fn delete_topic(State(state): State<AppState>, user: User, Path(name): Path<String>) -> ApiResult<Json<Value>> {
    let mut tx = db::change(&state, &user.id).await?;
    let ids = documents_with(&mut tx, &user.id, &name).await?;
    let done = sqlx::query("DELETE FROM topics WHERE user_id = $1 AND name = $2").bind(&user.id).bind(&name).execute(&mut *tx).await?;
    if done.rows_affected() == 0 {
        return Err(AppError::not_found());
    }
    tx.commit().await?;
    let _ = tokio::spawn(reindex(state, user.id, ids)).await;
    Ok(Json(json!({ "ok": true })))
}
