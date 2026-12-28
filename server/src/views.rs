//! Filtered views: saved queries with a name. The language of the queries is in filter.rs.

use crate::auth::{Caller, User, UserId};
use crate::error::{found, ApiResult, AppError};
use crate::{db, filter, AppState};
use axum::extract::{Path, State};
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgConnection, Row};

pub const SELECT_VIEW: &str = "SELECT v.id, v.name, v.query, v.icon, v.pinned, v.on_home, v.show_count, v.split, v.sort, v.position, v.created_at, v.rev FROM views v";

/// A view without its count.
pub fn view_json(r: &PgRow) -> sqlx::Result<Value> {
    Ok(json!({
        "id": r.try_get::<String, _>("id")?, "name": r.try_get::<String, _>("name")?, "query": r.try_get::<String, _>("query")?,
        "icon": r.try_get::<Option<String>, _>("icon")?, "pinned": r.try_get::<bool, _>("pinned")?, "on_home": r.try_get::<bool, _>("on_home")?,
        "show_count": r.try_get::<bool, _>("show_count")?, "split": r.try_get::<String, _>("split")?, "sort": r.try_get::<String, _>("sort")?,
    }))
}

async fn count_view(state: &AppState, user: &UserId, query: &str) -> Option<i64> {
    let mut args = vec![];
    let clause = filter::compile(user, query, &mut args).ok()?;
    let sql = format!("SELECT count(*) FROM documents d WHERE d.deleted_at IS NULL AND {clause}");
    filter::query(sql, args).fetch_one(&state.db).await.ok()?.try_get(0).ok()
}

/// All views with their counts. Call this after the commit of a change: a count that fails must not undo it.
async fn views_json(state: &AppState, user: &UserId) -> sqlx::Result<Vec<Value>> {
    let sql = format!("{SELECT_VIEW} WHERE v.user_id = $1 ORDER BY v.position, v.created_at, v.id");
    let rows = sqlx::query(AssertSqlSafe(sql)).bind(user).fetch_all(&state.db).await?;
    let mut out = vec![];
    for r in rows {
        let mut view = view_json(&r)?;
        let count = if r.try_get("show_count")? { count_view(state, user, r.try_get("query")?).await } else { None };
        view["count"] = json!(count);
        out.push(view);
    }
    Ok(out)
}

pub(crate) async fn list_views(State(state): State<AppState>, user: Caller) -> ApiResult<Json<Vec<Value>>> {
    Ok(Json(views_json(&state, &user.id).await?))
}

#[derive(Deserialize)]
pub(crate) struct ViewBody {
    name: Option<String>,
    query: Option<String>,
    icon: Option<String>,
    pinned: Option<bool>,
    on_home: Option<bool>,
    show_count: Option<bool>,
    split: Option<String>,
    sort: Option<String>,
}

async fn apply_view(conn: &mut PgConnection, user: &UserId, id: &str, body: ViewBody) -> ApiResult<()> {
    let name = body.name.and_then(db::clean_or_none);
    let query = body.query.map(|q| q.trim().to_string());
    if let Some(query) = &query {
        filter::check(query).map_err(AppError::bad_request)?;
    }
    if body.split.as_deref().is_some_and(|s| !matches!(s, "none" | "location" | "seen")) {
        return Err(AppError::bad_request("unknown split"));
    }
    // An empty icon removes it.
    let icon = body.icon.map(db::clean_or_none);
    let done = sqlx::query(
        "UPDATE views SET name = coalesce($2, name), query = coalesce($3, query), icon = CASE WHEN $4 THEN $5 ELSE icon END,
            pinned = coalesce($6, pinned), on_home = coalesce($7, on_home), show_count = coalesce($8, show_count),
            split = coalesce($9, split), sort = coalesce($10, sort)
         WHERE id = $1 AND user_id = $11",
    )
    .bind(id)
    .bind(name)
    .bind(query)
    .bind(icon.is_some())
    .bind(icon.flatten())
    .bind(body.pinned)
    .bind(body.on_home)
    .bind(body.show_count)
    .bind(body.split)
    .bind(body.sort)
    .bind(user)
    .execute(conn)
    .await?;
    found(done)
}

