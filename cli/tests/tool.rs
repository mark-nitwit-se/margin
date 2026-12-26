//! Runs the tool against a small server of the test, and looks at what it sends, prints and answers.

use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

/// Looks like a real one. It must never be in any output.
const TOKEN: &str = "margin_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct Asked {
    method: String,
    /// The address with its query.
    path: String,
    headers: HashMap<String, String>,
    body: String,
}

struct Answer {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: String,
}

fn json(status: u16, body: impl ToString) -> Answer {
    Answer { status, headers: vec![("content-type", "application/json".into())], body: body.to_string() }
}

struct Server {
    address: String,
    asked: Arc<Mutex<Vec<Asked>>>,
}

impl Server {
    /// Ends with the process of the test.
    fn start(answer: impl Fn(&Asked) -> Answer + Send + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(vec![]));
        let all = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                let mut first = line.split_whitespace().map(str::to_string);
                let (Some(method), Some(path)) = (first.next(), first.next()) else { continue };
                let mut headers = HashMap::new();
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let Some((name, value)) = line.trim_end().split_once(": ") else { break };
                    headers.insert(name.to_lowercase(), value.to_string());
                }
                let mut body = vec![0; headers.get("content-length").map_or(0, |n| n.parse().unwrap())];
                reader.read_exact(&mut body).unwrap();
                let request = Asked { method, path, headers, body: String::from_utf8(body).unwrap() };
                let a = answer(&request);
                all.lock().unwrap().push(request);
                let headers: String = a.headers.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
                // An answer can lie about its length.
                let length = if headers.contains("content-length") { String::new() } else { format!("content-length: {}\r\n", a.body.len()) };
                let _ = write!(stream, "HTTP/1.1 {} X\r\n{headers}{length}connection: close\r\n\r\n{}", a.status, a.body);
            }
        });
        Server { address, asked }
    }

    fn paths(&self) -> Vec<String> {
        self.asked.lock().unwrap().iter().map(|a| format!("{} {}", a.method, a.path)).collect()
    }
}

