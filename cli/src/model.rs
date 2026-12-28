//! Asks a language model one question, through Claude Code (`claude -p`) with the sign-in of the user.
//!
//! The question has the text of a page from a stranger in it. So the model gets no tools, no settings and no files of the user, and the
//! program does not get the token of Margin. Whatever a page makes the model do, all that comes back is a text, which the caller checks.

use crate::text::{lines, one_line};
use crate::{hide_tokens, say};
use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Set by Ctrl+C. It ends the program that runs.
pub static STOP: AtomicBool = AtomicBool::new(false);

/// The folder of the question that is asked now, and the number of the program, once it runs. For `exit_now`.
static RUNNING: Mutex<Option<(PathBuf, Option<u32>)>> = Mutex::new(None);

fn running() -> MutexGuard<'static, Option<(PathBuf, Option<u32>)>> {
    RUNNING.lock().unwrap_or_else(|e| e.into_inner())
}

/// The most that is read of an answer, and of the messages beside it, in bytes.
const LARGEST_ANSWER: usize = 1024 * 1024;
const LARGEST_MESSAGE: usize = 64 * 1024;
/// The answer is a call of a tool that Claude Code adds for the schema, which takes two turns. The others are for an answer that does not fit
/// the schema.
const TURNS: &str = "4";
/// How long the program may take to end after it was asked to.
const LAST_WORDS: Duration = Duration::from_secs(2);
/// Claude Code reads the file of an `@path` in a question by itself and puts it in front of the model, without any tool. A page could get
/// each file of the user in there like that, also the one with the token. So the sign never goes to the program: this one does.
pub const NO_MENTION: &str = "\u{ff20}";
/// All variables with these beginnings are kept from the program. Those of Anthropic can name a key, which would be paid for in place of the
/// subscription, or another server, which would get the library. Those of Claude Code can do the same (`CLAUDE_CODE_USE_BEDROCK`), or are from
/// a session of Claude Code that this tool was started in, which then adds things of its own to the question.
const NOT_GIVEN: [&str; 3] = ["MARGIN_", "ANTHROPIC_", "CLAUDE"];
/// Except the sign-in, the folder where it is, and what a company needs to get through its network.
const GIVEN: [&str; 6] = [
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_CODE_CERT_STORE",
    "CLAUDE_CODE_CLIENT_CERT",
    "CLAUDE_CODE_CLIENT_KEY",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
];
/// The same as `NO_MENTION` once more, for a program that finds a way around it, and what else could add something to the question.
const SWITCHES: [&str; 5] = [
    "CLAUDE_CODE_DISABLE_ATTACHMENTS",
    "CLAUDE_CODE_DISABLE_FILE_MENTIONS",
    "CLAUDE_CODE_DISABLE_CLAUDE_MDS",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
    "CLAUDE_CODE_DISABLE_ULTRATHINK",
];

pub struct Model {
    pub command: String,
    pub name: String,
    /// What the model must know before it reads the question, and the JSON Schema of its answer.
    pub instructions: &'static str,
    pub schema: String,
    pub timeout: Duration,
    pub verbose: bool,
}

/// Why there is no answer.
pub enum Trouble {
    /// The answer is not what was asked for. Another try can work.
    Wrong(String),
    /// No answer to this question, now or for ever: often nobody can tell.
    No(String),
    /// The subscription is used up for now. No other question works either.
    Limit(String),
    /// Claude Code is missing or not signed in.
    SignIn(String),
    /// Every question will fail like this.
    Setup(String),
    Interrupted,
}

/// A word that nobody can guess. The keys of the hasher come from the random numbers of the system.
pub fn random_word() -> String {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let part = || RandomState::new().build_hasher().finish();
    format!("{:016x}{:016x}", part(), part())
}

/// A new empty folder that goes at the end.
struct Folder(PathBuf);

