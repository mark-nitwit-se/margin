//! How a job ends if it does not do its work.

use std::fmt;

/// What a job run gives: a note for the log, or why it did not work.
pub type JobResult = Result<Option<String>, JobError>;

#[derive(Debug, PartialEq)]
pub enum JobError {
    /// A failure that can pass, such as a network error. The job runs again, up to `MAX_ATTEMPTS` times.
    Retry(String),
    /// A failure that will not pass if the job runs again.
    Fail(String),
    /// No failure: the library of the user is busy, and the job did not get its turn (`jobs::change`). It runs again after so many
    /// seconds, and this run does not count as an attempt. Only `jobs::change_within` makes it.
    GaveWay(i64),
}

/// The user can read this in `documents.error` and `feeds.last_error`. The log has the reason.
pub const DATABASE: &str = "Margin had a problem with its database.";

impl JobError {
    /// Something could not be stored. `e` can have an error of the database in it, or a `JobError`, and those keep their meaning.
    pub fn storing(what: &str, e: anyhow::Error) -> JobError {
        let e = match e.downcast::<JobError>() {
            Ok(e) => return e,
            Err(e) => e,
        };
        match e.downcast::<sqlx::Error>() {
            Ok(e) => e.into(),
            Err(e) => JobError::Retry(format!("Margin could not store {what} ({e:#}).")),
        }
    }
}

/// A database that is away or overloaded is back soon, so this is always a failure that can pass.
impl From<sqlx::Error> for JobError {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("jobs: the database failed: {e}");
        JobError::Retry(DATABASE.into())
    }
}

impl fmt::Display for JobError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            JobError::Retry(why) | JobError::Fail(why) => f.write_str(why),
            JobError::GaveWay(_) => f.write_str("the library of the user is busy"),
        }
    }
}

impl std::error::Error for JobError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of a database error is for the log, and a busy user stays apart from a failure, also inside another error.
    #[test]
    fn what_an_error_becomes() {
        let broken = || sqlx::Error::Protocol("secret detail".into());
        let plain = || JobError::Retry("Margin had a problem with its database.".into());
        assert_eq!(JobError::from(broken()), plain());
        assert_eq!(JobError::storing("the images", broken().into()), plain());
        assert_eq!(JobError::storing("the feed", JobError::GaveWay(60).into()), JobError::GaveWay(60));
        assert_eq!(
            JobError::storing("the file", std::io::Error::other("no space").into()),
            JobError::Retry("Margin could not store the file (no space).".into())
        );
    }
}
