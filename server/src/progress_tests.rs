//! How far a user read: the place of now (`reading_progress`) and the furthest one (`furthest_progress`).

use crate::testdb::{TestDb, TestServer};
use serde_json::{json, Value};

/// Each request with the two values that the document has after it. Both start at 0.
#[tokio::test]
async fn the_furthest_place_goes_back_only_when_the_user_says_so() {
    let s = TestServer::new(TestDb::new().await);
    let token = s.session(&s.db.user("a").await).await;
    s.db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES ('a', 'd', 'T', now(), now())").await;
    let steps: [(&str, Value, f64, f64); 21] = [
        ("reading on", json!({ "reading_progress": 0.6 }), 0.6, 0.6),
        ("back to look something up", json!({ "reading_progress": 0.2 }), 0.2, 0.6),
        ("back to the top", json!({ "reading_progress": 0 }), 0.0, 0.6),
        ("another change", json!({ "note": "n", "location": "later", "seen": true }), 0.0, 0.6),
        ("read further and went back, offline", json!({ "reading_progress": 0.1, "furthest_progress": 0.7 }), 0.1, 0.7),
        ("another device that was not as far", json!({ "reading_progress": 0.3, "furthest_progress": 0.4 }), 0.3, 0.7),
        ("a device whose place is not sent", json!({ "furthest_progress": 0.8 }), 0.3, 0.8),
        ("the same again", json!({ "furthest_progress": 0.8 }), 0.3, 0.8),
        ("a lower one alone", json!({ "furthest_progress": 0 }), 0.3, 0.8),
        ("looked something up further on", json!({ "reading_progress": 0.9, "furthest_progress": 0.5 }), 0.9, 0.8),
        ("and nothing was read", json!({ "reading_progress": 0.95, "furthest_progress": 0 }), 0.95, 0.8),
        ("a client that does not know the furthest place", json!({ "reading_progress": 0.9 }), 0.9, 0.9),
        ("null is nothing", json!({ "reading_progress": null, "furthest_progress": null }), 0.9, 0.9),
        ("less than 0", json!({ "reading_progress": -1, "furthest_progress": -1 }), 0.0, 0.9),
        ("more than 1", json!({ "furthest_progress": 7 }), 0.0, 1.0),
        ("set here, with the place", json!({ "reading_progress": 0.3, "furthest_here": true }), 0.3, 0.3),
        ("the same again", json!({ "reading_progress": 0.3, "furthest_here": true }), 0.3, 0.3),
        (
            "set here goes before a furthest place",
            json!({ "reading_progress": 0.4, "furthest_progress": 0.9, "furthest_here": true }),
            0.4,
            0.4,
        ),
        ("back again", json!({ "reading_progress": 0.1, "furthest_progress": 0 }), 0.1, 0.4),
        ("set here, at the place that the server has", json!({ "furthest_here": true }), 0.1, 0.1),
        ("not set here", json!({ "reading_progress": 0.2, "furthest_here": false }), 0.2, 0.2),
    ];
    for (name, body, place, furthest) in steps {
        let (status, d) = s.json(Some(&token), "PATCH", "/api/documents/d", body).await;
        assert_eq!(status, 200, "{name}: {d}");
        assert_eq!((d["reading_progress"].as_f64(), d["furthest_progress"].as_f64()), (Some(place), Some(furthest)), "{name}");
        // The answer is what is stored.
        let (_, stored) = s.json(Some(&token), "GET", "/api/documents/d", json!(null)).await;
        assert_eq!(
            (&stored["reading_progress"], &stored["furthest_progress"]),
            (&d["reading_progress"], &d["furthest_progress"]),
            "{name}"
        );
    }
}

#[tokio::test]
async fn another_user_changes_nothing() {
    let s = TestServer::new(TestDb::new().await);
    let (_, b) = (s.db.user("a").await, s.session(&s.db.user("b").await).await);
    s.db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES ('a', 'd', 'T', now(), now())").await;
    let theirs = s.json(Some(&b), "PATCH", "/api/documents/d", json!({ "furthest_progress": 1 })).await;
    assert_eq!((theirs.0, &theirs), (404, &s.json(Some(&b), "PATCH", "/api/documents/nothing", json!({ "furthest_progress": 1 })).await));
    assert_eq!(s.db.count("SELECT count(*) FROM documents WHERE furthest_progress = 0").await, 1);
}

/// Documents from before the column get it from `reading_progress`, and no client has to load anything again.
#[tokio::test]
async fn the_migration_fills_the_furthest_place_without_a_change_for_the_sync() {
    let db = TestDb::before(17).await;
    let owner = db.owner.as_str().to_string();
    for (id, progress) in [("none", 0.0), ("some", 0.4), ("all", 1.0)] {
        sqlx::query(
            "INSERT INTO documents (user_id, id, title, saved_at, updated_at, reading_progress) VALUES ($1, $2, 'T', now(), now(), $3)",
        )
        .bind(&owner)
        .bind(id)
        .bind(progress)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    let numbers = async || -> Vec<(String, i64, i64)> {
        let mut all = sqlx::query_as("SELECT id, rev, content_rev FROM documents ORDER BY id").fetch_all(&db.pool).await.unwrap();
        all.extend(
            sqlx::query_as::<_, (String, i64, i64)>("SELECT user_id, rev, pruned_rev FROM sync_state ORDER BY user_id")
                .fetch_all(&db.pool)
                .await
                .unwrap(),
        );
        all
    };
    let before = numbers().await;
    assert!(before.len() == 4 && before.iter().all(|(_, rev, _)| *rev > 0), "{before:?}");
    crate::db::migrate(&db.pool).await.unwrap();
    assert_eq!(numbers().await, before);
    let filled: Vec<(String, f64)> =
        sqlx::query_as("SELECT id, furthest_progress FROM documents ORDER BY id").fetch_all(&db.pool).await.unwrap();
    assert_eq!(filled, [("all".to_string(), 1.0), ("none".to_string(), 0.0), ("some".to_string(), 0.4)]);
    // From now on a new furthest place is a change.
    db.run("UPDATE documents SET furthest_progress = 0.5 WHERE id = 'some'").await;
    assert_ne!(numbers().await, before);
}
