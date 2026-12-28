//! What each command does, except `export`.

use crate::args::{Parsed, EXPORT_FROM, LOCATIONS, SAVE_TO, SORTS};
use crate::client::{Client, Trouble};
use crate::config::{self, Config, Token};
use crate::text::{from_html, json_line, lines, one_line, reading_time};
use crate::{export, organize, organize_run, print, say, Fail};
use serde_json::{json, Value};
use std::io::{BufRead, IsTerminal, Write};
use std::path::PathBuf;
use std::time::Duration;

/// How many documents `list` shows without `--limit`.
pub const LIST: usize = 50;
/// How many highlights the server gives for the whole library when nobody says a number.
const HIGHLIGHTS: usize = 500;

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn config_file() -> Option<PathBuf> {
    config::file(&env, cfg!(windows))
}

pub fn run(args: &Parsed) -> Result<(), Fail> {
    match args.command.name {
        "login" => return login(args),
        "logout" => return logout(),
        "organize failed" => return organize_run::failed(args, config_file().as_deref()),
        _ => {}
    }
    // What is wrong in the command comes before the first request.
    let query = list_query(args)?;
    let found = if args.command.name == "organize set" { Some(organize::body(args)?) } else { None };
    let job = if args.command.name == "organize run" { Some(organize_run::Job::new(args, config_file().as_deref())?) } else { None };
    let query: Vec<(&str, &str)> = query.iter().map(|(k, v)| (*k, v.as_str())).collect();
    let Config { server, token, source, open_file, new_server } =
        config::resolve(args.get("--server"), args.get("--token-file"), &env, config_file().as_deref()).map_err(Fail::Error)?;
    if let Some(warning) = config::warning(&server).filter(|_| new_server) {
        say(&warning);
    }
    if let Some(path) = open_file {
        say(&format!(
            "Warning: others on this computer can read the token in {0}. To stop that: chmod 600 {0}",
            one_line(&path.display().to_string())
        ));
    }
    let client = Client::new(server, token, source, args.has("--verbose"))?;
    match args.command.name {
        "save" => save(args, &client),
        "list" => list(args, &client, &query),
        "show" => show(args, &client),
        "highlights" => highlights(args, &client),
        "export" => export::run(args, &client, &query),
        "tags" => rows(args, &client, "tags", |t| format!("{:>6}  {}", number(t, "count"), field(t, "name"))),
        "topics" => rows(args, &client, "topics", |t| {
            format!("{:>6}  {:<7}  {}  {}", number(t, "count"), field(t, "made_by"), field(t, "name"), field(t, "description"))
                .trim_end()
                .to_string()
        }),
        "topics add" => organize::add_topic(args, &client),
        "organize next" => organize::next(args, &client),
        "organize run" => job.expect("made above").run(&client),
        "organize text" => organize::text(args, &client),
        "organize set" => organize::set(args, &client, &found.unwrap_or_default()),
        "views" => rows(args, &client, "views", |v| format!("{}\n    {}", field(v, "name"), field(v, "query"))),
        "feeds" => rows(args, &client, "feeds", |f| {
            let error = field(f, "last_error");
            format!(
                "{:>6}  {}  {}{}",
                number(f, "unseen"),
                field(f, "title"),
                dim(&field(f, "url")),
                if error.is_empty() { String::new() } else { format!("  ({error})") }
            )
        }),
        name => unreachable!("{name} is in the table and not here"),
    }
}

/// The parameters of the list of documents, for `list` and `export`.
fn list_query(args: &Parsed) -> Result<Vec<(&'static str, String)>, Fail> {
    let mut query = vec![];
    if matches!(args.command.name, "list" | "export") {
        let place = args.one_of("--in", if args.command.name == "export" { &EXPORT_FROM } else { &LOCATIONS }).map_err(Fail::Usage)?;
        let sort = args.one_of("--sort", &SORTS).map_err(Fail::Usage)?;
        for (name, value) in
            [("location", place), ("tag", args.get("--tag")), ("filter", args.get("--filter")), ("q", args.get("--search")), ("sort", sort)]
        {
            query.extend(value.map(|v| (name, v.to_string())));
        }
    }
    Ok(query)
}

// ---------------------------------------------------------------- values of the server

/// A text of a row on one line. Empty if it is not there.
pub fn field(row: &Value, key: &str) -> String {
    one_line(row[key].as_str().unwrap_or(""))
}

/// Only a number, whatever the server sent.
pub fn number(row: &Value, key: &str) -> i64 {
    row[key].as_i64().unwrap_or(0)
}

pub fn strings(value: &Value) -> Vec<String> {
    value.as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect()
}

/// The first part of an id, which is enough for `show`.
fn short_id(row: &Value) -> String {
    field(row, "id").chars().take(8).collect()
}

