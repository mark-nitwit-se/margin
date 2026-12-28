use super::*;
use crate::jobs::{title_payload, PRIORITY_FEED};
use crate::testdb::TestDb;

pub(in crate::jobs) async fn db() -> TestDb {
    let db = TestDb::new().await;
    db.run("INSERT INTO documents (user_id, id, title, status, saved_at, updated_at) SELECT owner(), i, i, 'processing', '2026-01-01', '2026-01-01' FROM unnest(ARRAY['a', 'b', 'c']) i").await;
    db
}

pub(in crate::jobs) fn t0() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-06-01T12:00:00Z").unwrap().with_timezone(&Utc)
}

async fn status(conn: &mut PgConnection, id: i64) -> String {
    sqlx::query_scalar("SELECT status FROM jobs WHERE id = $1").bind(id).fetch_one(conn).await.unwrap()
}

async fn run_at(conn: &mut PgConnection, id: i64, at: DateTime<Utc>) {
    sqlx::query("UPDATE jobs SET run_after = $1 WHERE id = $2").bind(at).bind(id).execute(conn).await.unwrap();
}

#[tokio::test]
async fn claims_the_oldest_job_first_and_each_job_once() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let a = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    let b = enqueue(conn, &db.owner, JobKind::ExtractPdf, "b", Some(&title_payload("B")), t0()).await.unwrap();
    let c = enqueue(conn, &db.owner, JobKind::FetchArticle, "c", None, t0()).await.unwrap();
    let now = t0() + Duration::seconds(1);
    let first = claim_next(conn, now, &[]).await.unwrap().unwrap();
    assert_eq!((first.id, first.doc_id.as_deref(), first.attempts), (a, Some("a"), 1));
    assert_eq!(status(conn, a).await, "running");
    let second = claim_next(conn, now, &[]).await.unwrap().unwrap();
    assert_eq!((second.id, second.kind()), (b, Some(JobKind::ExtractPdf)));
    assert_eq!(second.payload, Some(title_payload("B")));
    assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, c);
    // A running job is never taken again.
    assert_eq!(claim_next(conn, now, &[]).await.unwrap(), None);
    complete(conn, a, None, now).await.unwrap();
    assert_eq!(status(conn, a).await, "done");
    assert_eq!(claim_next(conn, now, &[]).await.unwrap(), None);
}

#[tokio::test]
async fn a_job_waits_for_run_after() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    run_at(conn, id, t0() + Duration::seconds(30)).await;
    assert_eq!(claim_next(conn, t0(), &[]).await.unwrap(), None);
    assert_eq!(next_run_after(conn).await.unwrap(), Some(t0() + Duration::seconds(30)));
    assert_eq!(claim_next(conn, t0() + Duration::seconds(30), &[]).await.unwrap().unwrap().id, id);
    assert_eq!(next_run_after(conn).await.unwrap(), None);
}

#[tokio::test]
async fn retries_with_a_growing_delay_then_fails() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    let mut now = t0();
    let mut delays = vec![];
    for attempt in 1..=MAX_ATTEMPTS {
        let job = claim_next(conn, now, &[]).await.unwrap().expect("the job runs again");
        assert_eq!(job.attempts, attempt);
        match fail(conn, id, "no network", true, now).await.unwrap() {
            FailOutcome::Retry(at) => {
                delays.push((at - now).num_seconds());
                // Not before its time.
                assert_eq!(claim_next(conn, at - Duration::milliseconds(1), &[]).await.unwrap(), None);
                now = at;
            }
            FailOutcome::Failed => assert_eq!(attempt, MAX_ATTEMPTS),
        }
    }
    assert_eq!(delays, vec![5, 20]);
    assert_eq!(status(conn, id).await, "failed");
    let err: String = sqlx::query_scalar("SELECT error FROM jobs WHERE id = $1").bind(id).fetch_one(&mut *conn).await.unwrap();
    assert_eq!(err, "no network");
    assert_eq!(claim_next(conn, now + Duration::days(1), &[]).await.unwrap(), None);
}

#[tokio::test]
async fn a_failure_that_cannot_pass_is_final_at_once() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!(fail(conn, id, "not found", false, t0()).await.unwrap(), FailOutcome::Failed);
    assert_eq!(status(conn, id).await, "failed");
}

