//! One document for one page, however its address is written, and lists that load in pages.

use crate::testdb::{Send, TestDb, TestServer};
use crate::{address, db, feeds, lists};
use serde_json::{json, Value};

struct Setup {
    s: TestServer,
    session: String,
}

impl Setup {
    async fn new() -> Setup {
        let s = TestServer::new(TestDb::new().await);
        let session = s.session(&s.db.user("a").await).await;
        Setup { s, session }
    }

    async fn ok(&self, method: &str, path: &str, body: Value) -> Value {
        let (status, v) = self.s.json(Some(&self.session), method, path, body).await;
        assert_eq!(status, 200, "{method} {path}: {v}");
        v
    }

    async fn save(&self, url: &str) -> Value {
        self.ok("POST", "/api/documents", json!({ "url": url })).await
    }

    async fn import(&self, dry_run: bool, links: &str) -> Value {
        let form = vec![("dry_run", None, dry_run.to_string()), ("file", Some("links.txt"), links.to_string())];
        let (status, text) = self.s.send(Some(&self.session), "POST", "/api/import", Send::Form(form)).await;
        assert_eq!(status, 200, "{text}");
        serde_json::from_str(&text).unwrap()
    }

    /// The ids of a list.
    async fn ids(&self, query: &str) -> Vec<String> {
        let docs = self.ok("GET", &format!("/api/documents?{query}"), json!(null)).await;
        docs.as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_string()).collect()
    }

    async fn urls(&self) -> Vec<(String, Option<String>)> {
        sqlx::query_as("SELECT url, url_key FROM documents WHERE url IS NOT NULL ORDER BY user_id, id")
            .fetch_all(&self.s.db.pool)
            .await
            .unwrap()
    }
}

const DOCS: &str = "SELECT count(*) FROM documents";

#[tokio::test]
async fn a_save_finds_the_page_under_another_form_of_its_address() {
    let t = Setup::new().await;
    let first = t.save("https://example.test/a/?utm_source=x#top").await;
    for again in ["https://example.test/a", "HTTPS://EXAMPLE.test:443/a/", "example.test/a?fbclid=1"] {
        let doc = t.save(again).await;
        assert_eq!((&doc["id"], &doc["url"]), (&first["id"], &json!("https://example.test/a/?utm_source=x#top")), "{again}");
    }
    for other in ["http://example.test/a", "https://www.example.test/a", "https://example.test/a?ref=x", "https://example.test/A"] {
        assert_ne!(t.save(other).await["id"], first["id"], "{other}");
    }
    assert_eq!(t.s.db.count(DOCS).await, 5);

    // The page from the extension.
    let html = json!({ "url": "https://example.test/a#x", "html": "<p>x</p>", "title": "T" });
    let saved = t.ok("POST", "/api/documents/html", html.clone()).await;
    assert_eq!((&saved["id"], &saved["already_saved"]), (&first["id"], &json!(true)));
    // One that failed is read from this page, and its title, which is the address that was saved, is replaced.
    t.s.db.run("UPDATE documents SET status = 'failed' WHERE url LIKE '%utm_source%'").await;
    let saved = t.ok("POST", "/api/documents/html", html).await;
    assert_eq!((&saved["id"], &saved["already_saved"], &saved["title"]), (&first["id"], &json!(false), &json!("T")));
    assert_eq!(t.s.db.count("SELECT count(*) FROM supplied_html").await, 1);

    // As for the same address before: one in the Trash or in the Feed does not count.
    t.s.db.run("UPDATE documents SET deleted_at = now()").await;
    let new = t.save("https://example.test/a").await;
    assert_ne!(new["id"], first["id"]);
    t.s.db.run("UPDATE documents SET location = 'feed'").await;
    assert_ne!(t.save("https://example.test/a").await["id"], new["id"]);
}