impl Folder {
    fn new() -> std::io::Result<Folder> {
        let path = std::env::temp_dir().join(format!("margin-organize-{}", random_word()));
        let mut folder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut folder, 0o700);
        // An error if it is there already.
        folder.create(&path)?;
        *running() = Some((path.clone(), None));
        Ok(Folder(path))
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        *running() = None;
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Ends the program that runs now, at once and with all that it started, and then this one.
pub fn exit_now(code: i32) -> ! {
    // Held to the end, so that no other question begins.
    let running = running();
    if let Some((folder, program)) = running.as_ref() {
        if let Some(program) = program {
            kill(*program);
        }
        let _ = std::fs::remove_dir_all(folder);
    }
    std::process::exit(code)
}

impl Model {
    pub fn arguments(&self) -> Vec<&str> {
        vec![
            "-p",
            "--output-format",
            "json",
            "--model",
            &self.name,
            "--max-turns",
            TURNS,
            // No tools of Claude Code, no servers with tools, and no skills or commands.
            "--tools",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
            // No settings, hooks, plugins or CLAUDE.md, of the user or of a folder.
            "--setting-sources",
            "",
            // Should there be a tool all the same, nobody says yes to it.
            "--permission-mode",
            "dontAsk",
            // The text of the library does not stay in the history of Claude Code.
            "--no-session-persistence",
            "--system-prompt",
            self.instructions,
            "--json-schema",
            &self.schema,
        ]
    }

    /// The JSON value that the model answers.
    pub fn ask(&self, question: &str) -> Result<Value, Trouble> {
        let question = &question.replace('@', NO_MENTION);
        if self.verbose {
            say(&format!(
                "{} {}",
                one_line(&self.command),
                self.arguments().iter().map(|a| if a.len() > 60 { "[...]".into() } else { format!("{a:?}") }).collect::<Vec<_>>().join(" ")
            ));
            say(&hide_tokens(&lines(question)));
        }
        let folder = Folder::new().map_err(|e| Trouble::Setup(format!("Cannot make a temporary folder: {e}")))?;
        let mut command = Command::new(&self.command);
        command.args(self.arguments()).current_dir(&folder.0).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (name, _) in std::env::vars_os() {
            let text = name.to_string_lossy().to_ascii_uppercase();
            if NOT_GIVEN.iter().any(|start| text.starts_with(start)) && !GIVEN.contains(&text.as_str()) {
                command.env_remove(&name);
            }
        }
        command.envs(SWITCHES.map(|name| (name, "1")));
        // A group of its own, so that all it started ends with it.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut started = running();
        if STOP.load(Ordering::SeqCst) {
            return Err(Trouble::Interrupted);
        }
        let mut child = command.spawn().map_err(|e| match e.kind() {
            ErrorKind::NotFound | ErrorKind::PermissionDenied => Trouble::SignIn(format!(
                "Cannot start {}: {e}. Install Claude Code (https://code.claude.com/docs/en/setup) and run claude once to sign in. If it is there, name its whole path with --command.",
                one_line(&self.command)
            )),
            _ => Trouble::Setup(format!("Cannot start {}: {e}", one_line(&self.command))),
        })?;
        *started = Some((folder.0.clone(), Some(child.id())));
        drop(started);
        let mut stdin = child.stdin.take().expect("piped");
        let input = question.clone();
        // Beside the reading: the program can write before it has read everything. It can also end without reading it.
        std::thread::spawn(move || stdin.write_all(input.as_bytes()));
        let output = read_beside(child.stdout.take().expect("piped"), LARGEST_ANSWER);
        let messages = read_beside(child.stderr.take().expect("piped"), LARGEST_MESSAGE);
        let ended = self.wait(&mut child, &output);
        if ended.is_err() {
            end(&mut child);
        }
        let (status, answer) = ended?;
        let Some(answer) = answer.or_else(|| output.recv_timeout(LAST_WORDS).ok()) else {
            // The program has ended, but something that it started still holds the other end.
            end(&mut child);
            return Err(Trouble::No(format!("{} ended, but its answer did not", one_line(&self.command))));
        };
        if answer.len() > LARGEST_ANSWER {
            return Err(too_long());
        }
        read_answer(&answer).map(|found| found.map(with_sign)).unwrap_or_else(|| {
            let said = messages.recv_timeout(LAST_WORDS).unwrap_or_default();
            let said: String = one_line(&hide_tokens(&String::from_utf8_lossy(&said))).chars().take(300).collect();
            Err(Trouble::No(format!(
                "{} did not answer in JSON ({status}){}{said}",
                one_line(&self.command),
                if said.is_empty() { "" } else { ": " }
            )))
        })
    }

