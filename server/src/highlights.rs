//! The highlights: their rows, their order, and the handlers. A highlight belongs to the user of its document.

use crate::auth::{Caller, User, UserId};
use crate::documents::lock_doc;
use crate::error::{found, ApiResult, AppError};
use crate::lists::time_param;
use crate::{db, parser, refetch, AppState};
use axum::extract::{Path, Query, State};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};

#[derive(Serialize)]
pub struct Highlight {
    id: String,
    doc_id: String,
    text: String,
    note: Option<String>,
    color: String,
    tags: Vec<String>,
    start_offset: i64,
    end_offset: i64,
    /// The page of a highlight in the pages of a PDF, from 1. The offsets are into the text of that page. Null for a highlight in the
    /// text of an article or of a PDF.
    page: Option<i64>,
    /// The page where a highlight in the text of a PDF begins, if the client said so. For the order and for people.
    text_page: Option<i64>,
    /// The address of a highlighted image, as it stands in the stored HTML. Then both offsets are the place of the image in the text,
    /// and `text` is its description. Null for a highlight of text.
    image: Option<String>,
    /// How often the daily review shows it: often | rarely | never. Null is normal.
    review: Option<String>,
    created_at: String,
    updated_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    doc_title: Option<String>,
    /// The stored copy of the image, or null if there is none. Only in the list of all highlights, and only for an image: the reader
    /// knows the copies of its document.
    #[serde(skip_serializing_if = "Option::is_none")]
    image_hash: Option<Option<String>>,
}

pub const SELECT_HL: &str = "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset,
    h.created_at, h.updated_at, h.page, h.text_page, h.image, h.review, h.rev FROM highlights h";

/// A highlight with its document and the stored copy of its image, for `row_to_highlight_with_doc`.
pub const SELECT_HL_WITH_DOC: &str = "SELECT h.id, h.doc_id, h.text, h.note, h.color, h.tags, h.start_offset, h.end_offset,
    h.created_at, h.updated_at, h.page, h.text_page, h.image, h.review, d.title AS doc_title, d.author AS doc_author,
    (SELECT i.hash FROM document_images i WHERE i.doc_id = h.doc_id AND i.user_id = d.user_id AND md5(i.url) = md5(h.image) AND i.url = h.image) AS image_hash
    FROM highlights h JOIN documents d ON d.id = h.doc_id";

/// The order of the highlights of a document. The offsets of the pages of a PDF and of its text cannot be compared, so on each page
/// those of the page come first. The same order is in `lists.ts` and in `highlight.ts`.
pub const HL_ORDER: &str = "coalesce(h.page, h.text_page, 0), h.page IS NULL, h.start_offset, h.created_at, h.id";

pub fn row_to_highlight(r: &PgRow) -> sqlx::Result<Highlight> {
    Ok(Highlight {
        id: r.try_get("id")?,
        doc_id: r.try_get("doc_id")?,
        text: r.try_get("text")?,
        note: r.try_get("note")?,
        color: r.try_get("color")?,
        tags: r.try_get("tags")?,
        start_offset: r.try_get("start_offset")?,
        end_offset: r.try_get("end_offset")?,
        created_at: db::ts(r.try_get("created_at")?),
        updated_at: db::ts(r.try_get("updated_at")?),
        page: r.try_get("page")?,
        text_page: r.try_get("text_page")?,
        image: r.try_get("image")?,
        review: r.try_get("review")?,
        doc_title: None,
        image_hash: None,
    })
}

/// A row of `SELECT_HL_WITH_DOC`.
pub fn row_to_highlight_with_doc(r: &PgRow) -> sqlx::Result<Highlight> {
    let highlight = row_to_highlight(r)?;
    let image_hash = if highlight.image.is_some() { Some(r.try_get("image_hash")?) } else { None };
    Ok(Highlight { doc_title: r.try_get("doc_title")?, image_hash, ..highlight })
}

/// A highlight belongs to the user of its document.
async fn load_highlight(conn: &mut PgConnection, user: &UserId, id: &str) -> sqlx::Result<Highlight> {
    let sql = format!("{SELECT_HL} JOIN documents d ON d.id = h.doc_id WHERE h.id = $1 AND d.user_id = $2");
    row_to_highlight(&sqlx::query(AssertSqlSafe(sql)).bind(id).bind(user).fetch_one(conn).await?)
}

