//! The only file that talks to the server, and only to `/api/v1` as `docs/API.md` describes it.
//!
//! The tool never prints the token in its own messages, in errors or with `--verbose`. An error can have words of the server
//! in it, and those go through `Token::hide`. The rows of the library are printed as they are.

use crate::commands::strings;
use crate::config::{is_here, shown, Token};
use crate::text::one_line;
use crate::{say, Fail};
use reqwest::blocking::{Client as Http, Response};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, LOCATION};
use reqwest::{redirect, Method, StatusCode, Url};
use serde_json::Value;
use std::io::Read;
use std::time::Duration;

/// The largest number of documents in one answer.
pub const PAGE: usize = 1000;
/// The smallest page after the first one.
const FEW: usize = 200;
/// The most documents that one command reads. A library is far smaller, so a server that gives more has a mistake.
pub const MOST: usize = 200_000;

/// The largest answer with documents, and the largest of any other kind, in bytes and after unpacking.
const LARGE: u64 = 256 * 1024 * 1024;
const SMALL: u64 = 64 * 1024;
/// The largest answer to a write. It has the row of the document, and a row can have a long excerpt.
const ROW: u64 = 8 * 1024 * 1024;

pub const NEEDS_READ: &str =
    "The token was refused. It may be an add-only token: this command needs one that reads. Make one in Settings → API tokens.";
const REFUSED: &str = "The token was refused. It is wrong, or somebody revoked it. Make a new one in Settings → API tokens.";
const NEEDS_ADD: &str = "The token was refused. It is wrong, or somebody revoked it, or it is one that organizes: such a token cannot add links. Make a new one in Settings → API tokens.";
const NEEDS_ORGANIZE: &str = "The token was refused. This command needs one that organizes. Make one in Settings → API tokens.";
const OLD_SERVER: &str = "This server is older than this tool. Update the server.";

pub struct Client {
    http: Http,
    server: Url,
    token: Token,
    /// Where the token came from.
    source: &'static str,
    verbose: bool,
}

/// Why a request did not work.
pub enum Trouble {
    /// The server refused this request. Another one can work.
    Refused(String),
    /// Margin has no such thing, or it is too old to know the route.
    NotFound(String),
    /// Too many links. The number is the minutes to wait.
    TooMany(String, u64),
    /// The user is removing all that tokens wrote. Later it works.
    Busy(String),
    /// The server has a problem with this request. Another one can work, and this one later.
    Broken(String),
    /// No other request will work now, but later they can: nobody is there, or a proxy says that Margin is not.
    Away(String),
    /// No other request will work either.
    Fatal(String),
}

impl From<Trouble> for Fail {
    fn from(t: Trouble) -> Fail {
        match t {
            Trouble::Refused(text) | Trouble::NotFound(text) | Trouble::Fatal(text) => Fail::Error(text),
            Trouble::Busy(text) | Trouble::Broken(text) | Trouble::TooMany(text, _) | Trouble::Away(text) => Fail::Later(text),
        }
    }
}

/// A page of the documents with highlights or a note.
pub struct Notebooks {
    /// Which library it is. Another account has another one, also on the same server.
    pub library: String,
    /// The time of the last change that the server knows, in a form where the later one is the larger text.
    pub now: String,
    /// False if the server does not know any more all that changed.
    pub complete: bool,
    pub rows: Vec<Value>,
    pub next: Option<String>,
    /// Documents without a notebook that changed or are deleted. Also some that never had one.
    pub removed: Vec<String>,
}

/// The scope that a route needs.
#[derive(Clone, Copy, PartialEq)]
enum Needs {
    Nothing,
    /// Any token.
    Any,
    Add,
    Read,
    Organize,
}

