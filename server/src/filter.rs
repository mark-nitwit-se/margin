//! The query language of filtered views.
//!
//! A query is a list of terms joined with AND, OR, NOT and parentheses. Adjacent terms are joined with AND.
//! A term is `field:value` or `field__operator:value`, for example:
//!
//! ```text
//! tag:favorite
//! feed:true AND title__contains:"rust"
//! (location:later OR location:shortlist) words__lt:1500 saved__gt:2w
//! ```
//!
//! A word without a field searches the title. `compile` turns a query into an SQL condition on `documents d`. The
//! condition always holds the user, so it never matches a document of someone else.

use crate::auth::UserId;
use crate::organize::{KINDS, PROBLEMS};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, SubsecRound, Utc};
use sqlx::postgres::{PgArguments, Postgres};

/// A bound value of a query that is put together at run time.
#[derive(Debug, Clone)]
pub enum Arg {
    Text(String),
    Int(i64),
    Num(f64),
    Bool(bool),
    Time(DateTime<Utc>),
    /// For `= ANY (...)`.
    Texts(Vec<String>),
}

type Query<'q> = sqlx::query::Query<'q, Postgres, PgArguments>;

/// Runs SQL that is put together at run time. All values from outside must be in `args`, never in the text.
pub fn query<'q>(sql: String, args: Vec<Arg>) -> Query<'q> {
    args.into_iter().fold(sqlx::query(sqlx::AssertSqlSafe(sql)), |q, a| match a {
        Arg::Text(v) => q.bind(v),
        Arg::Int(v) => q.bind(v),
        Arg::Num(v) => q.bind(v),
        Arg::Bool(v) => q.bind(v),
        Arg::Time(v) => q.bind(v),
        Arg::Texts(v) => q.bind(v),
    })
}

/// Adds a value and returns its placeholder, such as `$3`.
pub fn push(args: &mut Vec<Arg>, arg: Arg) -> String {
    args.push(arg);
    format!("${}", args.len())
}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    LParen,
    RParen,
    And,
    Or,
    Not,
    Term { field: String, op: String, value: String },
}

fn tokenize(input: &str) -> Result<Vec<Tok>, String> {
    let chars: Vec<char> = input.chars().collect();
    let mut toks = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
        } else if c == '(' {
            toks.push(Tok::LParen);
            i += 1;
        } else if c == ')' {
            toks.push(Tok::RParen);
            i += 1;
        } else {
            let mut key = String::new();
            let mut value = String::new();
            let mut has_colon = false;
            let mut quoted = false;
            while i < chars.len() {
                let c = chars[i];
                if c == '"' {
                    quoted = true;
                    i += 1;
                    let mut closed = false;
                    while i < chars.len() {
                        if chars[i] == '"' {
                            closed = true;
                            i += 1;
                            break;
                        }
                        if has_colon {
                            value.push(chars[i])
                        } else {
                            key.push(chars[i])
                        }
                        i += 1;
                    }
                    if !closed {
                        return Err("a quote is not closed".into());
                    }
                    continue;
                }
                if c.is_whitespace() || c == '(' || c == ')' {
                    break;
                }
                if c == ':' && !has_colon {
                    has_colon = true;
                } else if has_colon {
                    value.push(c);
                } else {
                    key.push(c);
                }
                i += 1;
            }
            if has_colon {
                if value.is_empty() && !quoted {
                    return Err(format!("\"{key}:\" has no value"));
                }
                let key = key.to_lowercase();
                let (field, op) = match key.split_once("__") {
                    Some((f, o)) => (f.to_string(), o.to_string()),
                    None => (key, "eq".to_string()),
                };
                toks.push(Tok::Term { field, op, value });
            } else if !quoted && key.eq_ignore_ascii_case("and") {
                toks.push(Tok::And);
            } else if !quoted && key.eq_ignore_ascii_case("or") {
                toks.push(Tok::Or);
            } else if !quoted && key.eq_ignore_ascii_case("not") {
                toks.push(Tok::Not);
            } else {
                toks.push(Tok::Term { field: "title".into(), op: "contains".into(), value: key });
            }
        }
    }
    Ok(toks)
}

