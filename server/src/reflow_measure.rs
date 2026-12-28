//! Compares the text view of real PDFs with their search text. The PDFs are not in the repository: give a folder of your own.
//!
//! ```bash
//! MARGIN_PDF_FOLDER=/path/to/pdfs cargo test -p margin-server --release measure_pdfs -- --ignored --nocapture
//! ```
//!
//! It prints numbers only, no text. Files are found by their content, also in folders below this one, so a copy of `blobs` works.

use super::*;
use std::path::{Path, PathBuf};
use std::time::Instant;
use unicode_normalization::UnicodeNormalization;

/// The text view has at least this part of each letter and digit of the search text, without the headers, the footers
/// and the text that runs another way than the page, such as a watermark or a label of a chart.
const LEAST: f64 = 0.98;
/// Fewer than this of one letter can be missing in any PDF.
const FEW: usize = 25;
/// `flatten` can take away at most this part of a letter of the search text.
const LOST: f64 = 0.01;
/// Two equal letters after each other: as many as in the search text, or almost.
const LEAST_DOUBLE: f64 = 0.95;
/// Seconds for the reading and the layout, in a release build. The server gives up after 60.
const LONGEST: f64 = 45.0;

thread_local! {
    /// What `leave_out` was called with.
    pub static ASIDE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

type Letters = BTreeMap<char, usize>;

fn letters(text: &str) -> Letters {
    let mut all = Letters::new();
    for c in text.nfkc().flat_map(char::to_lowercase).filter(|c| c.is_alphanumeric()) {
        *all.entry(c).or_default() += 1;
    }
    all
}

fn doubles(text: &str) -> usize {
    let text: Vec<char> = text.nfkc().flat_map(char::to_lowercase).collect();
    text.windows(2).filter(|w| w[0] == w[1] && w[0].is_alphanumeric()).count()
}

fn files(folder: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    for path in entries.flatten().map(|e| e.path()) {
        if path.is_dir() {
            files(&path, out);
        } else if std::fs::File::open(&path).is_ok_and(|f| {
            let mut start = vec![];
            std::io::Read::read_to_end(&mut std::io::Read::take(f, 5), &mut start).is_ok() && start == b"%PDF-"
        }) {
            out.push(path);
        }
    }
}

/// The text of the paragraphs, without the tags. The number of an item is in the tag of its list.
fn paragraphs(html: &str) -> Vec<String> {
    let mut number: Option<usize> = None;
    html.replace("</li>", "\n")
        .lines()
        .map(|block| {
            if let Some((_, rest)) = block.split_once("<ol") {
                let start = rest.strip_prefix(" start=\"").and_then(|r| r.split('"').next()?.parse().ok());
                number = Some(start.unwrap_or(1));
            } else if !block.contains("<li>") {
                number = None;
            }
            let mut tag = false;
            let text: String = block
                .chars()
                .filter(|c| match c {
                    '<' => {
                        tag = true;
                        false
                    }
                    '>' => {
                        tag = false;
                        false
                    }
                    _ => !tag,
                })
                .collect();
            let text = text.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
            match number.as_mut() {
                Some(n) if !text.is_empty() => {
                    *n += 1;
                    format!("{}. {text}", *n - 1)
                }
                _ => text,
            }
        })
        .filter(|text| !text.is_empty())
        .collect()
}

/// What `drop_running` takes away.
fn headers(pages: &[Vec<Piece>]) -> Letters {
    let mut pages = rows_of(pages.to_vec());
    let count =
        |pages: &[Vec<Vec<Part>>]| letters(&pages.iter().flatten().flatten().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" "));
    let before = count(&pages);
    if let Some(body) = body_size(&pages) {
        drop_running(&mut pages, body);
    }
    let after = count(&pages);
    before.into_iter().map(|(c, n)| (c, n - after.get(&c).copied().unwrap_or(0))).collect()
}