fn about() -> Answer {
    json(200, r#"{"name":"Margin","api":1,"version":"0.1.0"}"#)
}

struct Home(PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("margin-cli-tool-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Home(dir)
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Done {
    code: i32,
    out: String,
    err: String,
}

/// Runs the tool. Whatever happens, the token must not be in the output.
fn tool(home: &Home, env: &[(&str, &str)], args: &[&str], input: &str) -> Done {
    let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
    command.args(args).env("MARGIN_CONFIG_DIR", home.0.join("config")).env_remove("MARGIN_SERVER").env_remove("MARGIN_API_TOKEN").env("NO_PROXY", "*");
    command.envs(env.iter().copied()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    // The tool can end before it reads this.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    let output = child.wait_with_output().unwrap();
    let done = Done { code: output.status.code().unwrap(), out: String::from_utf8(output.stdout).unwrap(), err: String::from_utf8(output.stderr).unwrap() };
    let all = format!("{}{}", done.out, done.err);
    assert!(!all.contains(&TOKEN[7..]), "the token is in the output of {args:?}:\n{all}");
    done
}

/// With the address and the token in variables, and `--verbose`, which must not show the token either.
fn with(server: &Server, home: &Home, args: &[&str], input: &str) -> Done {
    let args: Vec<&str> = ["--verbose"].iter().chain(args).copied().collect();
    tool(home, &[("MARGIN_SERVER", &server.address), ("MARGIN_API_TOKEN", TOKEN)], &args, input)
}

const COMMANDS: [&[&str]; 9] = [
    &["save", "https://a.test"],
    &["list"],
    &["show", "00000000-0000-4000-8000-000000000001"],
    &["show", "0000"],
    &["highlights"],
    &["tags"],
    &["views"],
    &["feeds"],
    &["export", "FOLDER"],
];

fn every_command(server: &Server, name: &str, check: impl Fn(&str, Done)) {
    let home = Home::new(name);
    let folder = home.0.join("out");
    for command in COMMANDS {
        let args: Vec<&str> = command.iter().map(|a| if *a == "FOLDER" { folder.to_str().unwrap() } else { a }).collect();
        check(command[0], with(server, &home, &args, ""));
    }
}

#[test]
fn a_refused_token() {
    let server = Server::start(|_| json(401, r#"{"error":"Your session has ended"}"#));
    every_command(&server, "401", |command, done| {
        assert_eq!(done.code, 1);
        let expected = if command == "save" { "The token was refused. It is wrong" } else { "The token was refused. It may be an add-only token: this command needs one that reads. Make one in Settings → API tokens." };
        assert!(done.err.contains(expected) && done.err.contains("(The token is from MARGIN_API_TOKEN.)"), "{command}: {}", done.err);
        assert_eq!(done.out, "");
    });
}

#[test]
fn an_old_server() {
    let server = Server::start(|_| json(404, r#"{"error":"This server does not know this request."}"#));
    every_command(&server, "old", |command, done| {
        assert_eq!(done.code, 1);
        assert!(done.err.contains("This server is older than this tool. Update the server."), "{command}: {}", done.err);
    });
    // Only to the new address.
    assert!(server.paths().iter().all(|p| p.contains(" /api/v1")));
}

#[test]
fn something_that_is_not_margin() {
    for status in [200, 404] {
        let server = Server::start(move |_| Answer { status, headers: vec![("content-type", "text/html".into())], body: "<!doctype html>page".into() });
        every_command(&server, &format!("other{status}"), |command, done| {
            assert_eq!(done.code, 1);
            assert!(done.err.contains("is not from Margin") && done.err.contains(&server.address), "{command}: {}", done.err);
        });
    }
}

#[test]
fn a_redirect_is_not_followed() {
    let other = Server::start(|_| json(200, "[]"));
    let to = other.address.clone();
    for status in [301, 302, 303, 307, 308] {
        let to = format!("{to}/api/v1/x");
        let server = Server::start(move |_| Answer { status, headers: vec![("location", to.clone())], body: String::new() });
        every_command(&server, &format!("redirect{status}"), |command, done| {
            assert_eq!(done.code, 1);
            assert!(done.err.contains(&server.address) && done.err.contains(&other.address), "{command}: {}", done.err);
        });
        assert!(server.asked.lock().unwrap().iter().all(|a| a.headers["authorization"] == format!("Bearer {TOKEN}")));
    }
    assert_eq!(other.paths(), Vec::<String>::new(), "the other server got no request, so no token either");
    // Also not to the same server: a save would become a read.
    let server = Server::start(|_| Answer { status: 302, headers: vec![("location", "/api/v1/other".into())], body: String::new() });
    let home = Home::new("same");
    assert_eq!(with(&server, &home, &["save", "https://a.test"], "").code, 1);
    assert_eq!(server.paths(), ["POST /api/v1/documents"]);
}

#[test]
fn errors_of_the_server() {
    let html = |status| Answer { status, headers: vec![("content-type", "text/html".into())], body: "<h1>Bad gateway</h1>".into() };
    for (answer, expected) in [
        (json(400, r#"{"error":"unknown field \"x\""}"#), "margin: unknown field \"x\"\n"),
        (Answer { status: 422, headers: vec![("content-type", "text/plain".into())], body: "Failed to read\n\x1b[2Jthis".into() }, "margin: Failed to read [2Jthis\n"),
        (Answer { status: 414, headers: vec![], body: String::new() }, "answered 414 URI Too Long.\n"),
        (html(502), "answered 502 Bad Gateway.\n"),
        // A server that says the token.
        (json(500, format!("{{\"error\":\"bad: Bearer {TOKEN}\"}}")), "margin: bad: Bearer [token]\n"),
    ] {
        let answer = Mutex::new(Some(answer));
        let server = Server::start(move |_| answer.lock().unwrap().take().unwrap());
        let done = with(&server, &Home::new("errors"), &["tags"], "");
        assert_eq!(done.code, 1);
        assert!(done.err.ends_with(expected), "{}", done.err);
    }
    // Nobody is there.
    let address = format!("http://{}", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap());
    let done = tool(&Home::new("nobody"), &[("MARGIN_SERVER", &address), ("MARGIN_API_TOKEN", TOKEN)], &["list"], "");
    assert_eq!(done.code, 1);
    assert!(done.err.starts_with(&format!("margin: Cannot reach {address}: ")), "{}", done.err);
}

#[test]
fn wrong_usage_sends_nothing() {
    let server = Server::start(|_| json(200, "[]"));
    let home = Home::new("usage");
    for args in [
        &[][..],
        &["nothing"],
        &["save"],
        &["save", "-"],
        &["save", "a", "--to", "feed"],
        &["list", "--in", "nowhere"],
        &["list", "--sort", "x"],
        &["list", "--limit", "0"],
        &["list", "--limit", "5", "--all"],
        &["show", "../x"],
        &["show", "abc"],
        &["show", "0000", "--text", "--html"],
        &["export", "x", "--in", "trash"],
        &["login", TOKEN],
        &[TOKEN],
        &["login", "--token", TOKEN],
        &["login", "--server", TOKEN],
        &["list", "--in", TOKEN],
        &["login"],
    ] {
        // `login` takes the address from the variable, so without it here.
        let env: &[(&str, &str)] = if args.first() == Some(&"login") { &[] } else { &[("MARGIN_SERVER", &server.address), ("MARGIN_API_TOKEN", TOKEN)] };
        let done = tool(&home, env, args, "");
        assert_eq!((done.code, done.out.as_str()), (2, ""), "{args:?}: {}", done.err);
    }
    assert_eq!(server.paths(), Vec::<String>::new());
    let done = tool(&home, &[], &["list"], "");
    assert_eq!(done.code, 1);
    assert!(done.err.contains("margin login"), "{}", done.err);
}

#[test]
fn login_and_logout() {
    let server = Server::start(|a| match a.path.as_str() {
        "/api/v1" => about(),
        "/api/v1/token" => json(200, r#"{"token":"My script","scope":"read"}"#),
        _ => json(200, "[]"),
    });
    let home = Home::new("login");
    let file = home.0.join("config/config.toml");
    let done = tool(&home, &[], &["login", "--server", &server.address, "--verbose"], &format!("{TOKEN}\n"));
    assert_eq!(done.code, 0, "{}", done.err);
    assert!(done.out.contains("\"My script\" works (scope: read)") && done.out.contains(file.to_str().unwrap()), "{}", done.out);
    assert!(!server.asked.lock().unwrap()[0].headers.contains_key("authorization"), "the first question needs no token");
    assert!(fs::read_to_string(&file).unwrap().contains(TOKEN));
    #[cfg(unix)]
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
    assert_eq!(tool(&home, &[], &["tags"], "").code, 0);
    assert_eq!(server.asked.lock().unwrap().last().unwrap().headers["authorization"], format!("Bearer {TOKEN}"));
    // The stored token goes to no other server.
    let done = tool(&home, &[("MARGIN_SERVER", "http://127.0.0.1:1")], &["tags"], "");
    assert!(done.code == 1 && done.err.contains("The stored token is for"), "{}", done.err);
    let done = tool(&home, &[], &["logout"], "");
    assert!(done.code == 0 && !file.exists(), "{}", done.err);
    assert_eq!(tool(&home, &[], &["logout"], "").code, 0);

    // A token that does not work is not stored.
    let refuses = Server::start(|a| if a.path == "/api/v1" { about() } else { json(401, r#"{"error":"no"}"#) });
    let done = tool(&home, &[], &["login", "--server", &refuses.address], TOKEN);
    assert!(done.code == 1 && done.err.contains("(The token is from the input.)"), "{}", done.err);
    assert!(!file.exists());
}

#[test]
fn saving() {
    let server = Server::start(|a| if a.body.contains("bad") { json(400, r#"{"error":"this is not a valid address"}"#) } else { json(200, r#"{"saved":true}"#) });
    let home = Home::new("save");
    let done = with(&server, &home, &["save", "https://a.test/1", "-", "--tag", "x", "--tag", "y z", "--to", "later"], "\u{feff}https://a.test/2\r\n\n  bad\nhttps://a.test/3");
    assert_eq!((done.code, done.out.as_str()), (1, "saved: https://a.test/1\nsaved: https://a.test/2\nsaved: https://a.test/3\n"));
    assert!(done.err.contains("not saved: bad: this is not a valid address\n"), "{}", done.err);
    let asked = server.asked.lock().unwrap();
    let body: serde_json::Value = serde_json::from_str(&asked[0].body).unwrap();
    assert_eq!(body, serde_json::json!({ "url": "https://a.test/1", "location": "later", "tags": ["x", "y z"] }));
    assert_eq!((asked.len(), asked[0].headers["content-type"].as_str()), (4, "application/json"));
}

#[test]
fn the_limit_of_the_server() {
    let limited = |refusals: usize| {
        let left = Mutex::new((1, refusals));
        Server::start(move |_| {
            let mut left = left.lock().unwrap();
            if left.0 > 0 {
                left.0 -= 1;
            } else if left.1 > 0 {
                left.1 -= 1;
                return json(429, r#"{"error":"There were too many attempts. Try again in 0 minutes."}"#);
            }
            json(200, r#"{"saved":true}"#)
        })
    };
    let home = Home::new("limit");
    let links = ["save", "https://a.test/1", "https://a.test/2", "https://a.test/3"];
    let done = with(&limited(1), &home, &links, "");
    assert_eq!((done.code, done.out.lines().count()), (0, 3), "{}", done.err);
    assert!(done.err.contains("Try again in 0 minutes. The tool waits, and then saves the other 2."), "{}", done.err);
    let stopped = with(&limited(9), &home, &[&links[..], &["--no-wait"]].concat(), "");
    assert_eq!((stopped.code, stopped.out.as_str()), (1, "saved: https://a.test/1\n"));
    assert!(stopped.err.contains("not saved: https://a.test/2\nnot saved: https://a.test/3\n") && stopped.err.contains("The last 2 of 3 links"), "{}", stopped.err);
    // It does not wait for ever.
    let server = limited(99);
    assert_eq!(with(&server, &home, &links, "").code, 1);
    assert_eq!(server.paths().len(), 5);
}

/// A library of this many documents, in pages.
fn library(size: usize) -> Server {
    Server::start(move |a| {
        let url = reqwest::Url::parse(&format!("http://x{}", a.path)).unwrap();
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let row = |i: usize| serde_json::json!({ "id": format!("{i:08x}-0000-4000-8000-000000000000"), "title": format!("T\u{1b}[31m {i}"), "site_name": "a.test", "word_count": 1000, "status": "ready", "highlight_count": 1, "tags": [], "saved_at": "2026-01-05T00:00:00.000Z" });
        match a.path.split('?').next().unwrap() {
            "/api/v1" => about(),
            "/api/v1/documents" => {
                let (limit, offset): (usize, usize) = (query["limit"].parse().unwrap(), query["offset"].parse().unwrap());
                assert!((1..=1000).contains(&limit));
                json(200, serde_json::Value::from((offset..size.min(offset + limit)).map(row).collect::<Vec<_>>()))
            }
            "/api/v1/highlights" => json(200, serde_json::Value::from(vec![serde_json::json!({ "text": "words", "tags": [] }); 500])),
            path if path.ends_with("/highlights") => json(200, r#"[{"text":"a\nb","note":"n","tags":["two words"],"color":"yellow","page":null,"text_page":3,"created_at":"2026-01-05T00:00:00.000Z"}]"#),
            _ => json(200, row(1)),
        }
    })
}

#[test]
fn pages() {
    let home = Home::new("pages");
    for (size, args, lines, more) in [
        (2500, &["list", "--all", "--json"][..], 2500, false),
        (999, &["list", "--all"], 999, false),
        (1000, &["list", "--all"], 1000, false),
        (0, &["list"], 0, false),
        (50, &["list"], 50, false),
        (51, &["list"], 50, true),
        (2500, &["list", "--limit", "1500"], 1500, true),
        (1500, &["list", "--limit", "1500"], 1500, false),
    ] {
        let done = with(&library(size), &home, args, "");
        assert_eq!((done.code, done.out.lines().count(), done.err.contains("There are more.")), (0, lines, more), "{size} {args:?}");
        assert!(!done.out.contains('\u{1b}'));
    }
    let done = with(&library(1), &home, &["list"], "");
    assert_eq!(done.out, "00000000  T [31m 0  a.test  4 min\n");
    let server = library(3);
    with(&server, &home, &["list", "--in", "later", "--tag", "a b", "--filter", "x:1 AND y:2", "--search", "é", "--sort", "oldest"], "");
    assert_eq!(server.paths(), ["GET /api/v1/documents?location=later&tag=a+b&filter=x%3A1+AND+y%3A2&q=%C3%A9&sort=oldest&limit=51&offset=0"]);
}

#[test]
fn short_ids_and_highlights() {
    let home = Home::new("ids");
    let server = library(20);
    assert_eq!(with(&server, &home, &["show", "0000000A"], "").code, 0);
    assert_eq!(server.paths().last().unwrap(), "GET /api/v1/documents/0000000a-0000-4000-8000-000000000000");
    let done = with(&server, &home, &["show", "0000001"], "");
    assert!(done.code == 1 && done.err.contains("More than one") && done.err.contains("00000011-0000"), "{}", done.err);
    assert!(with(&server, &home, &["show", "ffff"], "").err.contains("No document"));
    let done = with(&server, &home, &["highlights", "0000000a", "--tag", "two words"], "");
    assert_eq!(done.out, "> a\n> b\nn\np. 3 · two words\n\n");
    assert_eq!(with(&server, &home, &["highlights", "0000000a", "--tag", "x"], "").out, "");
    assert!(with(&server, &home, &["highlights"], "").err.contains("the newest 500"));
}

#[test]
fn an_export() {
    let home = Home::new("export");
    let server = library(3);
    let folder = home.0.join("notes");
    let run = |more: &[&str]| with(&server, &home, &[&["export", folder.to_str().unwrap()], more].concat(), "");
    let done = run(&["--filter", "a:1 OR b:2"]);
    assert_eq!(done.code, 0, "{}", done.err);
    assert!(done.err.ends_with("3 written, 0 the same as before, 0 not written.\n"), "{}", done.err);
    assert_eq!(server.paths()[0], "GET /api/v1/documents?filter=%28a%3A1+OR+b%3A2%29+AND+highlights__gt%3A0&sort=oldest&limit=1000&offset=0");
    let file = folder.join("T [31m 1 (00000001).md");
    let expected = "---\ntitle: \"T\\u001b[31m 1\"\nsaved: 2026-01-05\n---\n\n# T\u{1b}[31m 1\n\n> a\n> b (p. 3)\n\nn\n\n#two-words\n\n";
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);
    assert!(run(&[]).err.ends_with("0 written, 3 the same as before, 0 not written.\n"));
    fs::write(&file, "mine").unwrap();
    let done = run(&[]);
    assert!(done.code == 1 && done.err.contains("changed it") && done.err.ends_with("2 the same as before, 1 not written.\n"), "{}", done.err);
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    assert_eq!(run(&["--force"]).code, 0);
    assert_eq!(fs::read_to_string(&file).unwrap(), expected);

    let template = home.0.join("template");
    fs::write(&template, "---\nx: {{title}}\n---\n{{#highlights}}{{text}}{{/highlights}}").unwrap();
    assert_eq!(run(&["--template", template.to_str().unwrap()]).code, 0);
    assert_eq!(fs::read_to_string(&file).unwrap(), "---\nx: T\u{1b}[31m 1\n---\na\nb");
    fs::write(&template, "a\n{{#highlights}}").unwrap();
    let done = run(&["--template", template.to_str().unwrap()]);
    assert!(done.code == 1 && done.err.contains("line 2, position 1"), "{}", done.err);
}

#[cfg(unix)]
#[test]
fn a_reader_that_stops_early() {
    let server = library(2500);
    let home = Home::new("pipe");
    let script = format!("'{}' list --all | head -n 1; exit ${{PIPESTATUS[0]}}", env!("CARGO_BIN_EXE_margin"));
    let output = Command::new("bash").args(["-c", &script]).env("MARGIN_CONFIG_DIR", &home.0).env("MARGIN_SERVER", &server.address).env("MARGIN_API_TOKEN", TOKEN).env("NO_PROXY", "*").output().unwrap();
    assert_eq!((output.status.code(), String::from_utf8_lossy(&output.stderr).as_ref()), (Some(0), ""));
}

#[test]
fn where_the_token_comes_from() {
    let server = Server::start(|a| match a.path.as_str() {
        "/api/v1" => about(),
        "/api/v1/token" => json(200, r#"{"token":"T","scope":"read"}"#),
        _ => json(401, r#"{"error":"no"}"#),
    });
    let home = Home::new("source");
    let file = home.0.join("token");
    let file = file.to_str().unwrap();
    fs::write(file, format!("{TOKEN}\nmore\n")).unwrap();
    let done = tool(&home, &[("MARGIN_SERVER", &server.address), ("MARGIN_API_TOKEN", "other")], &["tags", "--token-file", file], "");
    assert!(done.code == 1 && done.err.contains("(The token is from --token-file.)"), "{}", done.err);
    assert_eq!(server.asked.lock().unwrap()[0].headers["authorization"], format!("Bearer {TOKEN}"));
    // The old name of the setup token of the server.
    let asked = server.paths().len();
    let done = tool(&home, &[("MARGIN_SERVER", &server.address), ("MARGIN_TOKEN", TOKEN)], &["tags"], "");
    assert!(done.code == 1 && done.err.contains("does not know a token"), "{}", done.err);
    assert_eq!(server.paths().len(), asked);

    assert_eq!(tool(&home, &[], &["login", "--server", &server.address, "--token-file", file], "").code, 0);
    let done = tool(&home, &[], &["tags"], "");
    assert!(done.err.contains("(The token is from the config file.)") && !done.err.contains("Warning"), "{}", done.err);
    #[cfg(unix)]
    {
        let config = home.0.join("config/config.toml");
        fs::set_permissions(&config, std::os::unix::fs::PermissionsExt::from_mode(0o644)).unwrap();
        let done = tool(&home, &[], &["show", "0000"], "");
        assert_eq!(done.err.matches("Warning: others on this computer can read the token in ").count(), 1, "{}", done.err);
        // Not if another token is used.
        assert!(!tool(&home, &[], &["tags", "--token-file", file], "").err.contains("Warning"));
    }
}

#[test]
fn a_proxy_and_an_open_network() {
    let proxy = Server::start(|_| json(200, "[]"));
    let server = Server::start(|_| json(200, "[]"));
    let home = Home::new("proxy");
    let run = |address: &str| tool(&home, &[("MARGIN_SERVER", address), ("MARGIN_API_TOKEN", TOKEN), ("NO_PROXY", ""), ("HTTP_PROXY", &proxy.address), ("http_proxy", &proxy.address)], &["tags"], "");
    let done = run(&server.address);
    assert_eq!((done.code, done.err.as_str(), proxy.paths().len(), server.paths().len()), (0, "", 0, 1));
    // A name that does not exist: only the proxy sees it.
    let done = run("http://margin.invalid");
    assert_eq!((done.code, proxy.paths().len()), (0, 1), "{}", done.err);
    assert_eq!(done.err, "Warning: http://margin.invalid has no encryption, so others in the network can read the token.\n");
}

/// Starts the tool, and closes one of its outputs before it writes anything.
fn closed(server: &Server, home: &Home, args: &[&str], out: bool) -> i32 {
    let mut command = Command::new(env!("CARGO_BIN_EXE_margin"));
    command.args(args).env("MARGIN_CONFIG_DIR", &home.0).env("MARGIN_SERVER", &server.address).env("MARGIN_API_TOKEN", TOKEN).env("NO_PROXY", "*");
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    if out { drop(child.stdout.take()) } else { drop(child.stderr.take()) }
    child.wait().unwrap().code().unwrap()
}

#[test]
fn a_closed_output_does_not_stop_a_save() {
    let start = || Server::start(|a| if a.body.contains("bad") { json(400, r#"{"error":"no"}"#) } else { json(200, r#"{"saved":true}"#) });
    let home = Home::new("closed");
    for (links, code) in [(["a", "b", "c"], 0), (["a", "bad", "c"], 1)] {
        for out in [true, false] {
            let server = start();
            assert_eq!(closed(&server, &home, &[&["save", "--verbose"], &links[..]].concat(), out), code, "{links:?} {out}");
            assert_eq!(server.paths().len(), 3);
        }
    }
    // Errors that nobody can read have their exit code too.
    assert_eq!(closed(&start(), &home, &["nothing"], false), 2);
    assert_eq!(closed(&Server::start(|_| json(401, "{}")), &home, &["tags"], false), 1);
}

#[test]
fn a_list_without_an_end() {
    let home = Home::new("endless");
    // Gives the same page, whatever the offset is.
    let page: Vec<_> = (0..1000).map(|i| serde_json::json!({ "id": format!("{i}"), "highlight_count": 1 })).collect();
    let page = serde_json::Value::from(page).to_string();
    let server = Server::start(move |_| json(200, &page));
    for args in [&["list", "--all"][..], &["show", "abcd"], &["export", home.0.join("out").to_str().unwrap()]] {
        let before = server.paths().len();
        let done = with(&server, &home, args, "");
        assert!(done.code == 1 && done.err.contains("the same documents again and again"), "{args:?}: {}", done.err);
        assert_eq!(server.paths().len() - before, 2);
    }
    let done = with(&library(250_000), &home, &["list", "--all"], "");
    assert_eq!((done.code, done.out.lines().count()), (1, 200_000));
    assert!(done.err.contains("more than 200000 documents"), "{}", done.err);
}

#[test]
fn an_answer_that_is_too_large() {
    let home = Home::new("large");
    let lies = Server::start(|_| Answer { status: 200, headers: vec![("content-length", "300000000".into())], body: "[]".into() });
    let done = with(&lies, &home, &["list"], "");
    assert!(done.code == 1 && done.err.contains("is larger than 256 MB"), "{}", done.err);
    let long = format!("{{\"name\":\"Margin\",\"error\":\"{}\"}}", "x".repeat(70_000));
    let body = long.clone();
    let done = tool(&home, &[], &["login", "--server", &Server::start(move |_| json(200, &body)).address], TOKEN);
    assert!(done.code == 1 && done.err.contains("is larger than 64 KB"), "{}", done.err);
    // The status of a long error still counts.
    for (status, expected) in [(500, "answered 500 Internal Server Error."), (401, "The token was refused.")] {
        let body = long.clone();
        let done = with(&Server::start(move |_| json(status, &body)), &home, &["tags"], "");
        assert!(done.code == 1 && done.err.contains(expected) && done.err.len() < 500, "{}", done.err);
    }
}

#[test]
fn a_hostile_server_does_not_control_the_terminal() {
    let bad = "x\u{9b}2J\u{1b}[31m\u{202e}\u{200f}\u{2066}\u{61c}\ny";
    let row = serde_json::json!({ "id": bad, "title": bad, "name": bad, "count": bad, "unseen": bad, "word_count": bad, "highlight_count": bad, "query": bad, "url": bad, "last_error": bad, "status": bad, "error": bad,
        "text": bad, "note": bad, "tags": [bad], "page": bad, "text_page": bad, "color": bad, "doc_title": bad, "doc_id": bad, "image": bad, "location": bad, "deleted_at": bad, "saved_at": bad, "content_html": bad, "site_name": bad });
    let one = row.clone();
    let server = Server::start(move |a| match a.path.as_str() {
        p if p.starts_with("/api/v1/documents/") && !p.ends_with("/highlights") => json(200, &one),
        _ => json(200, serde_json::json!([one])),
    });
    let home = Home::new("hostile");
    let id = "00000000-0000-4000-8000-000000000001";
    for args in [&["list"][..], &["list", "--json"], &["show", id], &["show", id, "--text"], &["show", id, "--json"], &["highlights"], &["highlights", id], &["highlights", "--json"], &["tags"], &["tags", "--json"], &["views"], &["feeds"]] {
        let done = with(&server, &home, args, "");
        assert_eq!(done.code, 0, "{args:?}: {}", done.err);
        let found = format!("{}{}", done.out, done.err).chars().find(|c| (c.is_control() && *c != '\n') || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
        assert_eq!(found, None, "{args:?}: {:?}", done.out);
    }
    // The names in what `export` says.
    let title = row["title"].clone();
    let server = Server::start(move |a| if a.path.ends_with("/highlights") { json(404, serde_json::json!({ "error": title })) } else if a.path == "/api/v1" { about() } else { json(200, serde_json::json!([{ "id": id, "title": title, "highlight_count": 1 }])) });
    let done = with(&server, &home, &["export", home.0.join("out").to_str().unwrap()], "");
    assert!(done.code == 1 && done.err.contains("not written: x 2J [31m y: x 2J [31m y\n"), "{:?}", done.err);
}

#[test]
fn the_waits_have_an_end() {
    let links: Vec<String> = (0..10).map(|i| format!("https://a.test/{i}")).collect();
    let args: Vec<&str> = ["save"].into_iter().chain(links.iter().map(String::as_str)).collect();
    let home = Home::new("waits");
    // Two waits and a refusal for each link, and never a success.
    let n = Mutex::new(0);
    let server = Server::start(move |_| {
        let mut n = n.lock().unwrap();
        *n += 1;
        if *n % 3 == 0 { json(400, r#"{"error":"no"}"#) } else { json(429, r#"{"error":"Try again in 0 minutes."}"#) }
    });
    let done = with(&server, &home, &args, "");
    assert_eq!((done.code, done.err.matches("The tool waits").count()), (1, 6), "{}", done.err);
    assert!(done.err.contains("The last 7 of 10 links are not saved."), "{}", done.err);
    // Longer than an hour.
    let server = Server::start(|_| json(429, r#"{"error":"Try again in 61 minutes."}"#));
    let done = with(&server, &home, &args, "");
    assert!(done.code == 1 && done.err.contains("Try again in 61 minutes.\nThe last 10 of 10 links are not saved."), "{}", done.err);
    assert!(done.err.contains("not saved: https://a.test/9\n") && server.paths().len() == 1, "{}", done.err);
}