#[tokio::test]
async fn a_token_learns_and_changes_nothing() {
    let t = Setup::new().await;
    let token = t.ok("POST", "/api/account/tokens", json!({ "name": "Phone" })).await["token"].as_str().unwrap().to_string();
    let doc = t.save("https://example.test/a/?utm_source=x#top").await;
    let row = "SELECT to_jsonb(d)::text FROM documents d ORDER BY id";
    let before: Vec<String> = sqlx::query_scalar(row).fetch_all(&t.s.db.pool).await.unwrap();
    for (url, count) in
        [("https://example.test/a", 1), ("https://example.test/a/#b", 1), ("https://example.test/b", 2), ("https://example.test/b/", 2)]
    {
        let (status, text) =
            t.s.send(Some(&token), "POST", "/api/documents", Send::Json(json!({ "url": url, "tags": ["x"], "location": "later" }))).await;
        assert_eq!((status, text.as_str()), (200, r#"{"saved":true}"#), "{url}");
        assert_eq!(t.s.db.count(DOCS).await, count, "{url}");
    }
    let after: Vec<String> = sqlx::query_scalar(row).fetch_all(&t.s.db.pool).await.unwrap();
    assert!(after.contains(&before[0]), "{doc}");
}

#[tokio::test]
async fn an_import_finds_pages_that_are_here_and_pages_that_are_there_twice() {
    let t = Setup::new().await;
    t.save("https://example.test/a").await;
    // From before the keys.
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at) VALUES ('a', 'old', 'https://example.test/old/', 'Old', now(), now())").await;
    let links = "https://example.test/a/?utm_source=x\nhttps://example.test/old/\nhttps://example.test/new/#1\nhttps://example.test/new?gclid=2\nhttps://example.test/new?id=2\n";
    for dry_run in [true, false] {
        let v = t.import(dry_run, links).await;
        assert_eq!((&v["links"], &v["existing_links"], &v["duplicates"]), (&json!(2), &json!(2), &json!(1)), "{v}");
    }
    assert_eq!(t.s.db.count(DOCS).await, 4);
    // The same file again, now with other forms.
    let v = t.import(false, "https://example.test/new\nhttps://example.test/new/?id=2").await;
    assert_eq!((&v["links"], &v["existing_links"]), (&json!(0), &json!(2)));
    let imported = t.urls().await.into_iter().filter(|(url, _)| url.contains("/new")).collect::<Vec<_>>();
    assert!(imported.iter().all(|(url, key)| key.as_deref() == Some(&address::key(url))), "{imported:?}");
}

#[tokio::test]
async fn an_item_of_a_feed_comes_once() {
    let t = Setup::new().await;
    t.s.db.run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('a', 'f', 'https://f.example.test', 'F', now())").await;
    // From before the keys.
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, location, feed_id, saved_at, updated_at) VALUES ('a', 'old', 'https://example.test/old/', 'Old', 'feed', 'f', now(), now())").await;
    let store = async |links: &[&str]| {
        let items: String = links.iter().map(|l| format!("<item><title>T</title><link>{l}</link></item>")).collect();
        let xml = format!("<rss version=\"2.0\"><channel><title>F</title><link>https://f.example.test</link><description>d</description>{items}</channel></rss>");
        feeds::store_entries(&t.s.state, None, "f", "F", &feed_rs::parser::parse(xml.as_bytes()).unwrap(), 50).await.unwrap()
    };
    assert_eq!(store(&["https://example.test/old/", "https://example.test/1?utm_source=rss", "https://example.test/1/"]).await, 1);
    assert_eq!(store(&["https://example.test/1"]).await, 0);
    // A changelog on one page.
    assert_eq!(store(&["https://example.test/log#v1", "https://example.test/log#v2"]).await, 2);
    assert_eq!(store(&["https://example.test/log#v1", "https://example.test/log#v3"]).await, 1);
}

