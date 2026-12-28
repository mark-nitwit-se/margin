//! The text of a PDF as an ordinary article, for the text view of the reader.
//!
//! A PDF only says which characters are where on a page. `Recorder` takes these from the reader in pdf.rs, and `reflow` makes
//! paragraphs, headings and lists of them. All of this is guesswork from positions and sizes, so it is careful: a line that could be
//! a heading stays a paragraph. It runs in the child process that reads the PDF.
//!
//! The result is stored, and the highlights of the text view are offsets into it. So it is made again only by a newer `REFLOW_VERSION`,
//! and only while the document has no such highlight (see `store_reflow` in jobs.rs).
//!
//! The PDF comes from outside, so nothing here may take time or memory that grows faster than the PDF. `Limits` bounds what is kept.
//!
//! Each page begins with an empty `<span data-page="12" data-height="842">`. It can be in the middle of a paragraph that goes on
//! from the page before. It has no text, so it does not count in an offset. The height, in points, translates a place in the text to
//! one in the pages (`textplace.ts`). `data-empty` says that the page has no text. If the text was too long, a last mark with
//! `data-last` stands at its end, and has the number of the last page of the PDF.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt::Write;

/// Raise this when the output for PDFs that exist changes. The next start of the server then makes the texts of the older versions
/// again, except those with a highlight in them (`enqueue_old_pdfs` in jobs.rs).
pub const REFLOW_VERSION: i32 = 2;

// ---------------------------------------------------------------- from characters to pieces of a line

/// Which way the text of a page runs. A page can have its table on its side.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Turn {
    None,
    Up,
    Over,
    Down,
}

struct Glyph {
    x: f64,
    /// Down from the top of the page.
    y: f64,
    width: f64,
    size: f64,
    turn: Turn,
    /// The font does not say how wide it is.
    guessed: bool,
    /// Where its text is in `Recorder::text`.
    at: (u32, u32),
}

/// Characters beside each other, in one size and without a wide gap.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub x0: f64,
    pub x1: f64,
    pub y: f64,
    pub size: f64,
    pub text: String,
    /// There is a space before or after it.
    space: (bool, bool),
}

/// How much of a PDF is kept. A reader that takes the pages one by one hands on what is left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    /// In bytes. The HTML has a lower limit, but only after the headers and the like are gone.
    pub text: usize,
    pub pieces: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { text: 12 * 1024 * 1024, pieces: 2_000_000 }
    }
}

impl Limits {
    pub const NONE: Limits = Limits { text: 0, pieces: 0 };

    pub fn plus(self, more: Limits) -> Limits {
        Limits { text: self.text + more.text, pieces: self.pieces + more.pieces }
    }

    pub fn minus(self, less: Limits) -> Limits {
        Limits { text: self.text.saturating_sub(less.text), pieces: self.pieces.saturating_sub(less.pieces) }
    }
}

/// No page that people read has so many characters.
const MOST_GLYPHS: usize = 300_000;
/// The largest page that PDF has, in points, and larger than any character.
const LARGEST: f64 = 14_400.0;

/// Takes the characters while the PDF is read, page by page.
#[derive(Default)]
pub struct Recorder {
    pages: Vec<Vec<Piece>>,
    glyphs: Vec<Glyph>,
    text: String,
    /// The width and the height of the page.
    page: (f64, f64),
    left: Limits,
    /// Something was left out, and from there on nothing is kept.
    pub full: bool,
}

/// A wider gap, as a part of the size, ends a piece. The gap between two columns can be this small.
const WIDE: f64 = 0.9;
/// A gap from here on is a space between two words. A line that is set tight has spaces of a sixth of the size.
const SPACE: f64 = 0.13;

impl Recorder {
    pub fn new(left: Limits) -> Self {
        Recorder { left, ..Default::default() }
    }

    pub fn left(&self) -> Limits {
        self.left
    }

    pub fn begin_page(&mut self, width: f64, height: f64) {
        self.finish_page();
        let known = |n: f64| if n > 0.0 && n <= LARGEST { n } else { LARGEST };
        self.page = (known(width), known(height));
        self.pages.push(vec![]);
    }

    /// `along` is how far one character of a full width goes, to the right and up, and `x` and `y` are from the lower left corner. The
    /// widths are that of the character and that of the space which the line has after each one.
    pub fn character(&mut self, (x, y): (f64, f64), top: f64, along: (f64, f64), size: f64, (width, spaced): (f64, f64), text: &str) {
        let long = along.0.hypot(along.1);
        if self.full || self.pages.is_empty() || !(0.5..LARGEST).contains(&long) || !(0.5..LARGEST).contains(&size) {
            return;
        }
        // Nobody sees what is far outside of the page, and it would make the page as wide as it likes.
        let near = |at: f64, size: f64| at >= -0.2 * size && at <= 1.2 * size;
        if !near(x, self.page.0) || !near(top - y, self.page.1) {
            leave_out(text);
            return;
        }
        if self.glyphs.len() >= MOST_GLYPHS || self.text.len() + text.len() > self.left.text {
            self.full = true;
            return;
        }
        // The direction of the text becomes "to the right".
        let (turn, x, y) = if along.0 > long * 0.99 {
            (Turn::None, x, top - y)
        } else if along.0 < -long * 0.99 {
            (Turn::Over, -x, y)
        } else if along.1 > long * 0.99 {
            (Turn::Up, y, x)
        } else if along.1 < -long * 0.99 {
            (Turn::Down, -y, -x)
        } else {
            // Across the page, such as a watermark.
            leave_out(text);
            return;
        };
        let start = self.text.len() as u32;
        push_clean(&mut self.text, text);
        // Without a width, the next character would look far away.
        let guessed = width.is_nan() || width <= 0.0;
        let width = if guessed { 0.5 } else { width };
        // A line can be set wide. More than this is a way to go to another place.
        let spaced = if (0.0..=0.5).contains(&spaced) { spaced } else { 0.0 };
        let width = ((width + spaced) * long).min(LARGEST);
        self.glyphs.push(Glyph { x, y, width, size, turn, guessed, at: (start, self.text.len() as u32) });
    }

    pub fn finish_page(&mut self) {
        let glyphs = std::mem::take(&mut self.glyphs);
        let text = std::mem::take(&mut self.text);
        let Some(page) = self.pages.last_mut() else { return };
        if glyphs.is_empty() {
            return;
        }
        *page = pieces(&glyphs, &text);
        if page.len() > self.left.pieces {
            page.truncate(self.left.pieces);
            self.full = true;
        }
        self.left.text = self.left.text.saturating_sub(text.len());
        self.left.pieces -= page.len();
    }

    pub fn into_pages(mut self) -> Vec<Vec<Piece>> {
        self.finish_page();
        self.pages
    }
}

/// Without control characters: PostgreSQL cannot store NUL, and `MARK` and the like have a meaning here. Ligatures become letters, so
/// that a search finds them.
fn push_clean(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\u{fb00}' => out.push_str("ff"),
            '\u{fb01}' => out.push_str("fi"),
            '\u{fb02}' => out.push_str("fl"),
            '\u{fb03}' => out.push_str("ffi"),
            '\u{fb04}' => out.push_str("ffl"),
            '\u{fb05}' | '\u{fb06}' => out.push_str("st"),
            '\t' | '\n' | '\r' => out.push(' '),
            // The last one is no character at all. The PDF reader gives it for what it does not know.
            '\u{200b}' | '\u{feff}' | '\u{ffff}' => {}
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
}

