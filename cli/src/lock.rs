//! One export at a time in a folder. Two at once would each store a list of their own, and the files of one would be unknown.
//!
//! The lock is a file with the number of the process and the time. It is made only if it is not there, and it goes when the run ends.
//! After a run that was killed it stays, so a lock of a process that is gone, or one older than an hour, does not count.

use crate::{say, Fail};
use chrono::{DateTime, SecondsFormat, Utc};
use serde_json::{json, Value};
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

pub const LOCK: &str = ".margin-export.lock";

pub struct Lock {
    path: PathBuf,
    text: String,
}

impl Lock {
    pub fn take(dir: &Path) -> Result<Lock, Fail> {
        let path = dir.join(LOCK);
        let cannot = |e: std::io::Error| Fail::Error(format!("Cannot lock the folder {}: {e}", crate::text::one_line(&dir.display().to_string())));
        let text = json!({ "process": std::process::id(), "since": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true) }).to_string();
        // Again only after an old lock went away.
        for _ in 0..3 {
            match fs::OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(mut file) => {
                    let lock = Lock { path, text };
                    file.write_all(lock.text.as_bytes()).map_err(cannot)?;
                    return Ok(lock);
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(cannot(e)),
            }
            let old = match fs::read(&path) {
                Ok(old) => old,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(cannot(e)),
            };
            let (process, since) = read(&path, &old);
            let who = process.map_or("a process without a number".into(), |p| format!("process {p}"));
            let since_text = since.to_rfc3339_opts(SecondsFormat::Secs, true);
            let why = if process.is_some_and(is_gone) {
                "that process is gone"
            } else if Utc::now() - since > chrono::TimeDelta::hours(1) {
                "that is more than an hour ago"
            } else {
                return Err(Fail::Later(format!("Another margin export works in this folder ({who}, since {since_text}), so this one did nothing.")));
            };
            // Another export can take over at the same moment, and then the lock is a new one. So move it away, and look at what it was.
            let aside = dir.join(format!("{LOCK}.{}", std::process::id()));
            match fs::rename(&path, &aside) {
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                moved => moved.map_err(cannot)?,
            }
            if fs::read(&aside).ok().as_deref() != Some(&old) {
                let _ = fs::rename(&aside, &path);
                continue;
            }
            fs::remove_file(&aside).map_err(cannot)?;
            say(&format!("An earlier export in this folder did not come to its end ({who}, since {since_text}: {why}). This one goes on."));
        }
        Err(Fail::Later("Another margin export works in this folder, so this one did nothing.".into()))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        // After an hour somebody else can have it.
        if fs::read(&self.path).is_ok_and(|text| text == self.text.as_bytes()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// The process and the time. A lock that is not written to its end, or that is something else, has the time of the file.
fn read(path: &Path, text: &[u8]) -> (Option<u32>, DateTime<Utc>) {
    let v: Value = serde_json::from_slice(text).unwrap_or_default();
    let since = v["since"].as_str().and_then(|t| DateTime::parse_from_rfc3339(t).ok()).map(|t| t.with_timezone(&Utc));
    let of_file = || fs::metadata(path).and_then(|m| m.modified()).map_or_else(|_| Utc::now(), DateTime::from);
    (v["process"].as_u64().and_then(|p| p.try_into().ok()), since.unwrap_or_else(of_file))
}

/// True if there is no such process any more. A process has one lock at a time, so one with the own number is of an earlier process
/// that had it, for example in a container.
#[cfg(unix)]
fn is_gone(process: u32) -> bool {
    use nix::{errno::Errno, sys::signal::kill, unistd::Pid};
    // Zero and numbers below it mean groups of processes.
    let Some(pid) = i32::try_from(process).ok().filter(|p| *p > 0) else { return true };
    process == std::process::id() || kill(Pid::from_raw(pid), None) == Err(Errno::ESRCH)
}

/// Not known without more code for Windows, so there only the hour counts.
#[cfg(not(unix))]
fn is_gone(process: u32) -> bool {
    process == std::process::id()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_at_a_time() {
        let dir = std::env::temp_dir().join(format!("margin-cli-lock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LOCK);
        let ago = |minutes: i64| (Utc::now() - chrono::TimeDelta::minutes(minutes)).to_rfc3339();
        let taken = |text: String| {
            fs::write(&path, text).unwrap();
            Lock::take(&dir).is_ok()
        };
        // Process 1 always runs.
        assert!(!taken(json!({ "process": 1, "since": ago(59) }).to_string()));
        assert!(path.exists(), "the lock of the other one stays");
        assert!(taken(json!({ "process": 1, "since": ago(61) }).to_string()));
        assert!(!path.exists(), "it goes at the end");
        assert!(taken(json!({ "process": std::process::id(), "since": ago(1) }).to_string()));
        #[cfg(unix)]
        assert!(taken(json!({ "process": i32::MAX, "since": ago(1) }).to_string()) && taken(json!({ "process": 0, "since": ago(1) }).to_string()));
        // Half written, just now and long ago.
        assert!(!taken("{\"proc".into()) && !taken("[]".into()) && !taken(String::new()));
        fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3700)).unwrap();
        // Somebody took it over in the meantime: their lock stays.
        let lock = Lock::take(&dir).ok().unwrap();
        fs::write(&path, "other").unwrap();
        drop(lock);
        assert!(path.exists());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1, "nothing else is left");
        fs::remove_dir_all(dir).unwrap();
    }
}
