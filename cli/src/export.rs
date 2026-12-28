//! `margin export`: a Markdown file for each document with highlights or a note, in the same format as the export of the server.
//!
//! The folder can have notes of the user. So a list in the folder says which files the tool wrote and what was in them,
//! and it replaces or deletes a file only if it still is what the tool wrote.
//!
//! The list also has the time of the server at the last run that came to its end, and the next run asks only for what changed
//! after it. A run that was stopped or that failed leaves this time as it was, so the next one asks for the same again.
//!
//! The tool can be stopped at any point. So a file is in the list, with what is there and what will be there, before it is
//! written: see `Folder::write_waiting`.

use crate::args::Parsed;
use crate::client::{Client, Notebooks, Trouble, MOST};
use crate::commands::strings;
use crate::lock::{Lock, EXPORT};
use crate::text::one_line;
use crate::{hide_tokens, say, Fail};
use chrono::{DateTime, NaiveDate, Utc};
use margin_notebook::template::{self, Template};
use margin_notebook::{file_name, markdown_file, same_file, Document, Highlight, OwnFormat};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

/// The list of the files that the tool wrote.
const LIST: &str = ".margin-export.json";
/// How many documents the tool asks for at once. The server gives no more.
const PAGE: &str = "200";

pub fn run(args: &Parsed, client: &Client, query: &[(&str, &str)]) -> Result<(), Fail> {
    let every = args.get("--every").map(time_between).transpose()?;
    if !args.has("--watch") {
        return match every {
            Some(_) => Err(Fail::Usage("--every needs --watch.".into())),
            None => once(args, client, query, true),
        };
    }
    watch(every.unwrap_or(Duration::from_secs(15 * 60)), |first| once(args, client, query, first))
}