/// Text that is not part of what people read on the page. The tests count it.
fn leave_out(_text: &str) {
    #[cfg(test)]
    measure::ASIDE.with_borrow_mut(|aside| aside.push_str(_text));
}

/// Finds the characters that are drawn a second time in the same place. Some programs do this to make them bold.
#[derive(Default)]
struct Twice<'a> {
    /// The place, the size and the width of each character, by the part of the page where it is.
    places: HashMap<(i64, i64, &'a str), Vec<[f64; 4]>>,
}

impl<'a> Twice<'a> {
    /// The same letter right after this one is no second time: it begins where this one ends.
    fn drawn(&mut self, g: &Glyph, text: &'a str) -> bool {
        // Without a width, two letters after each other can seem to be in the same place.
        if g.guessed {
            return false;
        }
        const PART: f64 = 2.0;
        let near = (0.25 * g.width).min(0.1 * g.size).min(PART);
        let part = |n: f64| (n / PART).floor() as i64;
        let (x, y) = (part(g.x), part(g.y));
        for x in x - 1..=x + 1 {
            for y in y - 1..=y + 1 {
                // Not more than the last ones, so that a page with one letter many times takes no time.
                let same = |[gx, gy, size, width]: &[f64; 4]| {
                    (g.x - gx).abs() <= near
                        && (g.y - gy).abs() <= near
                        && (g.size - size).abs() <= 0.05 * g.size
                        && (g.width - width).abs() <= 0.2 * g.width
                };
                if self.places.get(&(x, y, text)).is_some_and(|all| all.iter().rev().take(8).any(same)) {
                    return true;
                }
            }
        }
        self.places.entry((x, y, text)).or_default().push([g.x, g.y, g.size, g.width]);
        false
    }
}

fn pieces(glyphs: &[Glyph], text: &str) -> Vec<Piece> {
    // What runs another way than most of the page is a note in the margin.
    let count = |t: Turn| glyphs.iter().filter(|g| g.turn == t).count();
    let turn = [Turn::None, Turn::Up, Turn::Down, Turn::Over].into_iter().rev().max_by_key(|t| count(*t)).unwrap_or(Turn::None);
    glyphs.iter().filter(|g| g.turn != turn).for_each(|g| leave_out(&text[g.at.0 as usize..g.at.1 as usize]));
    let mut out: Vec<Piece> = vec![];
    // Some programs draw a character twice to make it bold.
    let mut twice = Twice::default();
    let mut space = false;
    let mut open = false;
    for g in glyphs.iter().filter(|g| g.turn == turn) {
        let s = &text[g.at.0 as usize..g.at.1 as usize];
        if s.trim().is_empty() {
            space |= !s.is_empty();
            continue;
        }
        if twice.drawn(g, s) {
            // The spaces between them are drawn twice too, and do not belong to what comes next.
            space = false;
            continue;
        }
        let here = (g.x, g.x + g.width);
        if let Some(p) = out.last_mut().filter(|_| open) {
            let gap = (here.0 - p.x1) / p.size;
            if (g.y - p.y).abs() <= 0.1 * p.size && (g.size - p.size).abs() <= 0.1 * p.size && (-0.5..=WIDE).contains(&gap) {
                if (space || gap > SPACE) && !p.text.ends_with(' ') && !s.starts_with(' ') {
                    p.text.push(' ');
                }
                p.text.push_str(s);
                p.x1 = p.x1.max(here.1);
                space = false;
                continue;
            }
            p.space.1 = space;
        }
        out.push(Piece { x0: here.0, x1: here.1, y: g.y, size: g.size, text: s.to_string(), space: (space, false) });
        open = true;
        space = false;
    }
    for p in &mut out {
        p.text = p.text.trim_end().to_string();
    }
    out
}

// ---------------------------------------------------------------- from pieces to rows

/// The text between these is a raised mark, such as the number of a footnote.
const RAISED: (char, char) = ('\u{2}', '\u{3}');
/// Around the number of a page that begins here.
const MARK: char = '\u{1}';
/// Between the cells of a row of a table. HTML does not collapse it.
const CELLS: char = '\u{2003}';

/// A part of a row, without a wide gap in it.
#[derive(Clone, Debug)]
struct Part {
    x0: f64,
    x1: f64,
    y: f64,
    size: f64,
    text: String,
    row: usize,
}

struct Row {
    y: f64,
    size: f64,
    pieces: Vec<Piece>,
    /// Where its pieces begin and end, in hundredths of a point.
    edges: (BTreeSet<i64>, BTreeSet<i64>),
}

impl Row {
    fn add(&mut self, p: Piece) {
        self.edges.0.insert((p.x0 * 100.0) as i64);
        self.edges.1.insert((p.x1 * 100.0) as i64);
        self.pieces.push(p);
    }

    /// There is a piece right before or right after this one.
    fn touches(&self, p: &Piece) -> bool {
        let any = |edges: &BTreeSet<i64>, from: f64, to: f64| edges.range((from * 100.0) as i64..=(to * 100.0) as i64).next().is_some();
        any(&self.edges.1, p.x0 - 0.4 * self.size, p.x0 + 0.3 * self.size)
            || any(&self.edges.0, p.x1 - 0.3 * self.size, p.x1 + 0.4 * self.size)
    }
}

/// Puts a large first letter that goes over some lines at the beginning of the first of them. It stands on the last one, so it would be in
/// the middle of the sentence. The lines beside it then begin where it begins, as if it was not there.
fn drop_caps(pieces: &mut Vec<Piece>) {
    let is_cap = |p: &Piece| p.text.chars().count() == 1 && p.text.chars().all(char::is_uppercase);
    // No page has many of them, and each one costs a look at the whole page.
    let caps: Vec<Piece> = pieces.iter().filter(|p| is_cap(p)).take(200).cloned().collect();
    for cap in caps {
        let beside = |p: &Piece| {
            let text = p.size * 1.8 <= cap.size && p.text.chars().count() >= 8;
            let right = (-0.3..=1.2).contains(&((p.x0 - cap.x1) / p.size));
            text && right && p.y > cap.y - cap.size && p.y <= cap.y + 0.2 * p.size
        };
        let lines: Vec<usize> = (0..pieces.len()).filter(|i| beside(&pieces[*i])).collect();
        let Some(&first) = lines.iter().min_by(|a, b| pieces[**a].y.total_cmp(&pieces[**b].y)) else { continue };
        // The top of the letter is about that of the first line, and the last line is at its foot.
        let tops = (cap.y - 0.7 * cap.size) - (pieces[first].y - 0.7 * pieces[first].size);
        let foot = lines.iter().any(|i| (pieces[*i].y - cap.y).abs() <= 0.35 * pieces[*i].size);
        if lines.len() < 2 || !foot || tops.abs() > 0.8 * pieces[first].size {
            continue;
        }
        let space = if cap.space.1 || pieces[first].space.0 { " " } else { "" };
        pieces[first].text = format!("{}{space}{}", cap.text, pieces[first].text);
        for i in lines {
            pieces[i].x0 = cap.x0;
        }
        if let Some(i) = pieces.iter().position(|p| *p == cap) {
            pieces.remove(i);
        }
    }
}

