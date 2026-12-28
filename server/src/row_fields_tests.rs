//! The fields of a document, a highlight, a feed and a view, in every answer that has such rows. `row_fields.json` has their names, and
//! the test of the app compares them with its types.

use crate::testdb::Api;
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn names(list: &Value) -> BTreeSet<String> {
    list.as_array().unwrap().iter().map(|n| n.as_str().unwrap().to_string()).collect()
}

fn keys(row: &Value) -> BTreeSet<String> {
    row.as_object().unwrap_or_else(|| panic!("{row}")).keys().cloned().collect()
}

/// Every field that `row_fields.json` calls `always`, and these of the others.
fn fields(kind: &str, sometimes: &[&str]) -> BTreeSet<String> {
    let all: Value = serde_json::from_str(include_str!("row_fields.json")).unwrap();
    let known = names(&all[kind]["sometimes"]);
    let mut fields = names(&all[kind]["always"]);
    for f in sometimes {
        assert!(known.contains(*f), "{f} is not in `sometimes` of {kind}");
        fields.insert(f.to_string());
    }
    fields
}

#[tokio::test]
async fn the_rows_have_the_fields_that_the_app_knows() {
    let api = Api::new().await;
    api.doc("d", "A title", "Some words").await;
    api.db
        .run("INSERT INTO feeds (id, user_id, url, title, created_at) SELECT 'f', id, 'https://a.test/feed', 'A feed', now() FROM users")
        .await;
    let new =
        |start: i64, end: i64, image: Option<&str>| json!({ "text": "Some", "start_offset": start, "end_offset": end, "image": image });
    let made = api.ok("POST", "/api/v1/documents/d/highlights", new(0, 4, None)).await;
    api.ok("POST", "/api/v1/documents/d/highlights", new(5, 5, Some("https://a.test/a.png"))).await;
    let view = api.ok("POST", "/api/v1/views", json!({ "name": "V", "query": "words__gt:1" })).await;

    let documents = |sometimes| fields("documents", sometimes);
    let list = api.ok("GET", "/api/v1/documents", json!({})).await;
    assert_eq!(keys(&list[0]), documents(&[]), "a list");
    // Only an answer about one document has its text.
    assert_eq!(keys(&api.ok("GET", "/api/v1/documents/d", json!({})).await), documents(&["content_html", "images"]), "one document");
    assert_eq!(keys(&api.ok("PATCH", "/api/v1/documents/d", json!({ "note": "n" })).await), documents(&[]), "a change of a document");

    let highlights = |sometimes| fields("highlights", sometimes);
    assert_eq!(keys(&made), highlights(&[]), "a new highlight");
    let id = made["id"].as_str().unwrap();
    assert_eq!(
        keys(&api.ok("PATCH", &format!("/api/v1/highlights/{id}"), json!({ "color": "pink" })).await),
        highlights(&[]),
        "a change of a highlight"
    );
    for h in api.ok("GET", "/api/v1/documents/d/highlights", json!({})).await.as_array().unwrap() {
        assert_eq!(keys(h), highlights(&[]), "the highlights of a document");
    }
    // The list of all has the title of the document, and says of an image if it has a copy.
    let all = api.ok("GET", "/api/v1/highlights", json!({})).await;
    assert_eq!(all.as_array().unwrap().len(), 2);
    for h in all.as_array().unwrap() {
        let sometimes: &[&str] = if h["image"].is_null() { &["doc_title"] } else { &["doc_title", "image_hash"] };
        assert_eq!(keys(h), highlights(sometimes), "all highlights");
    }

    let feeds = fields("feeds", &[]);
    assert_eq!(keys(&api.ok("GET", "/api/v1/feeds", json!({})).await[0]), feeds, "the feeds");
    let views = fields("views", &[]);
    assert_eq!(keys(&view["views"][0]), views, "a new view");
    assert_eq!(keys(&api.ok("GET", "/api/v1/views", json!({})).await[0]), views, "the views");

    // A sync leaves out what a client counts itself, and has what it needs for the order. `SyncPage` in the app says the same.
    let sync = api.ok("GET", "/api/v1/sync", json!({})).await;
    let instead = |mut fields: BTreeSet<String>, without: &str, with: &[&str]| {
        assert!(fields.remove(without));
        fields.extend(with.iter().map(|f| f.to_string()));
        fields
    };
    assert_eq!(keys(&sync["documents"][0]), documents(&[]), "a document in a sync");
    assert_eq!(keys(&sync["highlights"][0]), highlights(&[]), "a highlight in a sync");
    assert_eq!(keys(&sync["feeds"][0]), instead(feeds, "unseen", &["created_at"]), "a feed in a sync");
    assert_eq!(keys(&sync["views"][0]), instead(views, "count", &["position", "created_at"]), "a view in a sync");
}