    /// Waits for the end of the program, and gives the answer if it is there by then.
    fn wait(&self, child: &mut Child, output: &Receiver<Vec<u8>>) -> Result<(ExitStatus, Option<Vec<u8>>), Trouble> {
        let start = Instant::now();
        let mut read = None;
        loop {
            read = read.or_else(|| output.try_recv().ok());
            if read.as_ref().is_some_and(|a| a.len() > LARGEST_ANSWER) {
                return Err(too_long());
            }
            match child.try_wait() {
                Ok(Some(status)) => return Ok((status, read)),
                Ok(None) => {}
                Err(e) => return Err(Trouble::No(format!("Cannot wait for {}: {e}", one_line(&self.command)))),
            }
            if STOP.load(Ordering::SeqCst) {
                return Err(Trouble::Interrupted);
            }
            if start.elapsed() > self.timeout {
                return Err(Trouble::No(format!("no answer after {} seconds", self.timeout.as_secs())));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// Puts the real sign back in every text of an answer.
fn with_sign(v: Value) -> Value {
    match v {
        Value::String(text) => text.replace(NO_MENTION, "@").into(),
        Value::Array(all) => all.into_iter().map(with_sign).collect(),
        Value::Object(all) => all.into_iter().map(|(name, v)| (name, with_sign(v))).collect(),
        other => other,
    }
}

fn too_long() -> Trouble {
    Trouble::No("the answer is too long".into())
}

/// Reads up to one byte more than the limit, in a thread. The rest is thrown away, so that the program does not wait for a reader.
fn read_beside(mut from: impl Read + Send + 'static, limit: usize) -> Receiver<Vec<u8>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || {
        let mut text = vec![];
        let _ = (&mut from).take(limit as u64 + 1).read_to_end(&mut text);
        let _ = send.send(text);
        let _ = std::io::copy(&mut from, &mut std::io::sink());
    });
    receive
}

/// Ends the program and all that it started: first with a request, because it can be writing its sign-in, and then at once.
#[cfg(unix)]
fn end(child: &mut Child) {
    use nix::{sys::signal::killpg, sys::signal::Signal, unistd::Pid};
    let Ok(group) = i32::try_from(child.id()).map(Pid::from_raw) else { return };
    let _ = killpg(group, Signal::SIGTERM);
    let start = Instant::now();
    while start.elapsed() < LAST_WORDS && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(20));
    }
    kill(child.id());
    let _ = child.wait();
}

/// The program is the first of its group.
#[cfg(unix)]
fn kill(program: u32) {
    use nix::{sys::signal::killpg, sys::signal::Signal, unistd::Pid};
    if let Ok(group) = i32::try_from(program) {
        let _ = killpg(Pid::from_raw(group), Signal::SIGKILL);
    }
}

#[cfg(not(unix))]
fn end(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// Without the `Child` this needs more code for Windows.
#[cfg(not(unix))]
fn kill(_: u32) {}

/// Reads the result of `claude -p --output-format json`. Nothing if it is no such result.
fn read_answer(text: &[u8]) -> Option<Result<Value, Trouble>> {
    let mut v: Value = serde_json::from_slice(text).ok()?;
    let is_error = v.get("is_error")?.as_bool()?;
    let result = v["result"].as_str().unwrap_or("").to_string();
    if !is_error {
        let answer = v.get_mut("structured_output").map(Value::take).filter(Value::is_object);
        // Without the schema, or from an older version, the answer is a text.
        let answer = answer.or_else(|| serde_json::from_str(&result).ok().filter(Value::is_object));
        return Some(answer.ok_or_else(|| Trouble::Wrong("the answer is not a JSON object".into())));
    }
    // Only errors of the program are looked at for words, never what the model said: a page can make it say anything.
    let said: String = one_line(&hide_tokens(&result)).chars().take(300).collect();
    if let Some(end) = v["subtype"].as_str().filter(|s| *s != "success") {
        return Some(Err(Trouble::Wrong(format!("the model did not come to an answer ({})", one_line(end)))));
    }
    Some(Err(sort(v["api_error"].as_str().unwrap_or(""), v["api_error_status"].as_u64(), said)))
}

/// What an error of Claude Code means. The texts are those of https://code.claude.com/docs/en/errors.
fn sort(error: &str, status: Option<u64>, said: String) -> Trouble {
    let text = said.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    let used_up = (has(&["hit your"]) && has(&["limit", "budget"]))
        || has(&["usage limit reached", "spend limit reached", "credit balance", "usage credits required", "group's budget"]);
    if used_up {
        Trouble::Limit(said)
    } else if error == "no_credential" || has(&["not logged in", "/login", "failed to authenticate", "invalid api key", "sign in again"]) {
        // Not by the status alone: a 401 or 403 can also be about this one question.
        Trouble::SignIn(format!("Claude Code is not signed in ({said}). Run claude and sign in there, or see claude setup-token for a machine without a browser."))
    } else if status == Some(404) || has(&["issue with the selected model"]) {
        Trouble::Setup(format!("Claude Code cannot use this model: {said}"))
    } else {
        // Such as a text that the model does not want to read, or a server that has too much to do.
        Trouble::No(if said.is_empty() { "Claude Code gave an error without a text".into() } else { said })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn read(v: Value) -> &'static str {
        match read_answer(v.to_string().as_bytes()) {
            None => "nothing",
            Some(Ok(_)) => "answer",
            Some(Err(Trouble::Wrong(_))) => "wrong",
            Some(Err(Trouble::No(_))) => "no",
            Some(Err(Trouble::Limit(_))) => "limit",
            Some(Err(Trouble::SignIn(_))) => "sign in",
            Some(Err(Trouble::Setup(_))) => "setup",
            Some(Err(Trouble::Interrupted)) => "interrupted",
        }
    }

    #[test]
    fn answers_and_errors() {
        assert_eq!(read(json!({ "is_error": false, "structured_output": {}, "result": "" })), "answer");
        assert_eq!(read(json!({ "is_error": false, "result": "{\"a\":1}" })), "answer");
        assert_eq!(read(json!({ "is_error": false, "structured_output": null, "result": "Here it is: {}" })), "wrong");
        // What the model says is never an error of the program.
        assert_eq!(read(json!({ "is_error": false, "result": "You've hit your session limit. Please run /login" })), "wrong");
        assert_eq!(read(json!({ "is_error": true, "subtype": "error_max_turns" })), "wrong");
        for other in [json!([]), json!({}), json!({ "is_error": "no" }), json!("x")] {
            assert_eq!(read(other), "nothing");
        }
        let error =
            |status: Value, text: &str| read(json!({ "is_error": true, "subtype": "success", "api_error_status": status, "result": text }));
        for text in [
            "You've hit your session limit · resets 3:45pm",
            "You've hit your weekly limit · resets Mon 12:00am",
            "You've hit your Sonnet limit · resets 3:45pm",
            "You've hit your team's shared budget · ask your admin",
            "Credit balance is too low",
        ] {
            assert_eq!((error(json!(429), text), error(json!(null), text)), ("limit", "limit"), "{text}");
        }
        assert_eq!(error(json!(429), "API Error: Server is temporarily limiting requests (not your usage limit)"), "no");
        assert_eq!(error(json!(529), "API Error: Repeated 529 Overloaded errors"), "no");
        assert_eq!(error(json!(null), "API Error: Unable to connect to API (ENOTFOUND)"), "no");
        // These three are from version 2.1.355.
        assert_eq!(error(json!(null), "Not logged in · Please run /login"), "sign in");
        assert_eq!(error(json!(401), "Failed to authenticate. API Error: 401 OAuth access token is invalid."), "sign in");
        assert_eq!(
            error(json!(404), "There's an issue with the selected model (x). It may not exist or you may not have access to it."),
            "setup"
        );
        // The status alone does not say that nobody is signed in.
        assert_eq!((error(json!(403), "API Error: 403 Request not allowed"), error(json!(401), "")), ("no", "no"));
        assert_eq!(error(json!(400), "API Error: 400 something about this text"), "no");
        assert_eq!(error(json!(null), ""), "no");
    }

    #[test]
    fn random_words() {
        let words: std::collections::HashSet<String> = (0..1000).map(|_| random_word()).collect();
        assert!(words.len() == 1000 && words.iter().all(|w| w.len() == 32));
    }
}
