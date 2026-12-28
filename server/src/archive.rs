//! Copies of pages in a web archive: archive.today with its other names, and the Wayback Machine.
//!
//! `read` finds the address of the original in the address or the page, and makes HTML that has only the archived page, ready for the
//! ordinary article extraction: nothing that the archive says about itself, links that go to the original sites, and images that still
//! load from the archive, because the original can be gone.
//!
//! The address says that a page is an archived copy, never its content. A client can send any HTML under such an address, so what comes
//! out must not be much larger than what went in: see `MOST_ADDED` and `LONGEST`.

use crate::address;
use crate::parser::escape;
use dom_smoothie::dom_query::{Document, NodeRef};
use url::{Position, Url};

/// The names of archive.today. Its images come from hosts below them.
const TODAY: [&str; 7] = ["archive.ph", "archive.today", "archive.is", "archive.li", "archive.vn", "archive.fo", "archive.md"];
const WAYBACK: &str = "web.archive.org";
/// The longest address of an original, in bytes.
const LONGEST: usize = 8 * 1024;
/// How many bytes the whole addresses can add to a page in the place of short ones. A link or an image after that loses its address.
const MOST_ADDED: usize = 2 * 1024 * 1024;
/// The article extraction takes any attribute of an image with one of these in it for an address that loads late, in small letters too.
const IMAGE_NAMES: [&str; 6] = [".jpg", ".jpeg", ".png", ".webp", ".avif", ".gif"];

#[derive(Debug, Clone, Copy, PartialEq)]
enum Archive {
    Today,
    Wayback,
}

/// A page under some address.
#[derive(Debug, PartialEq)]
pub enum Page {
    /// An archived copy: the address of the original, and the HTML of the copy alone.
    Copy { original: String, html: String },
    /// A page of archive.today that has no archived page in it, such as a captcha.
    Closed,
    /// Any other page.
    Other,
}

fn archive_of(url: &Url) -> Option<Archive> {
    let host = url.host_str().filter(|_| matches!(url.scheme(), "http" | "https"))?;
    // The name with a dot at its end is the same host.
    let host = host.strip_suffix('.').unwrap_or(host);
    let is = |name: &str| host.strip_suffix(name).is_some_and(|before| before.is_empty() || before.ends_with('.'));
    if TODAY.into_iter().any(is) {
        Some(Archive::Today)
    } else {
        is(WAYBACK).then_some(Archive::Wayback)
    }
}

pub fn is_archive(address: &str) -> bool {
    Url::parse(address).is_ok_and(|url| archive_of(&url).is_some())
}

/// `20210918121758`, `2021.09.18-121758`, or a part of it such as `2021`. The Wayback Machine can have a modifier after it, such as `im_`.
fn is_time(text: &str, archive: Archive) -> bool {
    let time = match archive {
        Archive::Today => text.replace(['.', '-'], ""),
        Archive::Wayback => text.strip_suffix('_').and_then(|t| t.get(..t.len().checked_sub(2)?)).unwrap_or(text).to_string(),
    };
    (4..=14).contains(&time.len()) && time.bytes().all(|b| b.is_ascii_digit())
}

/// The time and the address in `/web/<time>/<address>` or `/<time>/<address>`, as they stand there.
fn parts(url: &Url) -> Option<(&str, &str)> {
    let archive = archive_of(url)?;
    let path = url[Position::BeforePath..].strip_prefix(if archive == Archive::Wayback { "/web/" } else { "/" })?;
    path.split_once('/').filter(|(time, _)| is_time(time, archive))
}

/// A web address, without a user name and a password.
fn web_address(text: &str) -> Option<Url> {
    let mut url = Url::parse(text).ok().filter(|u| u.as_str().len() <= LONGEST && matches!(u.scheme(), "http" | "https"))?;
    // These two work for every address with a host.
    let _ = (url.set_username(""), url.set_password(None));
    Some(url)
}

/// What can be the address of an original: not one of an archive again. A fragment is a place in the copy, unless it names a page.
fn original(text: &str) -> Option<Url> {
    let mut url = web_address(text).filter(|url| archive_of(url).is_none())?;
    if !url.fragment().is_some_and(|f| f.starts_with(['/', '!'])) {
        url.set_fragment(None);
    }
    Some(url)
}

