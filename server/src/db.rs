//! The database: connection, migrations, first data and the search index.

use crate::auth::UserId;
use crate::AppState;
use anyhow::{anyhow, bail, Result};
use chrono::{DateTime, SecondsFormat, SubsecRound, Utc};
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions, PgRow};
use sqlx::{ConnectOptions, Connection, PgConnection, Postgres, Row, Transaction};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::str::FromStr;
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::sync::OwnedMutexGuard;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

/// The database of docker-compose.dev.yml. The server uses it when nothing else is set.
const DEV_URL: &str = "postgres://margin:margin@127.0.0.1:54329/margin";

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Where the database is: `DATABASE_URL`, or the parts `POSTGRES_HOST`, `POSTGRES_PORT`, `POSTGRES_USER`,
/// `POSTGRES_PASSWORD` and `POSTGRES_DB`, or the development database.
pub fn options_from_env() -> Result<PgConnectOptions> {
    if let Some(url) = env("DATABASE_URL") {
        // The error text could repeat the password, so it is left out.
        return PgConnectOptions::from_str(&url)
            .map_err(|_| anyhow!("DATABASE_URL is not a valid address. Use postgres://user:password@host:5432/name"));
    }
    let parts = ["POSTGRES_HOST", "POSTGRES_PORT", "POSTGRES_USER", "POSTGRES_PASSWORD", "POSTGRES_DB"];
    if parts.iter().any(|p| env(p).is_some()) {
        let port = env("POSTGRES_PORT").unwrap_or_else(|| "5432".into());
        let port: u16 = port.parse().map_err(|_| anyhow!("POSTGRES_PORT must be a number, not \"{port}\""))?;
        let user = env("POSTGRES_USER").unwrap_or_else(|| "margin".into());
        let mut options = PgConnectOptions::new_without_pgpass()
            .host(&env("POSTGRES_HOST").unwrap_or_else(|| "127.0.0.1".into()))
            .port(port)
            .database(&env("POSTGRES_DB").unwrap_or_else(|| user.clone()))
            .username(&user);
        if let Some(password) = env("POSTGRES_PASSWORD") {
            options = options.password(&password);
        }
        return Ok(options);
    }
    tracing::info!("DATABASE_URL is not set: using the development database at 127.0.0.1:54329");
    Ok(PgConnectOptions::from_str(DEV_URL)?)
}