#[tokio::test]
async fn the_same_address_of_two_users_is_two_documents() {
    let t = Setup::new().await;
    let other = t.s.session(&t.s.db.user("b").await).await;
    let mine = t.save("https://example.test/a").await;
    let (status, theirs) = t.s.json(Some(&other), "POST", "/api/documents", json!({ "url": "https://example.test/a/#x" })).await;
    assert_eq!(status, 200);
    assert_ne!(mine["id"], theirs["id"]);
    let form = Send::Form(vec![
        ("dry_run", None, "true".into()),
        ("file", Some("links.txt"), "https://example.test/a\nhttps://example.test/b".into()),
    ]);
    let (_, text) = t.s.send(Some(&other), "POST", "/api/import", form).await;
    let v: Value = serde_json::from_str(&text).unwrap();
    assert_eq!((&v["links"], &v["existing_links"]), (&json!(1), &json!(1)));
    t.save("https://example.test/b").await;
    assert_eq!(t.s.json(Some(&other), "POST", "/api/documents", json!({ "url": "https://example.test/b" })).await.0, 200);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'a'").await, 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE user_id = 'b'").await, 2);
}

#[tokio::test]
async fn documents_without_a_key_get_one() {
    let t = Setup::new().await;
    t.s.db.user("b").await;
    // More than one batch, and two documents of one user with the same key.
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at)
        SELECT u, u || i, 'https://example.test/' || (i / 2) || CASE WHEN i % 2 = 0 THEN '/' ELSE '?utm_source=x' END, 'T', '2026-01-01'::timestamptz + i * interval '1 minute', '2026-01-01'
        FROM generate_series(2, 1203) i, unnest(ARRAY['a', 'b']) u").await;
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at) VALUES ('a', 'pdf', NULL, 'P', now(), now()), ('a', 'odd', 'not an address', 'O', now(), now())").await;

    // Until then only the same address finds one, and it stays without a key.
    assert_eq!(t.save("https://example.test/5/").await["id"], "a10");
    assert_eq!(t.save("https://example.test/5?utm_source=x").await["id"], "a11");
    let total = t.s.db.count(DOCS).await;
    let unchanged = "SELECT count(*) FROM documents WHERE updated_at = '2026-01-01'";
    let old = t.s.db.count(unchanged).await;

    // Two at once, as with two servers.
    let (one, two) = tokio::join!(address::fill_keys(&t.s.db.pool), address::fill_keys(&t.s.db.pool));
    assert_eq!(one.unwrap() + two.unwrap(), 2405);
    let all = t.urls().await;
    assert!(all.iter().all(|(url, key)| key.as_deref() == Some(&address::key(url))));
    assert_eq!(address::fill_keys(&t.s.db.pool).await.unwrap(), 0);
    assert_eq!(t.urls().await, all);
    // Nothing is merged, and nothing else changed.
    assert_eq!((t.s.db.count(DOCS).await, t.s.db.count(unchanged).await), (total, old));

    // Of two documents for one page, the one with exactly this address, or else the newest.
    assert_eq!(t.save("https://example.test/7/").await["id"], "a14");
    assert_eq!(t.save("https://example.test/8").await["id"], "a17");
    assert_eq!(t.s.db.count(DOCS).await, total);
}