/// True for an address of archive.today that is one copy: `/kEUja`, or the long form with a time. A list of copies and a search have the
/// address that was looked for in the same places, but another text.
fn is_one_copy(url: &Url) -> bool {
    let id = url.path().strip_prefix('/').map_or("", |path| path.strip_suffix('/').unwrap_or(path));
    parts(url).is_some() || (!id.is_empty() && id != "search" && id.bytes().all(|b| b.is_ascii_alphanumeric()))
}

fn original_in(url: &Url) -> Option<Url> {
    original(parts(url)?.1)
}

/// The address of the original for a document that was saved under `saved`, when its page says that it is `found`. The Wayback Machine
/// answers for `http` and `https` with the same copy, under the address that it has. Then the one that the user saved counts.
pub fn original_of(saved: &str, found: &str) -> String {
    let rest = |address: &str| address::key(address).split_once("://").map(|(_, rest)| rest.to_string());
    let own = Url::parse(saved).ok().and_then(|url| original_in(&url)).map(String::from);
    own.filter(|own| rest(own) == rest(found)).unwrap_or_else(|| found.to_string())
}

/// Where a link of the archive goes: `https://archive.ph/o/kEUja/<address>`, or a link to another copy.
fn unwrapped(url: &Url) -> Option<Url> {
    let today = || url[Position::BeforePath..].strip_prefix("/o/")?.split_once('/').map(|(_, to)| to);
    let to = parts(url).map(|(_, to)| to).or_else(|| today().filter(|_| archive_of(url) == Some(Archive::Today)))?;
    web_address(to)
}

/// Makes the addresses in an archived page whole.
struct Addresses {
    page: Url,
    /// What a relative address is relative to: for archive.today its host, for the Wayback Machine the original page.
    base: Url,
    /// What comes before the address of an original image, for the Wayback Machine.
    images: Option<String>,
    left: usize,
}

impl Addresses {
    fn new(archive: Archive, page: &Url, original: &Url, base: Option<Url>) -> Addresses {
        // One on another host is ignored: it could name any host for the images.
        let base = base.filter(|base| archive_of(base) == Some(archive));
        let (base, images) = match archive {
            Archive::Today => (base.as_ref().unwrap_or(page).join("/").unwrap_or_else(|_| page.clone()), None),
            Archive::Wayback => {
                let time: String = parts(page).map_or("", |(time, _)| time).chars().take_while(char::is_ascii_digit).collect();
                (
                    base.and_then(|base| unwrapped(&base)).unwrap_or_else(|| original.clone()),
                    Some(format!("{}/web/{time}im_/", page.origin().ascii_serialization())),
                )
            }
        };
        Addresses { page: page.clone(), base, images, left: MOST_ADDED }
    }

    /// The whole address, and if it is one of the original that was relative there. Nothing for one that is no address.
    fn whole(&self, value: &str) -> Option<(Url, bool)> {
        // The article extraction takes an empty address, and one like `x:`, for relative to the original.
        let empty = |address: &str| address.split_once(':').is_some_and(|(_, rest)| rest.trim_start_matches('/').is_empty());
        self.joined(value).filter(|(url, _)| !value.is_empty() && !empty(url.as_str()))
    }

    fn joined(&self, value: &str) -> Option<(Url, bool)> {
        if let Ok(url) = Url::parse(value) {
            return Some((url, false));
        }
        // The Wayback Machine writes `/web/<time>/<address>`. What it did not write is relative to the original.
        if self.images.is_none() || value.starts_with("/web/") || value.starts_with("//") {
            let base = if self.images.is_none() { &self.base } else { &self.page };
            return base.join(value).ok().map(|url| (url, false));
        }
        self.base.join(value).ok().map(|url| (url, true))
    }

    fn link(&self, value: &str) -> Option<String> {
        let (url, _) = self.whole(value)?;
        Some(unwrapped(&url).unwrap_or(url).into())
    }