pub(crate) async fn list_doc_highlights(
    State(state): State<AppState>,
    user: Caller,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<Highlight>>> {
    let mut conn = state.db.acquire().await?;
    sqlx::query("SELECT 1 FROM documents WHERE id = $1 AND user_id = $2").bind(&id).bind(&user.id).fetch_one(&mut *conn).await?;
    let sql = format!(
        "{SELECT_HL} JOIN documents d ON d.id = h.doc_id WHERE h.doc_id = $1 AND d.user_id = $2
         ORDER BY {HL_ORDER}"
    );
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(&id).bind(&user.id).fetch_all(&mut *conn).await?;
    Ok(Json(rows.iter().map(row_to_highlight).collect::<sqlx::Result<_>>()?))
}

#[derive(Deserialize)]
pub(crate) struct HighlightParams {
    /// Only highlights with this tag, exactly as it is stored.
    tag: Option<String>,
    /// `never`: only those that the daily review does not show any more, so that the user can find them again.
    review: Option<String>,
    /// Only highlights that are new or changed after this time.
    updated_after: Option<String>,
    /// At most 1,000, and 500 without a value. As in the list of documents, one more than needed says if there are more.
    limit: Option<i64>,
    offset: Option<i64>,
}

pub(crate) async fn list_highlights(
    State(state): State<AppState>,
    user: Caller,
    Query(p): Query<HighlightParams>,
) -> ApiResult<Json<Vec<Highlight>>> {
    let after = p.updated_after.as_deref().map(|t| time_param("updated_after", t)).transpose()?;
    let sql = format!(
        "{SELECT_HL_WITH_DOC} WHERE d.user_id = $1 AND d.deleted_at IS NULL AND ($2::text IS NULL OR $2 = ANY (h.tags))
           AND ($3::text IS NULL OR h.review = $3) AND ($4::timestamptz IS NULL OR h.updated_at > $4)
         ORDER BY h.created_at DESC, h.id LIMIT $5 OFFSET $6"
    );
    let rows = sqlx::query(AssertSqlSafe(sql))
        .bind(&user.id)
        .bind(p.tag.map(db::clean))
        .bind(p.review.map(db::clean))
        .bind(after)
        .bind(p.limit.unwrap_or(500).clamp(1, 1000))
        .bind(p.offset.unwrap_or(0).max(0))
        .fetch_all(&state.db)
        .await?;
    Ok(Json(rows.iter().map(row_to_highlight_with_doc).collect::<sqlx::Result<_>>()?))
}

/// The tags in use on highlights, each with the number of highlights. The Trash does not count, as in the list.
pub(crate) async fn list_highlight_tags(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.name, count(DISTINCT h.id) FROM highlights h JOIN documents d ON d.id = h.doc_id CROSS JOIN unnest(h.tags) AS t (name)
         WHERE d.user_id = $1 AND d.deleted_at IS NULL GROUP BY t.name ORDER BY t.name COLLATE \"C\"",
    )
    .bind(&user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(|(name, count)| json!({ "name": name, "count": count })).collect()))
}

#[derive(Deserialize)]
pub(crate) struct HighlightBody {
    /// A UUID that the client made, so that it can send the same highlight again when it got no answer.
    id: Option<String>,
    text: String,
    start_offset: i64,
    end_offset: i64,
    #[serde(default)]
    page: Option<i64>,
    #[serde(default)]
    text_page: Option<i64>,
    /// For a highlight of an image: its address in the stored HTML. The range is empty then.
    #[serde(default)]
    image: Option<String>,
    note: Option<String>,
    color: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    /// See `review_of`. A highlight that takes the place of another one keeps it, and one that waited on a device can have got it there.
    review: Option<String>,
    /// The client shows the text of the feed. If the full page has replaced that text, the offsets are wrong.
    #[serde(default)]
    feed_text: bool,
    /// The `content_rev` of the text that the client shows. If a new version has replaced that text (refetch.rs), the offsets are wrong.
    content_rev: Option<i64>,
}

