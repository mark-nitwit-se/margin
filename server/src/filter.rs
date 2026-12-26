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
//! A word without a field searches the title. `compile` turns a query into an SQL condition on `documents d`.

use rusqlite::types::ToSql;

pub struct Sql {
    pub clause: String,
    pub args: Vec<Box<dyn ToSql>>,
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
    args: Vec<Box<dyn ToSql>>,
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

    fn arg(&mut self, v: impl ToSql + 'static) {
        self.args.push(Box::new(v));
    }

    fn term(&mut self, field: &str, op: &str, value: &str) -> Result<String, String> {
        let bad_op = || format!("\"{field}\" does not have the operator \"__{op}\"");
        match field {
            "title" | "author" | "site" | "url" | "note" | "excerpt" => {
                let col = if field == "site" { "d.site_name".to_string() } else { format!("d.{field}") };
                self.text(&col, op, value).ok_or_else(bad_op)
            }
            "domain" => {
                let cond = "d.url LIKE ? ESCAPE '\\'";
                let pattern = format!("%{}%", like_escape(value));
                match op {
                    "eq" | "contains" => {
                        self.arg(pattern);
                        Ok(format!("({cond})"))
                    }
                    "not" => {
                        self.arg(pattern);
                        Ok(format!("(d.url IS NULL OR NOT {cond})"))
                    }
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
                let cond = if field == "feed" { "d.location = 'feed'" } else { "d.seen = 1" };
                Ok(if want { format!("({cond})") } else { format!("(NOT {cond})") })
            }
            "tag" => {
                let sub = "SELECT 1 FROM doc_tags t WHERE t.doc_id = d.id";
                match op {
                    "eq" => {
                        self.arg(value.to_lowercase());
                        Ok(format!("EXISTS ({sub} AND t.name = ?)"))
                    }
                    "not" => {
                        self.arg(value.to_lowercase());
                        Ok(format!("NOT EXISTS ({sub} AND t.name = ?)"))
                    }
                    "contains" => {
                        self.arg(format!("%{}%", like_escape(&value.to_lowercase())));
                        Ok(format!("EXISTS ({sub} AND t.name LIKE ? ESCAPE '\\')"))
                    }
                    "exists" => {
                        let want = parse_bool(value).ok_or("\"tag__exists\" must be true or false")?;
                        Ok(format!("{}EXISTS ({sub})", if want { "" } else { "NOT " }))
                    }
                    _ => Err(bad_op()),
                }
            }
            "words" | "highlights" | "progress" => {
                let mut n: f64 = value.trim_end_matches('%').parse().map_err(|_| format!("\"{value}\" is not a number"))?;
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
                self.arg(n);
                Ok(format!("({col} {cmp} ?)"))
            }
            "saved" | "updated" | "published" | "opened" => {
                let col = match field {
                    "saved" => "d.saved_at",
                    "updated" => "d.updated_at",
                    "published" => "d.published_at",
                    _ => "d.last_opened_at",
                };
                if op == "exists" {
                    let want = parse_bool(value).ok_or("\"__exists\" must be true or false")?;
                    return Ok(format!("({col} IS {}NULL)", if want { "NOT " } else { "" }));
                }
                if op == "eq" {
                    self.arg(format!("{}%", like_escape(value)));
                    return Ok(format!("({col} LIKE ? ESCAPE '\\')"));
                }
                let cmp = compare_op(op).ok_or_else(bad_op)?;
                self.arg(parse_date(value)?);
                Ok(format!("({col} {cmp} ?)"))
            }
            "import" => match op {
                "exists" => {
                    let want = parse_bool(value).ok_or("\"import__exists\" must be true or false")?;
                    Ok(format!("(d.import_id IS {}NULL)", if want { "NOT " } else { "" }))
                }
                "eq" | "not" => {
                    let n: i64 = value.parse().map_err(|_| format!("\"{value}\" is not the number of an import"))?;
                    self.arg(n);
                    Ok(if op == "eq" { "(d.import_id = ?)".into() } else { "(d.import_id IS NULL OR d.import_id != ?)".into() })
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
        self.arg(value);
        Some(format!("({col} {cmp} ?)"))
    }

    fn text(&mut self, col: &str, op: &str, value: &str) -> Option<String> {
        match op {
            "eq" => {
                self.arg(value.to_string());
                Some(format!("({col} = ? COLLATE NOCASE)"))
            }
            "not" => {
                self.arg(value.to_string());
                Some(format!("({col} IS NULL OR {col} != ? COLLATE NOCASE)"))
            }
            "contains" => {
                self.arg(format!("%{}%", like_escape(value)));
                Some(format!("({col} LIKE ? ESCAPE '\\')"))
            }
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

/// Accepts a date such as `2026-01-31`, or an age such as `3d`, `2w`, `6m` or `1y`, which means that long ago.
fn parse_date(v: &str) -> Result<String, String> {
    let v = v.trim();
    if let Some(unit) = v.chars().last().filter(|c| "dwmy".contains(*c)) {
        if let Ok(n) = v[..v.len() - 1].parse::<i64>() {
            let days = n * match unit {
                'd' => 1,
                'w' => 7,
                'm' => 30,
                _ => 365,
            };
            let then = chrono::Utc::now() - chrono::Duration::days(days);
            return Ok(then.to_rfc3339_opts(chrono::SecondsFormat::Millis, true));
        }
    }
    if v.len() >= 4 && v.chars().take(4).all(|c| c.is_ascii_digit()) {
        return Ok(v.to_string());
    }
    Err(format!("\"{v}\" is not a date. Use 2026-01-31, or an age such as 2w"))
}

pub fn compile(input: &str) -> Result<Sql, String> {
    let toks = tokenize(input)?;
    if toks.is_empty() {
        return Err("the query is empty".into());
    }
    let mut parser = Parser { toks, pos: 0, args: vec![] };
    let clause = parser.or_expr()?;
    if parser.pos < parser.toks.len() {
        return Err("there is a \")\" with no \"(\"".into());
    }
    Ok(Sql { clause, args: parser.args })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn db() -> Connection {
        let dir = std::env::temp_dir().join(format!("margin-test-{}", uuid::Uuid::new_v4()));
        let conn = crate::db::open(&dir).unwrap();
        let old = (chrono::Utc::now() - chrono::Duration::days(60)).to_rfc3339();
        let now = crate::db::now();
        let rows = [
            ("a", "Rust in production", "later", "article", 900, 0.5, &now, "https://blog.rust-lang.org/a"),
            ("b", "Cooking with gas", "archive", "article", 5000, 0.0, &old, "https://food.example.com/b"),
            ("c", "Rust weekly", "feed", "rss", 300, 0.0, &now, "https://this-week-in-rust.org/c"),
            ("d", "A paper", "inbox", "pdf", 0, 0.0, &old, ""),
        ];
        for (id, title, loc, cat, words, progress, saved, url) in rows {
            conn.execute(
                "INSERT INTO documents (id, title, location, category, word_count, reading_progress, saved_at, updated_at, url, seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9)",
                rusqlite::params![id, title, loc, cat, words, progress, saved, url, (loc != "feed") as i64],
            )
            .unwrap();
        }
        conn.execute("INSERT INTO doc_tags VALUES ('a', 'favorite'), ('b', 'food')", []).unwrap();
        conn.execute("UPDATE documents SET status = 'failed', error = 'not found' WHERE id = 'b'", []).unwrap();
        conn.execute("UPDATE documents SET status = 'processing' WHERE id = 'd'", []).unwrap();
        conn.execute("INSERT INTO imports (id, format, created_at) VALUES (7, 'pocket', 'now')", []).unwrap();
        conn.execute("UPDATE documents SET import_id = 7 WHERE id IN ('a', 'b')", []).unwrap();
        conn
    }

    fn ids(conn: &Connection, q: &str) -> String {
        let sql = compile(q).unwrap_or_else(|e| panic!("{q}: {e}"));
        let mut stmt = conn.prepare(&format!("SELECT d.id FROM documents d WHERE {} ORDER BY d.id", sql.clause)).unwrap();
        let refs: Vec<&dyn ToSql> = sql.args.iter().map(|a| a.as_ref()).collect();
        let rows = stmt.query_map(&refs[..], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|r| r.unwrap()).collect::<Vec<_>>().join("")
    }

    #[test]
    fn queries() {
        let conn = db();
        assert_eq!(ids(&conn, "tag:favorite"), "a");
        assert_eq!(ids(&conn, "tag__not:favorite"), "bcd");
        assert_eq!(ids(&conn, "tag__exists:false"), "cd");
        assert_eq!(ids(&conn, r#"feed:true AND title__contains:"rust""#), "c");
        assert_eq!(ids(&conn, "feed:false title__contains:RUST"), "a");
        assert_eq!(ids(&conn, "rust"), "ac");
        assert_eq!(ids(&conn, "location:later OR location:archive"), "ab");
        assert_eq!(ids(&conn, "(location:later OR location:archive) AND words__gt:1000"), "b");
        assert_eq!(ids(&conn, "location:later OR location:archive AND words__gt:1000"), "ab");
        assert_eq!(ids(&conn, "NOT type:article"), "cd");
        assert_eq!(ids(&conn, "type:pdf"), "d");
        assert_eq!(ids(&conn, "words__lt:1200 words__gt:0"), "ac");
        assert_eq!(ids(&conn, "progress__gt:25"), "a");
        assert_eq!(ids(&conn, "saved__gt:2w"), "ac");
        assert_eq!(ids(&conn, "saved__lt:2w"), "bd");
        assert_eq!(ids(&conn, "seen:false"), "c");
        assert_eq!(ids(&conn, "domain:rust-lang.org"), "a");
        assert_eq!(ids(&conn, r#"title:"a paper""#), "d");
        assert_eq!(ids(&conn, "highlights__gt:0"), "");
        assert_eq!(ids(&conn, "status:failed"), "b");
        assert_eq!(ids(&conn, "status:Processing"), "d");
        assert_eq!(ids(&conn, "status:ready"), "ac");
        assert_eq!(ids(&conn, "status__not:ready"), "bd");
        assert_eq!(ids(&conn, "import__exists:true"), "ab");
        assert_eq!(ids(&conn, "import__exists:false"), "cd");
        assert_eq!(ids(&conn, "import:7"), "ab");
        assert_eq!(ids(&conn, "import:8"), "");
        assert_eq!(ids(&conn, "import__not:7"), "cd");
    }

    #[test]
    fn errors() {
        for q in ["", "tag:", "(tag:a", "tag:a)", "AND tag:a", "tag:a OR", "colour:red", "words__gt:many", "title__gt:a", "location:nowhere", "status:broken", "status__gt:ready", "import:x", "import__exists:maybe", "import__gt:1", r#"title:"open"#] {
            assert!(compile(q).is_err(), "{q} must fail");
        }
    }
}