/// Connects to the database. It can start after the server does, so this tries again for `patience`.
pub async fn connect(options: PgConnectOptions, patience: Duration) -> Result<PgPool> {
    let place = format!("{}:{}/{}", options.get_host(), options.get_port(), options.get_database().unwrap_or("?"));
    let started = std::time::Instant::now();
    loop {
        // One plain connection first: it says at once what is wrong. A pool only says that it timed out.
        let e = match tokio::time::timeout(Duration::from_secs(5), options.connect()).await {
            Ok(Ok(conn)) => {
                let _ = conn.close().await;
                return Ok(PgPoolOptions::new().max_connections(10).acquire_timeout(Duration::from_secs(10)).connect_with(options).await?);
            }
            Ok(Err(e)) => e,
            Err(_) => sqlx::Error::Io(std::io::Error::new(std::io::ErrorKind::TimedOut, "no answer in 5 seconds")),
        };
        // A wrong password or name does not get better with time.
        match e.as_database_error().and_then(|d| d.code()).as_deref() {
            Some("28P01") | Some("28000") => bail!("The database at {place} did not accept the user name or the password. Check DATABASE_URL, or POSTGRES_USER and POSTGRES_PASSWORD."),
            Some("3D000") => bail!("The database server answers, but it has no database with this name: {place}"),
            _ => {}
        }
        if started.elapsed() >= patience {
            bail!(
                "Margin could not connect to the PostgreSQL database at {place} ({e}). Check that the database runs and that the address is correct. For development, run: docker compose -f docker-compose.dev.yml up -d --wait"
            );
        }
        tracing::warn!("the database at {place} does not answer yet ({e}); trying again");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// Makes the tables, or brings them up to the current schema.
pub async fn migrate(pool: &PgPool) -> Result<()> {
    MIGRATOR.run(pool).await.map_err(|e| anyhow!("Margin could not update the database: {e}"))
}

/// Does only the migrations before this one, for the test of a migration.
#[cfg(test)]
pub async fn migrate_before(pool: &PgPool, version: i64) -> Result<()> {
    let migrations: Vec<_> = MIGRATOR.iter().filter(|m| m.version < version).cloned().collect();
    Ok(sqlx::migrate::Migrator::with_migrations(migrations).run(pool).await?)
}

/// The current time. The API gives times in milliseconds, so they are stored in milliseconds too.
pub fn now() -> DateTime<Utc> {
    Utc::now().trunc_subsecs(3)
}

/// A time as the API gives it: `2026-01-31T10:00:00.000Z`.
pub fn ts(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn time(r: &PgRow, col: &str) -> sqlx::Result<Option<String>> {
    Ok(r.try_get::<Option<DateTime<Utc>>, _>(col)?.map(ts))
}

/// PostgreSQL text cannot hold the NUL character. Text from pages and PDFs sometimes has it.
pub fn clean(s: impl Into<String>) -> String {
    let s = s.into();
    if s.contains('\0') {
        s.replace('\0', "")
    } else {
        s
    }
}

/// A text that the user can leave empty, such as a note, as it is stored: no spaces around it, and nothing if that is all.
pub fn clean_or_none(s: impl Into<String>) -> Option<String> {
    Some(clean(s).trim().to_string()).filter(|s| !s.is_empty())
}

/// For the `SET` of an `UPDATE documents`: gives a column the value of this SQL expression, unless the user edited the column.
/// Every write that is not an edit by the user needs it, for the columns in `edited_fields`.
pub fn unless_edited(column: &'static str, value: &str) -> String {
    format!("{column} = CASE WHEN '{column}' = ANY (edited_fields) THEN {column} ELSE {value} END")
}

/// A tag as it is stored: lower case, no spaces around it, and short enough for the index.
pub fn clean_tag(tag: &str) -> Option<String> {
    let tag: String = clean(tag).trim().to_lowercase().chars().take(500).collect();
    (!tag.is_empty()).then_some(tag)
}

/// The tags of a highlight as they are stored. The same rules as for the tags of a document: none twice, in the order of the names.
pub fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut tags: Vec<String> = tags.iter().filter_map(|t| clean_tag(t)).collect();
    tags.sort();
    tags.dedup();
    tags
}

/// The turns of the users of this server: one change of a library at a time. See `change`.
#[derive(Clone, Default)]
pub struct Turns(Arc<Mutex<HashMap<String, Weak<tokio::sync::Mutex<()>>>>>);

impl Turns {
    fn of(&self, user: &UserId) -> Arc<tokio::sync::Mutex<()>> {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(turn) = all.get(user.as_str()).and_then(Weak::upgrade) {
            return turn;
        }
        // Those that nobody has or waits for.
        all.retain(|_, turn| turn.strong_count() > 0);
        let turn = Arc::default();
        all.insert(user.as_str().into(), Arc::downgrade(&turn));
        turn
    }

    /// Takes the turn if nobody has it.
    pub fn try_take(&self, user: &UserId) -> Option<OwnedMutexGuard<()>> {
        self.of(user).try_lock_owned().ok()
    }

    /// The users whose library is being changed now.
    pub fn busy(&self) -> Vec<String> {
        let all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        all.iter().filter(|(_, turn)| turn.upgrade().is_some_and(|t| t.try_lock().is_err())).map(|(user, _)| user.clone()).collect()
    }

    /// How many wait for the turn of this user while somebody has it.
    #[cfg(test)]
    pub fn wanted(&self, user: &UserId) -> usize {
        // The one that has it and each one that waits hold it.
        self.0.lock().unwrap().get(user.as_str()).map_or(0, |turn| turn.strong_count().saturating_sub(1))
    }
}

/// When each of these documents was opened, by its id.
type Marks = HashMap<String, DateTime<Utc>>;

/// The documents that a user opened during a long change, until the mark can be stored. One task for each user writes all of
/// them when it is their turn, so there is never more than one task that waits for a user.
#[derive(Clone, Default)]
pub struct Opened(Arc<Mutex<HashMap<String, Marks>>>);

impl Opened {
    /// The most marks that wait, of all users together. One more is not kept.
    pub const MOST: usize = 1000;

    /// Keeps a mark. True if this is the first one of the user: then start the task that calls `take`.
    pub fn add(&self, user: &UserId, doc: String, at: DateTime<Utc>) -> bool {
        let mut all = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let full = all.values().map(HashMap::len).sum::<usize>() >= Self::MOST;
        match all.get_mut(user.as_str()) {
            Some(docs) => {
                if !full || docs.contains_key(&doc) {
                    docs.insert(doc, at);
                }
                false
            }
            None if full => false,
            None => all.insert(user.as_str().into(), HashMap::from([(doc, at)])).is_none(),
        }
    }

    /// The marks of a user. The next one needs a task again.
    pub fn take(&self, user: &UserId) -> Marks {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).remove(user.as_str()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.0.lock().unwrap().values().map(HashMap::len).sum()
    }
}

/// A transaction that changes the library of a user, and the turn of that user. Both end together, also when this is dropped
/// because of an error. The fields are dropped in this order.
pub struct Change {
    tx: Transaction<'static, Postgres>,
    _turn: OwnedMutexGuard<()>,
}

impl Change {
    pub async fn commit(self) -> sqlx::Result<()> {
        self.tx.commit().await
    }
}

impl std::ops::Deref for Change {
    type Target = PgConnection;
    fn deref(&self) -> &PgConnection {
        &self.tx
    }
}

impl std::ops::DerefMut for Change {
    fn deref_mut(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}

/// How long a statement of a change waits for a row that somebody else has. In one server the turns leave little to wait
/// for. A second server on the same database does not know them, and must not use up the connections of this one.
#[cfg(not(test))]
const BEGIN: &str = "BEGIN; SET LOCAL lock_timeout = '5s'";
#[cfg(test)]
const BEGIN: &str = "BEGIN; SET LOCAL lock_timeout = '2s'";

/// True if a statement waited for longer than that.
pub fn waited_too_long(e: &sqlx::Error) -> bool {
    e.as_database_error().and_then(|d| d.code()).as_deref() == Some("55P03")
}

/// Starts a transaction that changes something in the library of this user. Every change of a library starts with this, also
/// one of a single statement. Do not start a second one before the first has ended: it would wait for ever.
///
/// The triggers of `0015_sync.sql` lock the counter of the user at the first change, and until the transaction ends. So
/// two changes of one user never run at the same time, and this makes the second one wait in the right place:
/// - It waits for its turn before it takes a connection. The connections are for all users, and one user with a long change
///   and some more requests would have them all. Never call this while you hold a connection.
/// - It locks the counter before everything else. A transaction that locks a document first, and then waits for the counter,
///   would stop one that has the counter and waits for the document.
///
/// A change that forgets this still gets its number, but a request can fail when two run at the same time.
pub async fn change(state: &AppState, user: &UserId) -> sqlx::Result<Change> {
    let turn = state.turns.of(user).lock_owned().await;
    begin_change(state, user, turn).await
}

/// The same if it is the turn of the user within `patience`. Otherwise `None`.
pub async fn change_within(state: &AppState, user: &UserId, patience: Duration) -> sqlx::Result<Option<Change>> {
    match tokio::time::timeout(patience, state.turns.of(user).lock_owned()).await {
        Ok(turn) => begin_change(state, user, turn).await.map(Some),
        Err(_) => Ok(None),
    }
}

/// Starts a transaction that changes nothing in a library and can wait for a row, with the same limit.
pub async fn begin(pool: &PgPool) -> sqlx::Result<Transaction<'static, Postgres>> {
    pool.begin_with(BEGIN).await
}

async fn begin_change(state: &AppState, user: &UserId, turn: OwnedMutexGuard<()>) -> sqlx::Result<Change> {
    let mut tx = begin(&state.db).await?;
    lock_counter(&mut tx, user).await?;
    Ok(Change { tx, _turn: turn })
}

/// Locks the counter of a user until the transaction ends. For a transaction that does not come from `change`: the commands
/// `import-sqlite` and `restart-sync`, which are processes of their own.
pub async fn lock_counter(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<()> {
    sqlx::query("SELECT 1 FROM sync_state WHERE user_id = $1 FOR NO KEY UPDATE").bind(user).execute(conn).await?;
    Ok(())
}

/// Things that must not happen twice at the same time in the library of one user. The lock is held until the
/// transaction ends. It does not hold up other users.
#[derive(Clone, Copy)]
pub enum Lock {
    /// Adding saved links: "is this address here already?" and the insert belong together.
    AddLinks = 7_001,
    /// Changing or deleting many documents in one statement. Two of these at once can lock the same rows in a
    /// different order and then wait for each other. A change of one document does not need this.
    ManyDocuments = 7_004,
    /// Adding a view, which takes the last position, and changing the order of the views.
    ViewOrder = 7_002,
    /// Making the Daily Digest: "is there one for this day?" and the selection belong together.
    Digest = 7_006,
    /// The daily review: the same for its selection, and for what is done of it.
    Review = 7_007,
}

pub async fn lock(tx: &mut PgConnection, lock: Lock, user: &UserId) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2))").bind(lock as i32).bind(user).execute(tx).await?;
    Ok(())
}