pub(crate) async fn create_view(State(state): State<AppState>, user: User, Json(body): Json<ViewBody>) -> ApiResult<Json<Value>> {
    let name =
        body.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| AppError::bad_request("the view needs a name"))?;
    let query = body.query.as_deref().map(str::trim).unwrap_or("");
    filter::check(query).map_err(AppError::bad_request)?;
    let id = uuid::Uuid::new_v4().to_string();
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ViewOrder, &user.id).await?;
    sqlx::query(
        "INSERT INTO views (id, name, query, position, created_at, user_id)
         SELECT $1, $2, $3, coalesce(max(position), 0) + 1, $4, $5 FROM views WHERE user_id = $5",
    )
    .bind(&id)
    .bind(name)
    .bind(query)
    .bind(db::now())
    .bind(&user.id)
    .execute(&mut *tx)
    .await?;
    apply_view(&mut tx, &user.id, &id, body).await?;
    tx.commit().await?;
    Ok(Json(json!({ "id": id, "views": views_json(&state, &user.id).await? })))
}

pub(crate) async fn update_view(
    State(state): State<AppState>,
    user: User,
    Path(id): Path<String>,
    Json(body): Json<ViewBody>,
) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = db::change(&state, &user.id).await?;
    apply_view(&mut tx, &user.id, &id, body).await?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

#[derive(Deserialize)]
pub(crate) struct OrderBody {
    ids: Vec<String>,
}