    fn image(&self, value: &str) -> Option<String> {
        let (url, of_original) = self.whole(value)?;
        if value.starts_with("data:") {
            return Some(value.to_string());
        }
        Some(match self.images.as_ref().filter(|_| of_original) {
            Some(before) => format!("{before}{url}"),
            None => url.into(),
        })
    }

    /// Several images with their sizes: `a.png 1x, b.png 2x`.
    fn image_set(&self, value: &str) -> Option<String> {
        let (mut out, mut rest) = (String::new(), value);
        loop {
            rest = rest.trim_start_matches(|c: char| c == ',' || c.is_ascii_whitespace());
            if rest.is_empty() {
                return Some(out);
            }
            let (address, after) = rest.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((rest, ""));
            // An address can have a comma in it, but not at its end.
            let (address, size, after) = match address.strip_suffix(',') {
                Some(address) => (address, "", after),
                None => after.split_once(',').map_or((address, after, ""), |(size, after)| (address, size, after)),
            };
            if let Some(image) = self.image(address) {
                out += if out.is_empty() { "" } else { ", " };
                out += format!("{image} {}", size.trim()).trim_end();
            }
            if out.len() > value.len() + self.left {
                return None;
            }
            rest = after;
        }
    }

    /// Writes the new value of an attribute. Without one, or without room for it, the attribute goes: the article extraction would make
    /// a whole address from it in its own way.
    fn set(&mut self, node: &NodeRef, name: &str, old: &str, new: Option<String>) {
        match new.filter(|new| new.len() <= old.len() + self.left) {
            Some(new) => {
                self.left -= new.len().saturating_sub(old.len());
                if new != old {
                    node.set_attr(name, &new);
                }
            }
            None => node.remove_attr(name),
        }
    }

    fn rewrite(&mut self, doc: &Document) {
        for link in doc.select("a[href], area[href]").nodes() {
            let href = link.attr("href").unwrap_or_default();
            let to = href.trim();
            // A place in the page. With a space before it, the extraction would take it for a relative address.
            let new = if to.starts_with('#') { Some(to.to_string()) } else { self.link(to) };
            self.set(link, "href", &href, new);
        }
        for media in doc.select("img, source, video, audio, picture, figure").nodes() {
            for attr in media.attrs() {
                let (name, old): (&str, &str) = (&attr.name.local, &attr.value);
                let new = match name {
                    // The one text that the extraction never takes for an address.
                    "alt" => continue,
                    "src" | "poster" => self.image(old.trim()),
                    _ if name.contains("srcset") => self.image_set(old.trim()),
                    _ => match self.late_image(name, old.trim()) {
                        Late::No => continue,
                        Late::Yes(new) => new,
                    },
                };
                self.set(media, name, old, new);
            }
        }
    }

    /// What becomes of an attribute that the extraction could put in `src` or `srcset`, such as `data-src`.
    fn late_image(&self, name: &str, value: &str) -> Late {
        let small = value.to_ascii_lowercase();
        if !IMAGE_NAMES.into_iter().any(|end| small.contains(end)) {
            return Late::No;
        }
        // `a.png 1x, b.png 2x`, as the extraction recognises it.
        let with_size = |end: &str| {
            small.match_indices(end).any(|(at, _)| {
                let mut after = small[at + end.len()..].chars();
                after.next().is_some_and(char::is_whitespace) && after.next().is_some_and(|c| c.is_ascii_digit())
            })
        };
        Late::Yes(match name {
            // The name of a file in one of these is no address, but the extraction would make one of it, and even replace a real one.
            "title" | "class" | "id" | "width" | "height" | "style" => None,
            _ if IMAGE_NAMES.into_iter().any(with_size) => self.image_set(value),
            _ if value.contains(char::is_whitespace) => None,
            _ => self.image(value),
        })
    }
}

enum Late {
    /// The extraction leaves the attribute alone.
    No,
    /// The new value, or nothing if the attribute has to go.
    Yes(Option<String>),
}