/// The same for things of the whole server.
#[derive(Clone, Copy)]
pub enum ServerLock {
    /// First data and the search configuration, when the server starts.
    Startup = 7_003,
    /// Setup, and changes to who is an admin: "is there another admin?" and the change belong together.
    Accounts = 7_005,
}

pub async fn lock_server(tx: &mut PgConnection, lock: ServerLock) -> sqlx::Result<()> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)").bind(lock as i64).execute(tx).await?;
    Ok(())
}

// ---------------------------------------------------------------- search

/// The PostgreSQL text search configuration. `simple` finds words as they are written, in any language.
/// A language such as `english` also finds other forms of a word, and leaves out very common words.
static SEARCH_CONFIG: LazyLock<String> = LazyLock::new(|| env("MARGIN_SEARCH_CONFIG").unwrap_or_else(|| "simple".into()));

pub fn search_config() -> &'static str {
    &SEARCH_CONFIG
}

/// PostgreSQL refuses a search vector of more than 1 MB. Each different word takes its length and a few bytes,
/// and the positions take at most 32 kB together, so this limit on the different words is always safe.
const MAX_WORD_BYTES: usize = 900_000;
/// Longer "words" are data, not text.
const MAX_WORD_LEN: usize = 500;
/// PostgreSQL keeps the positions of the first 16,383 words of a text.
const MAX_POSITIONS: usize = 16_000;

