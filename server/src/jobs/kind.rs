//! What kinds of jobs there are, what each one means for the worker, and what a job carries in its payload.
//!
//! The names and the payloads are in the database, and a job can wait there while the server is updated. So a name never changes, and
//! neither does a key of a payload (`a_job_of_an_older_version_still_runs` in worker.rs).

use super::Job;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Makes the enum, its names and the list of all kinds from one table, so that none of them can miss a kind.
macro_rules! job_kinds {
    ($($(#[$doc:meta])* $kind:ident = $name:literal,)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum JobKind {
            $($(#[$doc])* $kind,)*
        }

        impl JobKind {
            pub const ALL: &[JobKind] = &[$(JobKind::$kind,)*];

            /// The name in the database.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(JobKind::$kind => $name,)*
                }
            }
        }
    };
}

job_kinds! {
    /// Fetches the page of a document. A link can also go to a PDF.
    FetchArticle = "fetch_article",
    /// Reads a page that a client sent as HTML, such as the browser extension. It fetches no page, except a discussion on Hacker News.
    /// The HTML waits in `supplied_html` until the job ends.
    ReadHtml = "read_html",
    ExtractPdf = "extract_pdf",
    /// Only makes the text view of a PDF that is ready already, from before there was one. It changes nothing else.
    ReflowPdf = "reflow_pdf",
    /// Fetches one feed and stores its newest entries. Used for subscriptions that come from an import.
    RefreshFeed = "refresh_feed",
    /// Reads one document from the content ZIP of its import, and does not touch the network.
    ImportContent = "import_content",
    /// Copies the images of an article to the server. The document is ready already, and this job never changes that.
    FetchImages = "fetch_images",
    /// Fetches the page of a feed item, which can replace the text of the feed. The document is ready already, and this job never
    /// changes that. See full_text.rs.
    FetchFullText = "fetch_full_text",
    /// Fetches a PDF again whose bytes are stored as the text of an article. The document is ready already, and this job changes it only
    /// when it has the PDF. See `enqueue_pdfs_as_text`.
    RefetchPdf = "refetch_pdf",
    /// Fetches the page of an article that is ready already, for a new version that the user can keep. It never changes the document. See
    /// refetch.rs.
    FetchAgain = "fetch_again",
}

/// What the library shows when a job failed for good.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum OnFailure {
    /// The document has no content without this job. It is `failed`, with the reason.
    DocumentFails,
    /// The feed keeps its row and gets the reason, if it has none.
    FeedGetsError,
    /// The item keeps the text of the feed (`full_text::give_up`).
    KeepsFeedText,
    /// The new version says why, and the document stays as it is (`refetch::give_up`).
    NewVersionFails,
    /// The PDF has no text view yet, and the next start looks again (`not_tried`).
    PdfNotTried,
    /// Nothing. The job only adds to a document that is good without it.
    Nothing,
}

/// What happens to a job that was running each time that the server stopped without warning.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum AfterStops {
    /// It is given up, because the PDF is likely the reason. The PDF stays readable.
    GivesUpPdf,
    /// The same for a page. The rest is as for any last failure (`OnFailure`).
    GivesUpPage,
    /// It always runs again.
    RunsAgain,
}

/// A new kind does not compile until each of these has an answer for it.
impl JobKind {
    /// The kind with this name in the database. Nothing for a name that this version does not know, such as one of a newer version.
    pub fn from_name(name: &str) -> Option<JobKind> {
        JobKind::ALL.iter().copied().find(|kind| kind.as_str() == name)
    }

    /// The job that makes the content of a document of this category.
    pub fn for_category(category: &str) -> JobKind {
        if category == "pdf" {
            JobKind::ExtractPdf
        } else {
            JobKind::FetchArticle
        }
    }