/// For offsets into a text that is not there any more.
fn other_text() -> AppError {
    AppError::conflict("A new version has replaced the text of this article. Select the text again.")
}

/// The longest address of an image that can be highlighted, in bytes.
const MAX_IMAGE_ADDRESS: usize = 4000;

/// The address of a highlighted image as it is stored. It must be the one of the stored HTML, so nothing is made shorter.
fn image_address(address: String) -> ApiResult<String> {
    let address = db::clean(address);
    let web = |scheme: &str| address.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    if address.len() > MAX_IMAGE_ADDRESS || !(web("http://") || web("https://")) || address.contains(char::is_control) {
        return Err(AppError::bad_request("The address of this image is not valid, so it cannot be highlighted."));
    }
    Ok(address)
}

/// The frequency in the daily review as it is stored: nothing for `normal`.
fn review_of(review: &str) -> ApiResult<Option<&str>> {
    match review {
        "normal" => Ok(None),
        "often" | "rarely" | "never" => Ok(Some(review)),
        _ => Err(AppError::bad_request("review must be often, normal, rarely or never")),
    }
}

pub(crate) async fn create_highlight(
    State(state): State<AppState>,
    user: User,
    Path(doc_id): Path<String>,
    Json(body): Json<HighlightBody>,
) -> ApiResult<Json<Highlight>> {
    let image = body.image.clone().map(image_address).transpose()?;
    if image.is_none() {
        check_range(body.start_offset, body.end_offset, &body.text)?;
    }
    if image.is_some() && (body.end_offset != body.start_offset || body.start_offset < 0) {
        return Err(AppError::bad_request("a highlight of an image has no text"));
    }
    if image.is_some() && (body.page.is_some() || body.text_page.is_some()) {
        return Err(AppError::bad_request(NO_PDF_IMAGES));
    }
    if body.page.or(body.text_page).is_some_and(|p| p < 1) {
        return Err(AppError::bad_request("the page number must be 1 or more"));
    }
    if body.page.is_some() && body.text_page.is_some() {
        return Err(AppError::bad_request("a highlight is on a page or in the text, not both"));
    }
    let review = body.review.as_deref().map(review_of).transpose()?.flatten();
    // One answer for an id that is no UUID and for one that belongs to something else, so it says nothing about the other highlight.
    let not_valid = || AppError::bad_request("The id of the highlight is not valid.");
    let id = match &body.id {
        Some(id) => uuid::Uuid::parse_str(id).map_err(|_| not_valid())?,
        None => uuid::Uuid::new_v4(),
    }
    .to_string();
    let now = db::now();
    let mut tx = db::change(&state, &user.id).await?;
    lock_doc(&mut tx, &user.id, &doc_id).await?;
    if body.id.is_some() {
        match load_highlight(&mut tx, &user.id, &id).await {
            // It came before, and only the answer was lost. What changed since then stays.
            Ok(highlight) if highlight.doc_id == doc_id => return Ok(Json(highlight)),
            Ok(_) => return Err(not_valid()),
            Err(sqlx::Error::RowNotFound) => {}
            Err(e) => return Err(e.into()),
        }
    }
    if body.feed_text {
        let replaced: bool =
            sqlx::query_scalar("SELECT full_text IS NOT DISTINCT FROM 'done' FROM documents WHERE id = $1 AND user_id = $2")
                .bind(&doc_id)
                .bind(&user.id)
                .fetch_one(&mut *tx)
                .await?;
        if replaced {
            return Err(AppError::conflict("The full article has replaced this text. Select the text again."));
        }
    }
    if refetch::is_replaced(&mut tx, &user.id, &doc_id, body.content_rev).await? {
        return Err(other_text());
    }
    if body.page.is_none() {
        let range = TextRange {
            start: body.start_offset,
            end: body.end_offset,
            text: &body.text,
            text_page: body.text_page,
            image: image.is_some(),
        };
        check_text_offsets(&mut tx, &user.id, &doc_id, range).await?;
    }
    let made = sqlx::query(
        "INSERT INTO highlights (id, doc_id, text, note, color, tags, start_offset, end_offset, page, text_page, image, review, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $13) ON CONFLICT (id) DO NOTHING",
    )
    .bind(&id)
    .bind(&doc_id)
    .bind(db::clean(body.text))
    .bind(body.note.and_then(db::clean_or_none))
    .bind(body.color.unwrap_or_else(|| "yellow".into()))
    .bind(db::clean_tags(&body.tags))
    .bind(body.start_offset)
    .bind(body.end_offset)
    .bind(body.page)
    .bind(body.text_page)
    .bind(image)
    .bind(review)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    // Another user has it. The transaction ends here, so nothing changed.
    if made.rows_affected() == 0 {
        return Err(not_valid());
    }
    sqlx::query("UPDATE documents SET updated_at = $1 WHERE id = $2 AND user_id = $3")
        .bind(now)
        .bind(&doc_id)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    let highlight = load_highlight(&mut tx, &user.id, &id).await?;
    tx.commit().await?;
    Ok(Json(highlight))
}