/// All that is on one line of the page, also in columns beside each other. From the top to the bottom.
fn rows(mut pieces: Vec<Piece>) -> Vec<Row> {
    drop_caps(&mut pieces);
    // The largest first, so that a raised number finds its word.
    pieces.sort_by(|a, b| b.size.total_cmp(&a.size).then(a.y.total_cmp(&b.y)).then(a.x0.total_cmp(&b.x0)));
    let mut rows: Vec<Row> = vec![];
    let mut by_y: BTreeMap<i64, Vec<usize>> = BTreeMap::new();
    let key = |y: f64| (y * 4.0) as i64;
    let largest = pieces.first().map_or(0.0, |p| p.size);
    for p in pieces {
        let near = by_y
            .range(key(p.y - largest.min(p.size * 4.0) * 0.65)..=key(p.y + largest.min(p.size * 4.0) * 0.65))
            .flat_map(|(_, i)| i.iter().copied());
        let mut best: Option<(f64, usize)> = None;
        for i in near {
            let row = &rows[i];
            let away = (p.y - row.y).abs();
            let same = away <= 0.2 * row.size;
            let beside = p.size < 0.85 * row.size && away <= 0.65 * row.size && row.touches(&p);
            // Something small that is beside a word belongs to it, even if another row is nearer.
            let rank = if beside { away - 1000.0 } else { away };
            if (same || beside) && best.is_none_or(|(r, _)| rank < r) {
                best = Some((rank, i));
            }
        }
        match best {
            Some((_, i)) => rows[i].add(p),
            None => {
                by_y.entry(key(p.y)).or_default().push(rows.len());
                let mut row = Row { y: p.y, size: p.size, pieces: vec![], edges: Default::default() };
                row.add(p);
                rows.push(row);
            }
        }
    }
    rows.sort_by(|a, b| a.y.total_cmp(&b.y));
    rows
}

/// The parts of a row between its wide gaps.
fn parts(row: Row, number: usize) -> Vec<Part> {
    let Row { y, size, mut pieces, .. } = row;
    pieces.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    let mut out: Vec<(Part, f64, bool)> = vec![];
    for p in pieces {
        let n = p.text.chars().count() as f64;
        let small = p.size < 0.85 * size && p.y < y - 0.15 * size;
        let raised = small
            && n <= 6.0
            && p.text.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | '*' | '†' | '‡' | '§' | '¶' | '–' | '-'));
        let text = if raised { format!("{}{}{}", RAISED.0, p.text, RAISED.1) } else { p.text };
        if let Some((last, chars, space)) = out.last_mut() {
            let gap = (p.x0 - last.x1) / size;
            if gap <= WIDE {
                if *space || p.space.0 || gap > SPACE {
                    last.text.push(' ');
                }
                last.text.push_str(&text);
                last.x1 = last.x1.max(p.x1);
                // Of most of the characters.
                if n > *chars {
                    (last.size, *chars) = (p.size, n);
                }
                *space = p.space.1;
                continue;
            }
        }
        out.push((Part { x0: p.x0, x1: p.x1, y, size: p.size, text, row: number }, n, p.space.1));
    }
    out.into_iter().map(|(part, ..)| part).collect()
}

// ---------------------------------------------------------------- headers, footers and page numbers

/// So many rows at the top and at the bottom of a page can be a header or a footer. More would cost real text.
const EDGE: usize = 2;

/// The number of a word, also a Roman one. The second says which kind it is.
fn number(word: &str) -> Option<(i64, bool)> {
    let word = word.trim_matches(|c: char| !c.is_alphanumeric());
    if !word.is_empty() && word.len() <= 5 && word.bytes().all(|b| b.is_ascii_digit()) {
        return word.parse().ok().map(|n| (n, false));
    }
    roman(word).map(|n| (n, true))
}

/// Only a number that is written right: "civil" and "mill" are words.
fn roman(word: &str) -> Option<i64> {
    const SIGNS: [(&str, i64); 9] = [("c", 100), ("xc", 90), ("l", 50), ("xl", 40), ("x", 10), ("ix", 9), ("v", 5), ("iv", 4), ("i", 1)];
    let word = if word.chars().all(char::is_uppercase) { word.to_lowercase() } else { word.to_string() };
    if word.is_empty() || word.len() > 10 {
        return None;
    }
    let (mut rest, mut n) = (word.as_str(), 0);
    for (sign, value) in SIGNS {
        while let Some(after) = rest.strip_prefix(sign) {
            (rest, n) = (after, n + value);
        }
    }
    let mut again = String::new();
    let mut left = n;
    for (sign, value) in SIGNS {
        while left >= value {
            again.push_str(sign);
            left -= value;
        }
    }
    (rest.is_empty() && again == word).then_some(n)
}

/// What a line says on each page if its number counts the pages: "Page 3 of 12" is the same as "Page 4 of 12" on the next page. Each
/// number can be such a one or not, so there are several.
fn running(text: &str, page: usize) -> Vec<String> {
    let mut all = vec![String::new()];
    let mut numbers = 0;
    for word in text.split_whitespace() {
        let n = number(word).filter(|_| numbers < 3);
        let mut next = vec![];
        for start in &all {
            next.push(format!("{start} {word}"));
            if let Some((n, roman)) = n {
                next.push(format!("{start} {MARK}{}{}", n - page as i64, if roman { "r" } else { "" }));
            }
        }
        numbers += n.is_some() as usize;
        all = next;
    }
    all
}

/// A row with nothing but a number, and how sure that is.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Alone {
    /// Such as "Page 3 of 12", "- 12 -" or "3 / 12".
    Sure,
    /// It can be a year or the number of a chapter too. Only the pages beside it say if it counts them.
    Maybe(i64, bool),
}

fn alone(text: &str) -> Option<Alone> {
    let digits = |w: &str| number(w).filter(|(_, roman)| !roman).map(|(n, _)| n);
    let words: Vec<&str> = text.split_whitespace().collect();
    match words.as_slice() {
        [n] => match n.split_once('/') {
            Some((a, b)) => (digits(a)? <= digits(b)?).then_some(Alone::Sure),
            None if n.len() > 2 && n.starts_with(['-', '–', '—']) && n.ends_with(['-', '–', '—']) => number(n).map(|_| Alone::Sure),
            None => number(n).map(|(n, roman)| Alone::Maybe(n, roman)),
        },
        [a, n, b] if a == b && matches!(*a, "-" | "–" | "—" | "|" | "*") => number(n).map(|_| Alone::Sure),
        [a, "/" | "of", b] => (digits(a)? <= digits(b)?).then_some(Alone::Sure),
        [page, rest @ ..] if page.eq_ignore_ascii_case("page") => match rest {
            [n] | [n, "of" | "/", _] => number(n).map(|_| Alone::Sure),
            _ => None,
        },
        _ => None,
    }
}

/// At the same height, on most of the pages from the first to the last of these, or on most of every second one. At least on `least`.
fn on_most(pages: &[usize], least: usize) -> bool {
    let (Some(first), Some(last)) = (pages.first(), pages.last()) else { return false };
    let step = if pages.iter().all(|p| (p - first) % 2 == 0) { 2 } else { 1 };
    pages.len() >= least && pages.len() * 5 >= ((last - first) / step + 1) * 3
}