#[tokio::test]
async fn pages_together_are_the_whole_list() {
    let t = Setup::new().await;
    // Many documents have the same value in each order.
    t.s.db.run("INSERT INTO documents (user_id, id, title, location, saved_at, updated_at, last_opened_at, word_count, reading_progress, deleted_at)
        SELECT 'a', md5(i::text), 'T', CASE WHEN i % 4 = 0 THEN 'feed' ELSE 'inbox' END, '2026-01-01'::timestamptz + (i % 5) * interval '1 day', '2026-01-01'::timestamptz + (i % 3) * interval '1 day',
            CASE WHEN i % 3 > 0 THEN '2026-01-01'::timestamptz + (i % 4) * interval '1 day' END, (i % 6) * 100, (i % 3) / 4.0, CASE WHEN i % 50 = 0 THEN now() END
        FROM generate_series(1, 230) i").await;
    t.s.db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) SELECT 'h' || id, id, 'x', 0, 1, '2026-01-01', '2026-01-01' FROM documents WHERE word_count = 100").await;
    let docs: Vec<String> = sqlx::query_scalar("SELECT id FROM documents ORDER BY id").fetch_all(&t.s.db.pool).await.unwrap();
    let mut conn = t.s.db.pool.acquire().await.unwrap();
    for (i, id) in docs.iter().enumerate() {
        let title = if i % 9 == 0 { "Zebra" } else { "Horse" };
        db::index_doc(&mut conn, id, title, None, ["a zebra", "zebra zebra", "nothing"][i % 3]).await.unwrap();
    }
    drop(conn);

    let sorts = ["saved", "oldest", "updated", "opened", "highlighted", "longest", "shortest", "continue", "relevance"];
    let mut lists: Vec<String> = sorts.iter().map(|s| format!("sort={s}")).collect();
    lists.extend(["location=feed", "location=trash", "q=zebra", "q=zebra&sort=oldest", "filter=words__gt:100"].map(String::from));
    for list in lists {
        let all = t.ids(&format!("{list}&limit=1000")).await;
        assert!(all.len() > 3, "{list}: {}", all.len());
        let mut pages = vec![];
        loop {
            let page = t.ids(&format!("{list}&limit=17&offset={}", pages.len())).await;
            let last = page.len() < 17;
            pages.extend(page);
            if last {
                break;
            }
        }
        assert_eq!(pages, all, "{list}");
        let mut different = pages.clone();
        different.sort();
        different.dedup();
        assert_eq!(different.len(), all.len(), "{list}");
        // A bulk action takes the same documents. It does not look at the page, and an order leaves nothing out.
        let params: serde_json::Map<String, Value> = url::form_urlencoded::parse(format!("{list}&x=").as_bytes())
            .filter(|(k, _)| k != "x")
            .map(|(k, v)| (k.into(), json!(v)))
            .collect();
        let count = t.ok("POST", "/api/documents/bulk", json!({ "select": { "list": params }, "action": { "count": true } })).await;
        assert_eq!(count["count"], all.len(), "{list}");
    }
    assert_eq!(t.ids("limit=10&offset=5000").await, Vec::<String>::new());
}

#[tokio::test]
async fn a_search_gives_the_best_matches_first() {
    let t = Setup::new().await;
    let filler = "other words that say nothing about it ".repeat(40);
    // The newest first: by date alone, the order would be the opposite of the one below.
    let docs = [
        ("title", "Über Rust", None, filler.clone()),
        ("author", "Something", Some("Rust, A."), filler.clone()),
        ("often", "Something", None, format!("{filler} rust rust rust {filler}")),
        ("once-new", "Something", None, format!("{filler} rust {filler}")),
        ("once-old", "Something", None, format!("{filler} rust {filler}")),
    ];
    let mut conn = t.s.db.pool.acquire().await.unwrap();
    for (i, (id, title, author, body)) in docs.iter().enumerate() {
        let day = if *id == "once-old" { -1 } else { i as i32 };
        sqlx::query("INSERT INTO documents (user_id, id, title, author, saved_at, updated_at) VALUES ('a', $1, $2, $3, '2026-01-01'::timestamptz + $4 * interval '1 day', now())")
            .bind(id)
            .bind(title)
            .bind(author)
            .bind(day)
            .execute(&mut *conn)
            .await
            .unwrap();
        db::index_doc(&mut conn, id, title, *author, body).await.unwrap();
    }
    drop(conn);
    let best = ["title", "author", "often", "once-new", "once-old"];
    let ranked = t.ids("q=rust").await;
    assert_eq!(ranked[2..], best[2..]);
    assert!(ranked[..2].contains(&"title".to_string()) && ranked[..2].contains(&"author".to_string()), "{ranked:?}");
    assert_eq!(t.ids("q=rust&sort=relevance").await, ranked);
    // Accents do not matter, and neither does a word that has only its first letters.
    assert_eq!(t.ids("q=words%20uber").await, ["title"]);
    assert_eq!(t.ids("q=rus").await, ranked);
    // An order that the user chose wins.
    assert_eq!(t.ids("q=rust&sort=saved").await, ["once-new", "often", "author", "title", "once-old"]);
    // Without words to search for, it is the usual list.
    assert_eq!(t.ids("q=%26&sort=relevance").await, t.ids("sort=saved").await);

    // Of many matches only the newest get a rank, here three. The others follow by date, wherever a page starts and ends.
    let part = async |limit: i64, offset: i64| -> Vec<String> {
        let p: lists::ListParams = serde_json::from_value(json!({ "q": "rust" })).unwrap();
        let query = db::search_query("rust").unwrap();
        let docs =
            lists::best_matches(&t.s.db.pool, &"a".into(), &p, query, (limit, offset), 3).await.unwrap_or_else(|_| panic!("no list"));
        json!(docs).as_array().unwrap().iter().map(|d| d["id"].as_str().unwrap().to_string()).collect()
    };
    let all = ["author", "often", "once-new", "title", "once-old"];
    for (limit, offset) in [(10, 0), (3, 0), (2, 0), (2, 1), (2, 2), (1, 2), (1, 3), (2, 3), (3, 4), (2, 5)] {
        let end = all.len().min((offset + limit) as usize);
        assert_eq!(part(limit, offset).await, all[(offset as usize).min(end)..end], "{limit} from {offset}");
    }
}