impl Client {
    pub fn new(server: Url, token: Token, source: &'static str, verbose: bool) -> Result<Client, Fail> {
        // The proxy of the environment has no business with this computer itself, and could read the token.
        let builder = if is_here(&server) { Http::builder().no_proxy() } else { Http::builder() };
        let http = builder
            .user_agent(concat!("margin-cli/", env!("CARGO_PKG_VERSION")))
            // See `send`.
            .redirect(redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()
            .map_err(|e| Fail::Error(format!("Cannot start: {}", cause(&e))))?;
        Ok(Client { http, server, token, source, verbose })
    }

    fn address(&self, path: &[&str], query: &[(&str, &str)]) -> Url {
        let mut url = self.server.clone();
        // An id is one part of the path, whatever is in it.
        url.path_segments_mut().expect("http and https have a path").pop_if_empty().extend(["api", "v1"]).extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        url
    }

    fn send(&self, method: Method, path: &[&str], query: &[(&str, &str)], body: Option<&Value>, needs: Needs) -> Result<Response, Trouble> {
        let url = self.address(path, query);
        let mut request = self.http.request(method.clone(), url.clone());
        if needs != Needs::Nothing {
            request = request.header(AUTHORIZATION, self.token.header());
        }
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body.to_string());
        }
        let answer = request.send();
        if self.verbose {
            let status = answer.as_ref().map_or("no answer".into(), |a| a.status().as_u16().to_string());
            say(&format!("{method} {} {status}", one_line(&self.token.hide(url.path()))));
        }
        let answer = answer.map_err(|e| Trouble::Away(format!("Cannot reach {}: {}", shown(&self.server), self.token.hide(&cause(&e)))))?;
        // A redirect is never followed. To another server it would carry the token there, and to the same one it can turn a
        // save into a read, which looks like a success.
        if answer.status().is_redirection() {
            let to = answer.headers().get(LOCATION).and_then(|l| l.to_str().ok()).and_then(|l| url.join(l).ok());
            return Err(Trouble::Fatal(match to {
                Some(to) => format!(
                    "{} sends this request on to {}. The tool does not follow, because it would send the token there. If that is your server, use its address.",
                    shown(&self.server),
                    one_line(&self.token.hide(to.as_str()))
                ),
                None => format!("{} answered {} without a new address.", shown(&self.server), answer.status()),
            }));
        }
        Ok(answer)
    }

    fn json(&self, method: Method, path: &[&str], query: &[(&str, &str)], body: Option<&Value>, needs: Needs) -> Result<Value, Trouble> {
        let answer = self.send(method, path, query, body, needs)?;
        let status = answer.status();
        let is_html = answer.headers().get(CONTENT_TYPE).and_then(|t| t.to_str().ok()).is_some_and(|t| t.starts_with("text/html"));
        if status.is_success() {
            let text = self.read(answer, if needs == Needs::Read { LARGE } else { ROW })?;
            return serde_json::from_slice(&text).map_err(|_| self.not_margin());
        }
        // A long error is no message for people. The status still says enough.
        let text = self.read(answer, SMALL).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let value: Option<Value> = serde_json::from_str(&text).ok();
        if status == StatusCode::NOT_FOUND {
            // There is no such document, or the server does not have the route at all.
            self.about()?;
            // Only Margin says this in JSON. While it starts again, a proxy has a 404 of its own, and that says nothing about a document.
            if !value.as_ref().is_some_and(|v| v["error"].is_string()) {
                return Err(Trouble::Away(format!(
                    "{} answered {status}, and not in the words of Margin. A proxy in front of it can do that while Margin starts.",
                    shown(&self.server)
                )));
            }
        }
        let said = value.as_ref().and_then(|v| v["error"].as_str()).unwrap_or(if is_html { "" } else { &text });
        let said: String = one_line(&self.token.hide(said)).chars().take(500).collect();
        let said = if said.is_empty() { format!("{} answered {status}.", shown(&self.server)) } else { said };
        Err(match status {
            StatusCode::UNAUTHORIZED => Trouble::Fatal({
                let text = match needs {
                    Needs::Read => NEEDS_READ,
                    Needs::Add => NEEDS_ADD,
                    Needs::Organize => NEEDS_ORGANIZE,
                    Needs::Any | Needs::Nothing => REFUSED,
                };
                format!("{text} (The token is from {}.)", self.source)
            }),
            StatusCode::TOO_MANY_REQUESTS => {
                let minutes = minutes_in(&said);
                Trouble::TooMany(said, minutes)
            }
            StatusCode::NOT_FOUND => Trouble::NotFound(said),
            StatusCode::CONFLICT => Trouble::Busy(said),
            _ if status.is_server_error() => Trouble::Broken(said),
            _ => Trouble::Refused(said),
        })
    }

    fn read(&self, answer: Response, limit: u64) -> Result<Vec<u8>, Trouble> {
        let too_large =
            || Trouble::Fatal(format!("The answer of {} is larger than {}, so it was not read.", shown(&self.server), size(limit)));
        if answer.content_length().is_some_and(|n| n > limit) {
            return Err(too_large());
        }
        match read_up_to(answer, limit) {
            Ok(text) => text.ok_or_else(too_large),
            Err(e) => Err(Trouble::Away(format!("The answer of {} broke off: {}", shown(&self.server), cause(&e)))),
        }
    }

    fn not_margin(&self) -> Trouble {
        Trouble::Fatal(format!(
            "The answer of {} is not from Margin. Check the address. A very old server answers like this too.",
            shown(&self.server)
        ))
    }

    /// Checks that a server with this API is there. The token does not go with it.
    pub fn about(&self) -> Result<(), Trouble> {
        let answer = self.send(Method::GET, &[], &[], None, Needs::Nothing)?;
        let status = answer.status();
        let v: Option<Value> = serde_json::from_slice(&self.read(answer, SMALL)?).ok();
        if status == StatusCode::NOT_FOUND {
            // An older Margin says in JSON that it does not know the address. Any other server can have a 404 of its own.
            let margin = v.is_some_and(|v| v["error"].is_string());
            return Err(if margin { Trouble::Fatal(OLD_SERVER.into()) } else { self.not_margin() });
        }
        if !status.is_success() {
            return Err(Trouble::Away(format!("{} answered {status}.", shown(&self.server))));
        }
        v.filter(|v| v["name"] == "Margin").map(|_| ()).ok_or_else(|| self.not_margin())
    }

    /// The name and the scope of the token.
    pub fn token(&self) -> Result<(String, String), Trouble> {
        let v = self.json(Method::GET, &["token"], &[], None, Needs::Any)?;
        let text = |key: &str| v[key].as_str().map(|t| one_line(&self.token.hide(t))).ok_or_else(|| self.not_margin());
        Ok((text("token")?, text("scope")?))
    }

    pub fn save(&self, body: &Value) -> Result<(), Trouble> {
        self.json(Method::POST, &["documents"], &[], Some(body), Needs::Add).map(|_| ())
    }

    /// Stores what a job found out about a document. The answer has the names of the fields that changed, and of those that did not.
    pub fn organize(&self, id: &str, body: &Value) -> Result<(Vec<String>, Vec<String>), Trouble> {
        let v = self.json(Method::PUT, &["documents", id, "organize"], &[], Some(body), Needs::Organize)?;
        if !v["changed"].is_array() || !v["left"].is_array() {
            return Err(self.not_margin());
        }
        Ok((strings(&v["changed"]), strings(&v["left"])))
    }

    pub fn add_topic(&self, body: &Value) -> Result<(), Trouble> {
        self.json(Method::POST, &["topics"], &[], Some(body), Needs::Organize).map(|_| ())
    }

    pub fn get(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Value, Trouble> {
        self.json(Method::GET, path, query, None, Needs::Read)
    }

    pub fn rows(&self, path: &[&str], query: &[(&str, &str)]) -> Result<Vec<Value>, Trouble> {
        match self.get(path, query)? {
            Value::Array(rows) => Ok(rows),
            _ => Err(self.not_margin()),
        }
    }

    pub fn notebooks(&self, query: &[(&str, &str)]) -> Result<Notebooks, Trouble> {
        let mut v = self.get(&["notebooks"], query)?;
        // Never `v["notebooks"]` here: to change a value like that ends the tool if the answer is no object.
        let Some(Value::Array(rows)) = v.get_mut("notebooks").map(Value::take) else { return Err(self.not_margin()) };
        let (Some(library), Some(now), Some(complete)) = (v["library"].as_str(), v["now"].as_str(), v["complete"].as_bool()) else {
            return Err(self.not_margin());
        };
        Ok(Notebooks {
            library: library.into(),
            now: now.into(),
            complete,
            rows,
            next: v["next"].as_str().map(str::to_string),
            removed: strings(&v["removed"]),
        })
    }

    /// The error for a token that cannot organize, before anything else is done for it.
    pub fn needs_organize(&self) -> Fail {
        Fail::Error(format!("{NEEDS_ORGANIZE} (The token is from {}.)", self.source))
    }

    /// The address of the server, for people and for the list of an export.
    pub fn address_of_server(&self) -> String {
        shown(&self.server)
    }

    /// The error for a list that does not go on.
    pub fn same_again(&self) -> Fail {
        self.no_end().into()
    }

    pub fn no_end(&self) -> Trouble {
        Trouble::Fatal(format!("{} gives the same documents again and again, so the tool stopped.", shown(&self.server)))
    }

    /// Up to `most` documents, and if there are more. Page after page: one row more than needed says if there is another one.
    pub fn documents(&self, query: &[(&str, &str)], most: usize, mut each: impl FnMut(Value) -> Result<(), Fail>) -> Result<bool, Fail> {
        self.documents_that(query, most, |d| each(d).map(|()| true))
    }

    /// The same, but only those count for which `each` says so.
    pub fn documents_that(
        &self,
        query: &[(&str, &str)],
        most: usize,
        mut each: impl FnMut(Value) -> Result<bool, Fail>,
    ) -> Result<bool, Fail> {
        // The list can change between two pages, and then a document can come twice.
        let mut seen = std::collections::HashSet::new();
        let mut offset = 0;
        let mut left = most;
        loop {
            // The server gives 1,000 at most, with the one that only says that there are more.
            // After the first page at least a few, because it can be that none of them count.
            let page = left.max(if offset > 0 { FEW } else { 0 }).min(PAGE - 1).min(MOST - offset);
            let (limit, from) = ((page + 1).to_string(), offset.to_string());
            let mut all = query.to_vec();
            all.extend([("limit", limit.as_str()), ("offset", from.as_str())]);
            let rows = self.rows(&["documents"], &all)?;
            let more = rows.len() > page;
            let before = seen.len();
            for row in rows.into_iter().take(page) {
                if !seen.insert(row["id"].as_str().unwrap_or_default().to_string()) {
                    continue;
                }
                if left == 0 {
                    return Ok(true);
                }
                left -= usize::from(each(row)?);
            }
            if more && seen.len() == before {
                return Err(self.same_again());
            }
            offset += page;
            if !more || left == 0 {
                return Ok(more);
            }
            if offset >= MOST {
                return Err(Fail::Error(format!(
                    "The list has more than {MOST} documents, so the tool stopped. Use --filter to ask for a part."
                )));
            }
        }
    }
}