fn dim(text: &str) -> String {
    let colour = std::io::stdout().is_terminal() && env("NO_COLOR").is_none() && env("TERM").as_deref() != Some("dumb");
    if colour && !text.is_empty() {
        format!("\x1b[2m{text}\x1b[0m")
    } else {
        text.to_string()
    }
}

pub fn title(row: &Value) -> String {
    let title = field(row, "title");
    if title.is_empty() {
        "Untitled".into()
    } else {
        title
    }
}

// ---------------------------------------------------------------- login

fn ask(question: &str) -> Result<String, Fail> {
    let _ = std::io::stderr().lock().write_all(question.as_bytes());
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line).map_err(|e| Fail::Error(format!("Cannot read the input: {e}")))?;
    Ok(line.trim().to_string())
}

fn login(args: &Parsed) -> Result<(), Fail> {
    let path =
        config_file().ok_or_else(|| Fail::Error("There is no folder for the settings of this user. Set MARGIN_CONFIG_DIR.".into()))?;
    let terminal = std::io::stdin().is_terminal();
    let server = match args.get("--server").map(str::to_string).or_else(|| env("MARGIN_SERVER")) {
        Some(server) => server,
        None if terminal => ask("Address of the server: ")?,
        None => return Err(Fail::Usage("Without a terminal, margin login needs --server or MARGIN_SERVER.".into())),
    };
    let server = config::server_address(&server).map_err(Fail::Usage)?;
    if let Some(warning) = config::warning(&server) {
        say(&warning);
    }
    let source = if args.has("--token-file") { "--token-file" } else { "the input" };
    let token = match args.get("--token-file") {
        Some(file) => Token::read(file),
        None if terminal => {
            let read = rpassword::prompt_password("API token (it does not show): ")
                .map_err(|e| Fail::Error(format!("Cannot read the token: {e}")))?;
            Token::new(&read)
        }
        None => Token::new(&ask("")?),
    };
    let token = token.map_err(Fail::Error)?;
    let client = Client::new(server.clone(), token.clone(), source, args.has("--verbose"))?;
    client.about()?;
    let (name, scope) = client.token()?;
    config::write_file(&path, &server, &token)
        .map_err(|e| Fail::Error(format!("Cannot write {}: {e}", one_line(&path.display().to_string()))))?;
    let can = match scope.as_str() {
        "add" => "It can only add links and pages.",
        "read" => "It can add links and pages, and read the library.",
        "organize" => "It can read the library, and write summaries, kinds, topics and titles. It cannot add links.",
        _ => "This tool does not know its scope.",
    };
    print(&format!("The token \"{name}\" works (scope: {scope}). {can}\nStored in {}\n", one_line(&path.display().to_string())))
}

fn logout() -> Result<(), Fail> {
    let Some(path) = config_file().filter(|p| p.exists()) else { return print("Nothing is stored.\n") };
    std::fs::remove_file(&path).map_err(|e| Fail::Error(format!("Cannot delete {}: {e}", one_line(&path.display().to_string()))))?;
    print(&format!(
        "Deleted {}\nThe token still works. You can revoke it in Settings → API tokens.\n",
        one_line(&path.display().to_string())
    ))
}

// ---------------------------------------------------------------- save

/// How often the tool waits for the same link, and how often in a row without a link that was saved.
const WAITS: u32 = 3;
const WAITS_IN_A_ROW: u32 = 6;
/// The longest wait, in minutes.
const LONGEST_WAIT: u64 = 60;