#[tokio::test]
async fn a_title_in_korean_counts_more_than_the_text() {
    let t = Setup::new().await;
    let mut conn = t.s.db.pool.acquire().await.unwrap();
    for (id, title, body) in [("title", "한국어 책", "other words"), ("text", "Something", "한국어 책 other words")] {
        sqlx::query("INSERT INTO documents (user_id, id, title, saved_at, updated_at) VALUES ('a', $1, $2, CASE $1 WHEN 'text' THEN now() ELSE '2026-01-01' END, now())")
            .bind(id)
            .bind(title)
            .execute(&mut *conn)
            .await
            .unwrap();
        db::index_doc(&mut conn, id, title, None, body).await.unwrap();
    }
    drop(conn);
    assert_eq!(t.ids("q=%ED%95%9C%EA%B5%AD%EC%96%B4").await, ["title", "text"]);
}

#[tokio::test]
async fn keys_that_fail_for_one_user_do_not_stop_the_others() {
    let t = Setup::new().await;
    for user in ["b", "c"] {
        t.s.db.user(user).await;
    }
    t.s.db.run("INSERT INTO documents (user_id, id, url, title, saved_at, updated_at) SELECT u, u, 'https://example.test/', 'T', now(), now() FROM unnest(ARRAY['a', 'b', 'c']) u").await;
    t.s.db.run("ALTER TABLE documents ADD CONSTRAINT broken CHECK (user_id <> 'b' OR url_key IS NULL)").await;
    assert_eq!(address::fill_keys(&t.s.db.pool).await.unwrap(), 2);
    assert_eq!(t.s.db.count("SELECT count(*) FROM documents WHERE url_key IS NOT NULL").await, 2);
    t.s.db.run("ALTER TABLE documents DROP CONSTRAINT broken").await;
    assert_eq!(address::fill_keys(&t.s.db.pool).await.unwrap(), 1);
}

#[tokio::test]
async fn pages_of_a_single_page_app_are_two_documents() {
    let t = Setup::new().await;
    let a = t.save("https://example.test/#/a").await;
    assert_ne!(t.save("https://example.test/#/b").await["id"], a["id"]);
    assert_eq!(t.save("https://example.test/?utm_source=x&#/a").await["id"], a["id"]);
    assert_eq!(t.s.db.count(DOCS).await, 2);
}