/// The innermost reason, such as "Connection refused". The outer ones repeat the address.
fn cause(e: &dyn std::error::Error) -> String {
    let mut e = e;
    while let Some(inner) = e.source() {
        e = inner;
    }
    one_line(&e.to_string())
}

/// Nothing if there is more than the limit. This counts what comes out of a compressed answer.
fn read_up_to(from: impl Read, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut text = vec![];
    from.take(limit + 1).read_to_end(&mut text)?;
    Ok((text.len() as u64 <= limit).then_some(text))
}

fn size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{} MB", bytes / 1024 / 1024)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

/// The minutes in "Try again in 15 minutes." One if the text has none.
fn minutes_in(text: &str) -> u64 {
    let words: Vec<&str> = text.split(' ').collect();
    let found =
        words.windows(2).find(|w| w[1].starts_with("minute")).filter(|w| !w[0].is_empty() && w[0].bytes().all(|b| b.is_ascii_digit()));
    // A number that does not fit is a very long time.
    found.map_or(1, |w| w[0].parse().unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::server_address;

    #[test]
    fn minutes() {
        assert_eq!(minutes_in("There were too many attempts. Try again in 15 minutes."), 15);
        assert_eq!(minutes_in("There were too many attempts. Try again in 1 minute."), 1);
        assert_eq!(minutes_in("Wait."), 1);
        assert_eq!(minutes_in("Try again in 100000 minutes."), 100_000);
        assert_eq!(minutes_in("Try again in 99999999999999999999999 minutes."), u64::MAX);
    }

    #[test]
    fn a_limit_on_the_answer() {
        assert_eq!(read_up_to(&b"12345"[..], 5).unwrap().as_deref(), Some(&b"12345"[..]));
        assert_eq!(read_up_to(&b"123456"[..], 5).unwrap(), None);
        assert_eq!(read_up_to(std::io::repeat(b'x'), 1 << 20).unwrap(), None);
    }

    #[test]
    fn addresses() {
        let at = |server: &str, path: &[&str], query: &[(&str, &str)]| {
            Client::new(server_address(server).unwrap(), Token::new("t").unwrap(), "a test", false)
                .ok()
                .unwrap()
                .address(path, query)
                .to_string()
        };
        assert_eq!(at("https://a.test", &[], &[]), "https://a.test/api/v1");
        assert_eq!(
            at("https://a.test/margin/", &["documents"], &[("filter", "a:\"b c\"&d")]),
            "https://a.test/margin/api/v1/documents?filter=a%3A%22b+c%22%26d"
        );
        assert_eq!(at("https://a.test", &["documents", "../x?y#z"], &[]), "https://a.test/api/v1/documents/..%2Fx%3Fy%23z");
    }
}