fn save(args: &Parsed, client: &Client) -> Result<(), Fail> {
    let to = args.one_of("--to", &SAVE_TO).map_err(Fail::Usage)?;
    let tags: Vec<&str> = args.all("--tag").collect();
    let mut links = vec![];
    for link in &args.operands {
        if link != "-" {
            links.push(link.trim().to_string());
            continue;
        }
        let mut text = vec![];
        std::io::Read::read_to_end(&mut std::io::stdin().lock(), &mut text)
            .map_err(|e| Fail::Error(format!("Cannot read the input: {e}")))?;
        let text = String::from_utf8(text).map_err(|_| Fail::Error("The input is not text in UTF-8.".into()))?;
        links.extend(text.trim_start_matches('\u{feff}').lines().map(|l| l.trim().to_string()));
    }
    links.retain(|l| !l.is_empty());
    if links.is_empty() {
        return Err(Fail::Usage("There is no link to save.".into()));
    }
    let mut failed = false;
    let mut waits = 0;
    let mut waits_in_a_row = 0;
    let mut listening = true;
    let mut i = 0;
    while let Some(link) = links.get(i) {
        let mut body = json!({ "url": link });
        if let Some(to) = to {
            body["location"] = to.into();
        }
        if !tags.is_empty() {
            body["tags"] = json!(tags);
        }
        let stop = match client.save(&body) {
            Ok(()) => {
                waits_in_a_row = 0;
                // Whoever reads this can stop, such as `head`. The links must be saved all the same.
                if listening {
                    match print(&format!("saved: {}\n", one_line(link))) {
                        Ok(()) => {}
                        Err(Fail::Error(text)) => {
                            say(&text);
                            (listening, failed) = (false, true);
                        }
                        Err(_) => listening = false,
                    }
                }
                None
            }
            Err(Trouble::Refused(text) | Trouble::NotFound(text) | Trouble::Busy(text) | Trouble::Broken(text)) => {
                say(&format!("not saved: {}: {text}", one_line(link)));
                failed = true;
                None
            }
            Err(Trouble::TooMany(text, minutes))
                if waits < WAITS && waits_in_a_row < WAITS_IN_A_ROW && minutes <= LONGEST_WAIT && !args.has("--no-wait") =>
            {
                waits += 1;
                waits_in_a_row += 1;
                let left = links.len() - i;
                say(&format!("{text} The tool waits, and then saves the other {left}. Stop it with Ctrl+C."));
                std::thread::sleep(Duration::from_secs(minutes * 60 + 1));
                continue;
            }
            Err(Trouble::TooMany(text, _) | Trouble::Away(text) | Trouble::Fatal(text)) => Some(text),
        };
        if let Some(text) = stop {
            for link in &links[i..] {
                say(&format!("not saved: {}", one_line(link)));
            }
            return Err(Fail::Error(format!("{text}\nThe last {} of {} links are not saved.", links.len() - i, links.len())));
        }
        waits = 0;
        i += 1;
    }
    if failed {
        Err(Fail::Said)
    } else {
        Ok(())
    }
}

// ---------------------------------------------------------------- reading

/// The number of a flag, from 1 on.
pub fn count(args: &Parsed, name: &str) -> Result<Option<usize>, Fail> {
    args.get(name)
        .map(|n| n.parse().ok().filter(|n| *n > 0).ok_or_else(|| Fail::Usage(format!("{name} needs a number from 1 on."))))
        .transpose()
}

fn list(args: &Parsed, client: &Client, query: &[(&str, &str)]) -> Result<(), Fail> {
    let limit = count(args, "--limit")?;
    if limit.is_some() && args.has("--all") {
        return Err(Fail::Usage("Use --limit or --all, not both.".into()));
    }
    let most = if args.has("--all") { usize::MAX } else { limit.unwrap_or(LIST) };
    let json = args.has("--json");
    let more = client.documents(query, most, |d| print(&if json { json_line(&d) + "\n" } else { document_line(&d) + "\n" }))?;
    if more {
        say("There are more. Use --limit <n> or --all.");
    }
    Ok(())
}

fn document_line(d: &Value) -> String {
    let time = reading_time(number(d, "word_count"));
    let status = field(d, "status");
    let mut line = format!("{}  {}", dim(&short_id(d)), title(d));
    for part in [field(d, "site_name"), time, if status == "ready" { String::new() } else { format!("({status})") }] {
        if !part.is_empty() {
            line += &format!("  {}", dim(&part));
        }
    }
    line
}

/// The shortest start of an id that the server takes.
const SHORTEST_ID: usize = 6;
/// How many documents an error lists when the start of an id fits more than one.
const SHOWN: usize = 10;

/// The whole id for the start of one.
pub fn whole_id(client: &Client, id: &str) -> Result<String, Fail> {
    let id = id.trim();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')) {
        return Err(Fail::Usage("This is not the id of a document. margin list shows the ids.".into()));
    }
    if id.len() >= 36 {
        return Ok(id.into());
    }
    if id.len() < SHORTEST_ID {
        return Err(Fail::Usage(format!("An id needs at least {SHORTEST_ID} characters.")));
    }
    let start = id.to_ascii_lowercase();
    let fits = |d: &Value| d["id"].as_str().is_some_and(|whole| whole.starts_with(&start));
    let mut found = vec![];
    let mut more = client.documents(&[("id_prefix", &start)], SHOWN, |d| {
        found.push(d);
        Ok(())
    })?;
    // An older server does not know the parameter, and gives the newest documents.
    if !found.iter().all(fits) {
        (found, more) = (vec![], false);
        client.documents(&[], usize::MAX, |d| {
            if fits(&d) {
                found.push(d);
            }
            Ok(())
        })?;
    }
    match found.as_slice() {
        [] => Err(Fail::Error(format!(
            "No document has an id that starts with {id}. For one in the Trash, use its whole id: margin list --in trash --json"
        ))),
        [one] => Ok(one["id"].as_str().unwrap_or_default().into()),
        several => {
            let lines: String = several.iter().map(|d| format!("\n  {}  {}", field(d, "id"), title(d))).collect();
            Err(Fail::Error(format!(
                "More than one document has an id that starts with {id}:{lines}{}",
                if more { "\n  and more" } else { "" }
            )))
        }
    }
}