/// One run. With `--watch` those after the `first` one that worked look only for changes, say nothing if there are none, and do not
/// replace files of the user any more.
fn once(args: &Parsed, client: &Client, query: &[(&str, &str)], first: bool) -> Result<(), Fail> {
    let source = args.get("--template").map(read_template).transpose()?.unwrap_or_default();
    let dir = Path::new(&args.operands[0]);
    fs::create_dir_all(dir).map_err(|e| cannot("make the folder", dir, e))?;
    // Until the end of this run, so not while `--watch` waits.
    let _lock = Lock::take(dir, &EXPORT)?;
    let mut folder = Folder::open(dir, first && args.has("--force"))?;
    folder.server = client.address_of_server();
    let export = Export {
        client,
        query,
        format: OwnFormat::read(&source),
        // What decides about the files and their text. If it is not that of the last run, every document counts as changed.
        flags: json!({ "query": query, "template": hash(source.as_bytes()), "tool": env!("CARGO_PKG_VERSION") }),
        everything: first && (args.has("--full") || args.has("--force")),
        first,
    };
    let done = export.bring_up_to_date(&mut folder);
    // Also after an error of the server: what came before it is good.
    let stored = folder.write_waiting();
    let point = done?;
    stored?;
    // A wrong token would else empty the folder: for another account, every document of this one is gone.
    let other_account = point.as_ref().is_some_and(|p| folder.last["library"].as_str().is_some_and(|before| before != p.library));
    folder.last =
        point.map_or(Value::Null, |p| json!({ "server": folder.server, "library": p.library, "flags": export.flags, "now": p.now }));
    folder.forget_deleted();
    folder.store()?;
    if args.has("--prune") && !other_account {
        let done = folder.prune(client);
        folder.store()?;
        done?;
    }

    let Counts { written, same, left, deleted } = folder.counts;
    folder.new_gone.sort();
    for name in &folder.new_gone {
        say(&format!("gone: {}", one_line(name)));
    }
    let gone = folder.files.values().filter(|f| f["gone"] == true).count();
    let changed = written + left + deleted > 0;
    if gone > 0 && (first || changed || !folder.new_gone.is_empty()) {
        let (files, belong) = if gone == 1 { ("file", "belongs") } else { ("files", "belong") };
        let hint = if args.has("--prune") { "" } else { " --prune deletes what you did not change." };
        say(&format!("{gone} {files} {belong} to documents that are deleted, in the Trash, or without highlights and a note.{hint}"));
        if other_account && args.has("--prune") {
            say("Nothing was pruned, because the token is of another account than at the last export. The next export with --prune deletes these files.");
        }
    }
    if changed || (first && same > 0) {
        let deleted = if deleted > 0 { format!(", {deleted} deleted") } else { String::new() };
        say(&format!("{written} written, {same} the same as before, {left} not written{deleted}."));
    } else if first && folder.new_gone.is_empty() {
        say("Nothing changed since the last export.");
    }
    if left > 0 {
        Err(Fail::Said)
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------- again and again

/// Set by Ctrl+C with `--watch`. Without it, Ctrl+C ends the process at once, which does no harm either.
static STOP: AtomicBool = AtomicBool::new(false);

fn go_on() -> Result<(), Fail> {
    if STOP.load(Ordering::SeqCst) {
        Err(Fail::Closed)
    } else {
        Ok(())
    }
}

/// A time such as `90s`, `15m` or `2h`: at least a minute, and at most a week.
fn time_between(text: &str) -> Result<Duration, Fail> {
    let seconds = text.char_indices().last().and_then(|(at, unit)| {
        let unit = match unit {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86_400,
            _ => return None,
        };
        text[..at].bytes().all(|b| b.is_ascii_digit()).then(|| text[..at].parse::<u64>().ok()?.checked_mul(unit)).flatten()
    });
    let seconds = seconds.filter(|s| (60..=7 * 86_400).contains(s));
    seconds.map(Duration::from_secs).ok_or_else(|| Fail::Usage("--every needs a time from 1m to 7d, such as 90s, 15m or 2h.".into()))
}

/// How long to wait after this many failures in a row: twice as long each time, up to an hour.
fn pause(every: Duration, failures: u32) -> Duration {
    let longest = every.max(Duration::from_secs(3600));
    every.saturating_mul(2u32.saturating_pow(failures)).min(longest)
}

fn watch(every: Duration, work: impl FnMut(bool) -> Result<(), Fail>) -> Result<(), Fail> {
    let (tell, stopped) = mpsc::channel();
    let handler = move || {
        // Twice: whoever sits there does not want to wait for the answer of a slow server.
        if STOP.swap(true, Ordering::SeqCst) {
            std::process::exit(130);
        }
        say("Stopping.");
        let _ = tell.send(());
    };
    ctrlc::set_handler(handler).map_err(|e| Fail::Error(format!("Cannot wait for Ctrl+C: {e}")))?;
    again_and_again(every, &stopped, work)
}

/// Does the work until `stopped` hears something. `work` gets true until it worked once.
fn again_and_again(every: Duration, stopped: &mpsc::Receiver<()>, mut work: impl FnMut(bool) -> Result<(), Fail>) -> Result<(), Fail> {
    let mut first = true;
    let mut failures = 0;
    loop {
        let mut wait = every;
        match work(first) {
            Ok(()) | Err(Fail::Said) => {
                if first {
                    say(&format!("Looking for changes every {}. Stop it with Ctrl+C.", minutes(every)));
                }
                (first, failures) = (false, 0);
            }
            Err(Fail::Closed) => return Ok(()),
            // Nobody wants to find out in an hour that the token was wrong. Later on the same error can be a server in the middle of an update.
            Err(e @ (Fail::Error(_) | Fail::Usage(_))) if first && failures == 0 => return Err(e),
            Err(Fail::Error(text) | Fail::Usage(text) | Fail::Later(text) | Fail::Ended(_, text)) => {
                failures += 1;
                wait = pause(every, failures);
                say(&format!("margin: {}\nTrying again in {}.", hide_tokens(&text), minutes(wait)));
            }
        }
        if stopped.recv_timeout(wait) != Err(mpsc::RecvTimeoutError::Timeout) {
            return Ok(());
        }
    }
}

fn minutes(time: Duration) -> String {
    format!("{:.1}", time.as_secs_f64() / 60.0).trim_end_matches(".0").to_string()
        + if time.as_secs() == 60 { " minute" } else { " minutes" }
}

// ---------------------------------------------------------------- what the server has

struct Export<'a> {
    client: &'a Client,
    /// `--in`, `--tag` and `--filter`, as the server names them.
    query: &'a [(&'a str, &'a str)],
    format: Option<OwnFormat>,
    flags: Value,
    /// Ask for all documents, whatever the last run was.
    everything: bool,
    first: bool,
}

/// Where the next run can go on.
struct Point {
    library: String,
    now: String,
}

/// True if the answer has all that changed since this time in this library.
fn has_all(page: &Notebooks, last: &Value, time: &str) -> bool {
    page.complete && last["library"] == page.library.as_str() && page.now.as_str() >= time
}

impl Export<'_> {
    /// Puts what changed in the folder, or everything if that is not known. Returns where the next run can go on.
    fn bring_up_to_date(&self, folder: &mut Folder) -> Result<Option<Point>, Fail> {
        let last = folder.last.clone();
        if last["flags"] != self.flags {
            // If this run is stopped, some files are in the new form and some in the old one, and no later run may go on from there.
            // The time stays, for what is gone.
            folder.last["flags"] = Value::Null;
        }
        let last_time = last["now"].as_str().filter(|_| last["server"] == folder.server.as_str());
        // A filter can count the days from today, and then a document comes in without a change.
        let filter = self.query.iter().any(|(name, _)| *name == "filter");
        let mut since = last_time.filter(|_| !self.everything && !filter && last["flags"] == self.flags && !folder.is_behind());
        // The documents that fit the flags do not say which of the others are gone.
        let narrow = !self.query.is_empty();
        let mut point = None;
        if narrow && since.is_none() {
            point = match self.find_gone(folder, &last, last_time) {
                Err(Trouble::NotFound(_)) => return self.the_old_way(folder),
                point => point?,
            };
        }

        let mut seen: HashSet<String> = HashSet::new();
        let mut after: Option<String> = None;
        loop {
            go_on()?;
            let mut query = self.query.to_vec();
            query.push(("limit", PAGE));
            query.extend(since.map(|time| ("changed_after", time)));
            query.extend(after.as_deref().map(|id| ("after", id)));
            let page = match self.client.notebooks(&query) {
                Err(Trouble::NotFound(_)) if after.is_none() => return self.the_old_way(folder),
                page => page?,
            };
            if after.is_none() {
                // The server forgot some deletions, it is an older copy of itself, or the token belongs to another account now.
                if since.is_some_and(|time| !has_all(&page, &last, time)) {
                    since = None;
                    if narrow {
                        point = self.find_gone(folder, &last, None)?;
                    }
                    continue;
                }
                point.get_or_insert(Point { library: page.library, now: page.now });
                folder.mark_gone(page.removed);
            }
            let before = seen.len();
            for d in &page.rows {
                go_on()?;
                let id = d["id"].as_str().unwrap_or_default();
                if !seen.insert(id.into()) {
                    continue;
                }
                let rows = if d["more_highlights"] == true {
                    match self.client.rows(&["documents", id, "highlights"], &[]) {
                        // It was deleted a moment ago, and the next run hears of it.
                        Err(Trouble::NotFound(_)) => continue,
                        rows => rows?,
                    }
                } else {
                    d["highlights"].as_array().cloned().unwrap_or_default()
                };
                self.put(folder, d, &rows)?;
            }
            let Some(next) = page.next else { break };
            if seen.len() == before {
                return Err(self.client.same_again());
            }
            if seen.len() >= MOST {
                return Err(Fail::Error(format!("The server has more than {MOST} documents with highlights, so the tool stopped.")));
            }
            after = Some(next);
        }
        if since.is_none() {
            if !narrow {
                folder.mark_all_gone_but(&seen);
            }
            folder.forget_missing(&seen);
        }
        Ok(point)
    }

    /// Marks the files whose documents are gone, whatever the flags are: with what changed since `time`, or else with a look at all
    /// notebooks. Without a file there is nothing to find out.
    fn find_gone(&self, folder: &mut Folder, last: &Value, time: Option<&str>) -> Result<Option<Point>, Trouble> {
        if !folder.has_files() {
            return Ok(None);
        }
        if let Some(time) = time {
            let page = self.client.notebooks(&[("changed_after", time), ("limit", "1")])?;
            if has_all(&page, last, time) {
                folder.mark_gone(page.removed);
                return Ok(Some(Point { library: page.library, now: page.now }));
            }
        }
        let mut there: HashSet<String> = HashSet::new();
        let mut point = None;
        let mut after: Option<String> = None;
        loop {
            let mut query = vec![("limit", PAGE)];
            query.extend(after.as_deref().map(|id| ("after", id)));
            let page = self.client.notebooks(&query)?;
            point.get_or_insert(Point { library: page.library, now: page.now });
            let before = there.len();
            there.extend(page.rows.iter().filter_map(|d| text(&d["id"])));
            let Some(next) = page.next else { break };
            if there.len() == before || there.len() >= MOST {
                return Err(self.client.no_end());
            }
            after = Some(next);
        }
        folder.mark_all_gone_but(&there);
        Ok(point)
    }

    fn put(&self, folder: &mut Folder, d: &Value, highlights: &[Value]) -> Result<(), Fail> {
        let document = document(d);
        let highlights: Vec<Highlight> = highlights.iter().map(highlight).collect();
        folder.put(d["id"].as_str().unwrap_or_default(), &document.title, markdown_file(self.format.as_ref(), &document, &highlights))
    }

    /// For a server that does not know what changed: the list of documents, and the highlights of each one.
    fn the_old_way(&self, folder: &mut Folder) -> Result<Option<Point>, Fail> {
        if self.first {
            say("This server is older than this tool: it cannot say what changed, so the tool asks for each document, and leaves out those with only a note.");
        }
        let filter = match self.query.iter().find(|(name, value)| *name == "filter" && !value.trim().is_empty()) {
            Some((_, own)) => format!("({own}) AND highlights__gt:0"),
            None => "highlights__gt:0".into(),
        };
        let mut query: Vec<(&str, &str)> = self.query.iter().copied().filter(|(name, _)| *name != "filter").collect();
        query.extend([("filter", filter.as_str()), ("sort", "oldest")]);
        let mut documents = vec![];
        self.client.documents(&query, usize::MAX, |d| {
            // An own filter with odd parentheses can let others through.
            if d["highlight_count"].as_i64().unwrap_or(0) > 0 {
                documents.push(d);
            }
            Ok(())
        })?;
        for d in &documents {
            go_on()?;
            match self.client.rows(&["documents", d["id"].as_str().unwrap_or_default(), "highlights"], &[]) {
                Ok(rows) if rows.is_empty() => {}
                // It was deleted a moment ago.
                Err(Trouble::Refused(text) | Trouble::NotFound(text) | Trouble::Busy(text) | Trouble::Broken(text)) => {
                    folder.leave(d["title"].as_str().unwrap_or_default(), &text)
                }
                rows => self.put(folder, d, &rows?)?,
            }
        }
        Ok(None)
    }
}