    pub(super) fn on_final_failure(self) -> OnFailure {
        match self {
            JobKind::FetchArticle | JobKind::ReadHtml | JobKind::ExtractPdf | JobKind::ImportContent => OnFailure::DocumentFails,
            JobKind::RefreshFeed => OnFailure::FeedGetsError,
            JobKind::FetchFullText => OnFailure::KeepsFeedText,
            JobKind::FetchAgain => OnFailure::NewVersionFails,
            // Nobody could read the file, so this says nothing about the PDF.
            JobKind::ReflowPdf => OnFailure::PdfNotTried,
            // An article is good without its images, and one that has the bytes of a PDF stays as it is (`refetch_pdf`).
            JobKind::FetchImages | JobKind::RefetchPdf => OnFailure::Nothing,
        }
    }

    /// A job that parses what comes from outside can take all the memory with it, and must not run for ever.
    pub(super) fn after_stops(self) -> AfterStops {
        match self {
            JobKind::ExtractPdf | JobKind::ReflowPdf => AfterStops::GivesUpPdf,
            JobKind::FetchArticle | JobKind::ReadHtml | JobKind::FetchFullText | JobKind::ImportContent | JobKind::FetchAgain => {
                AfterStops::GivesUpPage
            }
            JobKind::RefreshFeed | JobKind::FetchImages | JobKind::RefetchPdf => AfterStops::RunsAgain,
        }
    }
}

/// The payload of a job that gives a document its content. A job has only the keys that say something.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ReadPayload {
    /// The title that the document had when the job was added. It is provisional: the one that the job finds replaces it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// For a PDF from an import: its title comes from the import file and stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_title: Option<bool>,
    /// An API token sent the page.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_token: bool,
    /// The location that the save gave the document, if it was made together with the job.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
}

/// The payload of an `import_content` job.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct ContentPayload {
    /// The name in the ZIP.
    pub entry: Option<String>,
    /// The title from the import file. `ReadPayload` reads it.
    pub title: Option<String>,
}

/// The payload of a `fetch_again` job.
#[derive(Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct VersionPayload {
    /// The `id` in `refetches`. If another one is there when the job runs, nobody waits for this one.
    pub version: String,
}

fn json(payload: impl Serialize) -> Value {
    serde_json::to_value(payload).expect("a payload is plain JSON")
}

/// For a document with a provisional title, such as an imported one or the name of a file.
pub fn title_payload(title: &str) -> Value {
    json(ReadPayload { title: Some(title.into()), ..Default::default() })
}

/// For a `fetch_article` job whose document is made together with it, in this location.
pub fn new_link_payload(location: &str) -> Value {
    json(ReadPayload { location: Some(location.into()), ..Default::default() })
}

/// For a `read_html` job: the provisional title, if there is one, if the page came with an API token, and the location if the document
/// is made together with the job.
pub fn supplied_payload(title: Option<&str>, from_token: bool, location: Option<&str>) -> Value {
    json(ReadPayload { title: title.map(Into::into), from_token, location: location.map(Into::into), keep_title: None })
}

/// For a PDF from an import. Its title comes from the import file and stays, unless it is only the address.
pub fn imported_pdf_payload(title: &str, url: Option<&str>) -> Value {
    json(ReadPayload { title: Some(title.into()), keep_title: Some(url != Some(title)), ..Default::default() })
}

/// For an `import_content` job: the name in the ZIP, and the title from the import file.
pub fn content_payload(entry: &str, title: Option<&str>) -> Value {
    json(ContentPayload { entry: Some(entry.into()), title: title.map(Into::into) })
}

/// For a `fetch_again` job.
pub fn version_payload(version: &str) -> Value {
    json(VersionPayload { version: version.into() })
}

impl Job {
    /// The new version that a `fetch_again` job is for.
    pub fn version(&self) -> String {
        self.payload::<VersionPayload>().version
    }

    /// The payload as this type. One that cannot be read counts as none.
    pub(super) fn payload<T: Default + for<'a> Deserialize<'a>>(&self) -> T {
        let Some(payload) = &self.payload else { return T::default() };
        T::deserialize(payload).unwrap_or_else(|e| {
            tracing::warn!("jobs: the payload of job {} is not valid: {e}", self.id);
            T::default()
        })
    }
}
