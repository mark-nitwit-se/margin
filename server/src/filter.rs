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
                        if has_colon { value.push(chars[i]) } else { key.push(chars[i]) }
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

struct Parser {
    toks: Vec<Tok>,
    pos: usize,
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

    fn unary(&mut self) -> Result<String, String> {
        match self.peek().cloned() {
            Some(Tok::Not) => {
                self.pos += 1;
                Ok(format!("NOT {}", self.unary()?))
            }
            Some(Tok::LParen) => {
                self.pos += 1;
                let inner = self.or_expr()?;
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
            "feed" | "seen" => {
                let want = parse_bool(value).ok_or_else(|| format!("\"{field}\" must be true or false"))?;
                let want = if op == "not" { !want } else if op == "eq" { want } else { return Err(bad_op()) };
                let cond = if field == "feed" { "d.location = 'feed'" } else { "d.seen" };
                Ok(if want { format!("({cond})") } else { format!("(NOT {cond})") })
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
            "words" | "highlights" | "progress" => {
                let n: Option<f64> = value.trim_end_matches('%').parse().ok().filter(|n: &f64| !n.is_nan());
                let mut n = n.ok_or_else(|| format!("\"{value}\" is not a number"))?;
                let col = match field {
                    "words" => "d.word_count",
                    "highlights" => "(SELECT count(*) FROM highlights h WHERE h.doc_id = d.id)",
                    _ => {
                        // Progress is stored as 0 to 1. A query can give it as a percentage.
                        if n > 1.0 || value.ends_with('%') {
                            n /= 100.0;
                        }
                        "d.reading_progress"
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
    let toks = tokenize(input)?;
    if toks.is_empty() {
        return Err("the query is empty".into());
    }
    let mut parser = Parser { toks, pos: 0, args: std::mem::take(args) };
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

    async fn db() -> TestDb {
        let db = TestDb::new().await;
        let old = crate::db::now() - Duration::days(60);
        let now = crate::db::now();
        let rows = [
            ("a", "Rust in production", "later", "article", 900, 0.5, now, "https://blog.rust-lang.org/a"),
            ("b", "Cooking with gas", "archive", "article", 5000, 0.0, old, "https://food.example.com/b"),
            ("c", "Rust weekly", "feed", "rss", 300, 0.0, now, "https://this-week-in-rust.org/c"),
            ("d", "A paper", "inbox", "pdf", 0, 0.0, old, ""),
        ];
        for (id, title, loc, cat, words, progress, saved, url) in rows {
            sqlx::query(
                "INSERT INTO documents (user_id, id, title, location, category, word_count, reading_progress, saved_at, updated_at, url, seen)
                 VALUES (owner(), $1, $2, $3, $4, $5, $6, $7, $7, $8, $9)",
            )
            .bind(id).bind(title).bind(loc).bind(cat).bind(words).bind(progress).bind(saved).bind(url).bind(loc != "feed")
            .execute(&db.pool)
            .await
            .unwrap();
        }
        db.run("INSERT INTO doc_tags VALUES ('a', 'favorite'), ('b', 'food'), ('b', '100%_done')").await;
        db.run("UPDATE documents SET status = 'failed', error = 'not found' WHERE id = 'b'").await;
        db.run("UPDATE documents SET status = 'processing' WHERE id = 'd'").await;
        db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES (owner(), 7, 'pocket', now())").await;
        db.run("UPDATE documents SET import_id = 7 WHERE id IN ('a', 'b')").await;
        db.run("UPDATE documents SET author = 'Zoë ÅNGSTRÖM', site_name = 'Rust Blog', note = '' WHERE id = 'a'").await;
        // A date in the words of the source, and one that is not a date.
        db.run("UPDATE documents SET published_at = '2024-02-29', published_time = '2024-02-29T00:00:00Z', last_opened_at = '2026-03-31T23:59:59.999Z' WHERE id = 'a'").await;
        db.run("UPDATE documents SET published_at = 'last spring' WHERE id = 'b'").await;
        db.run("INSERT INTO highlights (id, doc_id, text, start_offset, end_offset, created_at, updated_at) VALUES ('h', 'b', 'x', 0, 1, now(), now())").await;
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
        let db = db().await;
        for (q, want) in [
            ("tag:favorite", "a"),
            ("tag:Favorite", "a"),
            ("tag__not:favorite", "bcd"),
            ("tag__exists:false", "cd"),
            ("tag__exists:true", "ab"),
            ("tag__contains:AVO", "a"),
            // % and _ are ordinary characters.
            ("tag__contains:0%_d", "b"),
            ("tag__contains:%", "b"),
            ("title__contains:%", ""),
            (r#"feed:true AND title__contains:"rust""#, "c"),
            ("feed:false title__contains:RUST", "a"),
            ("rust", "ac"),
            ("location:later OR location:archive", "ab"),
            ("(location:later OR location:archive) AND words__gt:1000", "b"),
            ("location:later OR location:archive AND words__gt:1000", "ab"),
            ("location__not:feed", "abd"),
            ("NOT type:article", "cd"),
            ("type:pdf", "d"),
            ("words__lt:1200 words__gt:0", "ac"),
            ("words:900", "a"),
            ("words__gte:900 words__lte:5000", "ab"),
            ("words__gt:899.5 words__lt:900.5", "a"),
            ("progress__gt:25", "a"),
            ("progress:50%", "a"),
            ("seen:false", "c"),
            ("seen__not:false", "abd"),
            ("domain:rust-lang.org", "a"),
            ("domain:RUST-lang.org", "a"),
            ("domain__not:rust-lang.org", "bcd"),
            (r#"title:"a paper""#, "d"),
            (r#"title__not:"a paper""#, "abc"),
            // Upper and lower case are the same for letters with accents too.
            ("author:\"zoë ångström\"", "a"),
            ("author__contains:ångs", "a"),
            ("author__exists:false", "bcd"),
            ("author__not:zoe", "abcd"),
            ("site:\"rust blog\"", "a"),
            ("note__exists:true", ""),
            ("note__exists:false", "abcd"),
            ("highlights__gt:0", "b"),
            ("highlights:0", "acd"),
            ("status:failed", "b"),
            ("status:Processing", "d"),
            ("status:ready", "ac"),
            ("status__not:ready", "bd"),
            ("import__exists:true", "ab"),
            ("import__exists:false", "cd"),
            ("import:7", "ab"),
            ("import:8", ""),
            ("import__not:7", "cd"),
        ] {
            assert_eq!(ids(&db, q).await, want, "{q}");
        }
    }

    #[tokio::test]
    async fn dates() {
        let db = db().await;
        for (q, want) in [
            ("saved__gt:2w", "ac"),
            ("saved__lt:2w", "bd"),
            ("saved__gt:1y", "abcd"),
            ("saved__gt:2020", "abcd"),
            ("published:2024", "a"),
            ("published:2024-02", "a"),
            ("published:2024-02-29", "a"),
            ("published:2024-03", ""),
            ("published__not:2024-03", "a"),
            ("published__gte:2024-02-29", "a"),
            ("published__lt:2024-02-29", ""),
            ("published__exists:true", "ab"),
            ("published__exists:false", "cd"),
            // The last millisecond of a period belongs to it.
            ("opened:2026-03-31", "a"),
            ("opened:2026-03", "a"),
            ("opened:2026-03-31T23", "a"),
            ("opened:2026-03-31T23:59", "a"),
            ("opened:2026-03-31T23:59:59", "a"),
            ("opened:2026-03-31T23:59:59.999Z", "a"),
            ("opened:2026-04", ""),
            ("opened__lt:2026-04-01", "a"),
            ("opened__exists:true", "a"),
            ("opened__exists:false", "bcd"),
            ("updated__exists:true", "abcd"),
        ] {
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
        for q in ["", "tag:", "(tag:a", "tag:a)", "AND tag:a", "tag:a OR", "colour:red", "words__gt:many", "words:nan", "title__gt:a", "location:nowhere", "status:broken", "status__gt:ready", "import:x", "import__exists:maybe", "import__gt:1", r#"title:"open"#,
            "saved:soon", "saved:2026-13", "saved:2026-02-30", "saved__gt:9999999999999999999y", "saved__gt:999999999999y", "saved__contains:2026"] {
            assert!(check(q).is_err(), "{q} must fail");
        }
    }

    /// No query gives a document of another user, however it is written.
    #[tokio::test]
    async fn a_query_cannot_leave_the_library_of_its_user() {
        let db = db().await;
        let other = db.user("other").await;
        db.run("INSERT INTO imports (user_id, id, format, created_at) VALUES ('other', 8, 'pocket', now())").await;
        db.run("INSERT INTO documents (user_id, id, title, url, import_id, saved_at, updated_at, last_opened_at) VALUES ('other', 'z', 'Rust', 'https://z.example.com', 8, now(), now(), now())").await;
        db.run("INSERT INTO doc_tags VALUES ('z', 'favorite')").await;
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