/// Puts the listed views first, in the order of the list. The others keep their order and come after them: a client
/// does not have to know a view that was just made on another device. An id that is not a view of this user is skipped:
/// the view can be deleted a moment ago.
pub(crate) async fn order_views(State(state): State<AppState>, user: User, Json(body): Json<OrderBody>) -> ApiResult<Json<Vec<Value>>> {
    let mut seen = std::collections::HashSet::new();
    if !body.ids.iter().all(|id| seen.insert(id)) {
        return Err(AppError::bad_request("A view is in the list twice."));
    }
    let mut tx = db::change(&state, &user.id).await?;
    db::lock(&mut tx, db::Lock::ViewOrder, &user.id).await?;
    let mut others: Vec<String> =
        sqlx::query_scalar("SELECT id FROM views WHERE user_id = $1 ORDER BY position, created_at, id FOR NO KEY UPDATE")
            .bind(&user.id)
            .fetch_all(&mut *tx)
            .await?;
    let mut order = vec![];
    for id in &body.ids {
        if let Some(i) = others.iter().position(|o| o == id) {
            order.push(others.remove(i));
        }
    }
    order.append(&mut others);
    sqlx::query("UPDATE views v SET position = o.position FROM unnest($1::text[]) WITH ORDINALITY o (id, position) WHERE v.id = o.id AND v.user_id = $2")
        .bind(&order)
        .bind(&user.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

pub(crate) async fn delete_view(State(state): State<AppState>, user: User, Path(id): Path<String>) -> ApiResult<Json<Vec<Value>>> {
    let mut tx = db::change(&state, &user.id).await?;
    found(sqlx::query("DELETE FROM views WHERE id = $1 AND user_id = $2").bind(id).bind(&user.id).execute(&mut *tx).await?)?;
    tx.commit().await?;
    Ok(Json(views_json(&state, &user.id).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::Api;
    use axum::http::StatusCode;

    #[tokio::test]
    async fn views_and_settings() {
        let api = Api::new().await;
        db::prepare(&api.db.pool).await.unwrap();
        // A second start does not add the built-in views again.
        db::prepare(&api.db.pool).await.unwrap();
        api.doc("a", "Rust", "").await;
        let made = api.ok("POST", "/api/views", json!({ "name": "R", "query": "rust", "show_count": true, "icon": "" })).await;
        let views = made["views"].as_array().unwrap();
        assert_eq!(views.len(), 5);
        assert_eq!((&views[4]["name"], &views[4]["count"], &views[4]["icon"]), (&json!("R"), &json!(1), &Value::Null));
        let path = format!("/api/views/{}", made["id"].as_str().unwrap());
        // A change that is not valid changes nothing.
        let (status, _) = api.call("PATCH", &path, json!({ "name": "S", "split": "nowhere" })).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(api.ok("PATCH", &path, json!({ "pinned": false })).await[4]["name"], "R");
        assert_eq!(api.ok("GET", "/api/settings", json!(null)).await, json!({}));
        let settings = json!({ "font": "serif", "lineHeight": 1.7, "nested": { "a": [1, null] } });
        api.ok("PUT", "/api/settings", settings.clone()).await;
        assert_eq!(api.ok("GET", "/api/settings", json!(null)).await, settings);
        assert_eq!(api.call("PUT", "/api/settings", json!({ "a": "\0" })).await.0, StatusCode::BAD_REQUEST);
        // As JavaScript counts, and each line end is one character. A mistake in the template is no reason to refuse it.
        for (template, status) in [
            ("a\r\n".repeat(4000), StatusCode::OK),
            ("\u{1f600}".repeat(4000), StatusCode::OK),
            ("{{".into(), StatusCode::OK),
            ("a".repeat(8001), StatusCode::BAD_REQUEST),
            ("\u{1f600}".repeat(4001), StatusCode::BAD_REQUEST),
        ] {
            let (got, answer) = api.call("PUT", "/api/settings", json!({ "notebookTemplate": template })).await;
            assert_eq!(got, status, "{answer}");
            if status != StatusCode::OK {
                assert_eq!(answer["error"], "The template for a notebook is longer than 8000 characters.");
            }
        }
        for other in [json!([1]), json!("text"), json!({ "notebookTemplate": 5 })] {
            api.ok("PUT", "/api/settings", other).await;
        }
    }

    #[tokio::test]
    async fn the_order_of_views() {
        let api = Api::new().await;
        // Two views in the same place, and a gap, as an import of an old library can leave them.
        api.db.run("DELETE FROM views").await;
        api.db
            .run(
                "INSERT INTO views (id, name, query, position, created_at, user_id)
                 SELECT v.id, v.id, '', v.position, '2026-01-01', owner() FROM (VALUES ('a', 1), ('b', 1), ('c', 5), ('d', 9)) v (id, position)",
            )
            .await;
        api.db.user("other").await;
        api.db.run("INSERT INTO views (id, name, query, position, created_at, user_id) VALUES ('x', 'x', '', 7, now(), 'other')").await;
        let names = |views: &Value| views.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect::<String>();
        let order = |ids: Value| api.call("POST", "/api/views/order", json!({ "ids": ids }));

        let (status, views) = order(json!(["d", "b", "a", "c"])).await;
        assert_eq!((status, names(&views).as_str()), (StatusCode::OK, "dbac"));
        assert_eq!(api.ok("GET", "/api/views", json!(null)).await, views);
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE user_id = owner() AND position = strpos('dbac', id)").await, 4);
        // Views that are not listed keep their order and come after the others.
        assert_eq!(names(&order(json!(["c", "b"])).await.1), "cbda");
        // An empty list changes nothing.
        let (status, views) = order(json!([])).await;
        assert_eq!((status, names(&views).as_str()), (StatusCode::OK, "cbda"));

        // A repeated id changes nothing, also when it is not a view.
        for ids in [json!(["a", "b", "a"]), json!(["a", "nothing", "nothing"])] {
            assert_eq!(order(ids).await, (StatusCode::BAD_REQUEST, json!({ "error": "A view is in the list twice." })));
        }
        assert_eq!(api.ok("GET", "/api/views", json!(null)).await, views);
        // The view of another user and one that is gone are skipped, and the rest of the list counts.
        assert_eq!(order(json!(["x", "nothing"])).await, (StatusCode::OK, views));
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE user_id = owner() AND position = strpos('cbda', id)").await, 4);
        assert_eq!(names(&order(json!(["nothing", "a", "x", "c"])).await.1), "acbd");
        assert_eq!(names(&order(json!(["c", "b", "d", "a"])).await.1), "cbda");
        assert_eq!(api.db.count("SELECT count(*) FROM views WHERE id = 'x' AND position = 7 AND user_id = 'other'").await, 1);

        // A new view goes to the end, and a view that is not pinned keeps its place.
        assert_eq!(names(&api.ok("POST", "/api/views", json!({ "name": "e", "query": "tag:x" })).await["views"]), "cbdae");
        assert_eq!(names(&api.ok("PATCH", "/api/views/b", json!({ "pinned": false })).await), "cbdae");
    }
}