/// The longest query, in characters.
const LONGEST: usize = 4000;
/// How deep parentheses and NOT can be inside each other. The parser calls itself for each of them, and a stack that is full ends the
/// whole server.
const DEEPEST: usize = 64;

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
    depth: usize,
    args: Vec<Arg>,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }

    fn or_expr(&mut self) -> Result<String, String> {
        let mut parts = vec![self.and_expr()?];
        while self.peek() == Some(&Tok::Or) {
            self.pos += 1;
            parts.push(self.and_expr()?);
        }
        Ok(if parts.len() == 1 { parts.remove(0) } else { format!("({})", parts.join(" OR ")) })
    }

    fn and_expr(&mut self) -> Result<String, String> {
        let mut parts = vec![self.unary()?];
        loop {
            match self.peek() {
                Some(Tok::And) => {
                    self.pos += 1;
                    parts.push(self.unary()?);
                }
                Some(Tok::Term { .. }) | Some(Tok::LParen) | Some(Tok::Not) => parts.push(self.unary()?),
                _ => break,
            }
        }
        Ok(if parts.len() == 1 { parts.remove(0) } else { format!("({})", parts.join(" AND ")) })
    }

    /// Goes one level deeper for `inner`.
    fn nested(&mut self, inner: fn(&mut Self) -> Result<String, String>) -> Result<String, String> {
        if self.depth == DEEPEST {
            return Err("The query is nested too deeply.".into());
        }
        self.depth += 1;
        let clause = inner(self)?;
        self.depth -= 1;
        Ok(clause)
    }

    fn unary(&mut self) -> Result<String, String> {
        match self.peek().cloned() {
            Some(Tok::Not) => {
                self.pos += 1;
                Ok(format!("NOT {}", self.nested(Self::unary)?))
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                let inner = self.nested(Self::or_expr)?;
                if self.peek() != Some(&Tok::RParen) {
                    return Err("a parenthesis is not closed".into());
                }
                self.pos += 1;
                Ok(inner)
            }
            Some(Tok::Term { field, op, value }) => {
                self.pos += 1;
                self.term(&field, &op, &value)
            }
            Some(Tok::RParen) => Err("there is a \")\" with no \"(\"".into()),
            Some(Tok::And) | Some(Tok::Or) => Err("AND and OR must be between two terms".into()),
            None => Err("the query stops too early".into()),
        }
    }

    fn arg(&mut self, v: Arg) -> String {
        push(&mut self.args, v)
    }

    fn text_arg(&mut self, v: impl Into<String>) -> String {
        self.arg(Arg::Text(v.into()))
    }

    fn term(&mut self, field: &str, op: &str, value: &str) -> Result<String, String> {
        let bad_op = || format!("\"{field}\" does not have the operator \"__{op}\"");
        match field {
            "title" | "author" | "site" | "url" | "note" | "excerpt" => {
                let col = if field == "site" { "d.site_name".to_string() } else { format!("d.{field}") };
                self.text(&col, op, value).ok_or_else(bad_op)
            }
            "domain" => {
                let pattern = format!("%{}%", like_escape(value));
                match op {
                    "eq" | "contains" => Ok(format!("(d.url ILIKE {})", self.text_arg(pattern))),
                    "not" => Ok(format!("(d.url IS NULL OR NOT d.url ILIKE {})", self.text_arg(pattern))),
                    _ => Err(bad_op()),
                }
            }
            "type" | "category" => {
                let v = match value.to_lowercase().as_str() {
                    "articles" => "article".to_string(),
                    "pdfs" => "pdf".to_string(),
                    "feed" => "rss".to_string(),
                    v => v.to_string(),
                };
                self.exact("d.category", op, v).ok_or_else(bad_op)
            }
            "location" => {
                let v = value.to_lowercase();
                if !matches!(v.as_str(), "inbox" | "later" | "shortlist" | "archive" | "feed") {
                    return Err(format!("\"{value}\" is not a location"));
                }
                self.exact("d.location", op, v).ok_or_else(bad_op)
            }
            "status" => {
                let v = value.to_lowercase();
                if !matches!(v.as_str(), "processing" | "ready" | "failed") {
                    return Err(format!("\"{value}\" is not a status. Use processing, ready or failed"));
                }
                self.exact("d.status", op, v).ok_or_else(bad_op)
            }
            "feed" | "seen" | "shared" | "organized" => {
                let want = parse_bool(value).ok_or_else(|| format!("\"{field}\" must be true or false"))?;
                let want = if op == "not" {
                    !want
                } else if op == "eq" {
                    want
                } else {
                    return Err(bad_op());
                };
                let cond = match field {
                    "feed" => "d.location = 'feed'",
                    "seen" => "d.seen",
                    "organized" => "d.organized_at IS NOT NULL",
                    _ => "EXISTS (SELECT 1 FROM shares s WHERE s.doc_id = d.id AND s.user_id = d.user_id)",
                };
                Ok(if want { format!("({cond})") } else { format!("(NOT ({cond}))") })
            }
            "tag" => {
                let sub = "SELECT 1 FROM doc_tags t WHERE t.doc_id = d.id";
                match op {
                    "eq" => Ok(format!("EXISTS ({sub} AND t.name = {})", self.text_arg(value.to_lowercase()))),
                    "not" => Ok(format!("NOT EXISTS ({sub} AND t.name = {})", self.text_arg(value.to_lowercase()))),
                    "contains" => {
                        let pattern = format!("%{}%", like_escape(&value.to_lowercase()));
                        Ok(format!("EXISTS ({sub} AND t.name LIKE {})", self.text_arg(pattern)))
                    }
                    "exists" => {
                        let want = parse_bool(value).ok_or("\"tag__exists\" must be true or false")?;
                        Ok(format!("{}EXISTS ({sub})", if want { "" } else { "NOT " }))
                    }
                    _ => Err(bad_op()),
                }
            }
            // These are never "unknown" as in SQL: a document without a kind is not of the kind `news`, so `NOT kind:news` matches it.
            "topic" => {
                let sub = "SELECT 1 FROM doc_topics t WHERE t.doc_id = d.id AND t.user_id = d.user_id";
                match op {
                    // A topic has the documents of the topics inside it too: `ai` also stands for `ai/agents`.
                    "eq" | "not" => {
                        let name = value.to_lowercase();
                        let inside = self.text_arg(format!("{name}/"));
                        let not = if op == "not" { "NOT " } else { "" };
                        Ok(format!("{not}EXISTS ({sub} AND (t.name = {} OR starts_with(t.name, {inside})))", self.text_arg(name)))
                    }
                    "exists" => {
                        let want = parse_bool(value).ok_or("\"topic__exists\" must be true or false")?;
                        Ok(format!("{}EXISTS ({sub})", if want { "" } else { "NOT " }))
                    }
                    _ => Err(bad_op()),
                }
            }
            "kind" | "language" | "problem" => {
                let col = format!("d.{field}");
                let v = value.to_lowercase();
                if op == "exists" || (field == "problem" && v == "any" && matches!(op, "eq" | "not")) {
                    let want = if op == "exists" {
                        parse_bool(value).ok_or_else(|| format!("\"{field}__exists\" must be true or false"))?
                    } else {
                        op == "eq"
                    };
                    return Ok(format!("({col} IS {}NULL)", if want { "NOT " } else { "" }));
                }
                match field {
                    "kind" if !KINDS.contains(&v.as_str()) => {
                        return Err(format!("\"{value}\" is not a kind. Use one of: {}", KINDS.join(", ")))
                    }
                    "problem" if !PROBLEMS.contains(&v.as_str()) => {
                        return Err(format!("\"{value}\" is not a problem. Use any, or one of: {}", PROBLEMS.join(", ")))
                    }
                    "language" if v.len() != 2 || !v.bytes().all(|b| b.is_ascii_lowercase()) => {
                        return Err(format!("\"{value}\" is not a language. Use two letters, such as en"))
                    }
                    _ => {}
                }
                let cmp = match op {
                    "eq" => "IS NOT DISTINCT FROM",
                    "not" => "IS DISTINCT FROM",
                    _ => return Err(bad_op()),
                };
                Ok(format!("({col} {cmp} {})", self.text_arg(v)))
            }
            "words" | "highlights" | "progress" | "furthest" | "organize_version" => {
                let n: Option<f64> = value.trim_end_matches('%').parse().ok().filter(|n: &f64| !n.is_nan());
                let mut n = n.ok_or_else(|| format!("\"{value}\" is not a number"))?;
                let col = match field {
                    "words" => "d.word_count",
                    "highlights" => "(SELECT count(*) FROM highlights h WHERE h.doc_id = d.id)",
                    // 0 for a document that no job looked at, so that "older than" finds it too.
                    "organize_version" => "coalesce(d.organize_version, 0)",
                    _ => {
                        // Progress is stored as 0 to 1. A query can give it as a percentage.
                        if n > 1.0 || value.ends_with('%') {
                            n /= 100.0;
                        }
                        if field == "furthest" {
                            "d.furthest_progress"
                        } else {
                            "d.reading_progress"
                        }
                    }
                };
                let cmp = compare_op(op).ok_or_else(bad_op)?;
                Ok(format!("({col} {cmp} {})", self.arg(Arg::Num(n))))
            }
            "saved" | "updated" | "published" | "opened" => {
                let col = match field {
                    "saved" => "d.saved_at",
                    "updated" => "d.updated_at",
                    "published" => "d.published_time",
                    _ => "d.last_opened_at",
                };
                if op == "exists" {
                    let want = parse_bool(value).ok_or("\"__exists\" must be true or false")?;
                    let col = if field == "published" { "d.published_at" } else { col };
                    return Ok(format!("({col} IS {}NULL)", if want { "NOT " } else { "" }));
                }
                let cmp = compare_op(op).ok_or_else(bad_op)?;
                Ok(match parse_date(value)? {
                    When::Moment(t) => format!("({col} {cmp} {})", self.arg(Arg::Time(t))),
                    // `saved:2026-01` is any time in that month. A comparison is with the start of the period.
                    When::Period(from, to) => match op {
                        "eq" => format!("({col} >= {} AND {col} < {})", self.arg(Arg::Time(from)), self.arg(Arg::Time(to))),
                        "not" => format!("({col} < {} OR {col} >= {})", self.arg(Arg::Time(from)), self.arg(Arg::Time(to))),
                        "gt" | "gte" => format!("({col} >= {})", self.arg(Arg::Time(from))),
                        _ => format!("({col} < {})", self.arg(Arg::Time(from))),
                    },
                })
            }
            "import" => match op {
                "exists" => {
                    let want = parse_bool(value).ok_or("\"import__exists\" must be true or false")?;
                    Ok(format!("(d.import_id IS {}NULL)", if want { "NOT " } else { "" }))
                }
                "eq" | "not" => {
                    let n: i64 = value.parse().map_err(|_| format!("\"{value}\" is not the number of an import"))?;
                    let n = self.arg(Arg::Int(n));
                    Ok(if op == "eq" { format!("(d.import_id = {n})") } else { format!("(d.import_id IS NULL OR d.import_id != {n})") })
                }
                _ => Err(bad_op()),
            },
            _ => Err(format!("\"{field}\" is not a field")),
        }
    }

    fn exact(&mut self, col: &str, op: &str, value: String) -> Option<String> {
        let cmp = match op {
            "eq" => "=",
            "not" => "!=",
            _ => return None,
        };
        Some(format!("({col} {cmp} {})", self.text_arg(value)))
    }

    fn text(&mut self, col: &str, op: &str, value: &str) -> Option<String> {
        match op {
            "eq" => Some(format!("(lower({col}) = lower({}))", self.text_arg(value))),
            "not" => Some(format!("({col} IS NULL OR lower({col}) != lower({}))", self.text_arg(value))),
            "contains" => Some(format!("({col} ILIKE {})", self.text_arg(format!("%{}%", like_escape(value))))),
            "exists" => {
                let want = parse_bool(value)?;
                Some(if want { format!("({col} IS NOT NULL AND {col} != '')") } else { format!("({col} IS NULL OR {col} = '')") })
            }
            _ => None,
        }
    }
}