const NO_PDF_IMAGES: &str = "An image in a PDF cannot be highlighted.";

/// What every highlight of text needs, before anything is looked up.
pub fn check_range(start: i64, end: i64, text: &str) -> ApiResult<()> {
    if start < 0 {
        return Err(AppError::bad_request("start_offset must be 0 or more"));
    }
    if end <= start || db::clean(text.to_string()).trim().is_empty() {
        return Err(AppError::bad_request("the highlight is empty"));
    }
    Ok(())
}

/// Where a highlight is in the text of an article or of a PDF.
struct TextRange<'a> {
    start: i64,
    end: i64,
    text: &'a str,
    text_page: Option<i64>,
    image: bool,
}

/// A highlight in the text view of a PDF must fit the text. The offsets of a client can be into a text that a newer version of Margin
/// has replaced (see `store_reflow` in jobs/pdf.rs), so the words are compared too. The document is locked, and the text cannot change
/// between this and the write. An article has no such check.
async fn check_text_offsets(tx: &mut PgConnection, user: &UserId, id: &str, range: TextRange<'_>) -> ApiResult<()> {
    let (category, state, html): (String, Option<String>, String) = sqlx::query_as(
        "SELECT category, pdf_text, CASE WHEN category = 'pdf' THEN content_html ELSE '' END FROM documents WHERE id = $1 AND user_id = $2",
    )
    .bind(id)
    .bind(user)
    .fetch_one(tx)
    .await?;
    if category != "pdf" {
        return if range.text_page.is_some() { Err(AppError::bad_request("Only a PDF has pages.")) } else { Ok(()) };
    }
    if range.image {
        return Err(AppError::bad_request(NO_PDF_IMAGES));
    }
    if !matches!(state.as_deref(), Some("done" | "truncated")) {
        return Err(AppError::bad_request("This PDF has no text view yet."));
    }
    let text: Vec<u16> = parser::pdf_text_content(&html).encode_utf16().collect();
    let place = usize::try_from(range.start).ok().zip(usize::try_from(range.end).ok());
    let there = place.and_then(|(start, end)| text.get(start..end)).map(String::from_utf16_lossy);
    // White space can differ: the client writes one space for a new paragraph.
    let words = |s: &str| s.chars().filter(|c| !c.is_whitespace() && !matches!(c, '\0' | '\u{feff}')).collect::<String>();
    // The new text can be shorter than the old one, so a place outside of it means the same as other words.
    if there.is_none_or(|t| words(&t) != words(range.text)) {
        return Err(AppError::conflict(
            "Margin has made the text of this PDF again, and it is a little different now. Select the text again.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
pub(crate) struct HighlightPatch {
    note: Option<String>,
    color: Option<String>,
    /// All tags that the highlight has from now on.
    tags: Option<Vec<String>>,
    /// Only what changes, after `tags`. The other tags stay.
    #[serde(default)]
    add_tags: Vec<String>,
    #[serde(default)]
    remove_tags: Vec<String>,
    /// Another range for a highlight of text: these three together.
    start_offset: Option<i64>,
    end_offset: Option<i64>,
    text: Option<String>,
    /// Goes with the range: the page where it begins now, for the text view of a PDF. Without it, that page is not known any more.
    text_page: Option<i64>,
    /// Goes with the range too: as in `HighlightBody`.
    content_rev: Option<i64>,
    /// How often the daily review shows it: often | normal | rarely | never.
    review: Option<String>,
}

pub(crate) async fn update_highlight(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<HighlightPatch>,
) -> ApiResult<Json<Highlight>> {
    let note = body.note.map(db::clean_or_none);
    let range = match (body.start_offset, body.end_offset, body.text) {
        (Some(start), Some(end), Some(text)) => Some((start, end, text)),
        (None, None, None) if body.text_page.is_none() => None,
        _ => return Err(AppError::bad_request("a new range needs start_offset, end_offset and text")),
    };
    if let Some((start, end, text)) = &range {
        check_range(*start, *end, text)?;
    }
    if body.text_page.is_some_and(|p| p < 1) {
        return Err(AppError::bad_request("the page number must be 1 or more"));
    }
    let review = body.review.as_deref().map(review_of).transpose()?;
    let mut tx = db::change(&state, &user.id).await?;
    if let Some((start, end, text)) = &range {
        // The document first, as in `create_highlight`, so that nothing replaces its text in the meantime.
        let highlight = load_highlight(&mut tx, &user.id, &id).await?;
        lock_doc(&mut tx, &user.id, &highlight.doc_id).await?;
        if highlight.page.is_some() {
            return Err(AppError::bad_request("The range of a highlight on a page of a PDF cannot be changed."));
        }
        if highlight.image.is_some() {
            return Err(AppError::bad_request("a highlight of an image has no text"));
        }
        if refetch::is_replaced(&mut tx, &user.id, &highlight.doc_id, body.content_rev).await? {
            return Err(other_text());
        }
        let range = TextRange { start: *start, end: *end, text, text_page: body.text_page, image: false };
        check_text_offsets(&mut tx, &user.id, &highlight.doc_id, range).await?;
    }
    // The answer has the row as it is now, so nothing changes it between the statements.
    sqlx::query("SELECT 1 FROM highlights h JOIN documents d ON d.id = h.doc_id WHERE h.id = $1 AND d.user_id = $2 FOR NO KEY UPDATE OF h")
        .bind(&id)
        .bind(&user.id)
        .fetch_one(&mut *tx)
        .await?;
    let tags = if body.tags.is_none() && body.add_tags.is_empty() && body.remove_tags.is_empty() {
        None
    } else {
        let mut tags = match body.tags {
            Some(tags) => db::clean_tags(&tags),
            None => load_highlight(&mut tx, &user.id, &id).await?.tags,
        };
        let remove = db::clean_tags(&body.remove_tags);
        tags.retain(|t| !remove.contains(t));
        tags.extend(body.add_tags);
        Some(db::clean_tags(&tags))
    };
    let new_range = range.is_some();
    let (start, end, text) = range.map_or((None, None, None), |(start, end, text)| (Some(start), Some(end), Some(db::clean(text))));
    sqlx::query(
        "UPDATE highlights SET note = CASE WHEN $2 THEN $3 ELSE note END, color = coalesce($4, color), tags = coalesce($5, tags), updated_at = $6,
            start_offset = coalesce($8, start_offset), end_offset = coalesce($9, end_offset), text = coalesce($10, text),
            text_page = CASE WHEN $11 THEN $12 ELSE text_page END, review = CASE WHEN $13 THEN $14 ELSE review END
         WHERE id = $1 AND EXISTS (SELECT 1 FROM documents d WHERE d.id = doc_id AND d.user_id = $7)",
    )
    .bind(&id)
    .bind(note.is_some())
    .bind(note.flatten())
    .bind(body.color)
    .bind(tags)
    .bind(db::now())
    .bind(&user.id)
    .bind(start)
    .bind(end)
    .bind(text)
    .bind(new_range)
    .bind(body.text_page)
    .bind(review.is_some())
    .bind(review.flatten())
    .execute(&mut *tx)
    .await?;
    let highlight = load_highlight(&mut tx, &user.id, &id).await?;
    tx.commit().await?;
    Ok(Json(highlight))
}

pub(crate) async fn delete_highlight(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    let done = sqlx::query("DELETE FROM highlights h USING documents d WHERE h.id = $1 AND d.id = h.doc_id AND d.user_id = $2")
        .bind(id)
        .bind(&user.id);
    let mut tx = db::change(&state, &user.id).await?;
    found(done.execute(&mut *tx).await?)?;
    tx.commit().await?;
    Ok(Json(json!({ "ok": true })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::Api;

    #[tokio::test]
    async fn tags_of_a_highlight_follow_the_rules_for_tags_of_a_document() {
        let api = Api::new().await;
        api.doc("a", "a", "text").await;
        let sent = json!([" Two Words ", "two words", "b,c", "#c", "\u{1f600}", "", "  ", "n\0ul", "Ä", "x".repeat(600)]);
        let stored = json!(["#c", "b,c", "nul", "two words", "x".repeat(500), "ä", "\u{1f600}"]);
        let made =
            api.ok("POST", "/api/documents/a/highlights", json!({ "text": "t", "start_offset": 0, "end_offset": 1, "tags": sent })).await;
        assert_eq!(made["tags"], stored);
        let path = format!("/api/highlights/{}", made["id"].as_str().unwrap());
        // Another change leaves the tags as they are.
        assert_eq!(api.ok("PATCH", &path, json!({ "note": "n" })).await["tags"], stored);
        assert_eq!(api.ok("PATCH", &path, json!({ "tags": [] })).await["tags"], json!([]));
        let changed = api.ok("PATCH", &path, json!({ "tags": sent })).await;
        assert_eq!((&changed["tags"], &changed["note"]), (&stored, &json!("n")));
        // A document stores the same tags in the same way.
        assert_eq!(api.ok("PATCH", "/api/documents/a", json!({ "tags": sent })).await["tags"], stored);
    }

    #[tokio::test]
    async fn highlights_by_tag_and_the_tags_in_use() {
        let api = Api::new().await;
        for id in ["a", "b", "gone"] {
            api.doc(id, id, "text").await;
        }
        let mut ids = vec![];
        for (doc, text, tags) in [
            ("a", "1", json!(["idea", "x & y"])),
            ("b", "2", json!(["idea"])),
            ("b", "3", json!([])),
            ("gone", "4", json!(["idea", "lost"])),
        ] {
            let made = api
                .ok(
                    "POST",
                    &format!("/api/documents/{doc}/highlights"),
                    json!({ "text": text, "start_offset": 0, "end_offset": 1, "tags": tags }),
                )
                .await;
            ids.push(made["id"].as_str().unwrap().to_string());
        }
        api.ok("DELETE", "/api/documents/gone", json!(null)).await;
        let api = &api;
        let texts = async |query: &str| {
            let found = api.ok("GET", &format!("/api/highlights{query}"), json!(null)).await;
            let mut texts: Vec<String> = found.as_array().unwrap().iter().map(|h| h["text"].as_str().unwrap().to_string()).collect();
            texts.sort();
            texts.concat()
        };
        let tags = async || api.ok("GET", "/api/highlights/tags", json!(null)).await;
        assert_eq!(tags().await, json!([{ "name": "idea", "count": 2 }, { "name": "x & y", "count": 1 }]));
        for (query, expected) in
            [("", "123"), ("?tag=idea", "12"), ("?tag=x%20%26%20y", "1"), ("?tag=ide", ""), ("?tag=lost", ""), ("?tag=%00", "")]
        {
            assert_eq!(texts(query).await, expected, "{query}");
        }

        // The filter comes before the limit of the list: this highlight is older than 500 others.
        api.db
            .run(
                "INSERT INTO highlights (id, doc_id, text, tags, start_offset, end_offset, created_at, updated_at)
            SELECT 'n' || n, 'a', 'n', '{}', 0, 1, now() + interval '1 minute', now() FROM generate_series(1, 500) n",
            )
            .await;
        assert_eq!((texts("").await, texts("?tag=x%20%26%20y").await), ("n".repeat(500), "1".into()));

        // The tag is gone with its last highlight.
        api.ok("PATCH", &format!("/api/highlights/{}", ids[0]), json!({ "tags": ["idea"] })).await;
        assert_eq!((tags().await, texts("?tag=x%20%26%20y").await), (json!([{ "name": "idea", "count": 2 }]), String::new()));
    }
}