/// Removes the headers and the footers. Such a row says the same on most pages, or it is the number of the page. A row of which only a
/// part repeats stays: it can be one of a table, such as those of a bank statement. Larger text is a title, such as those of slides.
fn drop_running(pages: &mut [Vec<Vec<Part>>], body: f64) {
    struct Edge {
        page: usize,
        row: usize,
        /// Its height, in steps of 3 points.
        y: i64,
        keys: Vec<String>,
        number: Option<Alone>,
    }
    let mut edges = vec![];
    for (page, rows) in pages.iter().enumerate() {
        for (row, parts) in rows.iter().enumerate() {
            let last = rows.len() - 1 - row;
            let size = parts.iter().map(|p| p.size).fold(0.0, f64::max);
            let long = parts.iter().map(|p| p.text.len() + 1).sum::<usize>() > 300;
            if (row >= EDGE && last >= EDGE) || size > 1.2 * body || parts.is_empty() || long {
                continue;
            }
            let text = parts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ");
            let mut keys = running(&text, page);
            let away = |other: Option<&Vec<Part>>| other.and_then(|o| o.first()).is_none_or(|o| (o.y - parts[0].y).abs() > 1.6 * size);
            let (top, bottom) = (row == 0 && away(rows.get(1)), last == 0 && away(row.checked_sub(1).and_then(|r| rows.get(r))));
            let mut found = None;
            if top || bottom {
                // The number of the page beside the name of a chapter, which is new on many pages. The number alone says what it is.
                let words = text.split_whitespace();
                let ends = [words.clone().next(), words.last()];
                keys.extend(
                    ends.into_iter()
                        .flatten()
                        .filter_map(number)
                        .map(|(n, roman)| format!("#{}{}", n - page as i64, if roman { "r" } else { "" })),
                );
                found = alone(&text).filter(|_| size <= 1.05 * body);
                // In a PDF of a page or two, nothing else can say that this is its number.
                if bottom && found == Some(Alone::Maybe(page as i64 + 1, false)) {
                    found = Some(Alone::Sure);
                }
            }
            edges.push(Edge { page, row, y: (parts[0].y / 3.0).floor() as i64, keys, number: found });
        }
    }
    let mut places: HashMap<(&str, i64), Vec<usize>> = HashMap::new();
    let mut counts: HashSet<(usize, i64, bool)> = HashSet::new();
    for e in &edges {
        for key in &e.keys {
            // The next step too, because a row can be close to the end of its own.
            for y in [e.y, e.y + 1] {
                let on = places.entry((key, y)).or_default();
                if on.last() != Some(&e.page) {
                    on.push(e.page);
                }
            }
        }
        if let Some(Alone::Maybe(n, roman)) = e.number {
            counts.insert((e.page, n, roman));
        }
    }
    let running: HashSet<(&str, i64)> =
        places.iter().filter(|((key, _), on)| on_most(on, if key.starts_with('#') { 4 } else { 3 })).map(|(at, _)| *at).collect();
    let goes = |e: &Edge| {
        let number = match e.number {
            Some(Alone::Sure) => true,
            Some(Alone::Maybe(n, roman)) => (1..=2).any(|by| {
                counts.contains(&(e.page + by, n + by as i64, roman))
                    || e.page.checked_sub(by).is_some_and(|p| counts.contains(&(p, n - by as i64, roman)))
            }),
            None => false,
        };
        number || e.keys.iter().any(|key| [e.y, e.y + 1].iter().any(|y| running.contains(&(key.as_str(), *y))))
    };
    let gone: HashSet<(usize, usize)> = edges.iter().filter(|e| goes(e)).map(|e| (e.page, e.row)).collect();
    for (page, rows) in pages.iter_mut().enumerate() {
        // Only from the edge on: a line below one that stays is part of the page.
        let first = (0..rows.len().min(EDGE)).take_while(|row| gone.contains(&(page, *row))).count();
        let last = (first..rows.len()).rev().take(EDGE).take_while(|row| gone.contains(&(page, *row))).count();
        rows.truncate(rows.len() - last);
        rows.drain(..first);
    }
}

// ---------------------------------------------------------------- columns

/// A line of a column, or of a page that has none.
#[derive(Clone, Debug)]
struct Line {
    x0: f64,
    x1: f64,
    y: f64,
    size: f64,
    text: String,
    /// It has cells beside each other.
    table: bool,
}

/// Lines below each other, between the same margins.
#[derive(Debug)]
struct Region {
    /// Where most of the lines begin, and where the long ones end.
    left: f64,
    right: f64,
    lines: Vec<Line>,
}

/// Puts the parts of a page in the order in which they are read: one column after the other, between the lines that go over both.
fn regions(parts: Vec<Part>, depth: usize, out: &mut Vec<Region>) {
    if parts.is_empty() {
        return;
    }
    let Some(x) = gutter(&parts.iter().collect::<Vec<_>>(), depth) else {
        return out.push(region(parts));
    };
    let mut both: Vec<Part> = vec![];
    let (mut left, mut right): (Vec<Part>, Vec<Part>) = (vec![], vec![]);
    let flush = |left: &mut Vec<Part>, right: &mut Vec<Part>, out: &mut Vec<Region>| {
        regions(std::mem::take(left), depth + 1, out);
        regions(std::mem::take(right), depth + 1, out);
    };
    let on_right: HashSet<usize> = parts.iter().filter(|p| p.x0 >= x).map(|p| p.row).collect();
    // They are in the order of the rows.
    for p in parts {
        let over = |p: &Part| p.x0 < x && p.x1 > x;
        // The last line of a paragraph over both can be short.
        let ends = both.last().is_some_and(|last| {
            over(last)
                && p.x1 <= x
                && !on_right.contains(&p.row)
                && same_size(last.size, p.size)
                && p.y - last.y <= 1.5 * p.size
                && !ends_sentence(&last.text)
        });
        if over(&p) || ends {
            flush(&mut left, &mut right, out);
            both.push(p);
        } else {
            if !both.is_empty() {
                out.push(region(std::mem::take(&mut both)));
            }
            if p.x1 <= x {
                left.push(p)
            } else {
                right.push(p)
            }
        }
    }
    flush(&mut left, &mut right, out);
    if !both.is_empty() {
        out.push(region(both));
    }
}

/// Each column has at least this many lines.
const COLUMN: usize = 4;
/// The places of the page that `strips` looks at.
const STEPS: usize = 1000;

/// The middle of the space between two columns, or nothing if the page has none. The lines of a column fill it, unlike the cells of a
/// table. `depth`: how often the parts were divided already.
fn gutter(parts: &[&Part], depth: usize) -> Option<f64> {
    if depth > 2 || parts.len() < 2 * COLUMN || parts.len() > 3000 {
        return None;
    }
    let from = parts.iter().map(|p| p.x0).fold(f64::INFINITY, f64::min);
    let to = parts.iter().map(|p| p.x1).fold(f64::NEG_INFINITY, f64::max);
    strips(parts, from, to).into_iter().find(|x| {
        let (left, right): (Vec<&Part>, Vec<&Part>) = parts.iter().filter(|p| p.x1 <= *x || p.x0 >= *x).partition(|p| p.x1 <= *x);
        if !beside(&left, &right) || !beside(&right, &left) {
            return false;
        }
        let (filled, also) = (fills(&left, x - from), fills(&right, to - x));
        if filled && also && !has_cells(&left) && !has_cells(&right) {
            return true;
        }
        let (text, also_text) = (runs(&left), runs(&right));
        // A side can be two columns itself. A table has columns too, but no sentences in most of them.
        if text && also_text && (filled || gutter(&left, depth + 1).is_some()) && (also || gutter(&right, depth + 1).is_some()) {
            return true;
        }
        // Running text beside a table or a chart. In a table with long texts in one column, both have the same rows.
        (filled && text && !shares_rows(&right, &left)) || (also && also_text && !shares_rows(&left, &right))
    })
}

