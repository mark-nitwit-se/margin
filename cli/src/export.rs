//! `margin export`: a Markdown file for each document with highlights, in the same format as the export of the server.
//!
//! The folder can have notes of the user. So a list in the folder says which files the tool wrote and what was in them,
//! and it replaces a file only if it still is what the tool wrote.
//!
//! The tool can be stopped at any point. So a file is in the list, with what is there and what will be there, before it is
//! written: see `Folder::write_waiting`.

use crate::args::Parsed;
use crate::client::{Client, Trouble};
use crate::commands::strings;
use crate::text::one_line;
use crate::{say, Fail};
use chrono::{DateTime, NaiveDate, Utc};
use margin_notebook::template::{self, Template};
use margin_notebook::{file_name, markdown_file, same_file, Document, Highlight, OwnFormat};
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// The list of the files that the tool wrote.
const LIST: &str = ".margin-export.json";

pub fn run(args: &Parsed, client: &Client, query: &[(&str, &str)]) -> Result<(), Fail> {
    let format = args.get("--template").map(own_format).transpose()?.flatten();
    let mut folder = Folder::open(Path::new(&args.operands[0]), args.has("--force"))?;

    let filter = match args.get("--filter").filter(|f| !f.trim().is_empty()) {
        Some(own) => format!("({own}) AND highlights__gt:0"),
        None => "highlights__gt:0".into(),
    };
    // The oldest first, as in the export of the server.
    let mut query: Vec<(&str, &str)> = query.iter().copied().filter(|(name, _)| *name != "filter").collect();
    query.extend([("filter", filter.as_str()), ("sort", "oldest")]);
    let mut documents = vec![];
    client.documents(&query, usize::MAX, |d| {
        // An own filter with odd parentheses can let others through.
        if d["highlight_count"].as_i64().unwrap_or(0) > 0 {
            documents.push(d);
        }
        Ok(())
    })?;

    let done = write_all(client, &documents, format.as_ref(), &mut folder);
    // Also after an error of the server: what came before it is good.
    let stored = folder.write_waiting();
    done?;
    stored?;
    let Counts { written, same, left } = folder.counts;
    say(&format!("{written} written, {same} the same as before, {left} not written."));
    if left > 0 { Err(Fail::Said) } else { Ok(()) }
}

fn write_all(client: &Client, documents: &[Value], format: Option<&OwnFormat>, folder: &mut Folder) -> Result<(), Fail> {
    for d in documents {
        let id = d["id"].as_str().unwrap_or_default();
        let document = document(d);
        let rows = match client.rows(&["documents", id, "highlights"], &[]) {
            Ok(rows) if rows.is_empty() => continue,
            // It was deleted a moment ago.
            Err(Trouble::Refused(text)) => {
                folder.leave(&document.title, &text);
                continue;
            }
            rows => rows?,
        };
        let highlights: Vec<Highlight> = rows.iter().map(highlight).collect();
        folder.put(id, &document.title, markdown_file(format, &document, &highlights))?;
    }
    Ok(())
}

/// Unlike the server, this says what is wrong with a template: somebody is there to read it.
fn own_format(path: &str) -> Result<Option<OwnFormat>, Fail> {
    let source = fs::read_to_string(path).map_err(|e| Fail::Error(format!("Cannot read {}: {e}", one_line(path))))?;
    if template::is_blank(&source) {
        return Ok(None);
    }
    if let Err(p) = Template::parse(&source) {
        return Err(Fail::Error(format!("{}, line {}, position {}: {}", one_line(path), p.line, p.position, one_line(&p.message))));
    }
    Ok(OwnFormat::read(&source))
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
    /// For the id of a document: the name of its file, the hash of what the tool wrote, and `before`, the hash of what the
    /// tool wrote the time before, which is still there if the tool was stopped.
    files: Map<String, Value>,
    /// The names in `files`. See `same_file`.
    taken: HashSet<String>,
    /// Names and texts that are in `files` and not in the folder yet.
    waiting: Vec<(String, String)>,
    counts: Counts,
}