fn show(args: &Parsed, client: &Client) -> Result<(), Fail> {
    if ["--text", "--html", "--json"].iter().filter(|f| args.has(f)).count() > 1 {
        return Err(Fail::Usage("Use one of --text, --html and --json.".into()));
    }
    let id = whole_id(client, &args.operands[0])?;
    let d = client.get(&["documents", &id], &[])?;
    if args.has("--json") {
        return print(&(json_line(&d) + "\n"));
    }
    let html = d["content_html"].as_str().unwrap_or("");
    if args.has("--html") {
        // A file gets it exactly. A terminal must not obey what is in it.
        return print(&if std::io::stdout().is_terminal() { lines(html) + "\n" } else { html.to_string() });
    }
    if args.has("--text") {
        return print(&from_html(html));
    }
    let day = |key| field(&d, key).chars().take(10).collect::<String>();
    let status = field(&d, "status");
    let words = number(&d, "word_count");
    let mut out = format!("{}\n", title(&d));
    for (name, value) in [
        ("Id", field(&d, "id")),
        ("Address", field(&d, "url")),
        ("Site", field(&d, "site_name")),
        ("Author", field(&d, "author")),
        ("Published", day("published_at")),
        ("Saved", day("saved_at")),
        ("Place", field(&d, if d["deleted_at"].is_null() { "location" } else { "deleted_at" })),
        ("Status", if status == "ready" { String::new() } else { format!("{status} {}", field(&d, "error")) }),
        ("Length", if words > 0 { format!("{words} words, {}", reading_time(words)) } else { String::new() }),
        ("Read", format!("{:.0}%", d["furthest_progress"].as_f64().unwrap_or(0.0) * 100.0)),
        ("Tags", one_line(&strings(&d["tags"]).join(", "))),
        ("Highlights", number(&d, "highlight_count").to_string()),
        ("Note", field(&d, "note")),
    ] {
        if !value.is_empty() {
            let name = if name == "Place" && !d["deleted_at"].is_null() { "In the Trash since" } else { name };
            out += &format!("{}  {value}\n", dim(&format!("{name:<10}")));
        }
    }
    print(&out)
}

fn highlights(args: &Parsed, client: &Client) -> Result<(), Fail> {
    let tag = args.get("--tag");
    let mut rows = match args.operands.first() {
        Some(id) => {
            let mut rows = client.rows(&["documents", &whole_id(client, id)?, "highlights"], &[])?;
            // This route has no filter of its own.
            rows.retain(|h| tag.is_none_or(|tag| strings(&h["tags"]).iter().any(|t| t == tag)));
            rows
        }
        None => {
            let query: Vec<_> = tag.map(|t| ("tag", t)).into_iter().collect();
            client.rows(&["highlights"], &query)?
        }
    };
    let cut = args.operands.is_empty() && rows.len() >= HIGHLIGHTS;
    for h in &mut rows {
        print(&if args.has("--json") { json_line(h) + "\n" } else { highlight_text(h) + "\n" })?;
    }
    if cut {
        say(&format!("These are the newest {HIGHLIGHTS}. For all of them: margin export <folder>"));
    }
    Ok(())
}

fn highlight_text(h: &Value) -> String {
    let text = match h["image"].as_str() {
        Some(address) => format!("[image] {} {address}", h["text"].as_str().unwrap_or("")),
        None => h["text"].as_str().unwrap_or("").to_string(),
    };
    let mut out: String = lines(text.trim()).lines().map(|l| format!("> {l}\n")).collect();
    let note = lines(h["note"].as_str().unwrap_or(""));
    if !note.is_empty() {
        out += &(note.trim_end().to_string() + "\n");
    }
    let page = h["page"].as_i64().or(h["text_page"].as_i64()).map(|p| format!("p. {p}")).unwrap_or_default();
    let tags = one_line(&strings(&h["tags"]).join(", "));
    let source = if h["doc_title"].is_string() {
        format!("{} ({})", field(h, "doc_title"), field(h, "doc_id").chars().take(8).collect::<String>())
    } else {
        String::new()
    };
    let last: Vec<String> = [source, page, tags].into_iter().filter(|p| !p.is_empty()).collect();
    if !last.is_empty() {
        out += &(dim(&last.join(" · ")) + "\n");
    }
    out
}

fn rows(args: &Parsed, client: &Client, path: &str, line: impl Fn(&Value) -> String) -> Result<(), Fail> {
    for row in client.rows(&[path], &[])? {
        print(&if args.has("--json") { json_line(&row) + "\n" } else { line(&row) + "\n" })?;
    }
    Ok(())
}