/// The places where the fewest lines go over, the widest first.
fn strips(parts: &[&Part], from: f64, to: f64) -> Vec<f64> {
    let step = (to - from) / STEPS as f64;
    if step.is_nan() || step <= 0.0 {
        return vec![];
    }
    // How many more lines go over a place than over the one before it.
    let mut more = vec![0i32; STEPS + 2];
    for p in parts {
        let at = |x: f64| ((x - from) / step).clamp(0.0, STEPS as f64);
        let (first, end) = (at(p.x0).floor() as usize + 1, at(p.x1).ceil() as usize);
        if first < end {
            more[first] += 1;
            more[end] -= 1;
        }
    }
    let mut over = 0;
    let over: Vec<i32> = more
        .iter()
        .map(|n| {
            over += n;
            over
        })
        .collect();
    let middle = STEPS / 5..STEPS * 4 / 5;
    let least = over[middle.clone()].iter().min().copied().unwrap_or(0);
    let mut found: Vec<(usize, usize)> = vec![];
    for i in middle.filter(|i| over[*i] == least) {
        match found.last_mut() {
            Some((_, end)) if *end + 1 == i => *end = i,
            _ => found.push((i, i)),
        }
    }
    found.sort_by_key(|(a, b)| std::cmp::Reverse(b - a));
    found.into_iter().take(3).map(|(a, b)| from + (a + b) as f64 / 2.0 * step).collect()
}

/// Enough of these lines are at the height of the others.
fn beside(lines: &[&Part], others: &[&Part]) -> bool {
    let (top, bottom) = others.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), p| (a.min(p.y), b.max(p.y)));
    lines.iter().filter(|p| p.y >= top - p.size && p.y <= bottom + p.size).count() >= COLUMN
}

fn fills(lines: &[&Part], column: f64) -> bool {
    let mut widths: Vec<f64> = lines.iter().map(|p| p.x1 - p.x0).collect();
    widths.sort_by(f64::total_cmp);
    widths.len() >= COLUMN && widths[widths.len() / 2] >= 0.55 * column
}

/// Many of its rows have more than one part, as in a table.
fn has_cells(lines: &[&Part]) -> bool {
    let rows: HashSet<usize> = lines.iter().map(|p| p.row).collect();
    lines.len() * 2 > rows.len() * 3
}

/// Sentences that go over many lines, and not names or cells, which begin with a capital letter or a number.
fn runs(lines: &[&Part]) -> bool {
    lines.len() >= 2 * COLUMN && lines.iter().filter(|p| starts_low(&p.text)).count() * 5 >= lines.len() * 2
}

/// Most of these are in a row with one of the others.
fn shares_rows(lines: &[&Part], others: &[&Part]) -> bool {
    let rows: HashSet<usize> = others.iter().map(|p| p.row).collect();
    lines.iter().filter(|p| rows.contains(&p.row)).count() * 2 > lines.len()
}

fn region(parts: Vec<Part>) -> Region {
    let mut lines: Vec<Line> = vec![];
    let mut row = usize::MAX;
    for p in parts {
        if p.row == row {
            let last = lines.last_mut().unwrap();
            let gap = (p.x0 - last.x1) / p.size.max(last.size);
            // The number of a heading or of an item can be far from its text.
            let cell = gap > 1.8 && !is_label(&last.text);
            last.table |= cell;
            last.text.push(if cell { CELLS } else { ' ' });
            last.text.push_str(&p.text);
            if p.x1 - p.x0 > last.x1 - last.x0 {
                last.size = p.size;
            }
            last.x1 = p.x1;
        } else {
            row = p.row;
            lines.push(Line { x0: p.x0, x1: p.x1, y: p.y, size: p.size, text: p.text, table: false });
        }
    }
    let mut starts: BTreeMap<i64, usize> = BTreeMap::new();
    for l in &lines {
        *starts.entry(l.x0.round() as i64).or_default() += 1;
    }
    // The first of the most common ones.
    let left = starts.iter().rev().max_by_key(|(_, n)| **n).map_or(0.0, |(x, _)| *x as f64);
    let mut ends: Vec<f64> = lines.iter().map(|l| l.x1).collect();
    ends.sort_by(f64::total_cmp);
    let right = ends[(ends.len() - 1) * 19 / 20];
    Region { left, right, lines }
}

// ---------------------------------------------------------------- from lines to blocks

#[derive(Clone, Copy, PartialEq, Debug)]
enum Marker {
    Bullet,
    Number(u32),
}

/// The marker of an item at the start of a line, and the text after it. "‹" is what the PDF reader makes of the bullet of LaTeX.
fn marker(text: &str) -> Option<(Marker, &str)> {
    let (first, rest) = text.split_once([' ', CELLS])?;
    let rest = rest.trim_start();
    if rest.is_empty() {
        return None;
    }
    if matches!(
        first,
        "•" | "‹"
            | "‣"
            | "◦"
            | "▪"
            | "▫"
            | "■"
            | "□"
            | "●"
            | "○"
            | "∙"
            | "·"
            | "–"
            | "—"
            | "-"
            | "*"
            | "➢"
            | "✓"
            | "\u{f0b7}"
            | "\u{f0a7}"
            | "\u{f0d8}"
            | "\u{f0fc}"
    ) {
        return Some((Marker::Bullet, rest));
    }
    let number = first.strip_suffix(['.', ')'])?;
    let number = number.strip_prefix('(').unwrap_or(number);
    (number.len() <= 3).then(|| number.parse().ok()).flatten().map(|n| (Marker::Number(n), rest))
}

/// Such as "a)" or "(iv)". These stay as they are: a list in HTML would show other numbers.
fn has_letter_label(text: &str) -> bool {
    let Some((first, _)) = text.split_once([' ', CELLS]) else { return false };
    let Some(label) = first.strip_suffix(')') else { return false };
    let label = label.strip_prefix('(').unwrap_or(label);
    (label.len() == 1 && label.bytes().all(|b| b.is_ascii_alphabetic()))
        || (!label.is_empty() && label.len() <= 4 && label.bytes().all(|b| b"ivx".contains(&b)))
}

fn is_label(text: &str) -> bool {
    marker(&format!("{text} x")).is_some() || has_letter_label(&format!("{text} x")) || is_section_number(text)
}

/// "2", "2.1" or "2.1.".
fn is_section_number(word: &str) -> bool {
    let parts: Vec<&str> = word.trim_end_matches('.').split('.').collect();
    parts.len() <= 5 && parts.iter().all(|p| !p.is_empty() && p.len() <= 2 && p.bytes().all(|b| b.is_ascii_digit()))
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Text,
    Item(Marker),
    /// Its rank: 0 for the largest.
    Heading(usize),
    /// A page begins.
    Page(usize),
}