#[derive(Default, Debug, PartialEq, Clone, Copy)]
struct Counts {
    written: usize,
    same: usize,
    left: usize,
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
        let is_old = || file.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok()?.elapsed().ok()).is_some_and(|age| age.as_secs() > 3600);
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
        fs::create_dir_all(dir).map_err(|e| cannot("make the folder", dir, e))?;
        remove_leftovers(dir);
        let path = dir.join(LIST);
        let list = match fs::read_to_string(&path) {
            Ok(text) => {
                let list: Option<Value> = serde_json::from_str(&text).ok();
                list.and_then(|l| l["files"].as_object().cloned()).ok_or_else(|| {
                    Fail::Error(format!("{} has a mistake in it. Delete it, and then use --force to replace the files of the last export.", one_line(&path.display().to_string())))
                })?
            }
            Err(e) if e.kind() == ErrorKind::NotFound => Map::new(),
            Err(e) => return Err(cannot("read", &path, e)),
        };
        // Two documents never have the same file, also if the list says so.
        let mut taken = HashSet::new();
        let files = list.into_iter().filter(|(_, f)| f["name"].as_str().is_some_and(|n| is_plain(n) && taken.insert(same_file(n)))).collect();
        Ok(Folder { dir: dir.into(), force, files, taken, waiting: vec![], counts: Counts::default() })
    }

    /// A document keeps the name of its file, also when its title changes: other notes can link to the file.
    fn name(&self, id: &str, title: &str) -> String {
        if let Some(name) = self.files.get(id).and_then(|f| f["name"].as_str()) {
            return name.into();
        }
        let id: String = id.chars().filter(char::is_ascii_alphanumeric).take(64).collect();
        let short: String = id.chars().take(8).collect();
        let marks = [short.clone(), id].into_iter().filter(|m| !m.is_empty()).chain((2..).map(|n| format!("{short} {n}").trim().to_string()));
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
        let known = entry.is_some();
        let own = |hash: &str| entry.is_some_and(|f| f["hash"] == hash || f["before"] == hash);
        let mut before = None;
        let mut same = false;
        let problem = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => None,
            Err(e) => Some(e.to_string()),
            Ok(there) if there.is_file() => match fs::read(&path) {
                Err(e) => Some(e.to_string()),
                Ok(old) if old == text.as_bytes() => {
                    same = true;
                    None
                }
                Ok(old) => {
                    let old = hash(&old);
                    if own(&old) {
                        before = Some(old);
                        None
                    } else if self.force {
                        // Not in `before`: if the user puts this text back, it is theirs again.
                        None
                    } else {
                        Some(format!("{}. --force replaces it.", if known { "somebody changed it after the last export" } else { "margin export did not write it" }))
                    }
                }
            },
            // The new file takes the place of a link, and does not go where the link points.
            Ok(there) if there.is_symlink() && self.force => None,
            Ok(_) => Some("there is something else with this name.".into()),
        };
        if let Some(why) = problem {
            // The name is not free, also not for the next document.
            self.taken.insert(same_file(&name));
            self.leave(&name, &why);
            return Ok(());
        }
        let mut entry = json!({ "name": name, "hash": hash(text.as_bytes()) });
        if let Some(before) = before {
            entry["before"] = before.into();
        }
        self.taken.insert(same_file(&name));
        self.files.insert(id.into(), entry);
        if same {
            self.counts.same += 1;
            return Ok(());
        }
        self.waiting.push((name, text));
        if self.waiting.len() >= TOGETHER { self.write_waiting() } else { Ok(()) }
    }

    /// First the list, then the files. Stopped in between, a file has the text of `before` or of `hash`, or is not there, and
    /// the next export knows it in each case.
    fn write_waiting(&mut self) -> Result<(), Fail> {
        self.store()?;
        for (name, text) in std::mem::take(&mut self.waiting) {
            match self.write(&self.dir.join(&name), &text) {
                Ok(()) => self.counts.written += 1,
                Err(e) => self.leave(&name, &e.to_string()),
            }
        }
        Ok(())
    }

    /// Writes a new file and puts it in the place of the old one, so that a file is never half written. It keeps the mode of
    /// the old one.
    fn write(&self, path: &Path, text: &str) -> std::io::Result<()> {
        let new = self.dir.join(format!(".margin-{}.tmp", std::process::id()));
        let _ = fs::remove_file(&new);
        let old = fs::symlink_metadata(path).ok().filter(|m| m.is_file()).map(|m| m.permissions());
        let write = || {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&new)?;
            file.write_all(text.as_bytes())?;
            if let Some(mode) = old {
                fs::set_permissions(&new, mode)?;
            }
            fs::rename(&new, path)
        };
        let done = write();
        if done.is_err() {
            let _ = fs::remove_file(&new);
        }
        done
    }

    fn store(&self) -> Result<(), Fail> {
        let list = json!({ "about": "The files that margin export wrote. It replaces only these.", "files": self.files });
        let path = self.dir.join(LIST);
        self.write(&path, &format!("{list:#}\n")).map_err(|e| cannot("write", &path, e))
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

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).filter(|n| n != LIST).collect();
        names.sort();
        names
    }

    /// Puts one text in a folder that is opened for it, as one run of the tool does.
    fn run(dir: &Path, force: bool, id: &str, title: &str, text: &str) -> Counts {
        let mut folder = Folder::open(dir, force).ok().unwrap();
        folder.put(id, title, text.into()).ok().unwrap();
        folder.write_waiting().ok().unwrap();
        folder.counts
    }

    const WRITTEN: Counts = Counts { written: 1, same: 0, left: 0 };
    const SAME: Counts = Counts { written: 0, same: 1, left: 0 };
    const LEFT: Counts = Counts { written: 0, same: 0, left: 1 };

    #[test]
    fn no_title_leaves_the_folder() {
        let dir = temp("names");
        let mut folder = Folder::open(&dir.join("in"), false).ok().unwrap();
        let long = "é".repeat(300);
        let titles = ["../../etc/passwd", "..", "a/b\\c", "C:\\x", "CON", "con.txt", "nul", ".hidden", "", " . ", "日本語 😀", "a\0b\nc", "/abs", "x.", long.as_str(), "same", "SAME"];
        for (i, title) in titles.iter().enumerate() {
            folder.put(&format!("{i:08}-0000-4000-8000-000000000000"), title, title.to_string()).ok().unwrap();
        }
        folder.write_waiting().ok().unwrap();
        assert_eq!(folder.counts, Counts { written: titles.len(), same: 0, left: 0 });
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
            let mut folder = Folder::open(&dir, force).ok().unwrap();
            let (a, b) = (format!("{}1", "a".repeat(90)), format!("{}2", "a".repeat(90)));
            let long = "😀".repeat(100);
            let ids = ["../../../x", "12345678-a", "12345678-b", "1234-5678b", "", "-", "--", &a, &b, "é"];
            for id in ids {
                folder.put(id, "T", id.into()).ok().unwrap();
                folder.put(&format!("{id}+"), &long, id.into()).ok().unwrap();
            }
            folder.write_waiting().ok().unwrap();
            assert_eq!(folder.counts, Counts { written: 2 * ids.len(), same: 0, left: 0 });
            let names = names(&dir);
            assert_eq!(names.len(), 2 * ids.len(), "{names:?}");
            assert!(names.iter().all(|n| n.len() <= LONGEST), "{names:?}");
            assert!(["T (12345678).md", "T (12345678b).md", "T (x).md", "T (2).md"].iter().all(|n| names.contains(&n.to_string())), "{names:?}");
            // The next run finds each one again.
            let mut folder = Folder::open(&dir, force).ok().unwrap();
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
        let mut folder = Folder::open(&dir, true).ok().unwrap();
        for id in ["3", "4"] {
            folder.put(id, "D", "x".into()).ok().unwrap();
        }
        fs::create_dir(dir.join("D (4).md")).unwrap();
        folder.put("5", "D", "x".into()).ok().unwrap();
        folder.write_waiting().ok().unwrap();
        assert_eq!(folder.counts, Counts { written: 1, same: 0, left: 2 });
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
                let mut folder = Folder::open(&dir, false).ok().unwrap();
                for id in ["1", "2"] {
                    folder.put(id, "T", "two".into()).ok().unwrap();
                }
                // What `write_waiting` does, but not to its end.
                folder.store().ok().unwrap();
                for (name, text) in folder.waiting.iter().take(files_written) {
                    folder.write(&dir.join(name), text).unwrap();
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
        for (name, minutes) in [(".margin-12.tmp", 61), (".margin-13.tmp", 5), (".margin-x.tmp", 61), (".margin-.tmp", 61), ("mine.tmp", 61)] {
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