/// Reads the page that came from `address`.
pub fn read(html: &str, address: &str) -> Page {
    let Ok(page) = Url::parse(address) else { return Page::Other };
    let Some(archive) = archive_of(&page) else { return Page::Other };
    let doc = Document::from(html);
    // Only the direct children: a selector such as `head link` walks up from every link of the page, which takes minutes in a deep one.
    let head = doc.head().map(|head| head.element_children()).unwrap_or_default();
    let base =
        head.iter().filter(|node| node.has_name("base")).find_map(|base| base.attr("href")).and_then(|href| page.join(href.trim()).ok());
    match archive {
        Archive::Today => {
            let content = doc.select("#CONTENT").first();
            if content.is_empty() {
                return Page::Closed;
            }
            if !is_one_copy(&page) {
                return Page::Other;
            }
            // Only what is outside of the archived page, which could name any address.
            let link = |rel: &str| {
                let link = head.iter().find(|node| node.has_name("link") && node.attr("rel").as_deref() == Some(rel))?;
                original_in(&page.join(link.attr("href")?.trim()).ok()?)
            };
            let field = || original(doc.select("#HEADER").first().select("input[name=\"q\"]").first().attr("value")?.trim());
            let Some(original) = original_in(&page).or_else(|| link("canonical")).or_else(|| link("bookmark")).or_else(field) else {
                return Page::Other;
            };
            content.select("link, meta, base, script").remove();
            let title = head.iter().find(|node| node.has_name("title")).map(|title| title.text()).unwrap_or_default();
            let copy = Document::from(format!(
                "<!DOCTYPE html><html><head><title>{}</title></head><body>{}</body></html>",
                escape(title.trim()),
                content.inner_html()
            ));
            Addresses::new(archive, &page, &original, base).rewrite(&copy);
            Page::Copy { original: original.into(), html: copy.html().into() }
        }
        Archive::Wayback => {
            let Some(original) = original_in(&page) else { return Page::Other };
            // The page is the original one with its own metadata. The toolbar is there if a browser sent the page.
            doc.select("base, #wm-ipp-base, #wm-ipp-print, #donato").remove();
            Addresses::new(archive, &page, &original, base).rewrite(&doc);
            Page::Copy { original: original.into(), html: doc.html().into() }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::parser;

    pub const PAGE: &str = include_str!("fixtures/archive_today.html");
    const EXAMPLE: &str = include_str!("fixtures/wayback_example.html");
    const SHORT: &str = "https://archive.ph/kEUja";
    const ORIGINAL: &str = "https://journal.example.com/tides/reading-a-tide-table-1b099e63";

    /// A captcha as the archive shows it, with other words around the known ones.
    pub const CAPTCHA: &str = "<html><head><title>archive.ph</title></head><body><h1>One more step</h1><p>Please complete the security check to access archive.ph</p></body></html>";

    fn copy(html: &str, address: &str) -> (String, String) {
        match read(html, address) {
            Page::Copy { original, html } => (original, html),
            other => panic!("{address}: {other:?}"),
        }
    }

    #[test]
    fn the_original_in_an_address() {
        for (address, want) in [
            ("https://archive.ph/2021.09.18-121758/https://e.example.com/a?b=c", Some("https://e.example.com/a?b=c")),
            ("http://archive.today/20210918121758/http://e.example.com/a", Some("http://e.example.com/a")),
            ("https://archive.is/2021/https://e.example.com/", Some("https://e.example.com/")),
            ("https://archive.ph/20210918121758/https://e.example.com/a#selection-1.0-2.3", Some("https://e.example.com/a")),
            ("https://archive.ph/20210918121758/https://e.example.com/#/a", Some("https://e.example.com/#/a")),
            ("https://web.archive.org/web/20210101235736/http://example.com/", Some("http://example.com/")),
            ("https://web.archive.org/web/20210101235736id_/https://example.com/a", Some("https://example.com/a")),
            ("https://web.archive.org/web/2021if_/https://example.com/a", Some("https://example.com/a")),
            // Some clients make one slash of two.
            ("https://web.archive.org/web/2021/https:/example.com/a", Some("https://example.com/a")),
            ("https://web.archive.org/web/2021/https://user:pw@example.com/a", Some("https://example.com/a")),
            ("https://archive.ph/kEUja", None),
            ("https://archive.ph/", None),
            // Lists of copies.
            ("https://archive.ph/https://e.example.com/a", None),
            ("https://web.archive.org/web/2021*/https://e.example.com/a", None),
            ("https://web.archive.org/web/https://e.example.com/a", None),
            ("https://web.archive.org/details/2021/https://e.example.com/a", None),
            // No web address, and an archive again.
            ("https://archive.ph/2021/ftp://e.example.com/a", None),
            ("https://archive.ph/2021/javascript:alert(1)", None),
            ("https://web.archive.org/web/2021/example.com/a", None),
            ("https://archive.ph/2021/https://archive.is/kEUja", None),
            ("https://archive.ph/2021/https://x.archive.today/kEUja", None),
            ("https://archive.ph/2021/https://archive.is./kEUja", None),
            ("https://archive.ph./2021/https://e.example.com/a", Some("https://e.example.com/a")),
            ("https://web.archive.org/web/2021/https://web.archive.org/web/2020/https://e.example.com/", None),
            // Hosts that only look like it.
            ("https://archive.ph.example.com/2021/https://e.example.com/a", None),
            ("https://notarchive.ph/2021/https://e.example.com/a", None),
            ("https://example.com/web/2021/https://e.example.com/a", None),
            ("ftp://archive.ph/2021/https://e.example.com/a", None),
        ] {
            assert_eq!(original_in(&Url::parse(address).unwrap()).map(String::from).as_deref(), want, "{address}");
        }
        assert_eq!(original(&format!("https://e.example.com/{}", "a".repeat(LONGEST))), None);
        for (address, is) in [
            (SHORT, true),
            ("https://archive.ph./kEUja", true),
            ("https://web.archive.org./x", true),
            ("http://web.archive.org/x", true),
            ("https://archive.org/details/x", false),
            ("https://example.com/https://archive.ph/x", false),
            ("x", false),
        ] {
            assert_eq!(is_archive(address), is, "{address}");
        }
    }

    #[test]
    fn the_scheme_that_the_user_saved_counts() {
        let saved = "https://web.archive.org/web/2021/https://example.com/a/";
        assert_eq!(original_of(saved, "http://example.com/a"), "https://example.com/a/");
        // The archive went on to another page.
        assert_eq!(original_of(saved, "http://example.com/b"), "http://example.com/b");
        assert_eq!(original_of(SHORT, "http://example.com/b"), "http://example.com/b");
    }

    #[test]
    fn the_original_in_a_page() {
        let without = |parts: &[&str]| {
            parts.iter().fold(PAGE.to_string(), |html, part| {
                assert!(html.contains(part), "{part}");
                html.replace(part, "x")
            })
        };
        let (canonical, bookmark, field) = ("rel=\"canonical\"", "rel=\"bookmark\"", "name=\"q\"");
        for html in [PAGE.to_string(), without(&[canonical]), without(&[canonical, bookmark])] {
            assert_eq!(copy(&html, SHORT).0, ORIGINAL);
        }
        assert_eq!(read(&without(&[canonical, bookmark, field]), SHORT), Page::Other);

        // They disagree: the canonical link counts, and before it the address.
        let other = PAGE.replace(&format!("value=\"{ORIGINAL}\""), "value=\"https://other.example.com/\"");
        assert_eq!(copy(&other, SHORT).0, ORIGINAL);
        assert_eq!(copy(&other, "https://archive.ph/20210918121758/https://long.example.com/a").0, "https://long.example.com/a");
        // A canonical link to another site is none of the archive.
        let foreign = PAGE.replace("https://archive.ph/2021.09.18-121758/", "");
        assert_eq!(copy(&foreign.replace("rel=\"bookmark\"", "x"), SHORT).0, ORIGINAL, "from the field");
        // What is in the archived page does not count.
        let inside = without(&[canonical, bookmark, field]).replace(
            "<link><meta>",
            "<link rel=\"canonical\" href=\"/2021/https://evil.example.com/\"><input name=\"q\" value=\"https://evil.example.com/\">",
        );
        assert!(inside.contains("evil"));
        assert_eq!(read(&inside, SHORT), Page::Other);
        // Originals that cannot be one.
        for bad in [
            "ftp://journal.example.com/a",
            "https://archive.is/abcde",
            "https://web.archive.org/web/2020/https://e.example.com/",
            "nothing",
        ] {
            assert_eq!(read(&PAGE.replace(ORIGINAL, bad), SHORT), Page::Other, "{bad}");
        }
    }

    #[test]
    fn only_the_archived_page_stays() {
        let (original, html) = copy(PAGE, SHORT);
        for gone in [
            "archive.today webpage capture",
            "All snapshots",
            "og:",
            "twitter:",
            "article:",
            "canonical",
            "<base",
            "scr.png",
            "archive.ph/o/",
            "2021-09-18",
            "<script",
            "itemtype",
        ] {
            assert!(PAGE.contains(gone) && !html.contains(gone), "{gone} in {html}");
        }
        assert!(html.contains("<title>Reading a tide table &amp; a chart</title>"), "{html}");

        let page = parser::parse_article(&html, &original).unwrap();
        assert_eq!((page.title.as_str(), page.site_name.as_deref()), ("Reading a tide table & a chart", Some("journal.example.com")));
        assert_eq!((page.published_at, page.image_url), (None, None));
        let text = &page.content_text;
        assert!(
            text.contains("The table on the harbour wall") && text.contains("Springs and neaps") && text.contains("leave an hour in hand"),
            "{text}"
        );
        assert!(!text.contains("Saved from") && !text.contains("download"), "{text}");
        for good in [
            "href=\"https://journal.example.com/tides\"",
            "href=\"https://almanac.example.org/moon?phase=full&amp;y=2021#table\"",
            "src=\"https://dblcidwkffkb5c.archive.ph/kEUja/81a97e1ef16e5b8fdf26a1db843e21e959780e7e.png\"",
        ] {
            assert!(page.content_html.contains(good), "no {good} in {}", page.content_html);
        }
    }

    #[test]
    fn the_base_of_the_images() {
        let image = |html: &str, address: &str| {
            let doc = Document::from(copy(html, address).1);
            doc.select("img").first().attr("src").unwrap().to_string()
        };
        let path = "/kEUja/81a97e1ef16e5b8fdf26a1db843e21e959780e7e.png";
        let base = "<base href=\"//dblcidwkffkb5c.archive.ph\">";
        assert!(PAGE.contains(base));
        assert_eq!(image(PAGE, SHORT), format!("https://dblcidwkffkb5c.archive.ph{path}"));
        for other in [
            "",
            "<base href=\"https://evil.example.com/\">",
            "<base href=\"//archive.ph.example.com\">",
            "<base href=\"https://web.archive.org/\">",
            "<base href=\"javascript:x\">",
        ] {
            assert_eq!(image(&PAGE.replace(base, other), "https://archive.is/kEUja"), format!("https://archive.is{path}"), "{other}");
        }
    }

    #[test]
    fn a_page_without_a_copy() {
        for address in [SHORT, "https://archive.ph/2021.09.18-121758/https://e.example.com/a"] {
            assert_eq!(read(CAPTCHA, address), Page::Closed);
        }
        // The address alone says that a page is from an archive.
        for address in ["https://example.com/kEUja", "https://archive.ph.example.com/kEUja", "not an address"] {
            assert_eq!(read(PAGE, address), Page::Other);
        }
        assert_eq!(read(PAGE, "https://web.archive.org/"), Page::Other);
    }

    #[test]
    fn a_page_of_the_wayback_machine() {
        let address = "https://web.archive.org/web/20210101235736/http://example.com/";
        let (original, html) = copy(EXAMPLE, address);
        assert_eq!(original, "http://example.com/");
        assert!(html.contains("<title>Example Domain</title>") && html.contains("href=\"https://www.iana.org/domains/example\""), "{html}");

        let html = "<html><head><title>T</title><base href=\"https://web.archive.org/web/20210101235736/http://example.com/deep/\">
            <meta property=\"og:site_name\" content=\"The Example\"><meta property=\"article:published_time\" content=\"2020-05-01\"></head><body>
            <div id=\"wm-ipp-base\">The toolbar <a href=\"/web/2021*/x\">x</a></div>
            <a id=\"one\" href=\"/web/20210101235736/https://other.example.com/a?b=1#c\">x</a><a id=\"two\" href=\"../up\">x</a><a id=\"three\" href=\"#here\">x</a>
            <a id=\"four\" href=\"mailto:a@example.com\">x</a>
            <img src=\"/web/20210101235736im_/http://example.com/a.png\" data-src=\"/web/20210101235736im_/http://example.com/late.png\"
                srcset=\"/web/20210101235736im_/http://example.com/a,b.png 1x, c.png 2x\"><img src=\"b.png\"><img src=\"https://cdn.example.com/d.png\"></body></html>";
        let (_, html) = copy(html, address);
        let doc = Document::from(html.as_str());
        let href = |id: &str| doc.select(&format!("#{id}")).attr("href").unwrap().to_string();
        assert_eq!(
            [href("one"), href("two"), href("three"), href("four")],
            ["https://other.example.com/a?b=1#c", "http://example.com/up", "#here", "mailto:a@example.com"]
        );
        let images: Vec<String> = doc.select("img").nodes().iter().flat_map(|img| img.attrs()).map(|a| a.value.to_string()).collect();
        let copy = "https://web.archive.org/web/20210101235736im_/http://example.com";
        assert_eq!(
            images,
            [
                format!("{copy}/a.png"),
                format!("{copy}/late.png"),
                format!("{copy}/a,b.png 1x, {copy}/deep/c.png 2x"),
                format!("{copy}/deep/b.png"),
                "https://cdn.example.com/d.png".into(),
            ]
        );
        assert!(!html.contains("toolbar") && !html.contains("<base"), "{html}");
        // What the original says about itself stays.
        assert!(html.contains("og:site_name") && html.contains("2020-05-01"), "{html}");
    }

    #[test]
    fn an_image_that_loads_late() {
        let words = "Words of the page. ".repeat(60);
        let article = |image: &str, address: &str| {
            let html = format!("<html><head><title>T</title></head><body><div id=\"CONTENT\"><article><p>{words}</p>{image}<p>{words}</p></article></div></body></html>");
            let (original, html) = copy(&html, address);
            parser::parse_article(&html, &original).unwrap().content_html
        };
        let wayback = "https://web.archive.org/web/20210101235736/http://example.com/deep/page";
        let at = "https://web.archive.org/web/20210101235736im_/http://example.com/deep";
        for (image, want) in [
            ("<img data-src=\"b.png\">", format!("src=\"{at}/b.png\"")),
            ("<img lazy=\"b.jpg?w=1\">", format!("src=\"{at}/b.jpg?w=1\"")),
            ("<figure data-src=\"b.png\"></figure>", format!("src=\"{at}/b.png\"")),
            (
                "<img data-src=\"/web/20210101235736im_/http://example.com/b.png\">",
                "src=\"https://web.archive.org/web/20210101235736im_/http://example.com/b.png\"".into(),
            ),
            ("<img data-src=\"https://cdn.example.com/b.png\">", "src=\"https://cdn.example.com/b.png\"".into()),
            // A text is no address.
            (
                "<img src=\"b.png\" alt=\"/r/programming\" title=\"/r/b\">",
                format!("src=\"{at}/b.png\" alt=\"/r/programming\" title=\"/r/b\""),
            ),
            ("<img class=\"lazy\" src=\"b.png\" title=\"c.png\">", format!("src=\"{at}/b.png\"")),
        ] {
            let html = article(image, wayback);
            assert!(html.contains(&want), "{image}: no {want} in {}", html.replace(&words, ""));
        }
        // Several with their sizes. The sanitizer lets none through for an image, so this looks at what the extraction gets.
        let (_, html) = copy("<img data-all=\"b.png 1x, c.png 2x\">", wayback);
        assert!(html.contains(&format!("data-all=\"{at}/b.png 1x, {at}/c.png 2x\"")), "{html}");
        let html = article("<img data-src=\"b.png\">", "https://archive.ph/2021/https://e.example.com/deep/a");
        assert!(html.contains("src=\"https://archive.ph/b.png\""), "{}", html.replace(&words, ""));
    }

    #[test]
    fn only_the_page_of_one_copy_names_an_original() {
        for address in [
            "https://archive.ph/https://e.example.com/a",
            "https://archive.ph/e.example.com",
            "https://archive.ph/search/?q=https://e.example.com/a",
            "https://archive.ph/search",
            "https://archive.ph/newest/https://e.example.com/a",
            "https://archive.ph/2021*/https://e.example.com/a",
            "https://archive.ph/",
        ] {
            assert_eq!(read(PAGE, address), Page::Other, "{address}");
        }
        for address in [SHORT, "https://archive.ph/kEUja/", "https://archive.ph/kEUja?x=1#y", "https://archive.ph./kEUja"] {
            assert_eq!(copy(PAGE, address).0, ORIGINAL, "{address}");
        }
        // The page has no head of its own, and what is deeper in it is no part of the head.
        let html =
            "<div><link rel=\"canonical\" href=\"/2021/https://evil.example.com/\"><title>x</title></div><div id=\"CONTENT\">x</div>";
        assert_eq!(read(html, SHORT), Page::Other);
    }

    /// A selector with an ancestor in it walks up from each match, so a deep page would keep the worker for minutes.
    #[test]
    fn a_deep_page_is_read_in_time() {
        let body = "<span><link rel=\"canonical\" href=x><base href=x><title>x</title>".repeat(20_000);
        let started = std::time::Instant::now();
        assert_eq!(read(&format!("<html><head></head><body><div id=HEADER>{body}"), SHORT), Page::Closed);
        assert_eq!(read(&format!("<html><head></head><body><div id=CONTENT>x</div><div id=HEADER>{body}"), SHORT), Page::Other);
        assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
    }

    #[test]
    fn a_page_does_not_grow_much() {
        let long = format!("https://web.archive.org/web/2021/https://e.example.com/{}/", "a".repeat(LONGEST - 100));
        let page = |body: &str| {
            format!(
                "<html><head><title>T</title></head><body><article><p>{}</p>{body}</article></body></html>",
                "Words of the page. ".repeat(60)
            )
        };
        let times = |part: &str| part.repeat(20_000);
        for body in [
            times("<a href=b>x</a>"),
            times("<img src=b>"),
            format!("<img srcset=\"{}\">", "b, ".repeat(50_000)),
            // What the article extraction takes for the address of an image that loads late.
            times("<img data-src=b.png>"),
            times("<img data-x=B.PNG>"),
            times("<figure lazy=b.png></figure>"),
            times("<picture data-x=b.png></picture>"),
            times("<img title=b.png>"),
            times("<img class=b.png>"),
            times("<img data-x='b b.png'>"),
            format!("<img data-x=\"{}\">", "b.png 1,".repeat(50_000)),
            // What it takes for relative, or for the address of the page.
            times("<img src>"),
            times("<img src=' '>"),
            times("<img src=x:>"),
            times("<img src=data:>"),
            times("<video poster></video>"),
            times("<a href>x</a>"),
            times("<a href=x:>x</a>"),
            times("<a href=' #b'>x</a>"),
        ] {
            let html = page(&body);
            let (original, out) = copy(&html, &long);
            let what = &body[..body.len().min(30)];
            assert!(out.len() < 3 * html.len() + MOST_ADDED, "{what}: {} from {}", out.len(), html.len());
            // The extraction makes whole what is left, without a limit.
            let article = parser::parse_article(&out, &original).unwrap().content_html;
            assert!(article.len() < 5 * html.len() + MOST_ADDED, "{what}: {} from {}", article.len(), html.len());
        }
        // One in another one comes out once.
        let nested = PAGE.replace("<div id=\"CONTENT\"", &"<div id=\"CONTENT\">".repeat(50));
        assert!(copy(&nested, SHORT).1.len() < PAGE.len());
        let deep = PAGE.replace("<!-- deep -->", &format!("{}deep{}", "<div>".repeat(5_000), "</div>".repeat(5_000)));
        assert!(copy(&deep, SHORT).1.contains("deep"));
    }
}