#[derive(Debug)]
struct Block {
    kind: Kind,
    text: String,
    lines: usize,
    size: f64,
    table: bool,
    /// There is more space above it than between two lines.
    apart: bool,
    /// Where its first line and its last line begin, and if its last line is as long as the others.
    start: f64,
    full: bool,
    /// How much of the width its first line has, and if it begins far from the margin.
    part: f64,
    middle: bool,
}

/// The last letter or mark, without quotes, brackets and raised numbers after it.
fn ends_sentence(text: &str) -> bool {
    let mut raised = false;
    for c in text.chars().rev() {
        match c {
            c if c == RAISED.1 => raised = true,
            c if c == RAISED.0 => raised = false,
            _ if raised => {}
            '"' | '\'' | '”' | '’' | '»' | ')' | ']' | ' ' => {}
            c => return matches!(c, '.' | '!' | '?' | ':' | ';' | '…' | '。' | '！' | '？'),
        }
    }
    true
}

fn starts_low(text: &str) -> bool {
    text.chars().find(|c| !matches!(c, '(' | '"' | '“' | '‘' | '\'' | '«' | '[')).is_some_and(char::is_lowercase)
}

/// Chinese and Japanese have no spaces between words, and Korean has.
fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x2E80..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF00..=0xFFEF | 0x20000..=0x3FFFF)
}

/// The words of the document that are not divided at the end of a line. They say if a hyphen there belongs to the word.
struct Words {
    whole: HashSet<String>,
    hyphened: HashSet<String>,
}

const HYPHENS: [char; 2] = ['-', '\u{2010}'];

fn plain(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase().replace(HYPHENS[1], "-")
}

impl Words {
    fn of(regions: &[Vec<Region>]) -> Self {
        let mut words = Words { whole: HashSet::new(), hyphened: HashSet::new() };
        for line in regions.iter().flatten().flat_map(|r| &r.lines) {
            let mut all = line.text.split_whitespace().peekable();
            while let Some(word) = all.next() {
                if all.peek().is_none() && word.ends_with(HYPHENS) {
                    break;
                }
                let word = plain(word);
                if word.contains('-') {
                    words.hyphened.insert(word)
                } else {
                    words.whole.insert(word)
                };
            }
        }
        words
    }

    /// `read-` and `later` are "read-later" only if the document writes it so somewhere else.
    fn keeps_hyphen(&self, before: &str, after: &str) -> bool {
        let (before, after) = (plain(before), plain(after));
        !self.whole.contains(&format!("{before}{after}")) && self.hyphened.contains(&format!("{before}-{after}"))
    }
}

/// Adds the next line of a paragraph. `pages` begin with this line. Their marks are never inside a word.
fn join(text: &mut String, line: &str, pages: &[usize], words: &Words) {
    let (first, rest) = line.split_once(' ').unwrap_or((line, ""));
    let last = text.chars().next_back().unwrap_or(' ');
    let mut before = text.chars().rev().skip(1);
    let after_letter = before.next().is_some_and(char::is_alphanumeric);
    let next = first.chars().next().unwrap_or(' ');
    let in_word = if last == '\u{ad}' {
        text.pop();
        true
    } else if HYPHENS.contains(&last) && after_letter {
        // A text can have no spaces at all.
        let word: String = text.chars().rev().take(60).take_while(|c| !c.is_whitespace()).collect::<Vec<_>>().into_iter().rev().collect();
        // "COVID-" and "19", or "Anglo-" and "Saxon".
        if next.is_lowercase() && !words.keeps_hyphen(&word, first) {
            text.pop();
        }
        true
    } else {
        (matches!(last, '–' | '—' | '/') && after_letter) || (is_cjk(last) && is_cjk(next))
    };
    let marks: String = pages.iter().map(|p| format!("{MARK}{p}{MARK}")).collect();
    if in_word && !marks.is_empty() {
        text.push_str(first);
        text.push(' ');
        text.push_str(&marks);
        text.push_str(rest);
    } else {
        if !in_word {
            text.push(' ');
        }
        text.push_str(&marks);
        text.push_str(line);
    }
}

struct Builder<'a> {
    blocks: Vec<Block>,
    /// The pages that began since the last line.
    pages: Vec<usize>,
    body: f64,
    leading: f64,
    words: &'a Words,
}

fn same_size(a: f64, b: f64) -> bool {
    (a - b).abs() <= 0.12 * a.max(b)
}

impl Builder<'_> {
    fn region(&mut self, r: &Region) {
        let wide = (r.right - r.left).max(1.0);
        let mut before: Option<&Line> = None;
        // The block that the last line went to.
        let mut open = 0;
        for line in &r.lines {
            let full = line.x1 >= r.right - 0.12 * wide;
            let target = match before {
                Some(last) if self.goes_on(r, &self.blocks[open], last, line) => Some(open),
                Some(_) => None,
                None => self.unfinished(r, line, full),
            };
            match target {
                Some(i) => {
                    let block = &mut self.blocks[i];
                    join(&mut block.text, &line.text, &std::mem::take(&mut self.pages), self.words);
                    block.lines += 1;
                    block.full = full;
                    open = i;
                }
                None => {
                    self.flush_pages();
                    let apart = before.is_none_or(|last| line.y - last.y > 1.35 * self.leading * line.size.max(last.size));
                    let found = marker(&line.text).filter(|_| line.size < 1.15 * self.body && !line.table);
                    let (kind, text) = found.map_or((Kind::Text, line.text.as_str()), |(m, rest)| (Kind::Item(m), rest));
                    self.blocks.push(Block {
                        kind,
                        text: text.to_string(),
                        lines: 1,
                        size: line.size,
                        table: line.table,
                        apart,
                        start: line.x0,
                        full,
                        part: (line.x1 - line.x0) / wide,
                        middle: line.x0 > r.left + 2.0 * line.size,
                    });
                    open = self.blocks.len() - 1;
                }
            }
            before = Some(line);
        }
    }

    fn flush_pages(&mut self) {
        for page in std::mem::take(&mut self.pages) {
            self.blocks.push(Block {
                kind: Kind::Page(page),
                text: String::new(),
                lines: 0,
                size: 0.0,
                table: false,
                apart: true,
                start: 0.0,
                full: false,
                part: 0.0,
                middle: false,
            });
        }
    }

    /// This line is in the same block as the one above it, which is in `block`.
    fn goes_on(&self, r: &Region, block: &Block, last: &Line, line: &Line) -> bool {
        let (size, wide) = (line.size, (r.right - r.left).max(1.0));
        if last.table || line.table || !same_size(last.size, size) || line.y - last.y > 1.35 * self.leading * size.max(last.size) {
            return false;
        }
        // The lines of a title are short, and often in the middle. A line from the middle to the margin is something else.
        if size >= 1.15 * self.body {
            let middles = (line.x0 + line.x1 - last.x0 - last.x1).abs() / 2.0;
            return line.x0 > last.x0 - size || middles < size;
        }
        let low = starts_low(&line.text);
        let first = line.text.split(' ').next().unwrap_or("");
        let first_width = (line.x1 - line.x0) * first.chars().count() as f64 / line.text.chars().count().max(1) as f64;
        // The first word of this line had room on the one before.
        let short = last.x1 + first_width + 0.3 * size < r.right - 0.02 * wide;
        let ended = ends_sentence(&last.text);
        match marker(&line.text) {
            Some((Marker::Bullet, _)) if !line.text.starts_with(['-', '*', '–', '—', '·']) => return false,
            Some((Marker::Number(n), _)) if block.kind == Kind::Item(Marker::Number(n.wrapping_sub(1))) => return false,
            Some((Marker::Bullet, _)) if block.kind == Kind::Item(Marker::Bullet) && (line.x0 - block.start).abs() < 0.5 * size => {
                return false
            }
            Some(_) if short || ended => return false,
            _ => {}
        }
        if has_letter_label(&line.text) && (short || ended || has_letter_label(&block.text)) {
            return false;
        }
        if let Kind::Item(_) = block.kind {
            // The lines of an item are below its text, or at least below its marker.
            return line.x0 > block.start + 0.4 * size || (!short && (line.x0 - block.start).abs() <= 0.4 * size && (low || !ended));
        }
        let indented = |l: &Line| l.x0 > r.left + 0.8 * size;
        let outside = |l: &Line| l.x0 < r.left - 0.8 * size;
        if (indented(line) && last.x0 < line.x0 - 0.5 * size) || (outside(line) && !outside(last)) {
            return false;
        }
        low || !short || (!ended && last.x1 - last.x0 > 0.55 * wide)
    }

    /// The block that goes on with the first line of a column or a page. Footnotes can be between the two.
    fn unfinished(&self, r: &Region, line: &Line, full: bool) -> Option<usize> {
        if line.table || line.size >= 1.15 * self.body || marker(&line.text).is_some() || has_letter_label(&line.text) {
            return None;
        }
        for (i, block) in self.blocks.iter().enumerate().rev().take(6) {
            if !matches!(block.kind, Kind::Text | Kind::Item(_)) || block.table {
                return None;
            }
            if same_size(block.size, line.size) {
                let hyphen = block.text.ends_with(HYPHENS) || block.text.ends_with('\u{ad}');
                let on = !ends_sentence(&block.text)
                    && (hyphen || starts_low(&line.text) || (block.full && full && block.lines > 1 && line.x0 <= r.left + 0.5 * line.size));
                return on.then_some(i);
            }
            if block.size > line.size {
                return None;
            }
        }
        None
    }
}