#[test]
#[ignore = "needs a folder with PDFs in MARGIN_PDF_FOLDER"]
fn measure_pdfs() {
    let Some(folder) = std::env::var_os("MARGIN_PDF_FOLDER") else { return println!("MARGIN_PDF_FOLDER is not set") };
    let mut all = vec![];
    files(Path::new(&folder), &mut all);
    all.sort_by_key(|p| (std::fs::metadata(p).map_or(0, |m| m.len()), p.clone()));
    assert!(!all.is_empty(), "no PDF in the folder");
    // The messages of the PDF library can have text of the file in them.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let wrong = std::panic::catch_unwind(|| measure(&all));
    std::panic::set_hook(hook);
    let Ok(wrong) = wrong else { panic!("the measure itself stopped") };
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn measure(all: &[PathBuf]) -> Vec<String> {
    println!("raw: letters and digits of the search text without `flatten`. lost: those of them that `flatten` takes away. failed: pages, without and with `flatten`.");
    println!("missing: letters and digits of the search text that are not in the view, without headers and what is aside. aside: text that runs another way. worst: the letter with the smallest part left.");
    println!(
        "{:>3} {:>6} {:>5} {:>8} {:>6} {:>7} {:>8} {:>8} {:>8} {:>8} {:>8} {:>10} {:>13} {:>7} {:>6} {:>6} {:>6}",
        "n",
        "KB",
        "pages",
        "raw",
        "lost",
        "failed",
        "search",
        "view",
        "headers",
        "aside",
        "missing",
        "worst",
        "doubles",
        "blocks",
        "median",
        "short",
        "s"
    );
    let mut wrong = vec![];
    for (n, path) in all.iter().enumerate() {
        let n = n + 1;
        let bytes = std::fs::read(path).unwrap();
        ASIDE.take();
        let start = Instant::now();
        let Ok(pdf) = crate::pdf::extract(&bytes) else {
            println!("{n:>3} {:>6} cannot be read", bytes.len() / 1024);
            continue;
        };
        let read = start.elapsed().as_secs_f64();
        let aside = letters(&ASIDE.take());
        // Not timed, because the server does not do it.
        let raw = crate::pdf::extract_with(&bytes, false).ok();
        let failed = format!("{}/{}", raw.as_ref().map_or("-".into(), |r| r.failed_pages.to_string()), pdf.failed_pages);
        let (raw, now) = (raw.map(|r| letters(&r.text)).unwrap_or_default(), letters(&pdf.text));
        let lost = |c: &char| raw[c].saturating_sub(now.get(c).copied().unwrap_or(0));
        if let Some(c) = raw.keys().filter(|c| lost(c) > FEW && lost(c) as f64 > LOST * raw[c] as f64).max_by_key(|c| lost(c)) {
            wrong.push(format!("{n}: flatten loses {} of {} '{c}'", lost(c), raw[c]));
        }
        let (all_raw, all_lost) = (raw.values().sum::<usize>(), raw.keys().map(lost).sum::<usize>());
        let (count, pieces) = (pdf.pages, pdf.pieces.clone());
        let start = Instant::now();
        let made = reflow(pdf.pieces, &pdf.heights, pdf.cut, 5 * 1024 * 1024);
        let time = read + start.elapsed().as_secs_f64();
        let Some(made) = made else {
            println!("{n:>3} {:>6} {count:>5} has no text", bytes.len() / 1024);
            if letters(&pdf.text).values().sum::<usize>() > 0 {
                wrong.push(format!("{n}: no view, but a search text"));
            }
            continue;
        };
        let blocks = paragraphs(&made.html);
        let view = blocks.join("\n");
        let (search, shown, gone) = (letters(&pdf.text), letters(&view), headers(&pieces));
        let of = |all: &Letters, c: &char| all.get(c).copied().unwrap_or(0);
        let missing = |c: &char| of(&search, c).saturating_sub(of(&shown, c) + of(&gone, c) + of(&aside, c));
        let worst = search
            .keys()
            .filter(|c| missing(c) > FEW)
            .map(|c| (1.0 - missing(c) as f64 / search[c] as f64, *c))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let sum = |all: &Letters| all.values().sum::<usize>();
        // The doubled letters of what is left out are not known, so only their share of the text.
        let kept = 1.0 - (sum(&gone) + sum(&aside)) as f64 / sum(&search).max(1) as f64;
        let (doubled, seen) = (doubles(&pdf.text), doubles(&view));
        let mut sizes: Vec<usize> = blocks.iter().map(|b| b.chars().count()).collect();
        sizes.sort();
        let short = sizes.iter().filter(|s| **s < 40).count() * 100 / sizes.len();
        println!(
            "{n:>3} {:>6} {count:>5} {all_raw:>8} {all_lost:>6} {failed:>7} {:>8} {:>8} {:>8} {:>8} {:>8} {:>10} {:>13} {:>7} {:>6} {:>5}% {time:>6.1}",
            bytes.len() / 1024,
            sum(&search),
            sum(&shown),
            sum(&gone),
            sum(&aside),
            search.keys().map(missing).sum::<usize>(),
            worst.map_or("-".into(), |(part, c)| format!("{c} {:.1}%", part * 100.0)),
            format!("{doubled}/{seen}"),
            sizes.len(),
            sizes[sizes.len() / 2],
            short,
        );
        if made.truncated {
            continue;
        }
        if let Some((part, c)) = worst.filter(|(part, _)| *part < LEAST) {
            wrong.push(format!("{n}: only {:.1}% of '{c}'", part * 100.0));
        }
        if (seen + FEW) as f64 <= LEAST_DOUBLE * kept * doubled as f64 {
            wrong.push(format!("{n}: {seen} of {doubled} doubled letters"));
        }
        if time > LONGEST {
            wrong.push(format!("{n}: {time:.1} s"));
        }
    }
    wrong
}
