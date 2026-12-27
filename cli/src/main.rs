//! `margin`: saves links to a Margin server, reads the library and exports highlights, with an API token.
//!
//! It uses only what `docs/API.md` describes. Results go to the standard output, everything else to the standard error.
//! The exit code is 0, 1 for an error of the server, the network or a file, and 2 for wrong usage. `margin organize run` has more of them.

mod args;
mod client;
mod commands;
mod config;
mod export;
mod lock;
mod model;
mod organize;
mod organize_run;
mod text;

use args::Request;
use std::io::{ErrorKind, Write};
use std::process::ExitCode;

pub enum Fail {
    Usage(String),
    Error(String),
    /// An error that can go away by itself.
    Later(String),
    /// The end of a run with an exit code of its own, so that a timer can tell why it ended.
    Ended(u8, String),
    /// Everything is said already.
    Said,
    /// Whoever read the output has seen enough, such as `head`.
    Closed,
}

/// Writes a line to the standard error. If nobody reads it, the work still goes on.
pub fn say(text: &str) {
    let _ = std::io::stderr().lock().write_all(format!("{text}\n").as_bytes());
}

/// Writes to the standard output.
pub fn print(text: &str) -> Result<(), Fail> {
    std::io::stdout().lock().write_all(text.as_bytes()).map_err(|e| match e.kind() {
        ErrorKind::BrokenPipe => Fail::Closed,
        _ => Fail::Error(format!("Cannot write: {e}")),
    })
}

fn run() -> Result<(), Fail> {
    let mut words = vec![];
    for word in std::env::args_os().skip(1) {
        words.push(word.into_string().map_err(|_| Fail::Usage("An argument is not valid UTF-8.".into()))?);
    }
    match args::parse(words).map_err(Fail::Usage)? {
        Request::Version => print(concat!("margin ", env!("CARGO_PKG_VERSION"), "\n")),
        Request::Help(command) => print(&args::help(command)),
        Request::Run(parsed) => commands::run(&parsed),
    }
}

fn main() -> ExitCode {
    let done = run().and_then(|()| match std::io::stdout().flush() {
        Err(e) if e.kind() != ErrorKind::BrokenPipe => Err(Fail::Error(format!("Cannot write: {e}"))),
        _ => Ok(()),
    });
    let (text, code) = match done {
        Ok(()) | Err(Fail::Closed) => return ExitCode::SUCCESS,
        Err(Fail::Said) => return ExitCode::from(1),
        Err(Fail::Error(text) | Fail::Later(text)) => (text, 1),
        Err(Fail::Usage(text)) => (text, 2),
        Err(Fail::Ended(code, text)) => (text, code),
    };
    say(&format!("margin: {}", hide_tokens(&text)));
    ExitCode::from(code)
}

/// A last net: somebody can type a token where something else belongs, such as the name of a command.
pub fn hide_tokens(text: &str) -> String {
    let mut parts = text.split("margin_");
    let mut out = parts.next().unwrap_or("").to_string();
    for part in parts {
        let rest = part.trim_start_matches(|c: char| c.is_ascii_alphanumeric());
        // Short words are names, such as `margin_real`. A token has 64 characters.
        out += if part.len() - rest.len() >= 16 { "[token]" } else { "margin_" };
        out += if part.len() - rest.len() >= 16 { rest } else { part };
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_are_hidden() {
        let token = format!("margin_{}", "0a".repeat(32));
        assert_eq!(super::hide_tokens(&format!("no \"{token}\", or {token}.")), "no \"[token]\", or [token].");
        assert_eq!(super::hide_tokens("the folder margin_notes, margin_"), "the folder margin_notes, margin_");
    }
}