/// How far the lines of the body are apart, as a multiple of the size.
fn leading(pages: &[Vec<Region>], body: f64) -> f64 {
    let mut steps: Vec<f64> = pages
        .iter()
        .flatten()
        .flat_map(|r| r.lines.windows(2))
        .filter(|w| same_size(w[0].size, body) && same_size(w[1].size, body))
        .map(|w| (w[1].y - w[0].y) / body)
        .filter(|step| (0.8..3.0).contains(step))
        .collect();
    steps.sort_by(f64::total_cmp);
    // The smaller half: a list with one line in each paragraph has many wide steps. A few lines do not say that all are far apart.
    let step = steps.get(steps.len() * 2 / 5).copied().unwrap_or(1.2);
    if steps.len() < 8 {
        step.min(1.3)
    } else {
        step
    }
}

// ---------------------------------------------------------------- headings and lists

fn is_title_case(text: &str) -> bool {
    let mut words = text.split_whitespace().peekable();
    if words.peek().is_some_and(|w| is_section_number(w)) {
        words.next();
        return words.next().and_then(|w| w.chars().next()).is_some_and(char::is_uppercase);
    }
    let words: Vec<&str> = words.collect();
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let first = words.first().and_then(|w| w.chars().next()).is_some_and(char::is_uppercase);
    let long: Vec<&&str> = words.iter().filter(|w| w.chars().count() > 3).collect();
    letters >= 4 && first && !long.is_empty() && long.iter().all(|w| w.chars().find(|c| c.is_alphabetic()).is_none_or(char::is_uppercase))
}

fn find_headings(blocks: &mut [Block], body: f64) {
    let letters = |b: &Block| b.text.chars().filter(|c| c.is_alphabetic()).count();
    let large = |b: &Block| {
        b.kind == Kind::Text && !b.table && b.size >= 1.15 * body && b.lines <= 3 && b.text.chars().count() <= 200 && letters(b) >= 2
    };
    let size = |b: &Block| (b.size * 2.0).round() as i64;
    let mut sizes: Vec<i64> = blocks.iter().filter(|b| large(b)).map(size).collect();
    sizes.sort_by(|a, b| b.cmp(a));
    sizes.dedup();
    sizes.truncate(3);
    // In the size of the text: a short line with space around it, before a paragraph.
    let small: Vec<usize> = (0..blocks.len())
        .filter(|&i| {
            let b = &blocks[i];
            let next = blocks[i + 1..].iter().find(|b| !matches!(b.kind, Kind::Page(_)));
            b.kind == Kind::Text
                && !b.table
                && b.lines == 1
                && b.apart
                && b.part < 0.75
                && same_size(b.size, body)
                && b.text.chars().count() <= 80
                && !b.text.ends_with(['.', ',', ';', ':', '!', '?'])
                && is_title_case(&b.text)
                && next.is_some_and(|n| n.kind == Kind::Text && !n.table && n.apart && n.lines >= 2 && same_size(n.size, body))
        })
        .collect();
    let lowest = if sizes.is_empty() { 1 } else { 2 };
    for b in blocks.iter_mut() {
        if large(b) {
            b.kind = Kind::Heading(sizes.iter().position(|s| *s == size(b)).unwrap_or(2));
        }
    }
    // Below the title are the authors and the date, often in the middle and larger than the text.
    if let Some(title) = blocks.iter().take(8).position(|b| b.kind == Kind::Heading(0)) {
        for b in blocks[title + 1..].iter_mut().take_while(|b| matches!(b.kind, Kind::Heading(_))) {
            if b.middle && b.kind != Kind::Heading(0) && !b.text.split(' ').next().is_some_and(is_section_number) {
                b.kind = Kind::Text;
            }
        }
    }
    for i in small {
        blocks[i].kind = Kind::Heading(lowest);
    }
}

/// A number alone is no list, such as "1. Introduction" or the first line of a legal text.
fn check_lists(blocks: &mut [Block]) {
    let items: Vec<(usize, Kind)> =
        blocks.iter().enumerate().filter(|(_, b)| !matches!(b.kind, Kind::Page(_))).map(|(i, b)| (i, b.kind)).collect();
    for (at, (i, kind)) in items.iter().enumerate() {
        let Kind::Item(Marker::Number(n)) = *kind else { continue };
        // A footnote can be between two items, at the end of a page.
        let has = |items: &[(usize, Kind)], m: u32| items.iter().any(|(_, k)| *k == Kind::Item(Marker::Number(m)));
        if !has(&items[at + 1..items.len().min(at + 4)], n + 1) && !(n > 0 && has(&items[at.saturating_sub(3)..at], n - 1)) {
            blocks[*i].kind = Kind::Text;
            blocks[*i].text = format!("{n}. {}", blocks[*i].text);
        }
    }
}

// ---------------------------------------------------------------- HTML

#[derive(Debug, PartialEq)]
pub struct Reflowed {
    pub html: String,
    /// The text went on after the limit.
    pub truncated: bool,
}

/// What the marks of the pages say.
struct Marks<'a> {
    heights: &'a [u32],
    /// The pages without text.
    empty: &'a [bool],
}