#[tokio::test]
async fn running_jobs_go_back_to_the_queue_after_a_restart() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let a = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    let b = enqueue(conn, &db.owner, JobKind::FetchArticle, "b", None, t0()).await.unwrap();
    claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!(reset_running(conn).await.unwrap(), 1);
    assert_eq!(status(conn, a).await, "queued");
    assert!(has_active_job(conn, "a").await.unwrap());
    // The interrupted job keeps its place at the front.
    let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!((job.id, job.attempts), (a, 2));
    assert_eq!(status(conn, b).await, "queued");
}

#[tokio::test]
async fn jobs_go_away_with_their_document() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    enqueue(conn, &db.owner, JobKind::FetchArticle, "b", None, t0()).await.unwrap();
    db.run("DELETE FROM documents WHERE id = 'a'").await;
    let n = db.count("SELECT count(*) FROM jobs").await;
    assert_eq!(n, 1);
    assert!(!has_active_job(conn, "a").await.unwrap());
    assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().doc_id.as_deref(), Some("b"));
}

#[tokio::test]
async fn old_finished_jobs_are_pruned() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let a = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    enqueue(conn, &db.owner, JobKind::FetchArticle, "b", None, t0()).await.unwrap();
    claim_next(conn, t0(), &[]).await.unwrap();
    complete(conn, a, None, t0()).await.unwrap();
    assert_eq!(prune(conn, 30, t0() + Duration::days(31)).await.unwrap(), 1);
    let n = db.count("SELECT count(*) FROM jobs").await;
    assert_eq!(n, 1);
}

#[tokio::test]
async fn a_normal_job_runs_before_older_low_priority_jobs() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let low1 = enqueue_with(conn, &db.owner, JobKind::FetchArticle, Target::Doc("a"), None, PRIORITY_LOW, t0()).await.unwrap();
    let low2 = enqueue_with(conn, &db.owner, JobKind::FetchArticle, Target::Doc("b"), None, PRIORITY_LOW, t0()).await.unwrap();
    let normal = enqueue(conn, &db.owner, JobKind::FetchArticle, "c", None, t0() + Duration::seconds(5)).await.unwrap();
    let now = t0() + Duration::seconds(10);
    assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, normal);
    assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, low1);
    // A normal job that waits for a retry does not block the low ones.
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "c", None, now).await.unwrap();
    run_at(conn, id, now + Duration::seconds(60)).await;
    assert_eq!(claim_next(conn, now, &[]).await.unwrap().unwrap().id, low2);
    assert_eq!(claim_next(conn, now + Duration::seconds(60), &[]).await.unwrap().unwrap().id, id);
}

#[tokio::test]
async fn feed_jobs_belong_to_a_feed_and_go_away_with_it() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    db.run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES (owner(), 'f', 'https://f.example.com/rss', 'F', '2026-01-01')")
        .await;
    let link = enqueue_with(conn, &db.owner, JobKind::FetchArticle, Target::Doc("a"), None, PRIORITY_LOW, t0()).await.unwrap();
    let id = enqueue_with(conn, &db.owner, JobKind::RefreshFeed, Target::Feed("f"), None, PRIORITY_FEED, t0()).await.unwrap();
    // An imported feed goes before the older links of an import.
    let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!((job.id, job.doc_id, job.feed_id.as_deref()), (id, None, Some("f")));
    db.run("DELETE FROM feeds WHERE id = 'f'").await;
    let n = db.count("SELECT count(*) FROM jobs WHERE feed_id IS NOT NULL").await;
    assert_eq!(n, 0);
    assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().id, link);
}

#[tokio::test]
async fn workers_at_the_same_time_never_take_the_same_job() {
    let db = db().await;
    {
        let conn = &mut *db.pool.acquire().await.unwrap();
        for _ in 0..40 {
            enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
        }
    }
    let workers: Vec<_> = (0..4)
        .map(|_| {
            let pool = db.pool.clone();
            tokio::spawn(async move {
                let mut mine = vec![];
                while let Some(job) = claim_next(&mut pool.acquire().await.unwrap(), t0(), &[]).await.unwrap() {
                    mine.push(job.id);
                }
                mine
            })
        })
        .collect();
    let mut all = vec![];
    for w in workers {
        all.extend(w.await.unwrap());
    }
    all.sort();
    let n = all.len();
    all.dedup();
    assert_eq!((n, all.len()), (40, 40));
}