/// Unlike the server, this says what is wrong with a template: somebody is there to read it.
fn read_template(path: &str) -> Result<String, Fail> {
    let source = fs::read_to_string(path).map_err(|e| Fail::Error(format!("Cannot read {}: {e}", one_line(path))))?;
    if template::is_blank(&source) {
        return Ok(String::new());
    }
    if let Err(p) = Template::parse(&source) {
        return Err(Fail::Error(format!("{}, line {}, position {}: {}", one_line(path), p.line, p.position, one_line(&p.message))));
    }
    Ok(source)
}

fn text(v: &Value) -> Option<String> {
    v.as_str().map(str::to_string)
}

fn document(d: &Value) -> Document {
    Document {
        title: text(&d["title"]).unwrap_or_default(),
        url: text(&d["url"]),
        author: text(&d["author"]),
        site_name: text(&d["site_name"]),
        note: text(&d["note"]),
        tags: strings(&d["tags"]),
        published_at: text(&d["published_at"]),
        // Always a time of the server, so better than nothing.
        saved_at: time(&d["saved_at"]).or_else(|| time(&d["updated_at"])).unwrap_or_default(),
    }
}

fn highlight(h: &Value) -> Highlight {
    Highlight {
        text: text(&h["text"]).unwrap_or_default(),
        note: text(&h["note"]),
        page: h["page"].as_i64().or(h["text_page"].as_i64()),
        tags: strings(&h["tags"]),
        color: text(&h["color"]).unwrap_or_default(),
        image: text(&h["image"]),
        created_at: time(&h["created_at"]).unwrap_or_default(),
    }
}

/// `saved_at` of a feed item can be the date of the feed, in the form of the feed.
fn time(v: &Value) -> Option<DateTime<Utc>> {
    let v = v.as_str()?.trim();
    let whole = DateTime::parse_from_rfc3339(v).or_else(|_| DateTime::parse_from_rfc2822(v)).ok().map(|t| t.with_timezone(&Utc));
    whole.or_else(|| Some(v.get(..10)?.replace('/', "-").parse::<NaiveDate>().ok()?.and_hms_opt(0, 0, 0)?.and_utc()))
}

// ---------------------------------------------------------------- the folder