fn compare_op(op: &str) -> Option<&'static str> {
    Some(match op {
        "eq" => "=",
        "not" => "!=",
        "gt" => ">",
        "gte" => ">=",
        "lt" => "<",
        "lte" => "<=",
        _ => return None,
    })
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.to_lowercase().as_str() {
        "true" | "yes" | "1" => Some(true),
        "false" | "no" | "0" => Some(false),
        _ => None,
    }
}

fn like_escape(v: &str) -> String {
    v.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

#[derive(Debug, PartialEq)]
enum When {
    Moment(DateTime<Utc>),
    /// From the first time up to, but not including, the second.
    Period(DateTime<Utc>, DateTime<Utc>),
}

/// Accepts a date such as `2026-01-31`, a part of one such as `2026-01`, a date with a time, or an age such as
/// `3d`, `2w`, `6m` or `1y`, which means that long ago. Dates are in UTC.
fn parse_date(v: &str) -> Result<When, String> {
    let v = v.trim();
    let bad = || format!("\"{v}\" is not a date. Use 2026-01-31, or an age such as 2w");
    if let Some(unit) = v.chars().last().filter(|c| "dwmy".contains(*c)) {
        if let Ok(n) = v[..v.len() - 1].parse::<i64>() {
            let days = match unit {
                'd' => 1,
                'w' => 7,
                'm' => 30,
                _ => 365,
            };
            // PostgreSQL has no times before 4713 BC.
            let ago = n.checked_mul(days).filter(|d| d.abs() < 1_000_000).ok_or_else(bad)?;
            return Ok(When::Moment((Utc::now() - Duration::days(ago)).trunc_subsecs(3)));
        }
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(v) {
        return Ok(When::Moment(t.with_timezone(&Utc)));
    }
    if v.len() < 4 || !v.bytes().take(4).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let day = |s: &str| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok();
    let period = match v.len() {
        4 => day(&format!("{v}-01-01")).and_then(|d| Some((d, d.with_year(d.year() + 1)?))),
        7 => day(&format!("{v}-01")).and_then(|d| Some((d, d.checked_add_months(chrono::Months::new(1))?))),
        10 => day(v).and_then(|d| Some((d, d.succ_opt()?))),
        _ => {
            let v = v.replacen(' ', "T", 1);
            let (full, length) = match v.len() {
                13 => (format!("{v}:00:00"), Duration::hours(1)),
                16 => (format!("{v}:00"), Duration::minutes(1)),
                _ => (v, Duration::seconds(1)),
            };
            let t = NaiveDateTime::parse_from_str(&full, "%Y-%m-%dT%H:%M:%S").map_err(|_| bad())?.and_utc();
            return Ok(When::Period(t, t + length));
        }
    };
    let (from, to) = period.ok_or_else(bad)?;
    let start = |d: NaiveDate| d.and_time(chrono::NaiveTime::MIN).and_utc();
    Ok(When::Period(start(from), start(to)))
}

/// Compiles a query of a user to a condition that only matches documents of that user, whatever the query says. The
/// values are added to `args`, which can hold values already, so that the placeholders fit in a larger statement.
pub fn compile(user: &UserId, input: &str, args: &mut Vec<Arg>) -> Result<String, String> {
    let scope = owned_by(user, args);
    let clause = compile_terms(input, args)?;
    Ok(format!("({scope} AND ({clause}))"))
}

/// The condition that a document belongs to a user.
pub fn owned_by(user: &UserId, args: &mut Vec<Arg>) -> String {
    format!("d.user_id = {}", push(args, Arg::Text(user.as_str().into())))
}

/// The condition for the query alone. It says nothing about the user, so it is only for `compile` and `check`.
fn compile_terms(input: &str, args: &mut Vec<Arg>) -> Result<String, String> {
    if input.chars().nth(LONGEST).is_some() {
        return Err(format!("The query is too long. It can have at most {LONGEST} characters."));
    }
    parse(input, args)
}

/// Only for `compile_terms`, which checks the length first.
fn parse(input: &str, args: &mut Vec<Arg>) -> Result<String, String> {
    let toks = tokenize(input)?;
    if toks.is_empty() {
        return Err("the query is empty".into());
    }
    let mut parser = Parser { toks, pos: 0, depth: 0, args: std::mem::take(args) };
    let clause = parser.or_expr()?;
    if parser.pos < parser.toks.len() {
        return Err("there is a \")\" with no \"(\"".into());
    }
    *args = parser.args;
    Ok(clause)
}

/// Says if a query is valid, with the reason if it is not.
pub fn check(input: &str) -> Result<(), String> {
    compile_terms(input, &mut vec![]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdb::TestDb;
    use sqlx::Row;

    /// The cases that the clients test too: `app/src/lib/filter.ts` has the same language for lists without a connection.
    fn cases() -> serde_json::Value {
        serde_json::from_str(include_str!("filter_cases.json")).unwrap()
    }

    fn pairs(cases: &serde_json::Value) -> Vec<(&str, &str)> {
        cases.as_array().unwrap().iter().map(|c| (c[0].as_str().unwrap(), c[1].as_str().unwrap())).collect()
    }

    async fn db() -> TestDb {
        let db = TestDb::new().await;
        db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES (owner(), 7, 'pocket', now())").await;
        for doc in cases()["documents"].as_array().unwrap() {
            let saved = crate::db::now() - Duration::days(if doc["saved"] == "old" { 60 } else { 0 });
            // The columns have the names of the fields.
            sqlx::query(
                "INSERT INTO documents (user_id, id, title, location, category, word_count, reading_progress, saved_at, updated_at, url, seen, author, site_name,
                    note, excerpt, status, published_at, published_time, last_opened_at, import_id, furthest_progress, summary, kind, language, problem, organized_at, organize_version)
                 SELECT owner(), id, title, location, category, word_count, reading_progress, $2, $2, url, seen, author, site_name,
                    note, excerpt, status, published_at, published_time, last_opened_at, import_id, coalesce(furthest_progress, reading_progress),
                    summary, kind, language, problem, organized_at, organize_version
                 FROM jsonb_populate_record(NULL::documents, $1)",
            )
            .bind(doc)
            .bind(saved)
            .execute(&db.pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO doc_tags (doc_id, name) SELECT $1->>'id', jsonb_array_elements_text($1->'tags')")
                .bind(doc)
                .execute(&db.pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO topics (user_id, name, made_by, created_at) SELECT owner(), t, 'user', now() FROM jsonb_array_elements_text($1->'topics') t ON CONFLICT DO NOTHING").bind(doc).execute(&db.pool).await.unwrap();
            sqlx::query(
                "INSERT INTO doc_topics (doc_id, user_id, name) SELECT $1->>'id', owner(), jsonb_array_elements_text($1->'topics')",
            )
            .bind(doc)
            .execute(&db.pool)
            .await
            .unwrap();
            sqlx::query("INSERT INTO shares (user_id, doc_id, token_hash, created_at) SELECT owner(), $1->>'id', '\\x00', now() WHERE $1->>'shared_at' IS NOT NULL").bind(doc).execute(&db.pool).await.unwrap();
            sqlx::query(
                "INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at)
                 SELECT $1->>'id' || n, $1->>'id', 'x', 0, 1, now(), now() FROM generate_series(1, ($1->>'highlight_count')::int) n",
            )
            .bind(doc)
            .execute(&db.pool)
            .await
            .unwrap();
        }
        db
    }

    async fn ids(db: &TestDb, q: &str) -> String {
        // The condition must also fit in a statement that has values already.
        let mut args = vec![Arg::Text("none".into())];
        let clause = compile(&db.owner, q, &mut args).unwrap_or_else(|e| panic!("{q}: {e}"));
        let sql = format!("SELECT d.id FROM documents d WHERE d.id != $1 AND {clause} ORDER BY d.id");
        let rows = query(sql, args).fetch_all(&db.pool).await.unwrap_or_else(|e| panic!("{q}: {e}"));
        rows.iter().map(|r| r.get::<String, _>(0)).collect()
    }

    #[tokio::test]
    async fn queries() {
        let (db, cases) = (db().await, cases());
        for (q, want) in pairs(&cases["queries"]).into_iter().chain(pairs(&cases["queries_for_the_server_only"])) {
            assert_eq!(ids(&db, q).await, want, "{q}");
        }
    }

    #[test]
    fn placeholders_continue_after_the_values_that_are_there() {
        let mut args = vec![Arg::Int(1), Arg::Bool(true)];
        assert_eq!(
            compile(&UserId::from("u"), "tag:a words__gt:5", &mut args).unwrap(),
            "(d.user_id = $3 AND ((EXISTS (SELECT 1 FROM doc_tags t WHERE t.doc_id = d.id AND t.name = $4) AND (d.word_count > $5))))"
        );
        assert_eq!(args.len(), 5);
    }

    #[test]
    fn errors() {
        for (q, message) in pairs(&cases()["errors"]) {
            assert_eq!(check(q).unwrap_err(), message, "{q}");
        }
    }

    /// A query of `[start, times, middle, end, answer]`: the start and the end are repeated.
    fn repeated(cases: &serde_json::Value) -> Vec<(String, &str)> {
        let row = |c: &serde_json::Value| {
            let text = |i: usize| c[i].as_str().unwrap().to_string();
            let n = c[1].as_u64().unwrap() as usize;
            text(0).repeat(n) + &text(2) + &text(3).repeat(n)
        };
        cases.as_array().unwrap().iter().map(|c| (row(c), c[4].as_str().unwrap())).collect()
    }

    #[tokio::test]
    async fn long_and_deep_queries() {
        let (db, cases) = (db().await, cases());
        for (q, want) in repeated(&cases["repeated"]) {
            assert_eq!(ids(&db, &q).await, want, "{:.60}", q);
        }
        for (q, message) in repeated(&cases["repeated_errors"]) {
            assert_eq!(check(&q).unwrap_err(), message, "{:.60}", q);
        }
    }

    /// The rule for the depth holds alone, on the small stack of a thread of the server. Without it this ends the test program.
    #[test]
    fn a_very_deep_query_does_not_fill_the_stack() {
        for q in [
            "(".repeat(100_000),
            "NOT ".repeat(100_000),
            "NOT (".repeat(100_000),
            "tag:a (".repeat(100_000),
            "(".repeat(100_000) + "tag:a" + &")".repeat(100_000),
        ] {
            let started = std::time::Instant::now();
            assert_eq!(parse(&q, &mut vec![]).unwrap_err(), "The query is nested too deeply.", "{:.30}", q);
            assert!(started.elapsed().as_secs() < 2);
            assert!(check(&q).unwrap_err().starts_with("The query is too long."));
        }
        // Many terms beside each other are not deep.
        assert!(parse(&"(NOT tag:a) ".repeat(1000), &mut vec![]).is_ok());
    }

    /// No query gives a document of another user, however it is written.
    #[tokio::test]
    async fn a_query_cannot_leave_the_library_of_its_user() {
        let db = db().await;
        let other = db.user("other").await;
        db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES ('other', 8, 'pocket', now())").await;
        db.run("INSERT INTO documents (user_id, id, title, url, import_id, saved_at, updated_at, last_opened_at) VALUES ('other', 'z', 'Rust', 'https://z.example.com', 8, now(), now(), now())").await;
        db.run("INSERT INTO doc_tags VALUES ('z', 'favorite')").await;
        db.run("INSERT INTO topics (user_id, name, made_by, created_at) VALUES ('other', 'theirs', 'user', now())").await;
        db.run("INSERT INTO doc_topics (doc_id, user_id, name) VALUES ('z', 'other', 'theirs')").await;
        for (q, want) in [
            ("tag:favorite", "a"),
            ("NOT tag:favorite", "bcd"),
            ("NOT (tag:favorite)", "bcd"),
            ("NOT NOT tag:favorite", "a"),
            ("tag:favorite OR NOT tag:favorite", "abcd"),
            ("tag:x OR location:inbox OR feed:true OR feed:false", "abcd"),
            ("(tag:x) OR (seen:true OR seen:false)", "abcd"),
            ("NOT (location:inbox AND NOT location:inbox)", "abcd"),
            ("tag__exists:true OR tag__exists:false", "abcd"),
            ("words__gte:0 OR title:x", "abcd"),
            ("import:8", ""),
            ("topic:x OR topic__not:x", "abcd"),
            ("topic:theirs", ""),
            ("organized:true OR organized:false", "abcd"),
            ("import__not:7 OR import:8", "cd"),
            ("saved__gt:1900", "abcd"),
            (r#""x) OR (1=1" OR title__exists:true"#, "abcd"),
            (r#"title:"') OR 1=1 --" OR title:rust"#, ""),
            (r#"title:"$1" OR author__not:"$1""#, "abcd"),
            (r#"title:other OR title:"d.user_id""#, ""),
        ] {
            assert_eq!(ids(&db, q).await, want, "{q}");
            let mut args = vec![];
            let clause = compile(&other, q, &mut args).unwrap();
            let rows = query(format!("SELECT d.id FROM documents d WHERE {clause}"), args).fetch_all(&db.pool).await.unwrap();
            assert!(rows.iter().all(|r| r.get::<String, _>(0) == "z"), "{q}");
        }
        // A query that tries to close the parentheses of the condition is not valid.
        for q in ["tag:a) OR (tag:b", ") OR (seen:true", "user:other", "user_id:other", "tag:a)) OR ((seen:true"] {
            assert!(compile(&other, q, &mut vec![]).is_err(), "{q}");
        }
    }
}