#[tokio::test]
async fn a_claim_does_not_wait_for_a_job_that_is_locked() {
    let db = db().await;
    let mut one = db.pool.begin().await.unwrap();
    let a = enqueue(&mut db.pool.acquire().await.unwrap(), &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    let b = enqueue(&mut db.pool.acquire().await.unwrap(), &db.owner, JobKind::FetchArticle, "b", None, t0()).await.unwrap();
    assert_eq!(claim_next(&mut one, t0(), &[]).await.unwrap().unwrap().id, a);
    // The first claim is not committed yet.
    let mut two = db.pool.acquire().await.unwrap();
    assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap().unwrap().id, b);
    assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap(), None);
    one.rollback().await.unwrap();
    assert_eq!(claim_next(&mut two, t0(), &[]).await.unwrap().unwrap().id, a);
}

#[tokio::test]
async fn a_job_that_gives_way_waits_and_had_its_turn() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    give_way(conn, id, t0() + Duration::seconds(5)).await.unwrap();
    assert_eq!(claim_next(conn, t0() + Duration::seconds(4), &[]).await.unwrap(), None);
    let started: Option<DateTime<Utc>> = sqlx::query_scalar("SELECT started_at FROM jobs").fetch_one(&mut *conn).await.unwrap();
    assert_eq!(started, Some(t0()));
    assert_eq!(claim_next(conn, t0() + Duration::seconds(5), &[]).await.unwrap().unwrap().attempts, 1);
}

#[tokio::test]
async fn a_job_that_is_put_back_does_not_lose_an_attempt() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let id = enqueue(conn, &db.owner, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
    claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    put_back_job(conn, id).await.unwrap();
    let job = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!((job.id, job.attempts), (id, 1));
    // A job that is done stays done.
    complete(conn, id, None, t0()).await.unwrap();
    put_back_job(conn, id).await.unwrap();
    assert_eq!(status(conn, id).await, "done");
}

#[tokio::test]
async fn many_jobs_keep_their_order() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let ids = ["c", "a", "b"].map(String::from);
    enqueue_articles(conn, &db.owner, &ids, &[Some(title_payload("C")), None, None], t0()).await.unwrap();
    let first = claim_next(conn, t0(), &[]).await.unwrap().unwrap();
    assert_eq!((first.doc_id.as_deref(), first.first_title().as_deref()), (Some("c"), Some("C")));
    assert_eq!(claim_next(conn, t0(), &[]).await.unwrap().unwrap().doc_id.as_deref(), Some("a"));
    // The payload of a job without one is empty, not a JSON null.
    assert_eq!(db.count("SELECT count(*) FROM jobs WHERE payload IS NULL").await, 2);
}

#[tokio::test]
async fn users_take_turns() {
    let db = db().await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let (big, small) = (db.owner.clone(), db.user("small").await);
    db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) SELECT owner(), 'big' || i, '', now(), now() FROM generate_series(1, 50) i").await;
    db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at) SELECT 'small', 'small' || i, '', now(), now() FROM generate_series(1, 3) i").await;
    let ids = |name: &str, n: usize| (1..=n).map(|i| format!("{name}{i}")).collect::<Vec<_>>();
    enqueue_articles(conn, &big, &ids("big", 50), &vec![None; 50], t0()).await.unwrap();
    let mut now = t0();
    let mut order = vec![];
    for step in 0..9 {
        // The second import starts when the first is on its way.
        if step == 2 {
            enqueue_articles(conn, &small, &ids("small", 3), &vec![None; 3], t0()).await.unwrap();
        }
        // What is saved by hand still runs before both, also for the user with the long import.
        if step == 5 {
            enqueue(conn, &big, JobKind::FetchArticle, "a", None, t0()).await.unwrap();
        }
        now += Duration::seconds(1);
        let job = claim_next(conn, now, &[]).await.unwrap().unwrap();
        complete(conn, job.id, None, now).await.unwrap();
        order.push(job.doc_id.unwrap());
    }
    assert_eq!(order, ["big1", "big2", "small1", "big3", "small2", "a", "small3", "big4", "big5"]);
}

#[tokio::test]
async fn a_job_cannot_have_the_document_of_another_user() {
    let db = db().await;
    let other = db.user("other").await;
    let conn = &mut *db.pool.acquire().await.unwrap();
    let e = enqueue(conn, &other, JobKind::FetchArticle, "a", None, t0()).await.unwrap_err();
    assert!(e.as_database_error().unwrap().is_foreign_key_violation());
}