/// Splits text into words: runs of letters and digits, in lower case and without accents. PostgreSQL has rules of
/// its own for addresses, hyphens and slashes, which would hide the words inside them.
fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !c.is_alphanumeric() && !is_combining_mark(c)).filter_map(|w| {
        let w: String = if w.is_ascii() {
            w.to_ascii_lowercase()
        } else {
            w.nfd().filter(|c| !is_combining_mark(*c)).nfc().collect::<String>().to_lowercase()
        };
        (!w.is_empty() && w.len() <= MAX_WORD_LEN).then_some(w)
    })
}

struct SearchText {
    text: String,
    /// True if some words have no position in the vector.
    partial_positions: bool,
}

/// The words of a document, ready for `to_tsvector`. In a document with a very large number of different words,
/// the last ones are left out.
fn search_text(title: &str, author: &str, about: &str, body: &str) -> SearchText {
    let mut text = String::new();
    let mut seen: HashSet<String> = HashSet::new();
    let (mut bytes, mut count) = (0, 0);
    for w in words(title).chain(words(author)).chain(words(about)).chain(words(body)) {
        if !seen.contains(&w) {
            if bytes + w.len() + 6 > MAX_WORD_BYTES {
                continue;
            }
            bytes += w.len() + 6;
            seen.insert(w.clone());
        }
        count += 1;
        text.push_str(&w);
        text.push(' ');
    }
    SearchText { text, partial_positions: count > MAX_POSITIONS }
}

/// The SQL of how well `documents d` matches a search, for `ORDER BY`. `config` and `query` are the placeholders of the search
/// configuration and of `SearchQuery::exact`.
///
/// The index has the words of the title, the author and the text together, all with the lowest weight (0.1). This adds the
/// title and the author again with the highest weight (1), as words in the same form as `words` gives them. A long text
/// has more matches by its length alone, so the rank is divided by 1 + the logarithm of the length.
pub fn relevance(config: &str, query: &str) -> String {
    format!(
        r"(SELECT ts_rank(
            setweight(to_tsvector({config}::text::regconfig, regexp_replace(normalize(regexp_replace(
                normalize(left(concat_ws(' ', d.title, d.author), 1000), NFD), '[\u0300-\u036f]+', '', 'g'), NFC), '[^[:alnum:]]+', ' ', 'g')), 'A') || s.tsv,
            to_tsquery({config}::text::regconfig, {query}), 1)
         FROM document_search s WHERE s.doc_id = d.id)"
    )
}