struct Folder {
    dir: PathBuf,
    force: bool,
    /// The address of the server of this run.
    server: String,
    /// The last run that came to its end: `server`, `library` (which account it was), `flags` and `now`, the time of that server. Null if
    /// there is none.
    last: Value,
    /// For the id of a document:
    /// - `name`: the name of its file.
    /// - `hash`: that of what the tool wrote. It is not there if the tool never wrote the file.
    /// - `before`: the hash of what the tool wrote the time before, which is still there if the tool was stopped.
    /// - `server`: where the document is.
    /// - `behind`: true if the file could not be written, so the tool has to come back to it.
    /// - `gone`: true if the document has no notebook any more.
    files: Map<String, Value>,
    /// The names in `files`. See `same_file`.
    taken: HashSet<String>,
    /// Names and texts that are in `files` and not in the folder yet, and what was there when the tool decided about them.
    waiting: Vec<(String, String, There)>,
    /// The list as it is in the folder.
    stored: String,
    counts: Counts,
    /// The files whose documents are gone since the last run.
    new_gone: Vec<String>,
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
struct Counts {
    written: usize,
    same: usize,
    left: usize,
    deleted: usize,
}

/// What is in the place of a file.
#[derive(PartialEq)]
enum There {
    Nothing,
    /// A file, with the hash of its text.
    File(String),
    Link,
    Other,
}

impl There {
    fn look(path: &Path) -> std::io::Result<There> {
        match fs::symlink_metadata(path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(There::Nothing),
            Err(e) => Err(e),
            Ok(there) if there.is_file() => Ok(There::File(hash(&fs::read(path)?))),
            Ok(there) if there.is_symlink() => Ok(There::Link),
            Ok(_) => Ok(There::Other),
        }
    }
}

/// False only if it is certain that nothing is there. A link counts, wherever it points.
fn is_there(path: &Path) -> bool {
    !fs::symlink_metadata(path).is_err_and(|e| e.kind() == ErrorKind::NotFound)
}

/// True if a file with this hash is one that the tool wrote for this entry of the list.
fn is_own(entry: &Value, hash: &str) -> bool {
    entry["hash"] == hash || entry["before"] == hash
}

/// How many files wait for each other. Before they are written the whole list is, which would be much for each file alone.
const TOGETHER: usize = 50;
/// The longest name of a file, in bytes.
const LONGEST: usize = 200;

/// True for the name of a file in the folder itself. The list can come from somebody else, for example with a shared folder.
fn is_plain(name: &str) -> bool {
    name.ends_with(".md") && !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.contains(char::is_control)
}

/// Tells one text from another (FNV-1a). It protects against a mistake, not against an attack.
fn hash(text: &[u8]) -> String {
    format!("{:016x}", text.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100000001b3)))
}

fn cannot(what: &str, path: &Path, e: std::io::Error) -> Fail {
    Fail::Error(format!("Cannot {what} {}: {e}", one_line(&path.display().to_string())))
}