impl Marks<'_> {
    fn html(&self, page: usize, last: bool) -> String {
        let height = self.heights.get(page - 1).filter(|h| **h > 0).map(|h| format!(" data-height=\"{h}\"")).unwrap_or_default();
        let empty = if !last && self.empty.get(page - 1) == Some(&true) { " data-empty=\"1\"" } else { "" };
        let last = if last { " data-last=\"1\"" } else { "" };
        format!("<span data-page=\"{page}\"{height}{empty}{last}></span>")
    }
}

fn html_of(text: &str, pages: &Marks) -> String {
    let mut out = String::with_capacity(text.len() + 16);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            MARK => {
                let page: String = chars.by_ref().take_while(|c| *c != MARK).collect();
                out.push_str(&page.parse().map(|p| pages.html(p, false)).unwrap_or_default());
            }
            c if c == RAISED.0 => out.push_str("<sup>"),
            c if c == RAISED.1 => out.push_str("</sup>"),
            c => out.push(c),
        }
    }
    out
}

/// The beginning of a text whose HTML has at most `max` bytes, up to the end of a sentence if there is one in its second half, or of a word.
fn shorten<'a>(text: &'a str, pages: &Marks, max: usize) -> &'a str {
    let mut size = 0;
    let (mut word, mut sentence) = (0, 0);
    // Not inside of a mark, and not in a raised number.
    let (mut mark, mut raised) = (false, false);
    let mut before = ' ';
    for (at, c) in text.char_indices() {
        if c.is_whitespace() && !mark && !raised && !before.is_whitespace() {
            word = at;
            if ends_sentence(&text[..at]) {
                sentence = at;
            }
        }
        size += match c {
            MARK => {
                mark = !mark;
                // More than any mark has.
                if mark {
                    pages.html(1, false).len() + 60
                } else {
                    0
                }
            }
            '&' | '<' | '>' => 5,
            c if c == RAISED.0 || c == RAISED.1 => {
                raised = c == RAISED.0;
                6
            }
            // `&nbsp;` after the sanitizer.
            '\u{a0}' => 6,
            c => c.len_utf8(),
        };
        if size > max {
            // Without any space, such as in Chinese, it ends where it has to.
            let end = if word > 0 || mark || raised { word } else { at };
            return &text[..if sentence > end / 2 { sentence } else { end }];
        }
        before = c;
    }
    text
}

fn write_html(blocks: &[Block], pages: &Marks, max: usize) -> Reflowed {
    let mut html = String::new();
    // The list that is open, and the number of its next item.
    let mut list: Option<(&str, u32)> = None;
    let mut marks = String::new();
    let mut truncated = false;
    for block in blocks {
        if let Kind::Page(page) = block.kind {
            // In a list it goes in the next item.
            marks.push_str(&pages.html(page, false));
            continue;
        }
        let mut text = html_of(&block.text, pages);
        // With room for the tags, and for the last mark.
        let full = html.len() + marks.len() + text.len() + 200 > max;
        if full {
            text = html_of(shorten(&block.text, pages, max.saturating_sub(html.len() + marks.len() + 200)), pages);
            if text.is_empty() {
                truncated = true;
                break;
            }
        }
        let wanted = match block.kind {
            Kind::Item(Marker::Bullet) => Some(("ul", 0)),
            Kind::Item(Marker::Number(n)) => Some(("ol", n)),
            _ => None,
        };
        if list.is_some() && list != wanted {
            let _ = write!(html, "</{}>\n", list.take().unwrap().0);
        }
        if let Some((tag, n)) = wanted {
            if list.is_none() {
                html.push_str(&std::mem::take(&mut marks));
                let _ = if n > 1 { write!(html, "<{tag} start=\"{n}\">") } else { write!(html, "<{tag}>") };
            }
            let _ = write!(html, "<li>{}{text}</li>", std::mem::take(&mut marks));
            list = Some((tag, if tag == "ol" { n + 1 } else { 0 }));
        } else {
            let tag = match block.kind {
                Kind::Heading(rank) => ["h2", "h3", "h4"][rank.min(2)],
                _ => "p",
            };
            let _ = write!(html, "{}<{tag}>{text}</{tag}>\n", std::mem::take(&mut marks));
        }
        truncated = full;
        if full {
            break;
        }
    }
    if let Some((tag, _)) = list {
        let _ = write!(html, "</{tag}>\n");
    }
    // The pages after the end of a text that is cut have no mark of their own, only the last one.
    html.push_str(&if truncated { pages.html(pages.empty.len(), true) } else { marks });
    Reflowed { html, truncated }
}

/// The rows of each page, in parts.
fn rows_of(pages: Vec<Vec<Piece>>) -> Vec<Vec<Vec<Part>>> {
    pages.into_iter().map(|p| rows(p).into_iter().enumerate().map(|(i, row)| parts(row, i)).collect()).collect()
}

/// The size that most of the characters have.
fn body_size(pages: &[Vec<Vec<Part>>]) -> Option<f64> {
    let mut sizes: BTreeMap<i64, usize> = BTreeMap::new();
    for part in pages.iter().flatten().flatten() {
        *sizes.entry((part.size * 2.0).round() as i64).or_default() += part.text.chars().count();
    }
    sizes.iter().max_by_key(|(_, n)| **n).map(|(size, _)| (*size as f64 / 2.0).max(0.5))
}

/// The HTML of a PDF, with at most `max` bytes, or nothing if it has no text. `heights` has the height of each page in points. `cut`:
/// the PDF has more text than `pages`.
pub fn reflow(pages: Vec<Vec<Piece>>, heights: &[u32], cut: bool, max: usize) -> Option<Reflowed> {
    let mut pages = rows_of(pages);
    let body = body_size(&pages)?;
    drop_running(&mut pages, body);
    let pages: Vec<Vec<Region>> = pages
        .into_iter()
        .map(|rows| {
            let mut out = vec![];
            regions(rows.into_iter().flatten().collect(), 0, &mut out);
            out
        })
        .collect();
    let mut empty: Vec<bool> =
        pages.iter().map(|p| !p.iter().flat_map(|r| &r.lines).any(|l| l.text.chars().any(char::is_alphanumeric))).collect();
    if empty.iter().all(|e| *e) {
        return None;
    }
    if cut {
        // Where the reading stopped, nobody knows if the pages are empty.
        let end = empty.iter().rposition(|e| !*e).unwrap_or(0) + 1;
        empty[end..].fill(false);
    }
    let words = Words::of(&pages);
    let mut builder = Builder { blocks: vec![], pages: vec![], body, leading: leading(&pages, body), words: &words };
    for (i, regions) in pages.iter().enumerate() {
        builder.pages.push(i + 1);
        for r in regions {
            builder.region(r);
        }
    }
    builder.flush_pages();
    let mut blocks = builder.blocks;
    check_lists(&mut blocks);
    find_headings(&mut blocks, body);
    let marks = Marks { heights, empty: &empty };
    let mut made = write_html(&blocks, &marks, max);
    if cut && !made.truncated {
        // The pages after the last text are not empty, they were not read.
        while made.html.ends_with("></span>") {
            let at = made.html.rfind("<span").unwrap_or(0);
            made.html.truncate(at);
        }
        made.html.push_str(&marks.html(empty.len(), true));
        made.truncated = true;
    }
    Some(made)
}

#[cfg(test)]
#[path = "reflow_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "reflow_measure.rs"]
mod measure;