/// Makes the search entry of a document, or replaces it. The summary and the topics come from the row of the document, so that no
/// caller can lose them. `body` is only the text: what is stored of it is compared with the text of a PDF later.
pub async fn index_doc(conn: &mut PgConnection, id: &str, title: &str, author: Option<&str>, body: &str) -> sqlx::Result<()> {
    let about: Option<String> = sqlx::query_scalar(
        "SELECT concat_ws(' ', d.summary, (SELECT string_agg(t.name, ' ' ORDER BY t.name) FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id))
         FROM documents d WHERE d.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let s = search_text(title, author.unwrap_or(""), about.as_deref().unwrap_or(""), body);
    sqlx::query(
        "INSERT INTO document_search (doc_id, body, partial_positions, tsv) VALUES ($1, $2, $3, to_tsvector($4::text::regconfig, $5))
         ON CONFLICT (doc_id) DO UPDATE SET body = excluded.body, partial_positions = excluded.partial_positions, tsv = excluded.tsv",
    )
    .bind(id)
    .bind(body)
    .bind(s.partial_positions)
    .bind(search_config())
    .bind(s.text)
    .execute(conn)
    .await?;
    Ok(())
}

/// Makes the search entries of new documents that have a title only.
pub async fn index_titles(conn: &mut PgConnection, ids: &[String], titles: &[String]) -> sqlx::Result<()> {
    let texts: Vec<SearchText> = titles.iter().map(|t| search_text(t, "", "", "")).collect();
    let partial: Vec<bool> = texts.iter().map(|t| t.partial_positions).collect();
    let texts: Vec<String> = texts.into_iter().map(|t| t.text).collect();
    sqlx::query(
        "INSERT INTO document_search (doc_id, partial_positions, tsv)
         SELECT id, p, to_tsvector($1::text::regconfig, t) FROM unnest($2::text[], $3::bool[], $4::text[]) AS n (id, p, t)",
    )
    .bind(search_config())
    .bind(ids)
    .bind(partial)
    .bind(texts)
    .execute(conn)
    .await?;
    Ok(())
}

/// Makes the search entry again after the title, the author, the summary or the topics changed.
pub async fn reindex_doc(conn: &mut PgConnection, id: &str) -> sqlx::Result<()> {
    let row: Option<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT d.title, d.author, s.body FROM documents d LEFT JOIN document_search s ON s.doc_id = d.id WHERE d.id = $1")
            .bind(id)
            .fetch_optional(&mut *conn)
            .await?;
    if let Some((title, author, body)) = row {
        index_doc(conn, id, &title, author.as_deref(), body.as_deref().unwrap_or("")).await?;
    }
    Ok(())
}

/// What the user typed, as a search that PostgreSQL always accepts.
#[derive(Debug, PartialEq)]
pub struct SearchQuery {
    /// For `to_tsquery`. All words must be there, and the last one can be the start of a word.
    pub exact: String,
    /// The same without the order of words, for documents with partial positions. Only if it is different.
    pub loose: Option<String>,
}

/// Turns free text into a search. A typed word that holds several words, such as `read-later` or `example.com`,
/// matches those words next to each other. Returns nothing if the text has no words.
pub fn search_query(q: &str) -> Option<SearchQuery> {
    // Words have letters and digits only, so no text can break the syntax of the query.
    let groups: Vec<Vec<String>> =
        q.split_whitespace().map(|g| words(g).map(|w| format!("'{w}'")).collect::<Vec<_>>()).filter(|g| !g.is_empty()).collect();
    if groups.is_empty() {
        return None;
    }
    let join = |sep: &str| groups.iter().map(|g| g.join(sep)).collect::<Vec<_>>().join(" & ");
    let phrase = groups.iter().any(|g| g.len() > 1);
    // `<->` binds tighter than `&`, so no parentheses are necessary.
    Some(SearchQuery { exact: format!("{}:*", join(" <-> ")), loose: phrase.then(|| format!("{}:*", join(" & "))) })
}

// ---------------------------------------------------------------- startup

/// Gives a new database its first data, and makes the search index again if the search configuration changed.
pub async fn prepare(pool: &PgPool) -> Result<()> {
    let config = search_config();
    let known: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_ts_config WHERE cfgname = $1)").bind(config).fetch_one(pool).await?;
    if !known {
        bail!("MARGIN_SEARCH_CONFIG is \"{config}\", which the database does not know. Use simple, or a language such as english.");
    }
    let mut tx = pool.begin().await?;
    lock_server(&mut tx, ServerLock::Startup).await?;
    crate::sync::notice_a_copy(pool).await?;
    // The owner of a new server gets the built-in views here. Other users get them with their account.
    let new_users: Vec<UserId> = sqlx::query_scalar(
        "SELECT id FROM users u WHERE NOT EXISTS (SELECT 1 FROM user_settings s WHERE s.user_id = u.id AND s.key = 'views_seeded')",
    )
    .fetch_all(&mut *tx)
    .await?;
    for user in new_users {
        seed_views(&mut tx, &user).await?;
    }
    let current: Option<serde_json::Value> =
        sqlx::query_scalar("SELECT value FROM settings WHERE key = 'search_config'").fetch_optional(&mut *tx).await?;
    if current.as_ref().and_then(|c| c.as_str()) != Some(config) {
        let ids: Vec<String> = sqlx::query_scalar("SELECT id FROM documents ORDER BY id").fetch_all(&mut *tx).await?;
        if !ids.is_empty() {
            tracing::info!("making the search index of {} documents again for the configuration \"{config}\"", ids.len());
        }
        for id in ids {
            reindex_doc(&mut tx, &id).await?;
        }
        set_setting(&mut tx, "search_config", &serde_json::json!(config)).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Stores a setting of the whole server.
pub async fn set_setting(conn: &mut PgConnection, key: &str, value: &serde_json::Value) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = excluded.value")
        .bind(key)
        .bind(value)
        .execute(conn)
        .await?;
    Ok(())
}

/// Stores a setting of one user.
pub async fn set_user_setting(conn: &mut PgConnection, user: &UserId, key: &str, value: &serde_json::Value) -> sqlx::Result<()> {
    sqlx::query("INSERT INTO user_settings (user_id, key, value) VALUES ($1, $2, $3) ON CONFLICT (user_id, key) DO UPDATE SET value = excluded.value")
        .bind(user)
        .bind(key)
        .bind(value)
        .execute(conn)
        .await?;
    Ok(())
}

/// Stores the size of uploaded files that have none yet: those from before the server kept it, or from a conversion.
/// A file that is missing now is looked for again at the next start.
pub async fn measure_files(pool: &PgPool, data_dir: &Path) -> Result<()> {
    let files: Vec<(String, String)> =
        sqlx::query_as("SELECT id, file_path FROM documents WHERE file_path IS NOT NULL AND file_size IS NULL").fetch_all(pool).await?;
    for (id, rel) in files {
        if let Ok(meta) = tokio::fs::metadata(data_dir.join(rel)).await {
            sqlx::query("UPDATE documents SET file_size = $1 WHERE id = $2").bind(meta.len() as i64).bind(id).execute(pool).await?;
        }
    }
    Ok(())
}

/// The built-in views: name, icon, query, sort, pinned, on Home.
pub const BUILT_IN_VIEWS: [(&str, &str, &str, &str, bool, bool); 4] = [
    ("Quick reads", "☕", "feed:false AND words__gt:0 AND words__lt:1200", "saved", true, true),
    ("Long reads", "📚", "feed:false AND words__gt:4000", "saved", true, true),
    ("Continue reading", "📖", "feed:false AND progress__gt:0 AND progress__lt:98", "opened", false, false),
    ("Recently highlighted", "🖍️", "highlights__gt:0", "highlighted", false, false),
];

/// The built-in views are ordinary filtered views. A new user starts with them.
pub async fn seed_views(conn: &mut PgConnection, user: &UserId) -> sqlx::Result<()> {
    let new = sqlx::query("INSERT INTO user_settings (user_id, key, value) VALUES ($1, 'views_seeded', 'true') ON CONFLICT DO NOTHING")
        .bind(user)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    if new == 0 {
        return Ok(());
    }
    for (i, (name, icon, query, sort, pinned, on_home)) in BUILT_IN_VIEWS.iter().enumerate() {
        sqlx::query("INSERT INTO views (id, name, query, icon, pinned, on_home, sort, position, created_at, user_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)")
            .bind(uuid::Uuid::new_v4().to_string())
            .bind(name)
            .bind(query)
            .bind(icon)
            .bind(pinned)
            .bind(on_home)
            .bind(sort)
            .bind(i as i64)
            .bind(now())
            .bind(user)
            .execute(&mut *conn)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::TestDb;

    /// Every other test starts with an empty schema and would not notice.
    #[test]
    fn a_committed_migration_stays_as_it_is() {
        let mut lock: HashMap<i64, (&str, &str)> = HashMap::new();
        for line in include_str!("../migrations.lock").lines() {
            let (checksum, file) = line.split_once("  ").expect("a checksum, two spaces and the name of the file");
            lock.insert(file.split_once('_').unwrap().0.parse().unwrap(), (checksum, file));
        }
        for m in MIGRATOR.iter() {
            let Some((checksum, file)) = lock.remove(&m.version) else {
                panic!(
                    "Migration {0} is not in server/migrations.lock. Add its line, and commit both together:\n\
                     cd server/migrations && shasum -a 384 {0:04}_*.sql >> ../migrations.lock",
                    m.version
                );
            };
            let now: String = m.checksum.iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(
                now, checksum,
                "{file} is not the file of server/migrations.lock. A committed migration must never change: a server that has a library \
                 already then refuses to start. Take the change back, and put it in a new migration. Only if this file was never committed, \
                 delete its line and make it again: cd server/migrations && shasum -a 384 {file} >> ../migrations.lock"
            );
        }
        assert!(lock.is_empty(), "A committed migration must stay, but these are gone: {lock:?}");
    }

    #[tokio::test]
    async fn migrations_apply_to_an_empty_database() {
        let db = TestDb::new().await;
        // Again, as at each start of the server.
        migrate(&db.pool).await.unwrap();
        prepare(&db.pool).await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM documents").await, 0);
        assert_eq!(db.count("SELECT count(*) FROM views").await, BUILT_IN_VIEWS.len() as i64);
        assert_eq!(db.count("SELECT count(*) FROM _sqlx_migrations WHERE success").await, MIGRATOR.iter().count() as i64);
    }

    /// The views "Quick reads" and "Long reads" replace the cards that Home had.
    #[tokio::test]
    async fn the_built_in_reading_lists_are_on_home() {
        const ON_HOME: &str = "SELECT count(*) FROM views WHERE on_home AND name IN ('Quick reads', 'Long reads')";
        let db = TestDb::new().await;
        prepare(&db.pool).await.unwrap();
        seed_views(&mut db.pool.acquire().await.unwrap(), &db.user("other").await).await.unwrap();
        assert_eq!((db.count(ON_HOME).await, db.count("SELECT count(*) FROM views WHERE on_home").await), (4, 4));

        // The migration does the same for the views of users who were there before it, and leaves their own views alone.
        db.run("UPDATE views SET on_home = FALSE").await;
        db.run("UPDATE views SET query = 'words__lt:500' WHERE name = 'Quick reads' AND user_id = 'other'").await;
        db.run("UPDATE views SET name = 'Essays' WHERE name = 'Long reads' AND user_id = 'other'").await;
        let migration = MIGRATOR.iter().find(|m| m.version == 9).unwrap();
        sqlx::raw_sql(migration.sql.clone()).execute(&db.pool).await.unwrap();
        assert_eq!((db.count(ON_HOME).await, db.count("SELECT count(*) FROM views WHERE on_home AND user_id = owner()").await), (2, 2));
        assert_eq!(db.count("SELECT count(*) FROM views WHERE on_home").await, 2);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn two_servers_that_start_at_once_make_the_first_data_once() {
        let db = TestDb::new().await;
        let (a, b) = tokio::join!(prepare(&db.pool), prepare(&db.pool));
        a.unwrap();
        b.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM views").await, BUILT_IN_VIEWS.len() as i64);
    }

    #[tokio::test]
    async fn a_new_search_configuration_makes_the_index_again() {
        let db = TestDb::new().await;
        prepare(&db.pool).await.unwrap();
        db.run(
            "INSERT INTO documents (user_id, id, title, author, saved_at, updated_at) VALUES (owner(), 'a', 'Title', 'Name', now(), now())",
        )
        .await;
        index_doc(&mut db.pool.acquire().await.unwrap(), "a", "Title", Some("Name"), "body").await.unwrap();
        db.run("UPDATE document_search SET tsv = ''").await;
        prepare(&db.pool).await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM document_search WHERE tsv = ''").await, 1);
        db.run("UPDATE settings SET value = '\"english\"' WHERE key = 'search_config'").await;
        prepare(&db.pool).await.unwrap();
        assert_eq!(db.count("SELECT count(*) FROM document_search WHERE tsv @@ to_tsquery('simple', 'title & name & body')").await, 1);
    }

    #[test]
    fn search_queries() {
        let q = |s: &str| search_query(s).map(|q| (q.exact, q.loose));
        assert_eq!(q("  "), None);
        assert_eq!(q("& | ! :* ' \""), None);
        assert_eq!(q("Rust"), Some(("'rust':*".into(), None)));
        assert_eq!(q("rust async"), Some(("'rust' & 'async':*".into(), None)));
        assert_eq!(
            q("a read-later app"),
            Some(("'a' & 'read' <-> 'later' & 'app':*".into(), Some("'a' & 'read' & 'later' & 'app':*".into())))
        );
        // Both ways to write an accent are the same.
        assert_eq!(q("Zo\u{eb}"), q("zoe\u{308}"));
    }

    #[test]
    fn tags_and_text_are_cleaned() {
        assert_eq!(clean_tag("  To Read "), Some("to read".into()));
        assert_eq!(clean_tag(" \0 "), None);
        assert_eq!(clean_tag(&"é".repeat(600)).unwrap().chars().count(), 500);
        assert_eq!(clean("a\0b"), "ab");
    }

    /// A database of the version with one user, with a library in it, gets users.
    #[tokio::test]
    async fn the_library_of_the_version_without_users_goes_to_the_owner() {
        let db = TestDb::empty().await;
        for m in MIGRATOR.iter().filter(|m| m.version < 2) {
            sqlx::raw_sql(m.sql.clone()).execute(&db.pool).await.unwrap();
        }
        // The migrations table says that the first one is there, as in a real database.
        let mut conn = db.pool.acquire().await.unwrap();
        db.run("CREATE TABLE _sqlx_migrations (version BIGINT PRIMARY KEY, description TEXT NOT NULL, installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL, checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL)").await;
        for m in MIGRATOR.iter().filter(|m| m.version < 2) {
            sqlx::query(
                "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES ($1, 'x', TRUE, $2, 0)",
            )
            .bind(m.version)
            .bind(m.checksum.as_ref())
            .execute(&mut *conn)
            .await
            .unwrap();
        }
        for sql in [
            "INSERT INTO imports (format, created_at, links) VALUES ('csv', now(), 1)",
            "INSERT INTO feeds (id, url, title, created_at) VALUES ('f', 'https://f.example.com', 'F', now())",
            "INSERT INTO documents (id, url, title, saved_at, updated_at, feed_id, import_id, status) VALUES
                ('a', 'https://a.example.com', 'A', now(), now(), NULL, 1, 'processing'), ('b', NULL, 'B', now(), now(), 'f', NULL, 'ready')",
            "INSERT INTO doc_tags VALUES ('a', 'x')",
            "INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'a', 't', 0, 1, now(), now())",
            "INSERT INTO document_search (doc_id, tsv) VALUES ('a', 'word')",
            "INSERT INTO views (id, name, query, created_at) VALUES ('v', 'Mine', 'tag:x', now())",
            "INSERT INTO jobs (kind, doc_id, run_after, created_at) VALUES ('fetch_article', 'a', now(), now())",
            "INSERT INTO jobs (kind, feed_id, run_after, created_at) VALUES ('refresh_feed', 'f', now(), now())",
            "INSERT INTO settings VALUES ('client', '{\"font\": \"mono\"}'), ('views_seeded', 'true'), ('search_config', '\"simple\"')",
        ] {
            db.run(sql).await;
        }
        migrate(&db.pool).await.unwrap();
        prepare(&db.pool).await.unwrap();
        // One owner, who has everything, and cannot sign in yet.
        assert_eq!(db.count("SELECT count(*) FROM users WHERE email IS NULL AND password_hash IS NULL AND role = 'admin'").await, 1);
        assert_eq!(db.count("SELECT count(*) FROM users").await, 1);
        for (sql, n) in [
            ("SELECT count(*) FROM imports JOIN users u ON u.id = user_id", 1),
            ("SELECT count(*) FROM feeds JOIN users u ON u.id = user_id", 1),
            ("SELECT count(*) FROM documents JOIN users u ON u.id = user_id", 2),
            ("SELECT count(*) FROM documents WHERE feed_id = 'f' OR import_id = 1", 2),
            // The built-in views do not come back for a user who removed them.
            ("SELECT count(*) FROM views JOIN users u ON u.id = user_id", 1),
            ("SELECT count(*) FROM jobs JOIN users u ON u.id = user_id", 2),
            ("SELECT count(*) FROM highlights", 1),
            ("SELECT count(*) FROM user_settings JOIN users u ON u.id = user_id WHERE key = 'client' AND value->>'font' = 'mono'", 1),
            ("SELECT count(*) FROM settings WHERE key = 'search_config'", 1),
            // Each user has a counter, and a client that has seen numbers of this server before starts again.
            ("SELECT count(*) FROM sync_state JOIN users u ON u.id = user_id WHERE pruned_rev > 0", 1),
            ("SELECT count(*) FROM highlights JOIN users u ON u.id = user_id WHERE rev = 0", 1),
            ("SELECT count(*) FROM documents WHERE rev = 0 AND content_rev = 0", 2),
        ] {
            assert_eq!(db.count(sql).await, n, "{sql}");
        }
        crate::accounts::tests::setup_claims_the_library(db).await;
    }

    /// The database refuses what the code must never do.
    #[tokio::test]
    async fn a_document_cannot_point_to_the_feed_or_import_of_another_user() {
        let db = TestDb::new().await;
        db.user("other").await;
        db.run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES (owner(), 'f', 'https://f.example.com', 'F', now())").await;
        db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES (owner(), 1, 'csv', now())").await;
        for sql in [
            "INSERT INTO documents (user_id, id, title, saved_at, updated_at, feed_id) VALUES ('other', 'a', 'A', now(), now(), 'f')",
            "INSERT INTO documents (user_id, id, title, saved_at, updated_at, import_id) VALUES ('other', 'a', 'A', now(), now(), 1)",
        ] {
            assert!(sqlx::query(sql).execute(&db.pool).await.is_err(), "{sql}");
        }
        // The same feed address for two users is two subscriptions. A document stays when its feed or import goes.
        db.run("INSERT INTO feeds (user_id, id, url, title, created_at) VALUES ('other', 'g', 'https://f.example.com', 'F', now())").await;
        db.run("INSERT INTO documents (user_id, id, title, saved_at, updated_at, feed_id, import_id) VALUES (owner(), 'a', 'A', now(), now(), 'f', 1)").await;
        db.run("DELETE FROM feeds WHERE id = 'f'").await;
        db.run("DELETE FROM imports").await;
        assert_eq!(db.count("SELECT count(*) FROM documents WHERE user_id = owner() AND feed_id IS NULL AND import_id IS NULL").await, 1);
    }
}