/// Deletes the unfinished files of exports that were killed. After an hour no export still writes one.
fn remove_leftovers(dir: &Path) {
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = file.file_name();
        let number = name.to_str().and_then(|n| n.strip_prefix(".margin-")?.strip_suffix(".tmp"));
        let is_ours = number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        let is_old = || {
            file.metadata()
                .ok()
                .filter(|m| m.is_file())
                .and_then(|m| m.modified().ok()?.elapsed().ok())
                .is_some_and(|age| age.as_secs() > 3600)
        };
        if is_ours && is_old() {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// `title (mark).md`, with a title that is short enough.
fn name_with(title: &str, mark: &str) -> String {
    let end = format!(" ({mark}).md");
    let title = file_name(title);
    let mut to = title.len().min(LONGEST.saturating_sub(end.len()));
    while !title.is_char_boundary(to) {
        to -= 1;
    }
    // As in `file_name`: a joined emoji can be cut in two.
    format!("{}{end}", title[..to].trim_end_matches(['.', ' ', '\u{200d}']))
}

impl Folder {
    fn open(dir: &Path, force: bool) -> Result<Folder, Fail> {
        remove_leftovers(dir);
        let path = dir.join(LIST);
        let stored = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(cannot("read", &path, e)),
        };
        let (list, last) = if stored.is_empty() {
            (Map::new(), Value::Null)
        } else {
            let list: Option<Value> = serde_json::from_str(&stored).ok();
            // Somebody can have changed it, so nothing in it is certain, also not that it is an object.
            let part = |l: &mut Value, key: &str| l.get_mut(key).and_then(Value::as_object_mut).map(std::mem::take);
            list.and_then(|mut l| Some((part(&mut l, "files")?, part(&mut l, "last").map_or(Value::Null, Value::Object)))).ok_or_else(
                || {
                    Fail::Error(format!(
                        "{} has a mistake in it. Delete it, and then use --force to replace the files of the last export.",
                        one_line(&path.display().to_string())
                    ))
                },
            )?
        };
        // Two documents never have the same file, also if the list says so.
        let mut taken = HashSet::new();
        let files =
            list.into_iter().filter(|(_, f)| f["name"].as_str().is_some_and(|n| is_plain(n) && taken.insert(same_file(n)))).collect();
        Ok(Folder {
            dir: dir.into(),
            force,
            server: String::new(),
            last,
            files,
            taken,
            waiting: vec![],
            stored,
            counts: Counts::default(),
            new_gone: vec![],
        })
    }

    /// A document keeps the name of its file, also when its title changes: other notes can link to the file.
    fn name(&self, id: &str, title: &str) -> String {
        if let Some(name) = self.files.get(id).and_then(|f| f["name"].as_str()) {
            return name.into();
        }
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).take(64).collect();
        let short: String = id.chars().take(8).collect();
        let marks =
            [short.clone(), id].into_iter().filter(|m| !m.is_empty()).chain((2..).map(|n| format!("{short} {n}").trim().to_string()));
        marks.map(|mark| name_with(title, &mark)).find(|name| !self.taken.contains(&same_file(name))).expect("the numbers do not end")
    }

    /// Says that a file is not written.
    fn leave(&mut self, name: &str, why: &str) {
        say(&format!("not written: {}: {why}", one_line(name)));
        self.counts.left += 1;
    }

    /// Decides about the file of a document. A problem with one file does not stop the others.
    fn put(&mut self, id: &str, title: &str, text: String) -> Result<(), Fail> {
        let name = self.name(id, title);
        let path = self.dir.join(&name);
        let entry = self.files.get(id);
        // Without a hash the tool only knows the name: the file is one of the user.
        let known = entry.is_some_and(|f| f["hash"].is_string());
        let new = hash(text.as_bytes());
        let there = There::look(&path);
        let mut before = None;
        let mut same = false;
        let problem = match &there {
            Err(e) => Some(e.to_string()),
            Ok(There::Nothing) => None,
            // A file of the user with the same text stays theirs, or a later export would replace it.
            Ok(There::File(old)) if *old == new && (known || self.force) => {
                same = true;
                None
            }
            Ok(There::File(old)) if entry.is_some_and(|f| is_own(f, old)) => {
                before = Some(old.clone());
                None
            }
            // Not in `before`: if the user puts this text back, it is theirs again. A new file takes the place of a link, and does not go
            // where the link points.
            Ok(There::File(_) | There::Link) if self.force => None,
            Ok(There::File(_)) => Some(format!(
                "{}. --force replaces it.",
                if known { "somebody changed it after the last export" } else { "margin export did not write it" }
            )),
            Ok(There::Link | There::Other) => Some("there is something else with this name.".into()),
        };
        if let Some(why) = problem {
            // The name is not free, also not for the next document.
            self.taken.insert(same_file(&name));
            let mut entry = json!({ "name": name, "server": self.server, "behind": true });
            for key in ["hash", "before"] {
                if let Some(hash) = self.files.get(id).and_then(|f| f.get(key)) {
                    entry[key] = hash.clone();
                }
            }
            self.files.insert(id.into(), entry);
            self.leave(&name, &why);
            return Ok(());
        }
        let mut entry = json!({ "name": name, "hash": new, "server": self.server });
        if let Some(before) = before {
            entry["before"] = before.into();
        }
        self.taken.insert(same_file(&name));
        self.files.insert(id.into(), entry);
        if same {
            self.counts.same += 1;
            return Ok(());
        }
        self.waiting.push((name, text, there.unwrap_or(There::Other)));
        if self.waiting.len() >= TOGETHER {
            self.write_waiting()
        } else {
            Ok(())
        }
    }

    /// First the list, then the files. Stopped in between, a file has the text of `before` or of `hash`, or is not there, and
    /// the next export knows it in each case.
    fn write_waiting(&mut self) -> Result<(), Fail> {
        self.store()?;
        for (name, text, there) in std::mem::take(&mut self.waiting) {
            go_on()?;
            match self.write(&self.dir.join(&name), &text, Some(&there)) {
                Ok(()) => self.counts.written += 1,
                Err(e) => {
                    self.leave(&name, &e.to_string());
                    if let Some(entry) = self.files.values_mut().find(|f| f["name"] == name.as_str()).and_then(Value::as_object_mut) {
                        entry.insert("behind".into(), true.into());
                        // The new text was never there.
                        match entry.remove("before") {
                            Some(before) => entry.insert("hash".into(), before),
                            None => entry.remove("hash"),
                        };
                    }
                }
            }
        }
        Ok(())
    }

    /// True if a file that the tool should have is not there, or if one that it could not write is not in the way any more. Then what
    /// changed on the server is not enough.
    fn is_behind(&self) -> bool {
        self.files.values().filter(|f| f["server"] == self.server.as_str() && f["gone"] != true).any(|f| {
            let path = self.dir.join(f["name"].as_str().unwrap_or_default());
            match There::look(&path) {
                Ok(There::Nothing) => true,
                Ok(There::File(hash)) => f["behind"] == true && is_own(f, &hash),
                _ => false,
            }
        })
    }

    fn has_files(&self) -> bool {
        self.files.values().any(|f| f["server"] == self.server.as_str())
    }

    /// The same for all documents of the list that are not in `there`. Those that are there are not gone any more.
    fn mark_all_gone_but(&mut self, there: &HashSet<String>) {
        let (back, others): (Vec<String>, Vec<String>) = self.files.keys().cloned().partition(|id| there.contains(id));
        for id in back {
            self.files.get_mut(&id).and_then(Value::as_object_mut).map(|f| f.remove("gone"));
        }
        self.mark_gone(others);
    }

    /// Forgets the files of documents that are gone if somebody deleted them.
    fn forget_deleted(&mut self) {
        let dir = &self.dir;
        self.files.retain(|_, f| f["gone"] != true || is_there(&dir.join(f["name"].as_str().unwrap_or_default())));
    }

    /// Notes that these documents have no notebook any more. Those of another server, and those that have no file here, do not count.
    fn mark_gone(&mut self, ids: Vec<String>) {
        for id in ids {
            let Some(entry) = self.files.get_mut(&id).filter(|f| f["server"] == self.server.as_str() && f["gone"] != true) else {
                continue;
            };
            entry["gone"] = true.into();
            let name = entry["name"].as_str().unwrap_or_default().to_string();
            // Without a hash it is a file of the user. A file that is not there needs no word either.
            if entry["hash"].is_string() && is_there(&self.dir.join(&name)) {
                self.new_gone.push(name);
            } else {
                self.files.remove(&id);
            }
        }
    }

    /// After a look at all documents: forgets those that did not come and whose files are not there.
    fn forget_missing(&mut self, seen: &HashSet<String>) {
        let (dir, server) = (&self.dir, &self.server);
        self.files.retain(|id, f| {
            seen.contains(id) || f["server"] != server.as_str() || is_there(&dir.join(f["name"].as_str().unwrap_or_default()))
        });
    }

    /// Deletes the files of documents that are gone, if they still are what the tool wrote. It asks for each document again, because
    /// a deleted file does not come back.
    fn prune(&mut self, client: &Client) -> Result<(), Fail> {
        let gone: Vec<String> =
            self.files.iter().filter(|(_, f)| f["gone"] == true && f["server"] == self.server.as_str()).map(|(id, _)| id.clone()).collect();
        for id in gone {
            go_on()?;
            let is_back = match client.get(&["documents", &id], &[]) {
                Err(Trouble::NotFound(_)) => false,
                d => {
                    let d = d?;
                    if d["id"] != id.as_str() {
                        return Err(Fail::Error(
                            "The server gave another document than the tool asked for, so nothing more was deleted.".into(),
                        ));
                    }
                    d["deleted_at"].is_null() && (d["highlight_count"] != 0 || d["note"].as_str().is_some_and(|n| !n.is_empty()))
                }
            };
            let entry = &mut self.files[&id];
            if is_back {
                entry.as_object_mut().map(|e| e.remove("gone"));
                continue;
            }
            let name = entry["name"].as_str().unwrap_or_default().to_string();
            let path = self.dir.join(&name);
            let problem = match There::look(&path) {
                Err(e) => Some(e.to_string()),
                Ok(There::Nothing) => None,
                Ok(There::Link | There::Other) => Some("there is something else with this name.".into()),
                Ok(There::File(hash)) if !is_own(entry, &hash) => Some("somebody changed it after the last export.".into()),
                Ok(There::File(_)) => match fs::remove_file(&path) {
                    Err(e) => Some(e.to_string()),
                    Ok(()) => {
                        self.counts.deleted += 1;
                        self.new_gone.retain(|n| *n != name);
                        None
                    }
                },
            };
            match problem {
                Some(why) => say(&format!("not deleted: {}: {why}", one_line(&name))),
                None => {
                    self.files.remove(&id);
                }
            }
        }
        Ok(())
    }

    /// Writes a new file and puts it in the place of the old one, so that a file is never half written. It keeps the mode of
    /// the old one. With `there` it looks again at the last moment: much time can go by after `put`, and somebody can have changed the file.
    fn write(&self, path: &Path, text: &str, there: Option<&There>) -> std::io::Result<()> {
        let new = self.dir.join(format!(".margin-{}.tmp", std::process::id()));
        let _ = fs::remove_file(&new);
        let old = fs::symlink_metadata(path).ok().filter(|m| m.is_file()).map(|m| m.permissions());
        let write = || {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
            file.write_all(text.as_bytes())?;
            if let Some(mode) = old {
                fs::set_permissions(&new, mode)?;
            }
            if there.is_some_and(|there| There::look(path).ok().as_ref() != Some(there)) {
                return Err(std::io::Error::other("somebody changed it during this export."));
            }
            fs::rename(&new, path)
        };
        let done = write();
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done
    }

    /// Writes the list, if something in it is new.
    fn store(&mut self) -> Result<(), Fail> {
        let list = json!({ "about": "The files that margin export wrote. It replaces and deletes only these.", "last": self.last, "files": self.files });
        let list = format!("{list:#}\n");
        if list != self.stored {
            let path = self.dir.join(LIST);
            self.write(&path, &list, None).map_err(|e| cannot("write", &path, e))?;
            self.stored = list;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-cli-export-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn open(dir: &Path, force: bool) -> Folder {
        fs::create_dir_all(dir).unwrap();
        Folder::open(dir, force).ok().unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).filter(|n| n != LIST).collect();
        names.sort();
        names
    }

    /// Puts one text in a folder that is opened for it, as one run of the tool does.
    fn run(dir: &Path, force: bool, id: &str, title: &str, text: &str) -> Counts {
        let mut folder = open(dir, force);
        folder.put(id, title, text.into()).ok().unwrap();
        folder.write_waiting().ok().unwrap();
        folder.counts
    }

    const WRITTEN: Counts = Counts { written: 1, same: 0, left: 0, deleted: 0 };
    const SAME: Counts = Counts { written: 0, same: 1, left: 0, deleted: 0 };
    const LEFT: Counts = Counts { written: 0, same: 0, left: 1, deleted: 0 };

    #[test]
    fn no_title_leaves_the_folder() {
        let dir = temp("names");
        let mut folder = open(&dir.join("in"), false);
        let long = "é".repeat(300);
        let titles = [
            "../../etc/passwd",
            "..",
            "a/b\\c",
            "C:\\x",
            "CON",
            "con.txt",
            "nul",
            ".hidden",
            "",
            " . ",
            "日本語 😀",
            "a\0b\nc",
            "/abs",
            "x.",
            long.as_str(),
            "same",
            "SAME",
        ];
        for (i, title) in titles.iter().enumerate() {
            folder.put(&format!("{i:08}-0000-4000-8000-000000000000"), title, title.to_string()).ok().unwrap();
        }
        folder.write_waiting().ok().unwrap();
        assert_eq!(folder.counts, Counts { written: titles.len(), same: 0, left: 0, deleted: 0 });
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing beside the folder");
        let names = names(&dir.join("in"));
        assert_eq!(names.len(), titles.len());
        for name in &names {
            assert!(is_plain(name) && name.len() <= LONGEST && name.ends_with(").md"), "{name}");
        }
        assert!(names.contains(&"_CON (00000004).md".to_string()), "{names:?}");
        assert!(names.contains(&"日本語 😀 (00000010).md".to_string()), "{names:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn no_two_documents_have_the_same_file() {
        for force in [false, true] {
            let dir = temp(&format!("ids{force}"));
            let mut folder = open(&dir, force);
            let (a, b) = (format!("{}1", "a".repeat(90)), format!("{}2", "a".repeat(90)));
            let long = "😀".repeat(100);
            let ids = ["../../../x", "12345678-a", "12345678-b", "1234-5678b", "", "-", "--", &a, &b, "é"];
            for id in ids {
                folder.put(id, "T", id.into()).ok().unwrap();
                folder.put(&format!("{id}+"), &long, id.into()).ok().unwrap();
            }
            folder.write_waiting().ok().unwrap();
            assert_eq!(folder.counts, Counts { written: 2 * ids.len(), same: 0, left: 0, deleted: 0 });
            let names = names(&dir);
            assert_eq!(names.len(), 2 * ids.len(), "{names:?}");
            assert!(names.iter().all(|n| n.len() <= LONGEST), "{names:?}");
            assert!(
                ["T (12345678).md", "T (12345678b).md", "T (x).md", "T (2).md"].iter().all(|n| names.contains(&n.to_string())),
                "{names:?}"
            );
            // The next run finds each one again.
            let mut folder = open(&dir, force);
            for id in ids {
                folder.put(id, "Other", id.into()).ok().unwrap();
            }
            assert_eq!(folder.counts.same, ids.len());
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn only_its_own_files_are_replaced() {
        let dir = temp("own");
        let path = dir.join("T (1).md");
        assert_eq!(run(&dir, false, "1", "T", "one"), WRITTEN);
        // Another title, another text: the same file.
        assert_eq!(run(&dir, false, "1", "New title", "two"), WRITTEN);
        assert_eq!(run(&dir, false, "1", "New title", "two"), SAME);
        assert_eq!((names(&dir), fs::read_to_string(&path).unwrap().as_str()), (vec!["T (1).md".to_string()], "two"));
        // The user changed it.
        fs::write(&path, "mine").unwrap();
        assert_eq!(run(&dir, false, "1", "T", "three"), LEFT);
        // With --force it goes. If the user puts it back, it is theirs again.
        assert_eq!(run(&dir, true, "1", "T", "three"), WRITTEN);
        fs::write(&path, "mine").unwrap();
        assert_eq!(run(&dir, false, "1", "T", "four"), LEFT);
        // It was there before the tool.
        let by_hand = dir.join("H (2).md");
        fs::write(&by_hand, "by hand").unwrap();
        assert_eq!(run(&dir, false, "2", "H", "three"), LEFT);
        assert_eq!(fs::read_to_string(&by_hand).unwrap(), "by hand");
        assert_eq!(run(&dir, true, "2", "H", "three"), WRITTEN);
        // One that cannot be written does not stop the others.
        fs::create_dir(dir.join("D (3).md")).unwrap();
        let mut folder = open(&dir, true);
        for id in ["3", "4"] {
            folder.put(id, "D", "x".into()).ok().unwrap();
        }
        fs::create_dir(dir.join("D (4).md")).unwrap();
        folder.put("5", "D", "x".into()).ok().unwrap();
        folder.write_waiting().ok().unwrap();
        assert_eq!(folder.counts, Counts { written: 1, same: 0, left: 2, deleted: 0 });
        fs::remove_dir_all(dir).unwrap();
    }

    /// The tool is killed at each point of a run, and the next run has another text again.
    #[test]
    fn an_export_that_was_stopped_goes_on() {
        for there in [false, true] {
            for files_written in 0..=2 {
                let dir = temp(&format!("stop{there}{files_written}"));
                if there {
                    for id in ["1", "2"] {
                        assert_eq!(run(&dir, false, id, "T", "one"), WRITTEN);
                    }
                }
                let mut folder = open(&dir, false);
                for id in ["1", "2"] {
                    folder.put(id, "T", "two".into()).ok().unwrap();
                }
                // What `write_waiting` does, but not to its end.
                folder.store().ok().unwrap();
                for (name, text, there) in folder.waiting.iter().take(files_written) {
                    folder.write(&dir.join(name), text, Some(there)).unwrap();
                }
                drop(folder);
                for id in ["1", "2"] {
                    assert_eq!(run(&dir, false, id, "T", "three"), WRITTEN, "{there} {files_written}");
                }
                assert_eq!(names(&dir), ["T (1).md", "T (2).md"]);
                fs::remove_dir_all(dir).unwrap();
            }
        }
    }

    #[test]
    fn leftovers_go_after_an_hour() {
        let dir = temp("leftovers");
        fs::create_dir_all(&dir).unwrap();
        for (name, minutes) in
            [(".margin-12.tmp", 61), (".margin-13.tmp", 5), (".margin-x.tmp", 61), (".margin-.tmp", 61), ("mine.tmp", 61)]
        {
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(minutes * 60);
            fs::File::create(dir.join(name)).unwrap().set_modified(time).unwrap();
        }
        assert!(Folder::open(&dir, false).is_ok());
        assert_eq!(names(&dir), [".margin-.tmp", ".margin-13.tmp", ".margin-x.tmp", "mine.tmp"]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_list_from_somebody_else_points_nowhere() {
        let dir = temp("list");
        let inside = dir.join("in");
        fs::create_dir_all(&inside).unwrap();
        let victim = dir.join("victim.md");
        fs::write(&victim, "v").unwrap();
        let list = json!({ "files": { "1": { "name": "../victim.md", "hash": hash(b"v") }, "2": { "name": victim, "hash": hash(b"v") }, "3": 7, "4": { "name": "A.md" }, "5": { "name": "a.md" } } });
        fs::write(inside.join(LIST), list.to_string()).unwrap();
        for id in ["1", "2", "3", "4", "5"] {
            assert_eq!(run(&inside, true, id, "T", id), WRITTEN);
        }
        assert_eq!(names(&inside), ["A.md", "T (1).md", "T (2).md", "T (3).md", "T (5).md"]);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "v");
        fs::write(inside.join(LIST), "{").unwrap();
        assert!(Folder::open(&inside, true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_followed() {
        let dir = temp("link");
        let inside = dir.join("in");
        fs::create_dir_all(&inside).unwrap();
        let victim = dir.join("victim");
        fs::write(&victim, "v").unwrap();
        std::os::unix::fs::symlink(&victim, inside.join("T (1).md")).unwrap();
        assert_eq!(run(&inside, false, "1", "T", "new"), LEFT);
        assert_eq!(run(&inside, true, "1", "T", "new"), WRITTEN);
        assert_eq!(fs::read_to_string(&victim).unwrap(), "v");
        assert_eq!(fs::read_to_string(inside.join("T (1).md")).unwrap(), "new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_file_keeps_its_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("mode");
        run(&dir, false, "1", "T", "one");
        let path = dir.join("T (1).md");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(run(&dir, false, "1", "T", "two"), WRITTEN);
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn times_to_wait() {
        let seconds = |text: &str| time_between(text).ok().map(|t| t.as_secs());
        assert_eq!(
            (seconds("60s"), seconds("1m"), seconds("15m"), seconds("2h"), seconds("7d")),
            (Some(60), Some(60), Some(900), Some(7200), Some(604_800))
        );
        for bad in ["", "m", "15", "59s", "0m", "8d", "-5m", "+5m", "1.5h", "5 m", "5é", "99999999999999999999d", "9999999999999999999h"] {
            assert_eq!(seconds(bad), None, "{bad}");
        }
        let waits = |every: u64| [1, 2, 3, 40, 4_000_000_000].map(|n| pause(Duration::from_secs(every * 60), n).as_secs() / 60);
        assert_eq!((waits(15), waits(1), waits(120)), ([30, 60, 60, 60, 60], [2, 4, 8, 60, 60], [120; 5]));
        assert_eq!((minutes(Duration::from_secs(900)), minutes(Duration::from_secs(90))), ("15 minutes".into(), "1.5 minutes".into()));
    }

    #[test]
    fn after_an_error() {
        let error = || Err(Fail::Error("x".into()));
        let later = || Err(Fail::Later("x".into()));
        let run = |results: Vec<Result<(), Fail>>| {
            let (_tell, stopped) = mpsc::channel();
            let (mut results, mut asked) = (results.into_iter(), vec![]);
            let end = again_and_again(Duration::from_millis(1), &stopped, |first| {
                asked.push(first);
                results.next().unwrap_or(Err(Fail::Closed))
            });
            (end.is_ok(), asked)
        };
        assert_eq!(run(vec![Ok(()), error(), later(), Err(Fail::Said), error()]), (true, vec![true, false, false, false, false, false]));
        // At the start only an error that can go away is tried again, and then it still is the first run.
        assert_eq!(run(vec![error()]), (false, vec![true]));
        assert_eq!(run(vec![Err(Fail::Usage("x".into()))]), (false, vec![true]));
        assert_eq!(run(vec![later(), error(), Ok(())]), (true, vec![true, true, true, false]));
    }

    /// The runs after one that could not write everything look at all documents again as soon as that helps.
    #[test]
    fn a_file_that_is_missing_comes_back() {
        let dir = temp("behind");
        let path = dir.join("T (1).md");
        let behind = || open(&dir, false).is_behind();
        run(&dir, false, "1", "T", "one");
        assert!(!behind());
        fs::write(&path, "mine").unwrap();
        assert!(!behind(), "nothing to do until the document changes");
        assert_eq!(run(&dir, false, "1", "T", "two"), LEFT);
        assert!(!behind(), "the file of the user is still in the way");
        fs::write(&path, "one").unwrap();
        assert!(behind(), "what the tool wrote is back");
        fs::remove_file(&path).unwrap();
        assert!(behind());
        assert_eq!(run(&dir, false, "1", "T", "two"), WRITTEN);
        assert!(!behind());
        // One that the tool never wrote.
        fs::write(dir.join("H (2).md"), "by hand").unwrap();
        assert_eq!(run(&dir, false, "2", "H", "x"), LEFT);
        assert!(!behind());
        fs::remove_file(dir.join("H (2).md")).unwrap();
        assert!(behind());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_files_of_this_server_are_gone() {
        let dir = temp("gone");
        for (server, id) in [("a", "1"), ("b", "2")] {
            let mut folder = open(&dir, false);
            folder.server = server.into();
            folder.put(id, "T", "x".into()).ok().unwrap();
            folder.write_waiting().ok().unwrap();
        }
        let mut folder = open(&dir, false);
        folder.server = "a".into();
        folder.mark_gone(["1", "2", "3"].map(String::from).to_vec());
        assert_eq!(
            (folder.new_gone.as_slice(), &folder.files["1"]["gone"], folder.files["2"].get("gone")),
            (["T (1).md".to_string()].as_slice(), &json!(true), None)
        );
        // Once is enough.
        folder.mark_gone(vec!["1".into()]);
        assert_eq!(folder.new_gone.len(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Between the decision about a file and its turn, much time can go by.
    #[test]
    fn a_change_during_the_export_stays() {
        let dir = temp("during");
        for id in ["1", "2", "3"] {
            run(&dir, false, id, "T", "one");
        }
        fs::write(dir.join("T (3).md"), "mine").unwrap();
        let mut folder = open(&dir, true);
        for id in ["1", "2", "3", "4", "5"] {
            folder.put(id, "T", "two".into()).ok().unwrap();
        }
        // Changed, deleted, changed again, and one where nothing was.
        fs::write(dir.join("T (1).md"), "edit").unwrap();
        fs::remove_file(dir.join("T (2).md")).unwrap();
        fs::write(dir.join("T (3).md"), "mine again").unwrap();
        fs::write(dir.join("T (4).md"), "new").unwrap();
        folder.write_waiting().ok().unwrap();
        assert_eq!(folder.counts, Counts { written: 1, same: 0, left: 4, deleted: 0 });
        folder.store().ok().unwrap();
        let text = |id: &str| fs::read_to_string(dir.join(format!("T ({id}).md"))).unwrap_or_default();
        assert_eq!(["1", "2", "3", "4", "5"].map(text), ["edit", "", "mine again", "new", "two"]);
        assert_eq!(names(&dir).len(), 4, "no unfinished file");
        // The next run leaves them too, writes the one that is not there, and knows its own old text again.
        assert_eq!(["1", "2", "3", "4"].map(|id| run(&dir, false, id, "T", "two")), [LEFT, WRITTEN, LEFT, LEFT]);
        fs::write(dir.join("T (1).md"), "one").unwrap();
        assert_eq!(run(&dir, false, "1", "T", "two"), WRITTEN);
        fs::remove_dir_all(dir).unwrap();
    }

    /// The user made the same file by hand. It is not one of the tool, so no later run may replace it.
    #[test]
    fn the_same_text_by_hand() {
        let dir = temp("equal");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("T (1).md"), "one").unwrap();
        for _ in 0..2 {
            assert_eq!(run(&dir, false, "1", "T", "one"), LEFT);
        }
        assert_eq!(run(&dir, false, "1", "T", "two"), LEFT);
        assert_eq!((run(&dir, true, "1", "T", "one"), run(&dir, false, "1", "T", "two")), (SAME, WRITTEN));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_list_of_another_shape() {
        let dir = temp("shape");
        fs::create_dir_all(&dir).unwrap();
        for list in ["[]", "7", "\"x\"", "null", "{}", r#"{"files":[]}"#, r#"{"files":"x","last":{}}"#] {
            fs::write(dir.join(LIST), list).unwrap();
            assert!(matches!(Folder::open(&dir, false), Err(Fail::Error(text)) if text.contains("has a mistake in it")), "{list}");
        }
        for last in ["\"x\"", "[]", "7", "null"] {
            fs::write(dir.join(LIST), format!(r#"{{"files":{{"1":"x","2":[]}},"last":{last}}}"#)).unwrap();
            let mut folder = open(&dir, false);
            assert_eq!((folder.files.len(), &folder.last), (0, &Value::Null));
            folder.last["flags"] = Value::Null;
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn dates() {
        let day = |s: &str| time(&json!(s)).map(|t| t.format("%Y-%m-%d").to_string());
        assert_eq!(day("2026-01-05T23:30:00.000Z").as_deref(), Some("2026-01-05"));
        assert_eq!(day("2026-01-05T23:30:00-05:00").as_deref(), Some("2026-01-06"));
        assert_eq!(day("Mon, 05 Jan 2026 10:00:00 GMT").as_deref(), Some("2026-01-05"));
        assert_eq!(day("2026-01-05").as_deref(), Some("2026-01-05"));
        assert_eq!(day("2026/01/05 10:00:00").as_deref(), Some("2026-01-05"));
        assert_eq!((day("é2026-01-05"), day("soon")), (None, None));
    }
}
