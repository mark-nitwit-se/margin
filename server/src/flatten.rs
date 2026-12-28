//! Makes the content of each page of a PDF one plain stream of text, before pdf-extract reads it.
//!
//! pdf-extract loses the place of some characters:
//! - A page can draw a form, which has its own fonts and its own place. The reader ignores the place. It also knows a font only by its
//!   name on the page, and the "F1" of a form can be another font than the "F1" of the page. Then characters have no width, and all that
//!   follows on the line is in the wrong place.
//! - It takes the widths of a Type 3 font as thousandths. Such a font says itself what its unit is.
//! - It does not know the operators `'` and `"`, which show a line of text.
//!
//! So the forms go into the stream of their page, each font gets a name of its own, and only what places text stays.
//!
//! A PDF decides how much work this is, so all of it has a limit (`Budget`). A page is changed as a whole or not at all: one that cannot
//! be read here, or that comes after the end of a budget, stays as it was, and pdf-extract reads it as it did before. There is one
//! exception. A page whose forms draw more than any real page has would stop pdf-extract too, and with it the text of all other pages.
//! It keeps its own text, loses its forms, and counts as failed.

use flate2::read::{DeflateDecoder, ZlibDecoder};
use pdf_extract::content::{Content, Operation};
use pdf_extract::{Dictionary, Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Forms inside of forms. More is a circle, or made to take time.
const DEEPEST: usize = 12;
/// What the entry of a font takes in the resources of a page, in bytes.
const FONT_ENTRY: usize = 150;

/// How much work one PDF can be. Sizes are in bytes.
pub struct Budget {
    /// One stream after it is unpacked. The operators of a stream take many times its size while they are read.
    stream: usize,
    /// All streams that are read, each time that this happens.
    read: usize,
    /// The new content of one page.
    page: usize,
    /// The new content of all pages. They are in memory at the same time.
    kept: usize,
    /// The operators of forms that stay in memory, because another page can draw the form too.
    forms: usize,
    /// The operators of one page, with those of its forms each time that they are drawn.
    steps: usize,
    time: Duration,
}

const BUDGET: Budget = Budget {
    stream: 16 << 20,
    read: 512 << 20,
    page: 8 << 20,
    kept: 128 << 20,
    forms: 64 << 20,
    steps: 10_000_000,
    time: Duration::from_secs(15),
};

/// Why a page is not done.
#[derive(Debug, PartialEq)]
enum Stop {
    /// This page stays as it was.
    Page,
    /// The forms of this page draw too much.
    Forms,
    /// This page and those after it stay as they were.
    All,
}

/// A font that the stream chose.
#[derive(Clone, Copy, PartialEq)]
struct Chosen {
    /// Its place in `Flat::fonts`.
    font: usize,
    size: f32,
    /// By how much the size is larger than the stream says.
    scale: f64,
}

/// What `q` keeps and `Q` brings back.
type State = Option<Chosen>;

struct Page {
    id: ObjectId,
    content: Vec<u8>,
    fonts: BTreeSet<usize>,
}

struct Flat<'a> {
    doc: &'a Document,
    budget: &'a Budget,
    start: Instant,
    /// What was read, and what the pages before this one keep.
    read: usize,
    kept: usize,
    /// The operators of the forms by their id, and the size of all of them.
    forms: BTreeMap<ObjectId, Rc<Vec<Operation>>>,
    forms_size: usize,
    /// All fonts, with their scale, and where each one is by the place of its dictionary, because not every font has a number.
    fonts: Vec<(&'a Object, f64)>,
    known: BTreeMap<*const Dictionary, usize>,
    // What follows is about one page.
    out: Vec<u8>,
    used: BTreeSet<usize>,
    steps: usize,
    /// The forms that the current stream is in.
    inside: Vec<ObjectId>,
    without_forms: bool,
    /// There is text that cannot be read.
    lost: bool,
}

/// Returns the pages with text that is lost here: it has no font, or is in a form that cannot be read.
pub fn flatten(doc: &mut Document) -> BTreeSet<ObjectId> {
    flatten_within(doc, &BUDGET).0
}

/// The same with another budget. Also returns how many bytes were read and kept.
fn flatten_within(doc: &mut Document, budget: &Budget) -> (BTreeSet<ObjectId>, usize, usize) {
    let mut flat = Flat {
        doc,
        budget,
        start: Instant::now(),
        read: 0,
        kept: 0,
        forms: BTreeMap::new(),
        forms_size: 0,
        fonts: vec![],
        known: BTreeMap::new(),
        out: vec![],
        used: BTreeSet::new(),
        steps: 0,
        inside: vec![],
        without_forms: false,
        lost: false,
    };
    let (mut done, mut lost, mut seen) = (vec![], BTreeSet::new(), BTreeSet::new());
    // The document changes only after this, so that a place in it means the same thing until the end.
    for id in doc.page_iter() {
        // A page can be in the document twice.
        if !seen.insert(id) {
            continue;
        }
        let mut made = flat.page(id, false);
        if made == Err(Stop::Forms) {
            made = flat.page(id, true);
            flat.lost = true;
        }
        match made {
            Ok(()) => {
                let page = Page { id, content: std::mem::take(&mut flat.out), fonts: std::mem::take(&mut flat.used) };
                flat.kept += page.content.len() + page.fonts.len() * FONT_ENTRY;
                done.push(page);
                if flat.lost {
                    lost.insert(id);
                }
            }
            Err(Stop::All) => break,
            Err(_) => {}
        }
    }
    let (read, kept) = (flat.read, flat.kept);
    let fonts: BTreeMap<usize, Object> = done
        .iter()
        .flat_map(|p| &p.fonts)
        .map(|n| (*n, flat.fonts[*n].0))
        .collect::<BTreeMap<_, _>>()
        .into_iter()
        .map(|(n, o)| (n, o.clone()))
        .collect();
    drop(flat);

    // Each font as an object of its own, so that the repairs of the fonts find it.
    let fonts: BTreeMap<usize, ObjectId> = fonts
        .into_iter()
        .map(|(n, font)| match font {
            Object::Reference(id) => (n, id),
            font => (n, doc.add_object(font)),
        })
        .collect();
    for page in done {
        let mut names = Dictionary::new();
        for n in &page.fonts {
            names.set(format!("F{n}"), Object::Reference(fonts[n]));
        }
        let content = doc.add_object(Stream::new(Dictionary::new(), page.content));
        if let Ok(page) = doc.get_dictionary_mut(page.id) {
            let mut resources = Dictionary::new();
            resources.set("Font", names);
            page.set("Resources", resources);
            page.set("Contents", content);
        }
    }
    (lost, read, kept)
}

/// What the page says, or the page tree above it. A tree can be a circle.
fn resources_of(doc: &Document, page: ObjectId) -> Option<&Dictionary> {
    let mut dict = doc.get_dictionary(page).ok()?;
    for _ in 0..50 {
        if let Ok(found) = dict.get_deref(b"Resources", doc) {
            return found.as_dict().ok();
        }
        dict = dict.get_deref(b"Parent", doc).ok()?.as_dict().ok()?;
    }
    None
}

/// A number that pdf-extract can calculate with.
fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(n) => Some(*n as f64),
        Object::Real(n) => Some(*n as f64).filter(|n| n.is_finite()),
        _ => None,
    }
}

/// The numbers in a list, at most 256: no list that is read here has more that count.
fn numbers(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<Vec<f64>> {
    let list = dict.get_deref(key, doc).ok()?.as_array().ok()?;
    list.iter().take(256).map(|o| number(doc.dereference(o).ok()?.1)).collect()
}

/// The content of a stream, or nothing if it is larger than `most`. What cannot be unpacked is taken as it is, as pdf-extract does it.
fn unpack(stream: &Stream, most: usize) -> Option<Vec<u8>> {
    let as_it_is = || (stream.content.len() <= most).then(|| stream.content.clone());
    let Ok(filters) = stream.filters() else { return as_it_is() };
    let mut data = as_it_is()?;
    // One after the other, because each can make its input a thousand times larger.
    for filter in filters {
        let fits = match filter {
            b"FlateDecode" => {
                let size = |from: &mut dyn Read| std::io::copy(&mut from.take(most as u64 + 1), &mut std::io::sink());
                let mut all = ZlibDecoder::new(data.as_slice());
                let failed = size(&mut all).is_err();
                // After an error, what came before it counts, or the data without its header.
                let raw = if failed && data.len() > 2 { size(&mut DeflateDecoder::new(&data[2..])).unwrap_or(0) } else { 0 };
                all.total_out().max(raw) <= most as u64
            }
            // Nothing tells the size before, and real content with this old filter is small.
            b"LZWDecode" => data.len() <= most / 64,
            _ => data.len() <= most / 4,
        };
        if !fits {
            return None;
        }
        let mut dict = Dictionary::new();
        dict.set("Filter", Object::Name(filter.to_vec()));
        if let Ok(params) = stream.dict.get(b"DecodeParms") {
            dict.set("DecodeParms", params.clone());
        }
        match Stream::new(dict, data).decompressed_content() {
            Ok(unpacked) => data = unpacked,
            Err(_) => return as_it_is(),
        }
    }
    (data.len() <= most).then_some(data)
}

/// The operators of a stream that place text. Nothing if it cannot be read.
fn operators(content: &[u8]) -> Option<Vec<Operation>> {
    // The parser panics on an image in the stream that does not say its colours.
    let read = |content: &[u8]| catch_unwind(AssertUnwindSafe(|| Content::decode(content))).ok()?.ok();
    let mut all = read(content).or_else(|| read(&without_images(content)))?.operations;
    all.retain(|op| {
        matches!(
            op.operator.as_str(),
            "q" | "Q"
                | "cm"
                | "BT"
                | "ET"
                | "T*"
                | "Tm"
                | "Td"
                | "TD"
                | "Tc"
                | "Tw"
                | "Tz"
                | "TL"
                | "Ts"
                | "Tf"
                | "Tj"
                | "TJ"
                | "'"
                | "\""
                | "Do"
        )
    });
    all.shrink_to_fit();
    Some(all)
}

/// Leaves out the images that are in the stream itself, from `BI` to `EI`.
fn without_images(content: &[u8]) -> Vec<u8> {
    let space = |i: usize| content.get(i).is_none_or(|b| b.is_ascii_whitespace() || *b == 0);
    let mut out = vec![];
    let mut i = 0;
    while i < content.len() {
        let start = i;
        match content[i] {
            b'%' => i += content[i..].iter().position(|b| matches!(b, b'\n' | b'\r')).unwrap_or(content.len() - i),
            b'(' => {
                let mut open = 0;
                while i < content.len() {
                    match content[i] {
                        b'\\' => i += 1,
                        b'(' => open += 1,
                        b')' => open -= 1,
                        _ => {}
                    }
                    i += 1;
                    if open == 0 {
                        break;
                    }
                }
                i = i.min(content.len());
            }
            b'B' if content[i..].starts_with(b"BI") && (i == 0 || space(i - 1)) && (space(i + 2) || content[i + 2] == b'/') => {
                let end = (i + 2..content.len()).find(|e| space(*e) && content[e + 1..].starts_with(b"EI") && space(e + 3));
                i = end.map_or(content.len(), |e| e + 3);
                continue;
            }
            _ => i += 1,
        }
        out.extend(&content[start..i]);
    }
    out
}

/// About what an operator takes in memory.
fn size_of(op: &Operation) -> usize {
    let one = std::mem::size_of::<Object>();
    let of = |o: &Object| match o {
        Object::String(s, _) => one + s.len(),
        Object::Name(n) => one + n.len(),
        _ => one,
    };
    let all = op.operands.iter().map(|o| if let Object::Array(list) = o { one + list.iter().map(of).sum::<usize>() } else { of(o) });
    std::mem::size_of::<Operation>() + 16 + all.sum::<usize>()
}

impl<'a> Flat<'a> {
    /// Makes the content of a page in `out`. Whatever goes wrong, the page itself is not changed.
    fn page(&mut self, id: ObjectId, without_forms: bool) -> Result<(), Stop> {
        self.out = vec![];
        self.used.clear();
        self.steps = 0;
        self.inside.clear();
        self.without_forms = without_forms;
        self.lost = false;
        catch_unwind(AssertUnwindSafe(|| {
            let doc = self.doc;
            let mut content = vec![];
            for stream in doc.get_page_contents(id) {
                let Ok(stream) = doc.get_object(stream).and_then(Object::as_stream) else { continue };
                content.extend(self.unpacked(stream, self.budget.stream.saturating_sub(content.len()))?);
                content.push(b'\n');
            }
            let all = operators(&content).ok_or(Stop::Page)?;
            drop(content);
            self.stream(&all, resources_of(doc, id), None)
        }))
        .unwrap_or(Err(Stop::Page))
    }

    fn unpacked(&mut self, stream: &Stream, most: usize) -> Result<Vec<u8>, Stop> {
        self.check_time()?;
        let left = self.budget.read.saturating_sub(self.read);
        let Some(content) = unpack(stream, most.min(left)) else { return Err(if left < most { Stop::All } else { Stop::Page }) };
        // An empty stream is work too.
        self.read += content.len() + 100;
        Ok(content)
    }

    fn check_time(&self) -> Result<(), Stop> {
        if self.start.elapsed() > self.budget.time {
            Err(Stop::All)
        } else {
            Ok(())
        }
    }

    /// There is too much on this page.
    fn too_much(&self) -> Stop {
        if self.inside.is_empty() {
            Stop::Page
        } else {
            Stop::Forms
        }
    }

    /// So many bytes are about to be written.
    fn room(&self, bytes: usize) -> Result<(), Stop> {
        if self.out.len() + bytes > self.budget.page {
            return Err(self.too_much());
        }
        if self.kept + self.used.len() * FONT_ENTRY + self.out.len() + bytes > self.budget.kept {
            return Err(Stop::All);
        }
        Ok(())
    }

    fn put(&mut self, text: &str) -> Result<(), Stop> {
        self.room(text.len() + 1)?;
        self.out.extend(text.bytes());
        self.out.push(b' ');
        Ok(())
    }

    /// Writes an operator that has only numbers. Nothing if one of them is too large to calculate with.
    fn put_numbers(&mut self, numbers: &[f64], operator: &str) -> Result<(), Stop> {
        if numbers.iter().all(|n| (*n as f32).is_finite()) {
            for n in numbers {
                self.put(&written(*n))?;
            }
            self.put(operator)?;
        }
        Ok(())
    }

    /// In hexadecimal form nothing in the text needs a mark, however long it is.
    fn put_text(&mut self, text: &[u8]) -> Result<(), Stop> {
        const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
        self.room(2 * text.len() + 2)?;
        self.out.push(b'<');
        self.out.extend(text.iter().flat_map(|b| [DIGITS[(b >> 4) as usize], DIGITS[(b & 15) as usize]]));
        self.out.push(b'>');
        Ok(())
    }

    fn put_font(&mut self, chosen: Chosen) -> Result<(), Stop> {
        self.used.insert(chosen.font);
        self.put(&format!("/F{} {} Tf", chosen.font, written(chosen.size as f64)))
    }

    /// Adds the text of a stream.
    fn stream(&mut self, all: &[Operation], resources: Option<&'a Dictionary>, mut state: State) -> Result<(), Stop> {
        let mut saved: Vec<State> = vec![];
        let mut in_text = false;
        // The forms that are drawn between `BT` and `ET`. They come after it, because their own text would change where the text goes on.
        let mut waiting: Vec<(&[u8], State)> = vec![];
        for op in all {
            self.steps += 1;
            if self.steps > self.budget.steps {
                return Err(self.too_much());
            }
            if self.steps.is_multiple_of(256) {
                self.check_time()?;
            }
            let name = op.operator.as_str();
            match name {
                "q" => {
                    saved.push(state);
                    self.put("q")?;
                }
                "Q" => {
                    // One too many must not end the state of what is around a form.
                    if let Some(before) = saved.pop() {
                        state = before;
                        self.put("Q")?;
                    }
                }
                "BT" => {
                    in_text = true;
                    self.put("BT")?;
                }
                "ET" => {
                    in_text = false;
                    self.put("ET")?;
                    self.waiting(&mut waiting, resources)?;
                }
                "T*" => self.put("T*")?,
                "cm" | "Tm" | "Td" | "TD" | "Tc" | "Tw" | "Tz" | "TL" | "Ts" => {
                    let count = match name {
                        "cm" | "Tm" => 6,
                        "Td" | "TD" => 2,
                        _ => 1,
                    };
                    if let Some(numbers) =
                        Some(&op.operands).filter(|o| o.len() == count).and_then(|o| o.iter().map(number).collect::<Option<Vec<f64>>>())
                    {
                        self.put_numbers(&numbers, name)?;
                    }
                }
                "Tf" => {
                    let [name, size] = op.operands.as_slice() else { continue };
                    let (Ok(name), Some(size)) = (name.as_name(), number(size)) else { continue };
                    state = self.font(resources, name, size);
                    if let Some(chosen) = state {
                        self.put_font(chosen)?;
                    }
                }
                "Do" => {
                    let Some(name) = op.operands.first().and_then(|o| o.as_name().ok()) else { continue };
                    if in_text {
                        waiting.push((name, state));
                    } else {
                        self.form(resources, name, state, false)?;
                    }
                }
                _ => self.show(op, state)?,
            }
        }
        if in_text {
            self.put("ET")?;
            self.waiting(&mut waiting, resources)?;
        }
        for _ in saved {
            self.put("Q")?;
        }
        Ok(())
    }

    fn waiting(&mut self, forms: &mut Vec<(&[u8], State)>, resources: Option<&'a Dictionary>) -> Result<(), Stop> {
        for (name, state) in forms.drain(..) {
            self.form(resources, name, state, true)?;
        }
        Ok(())
    }

    fn font(&mut self, resources: Option<&'a Dictionary>, name: &[u8], size: f64) -> State {
        let doc = self.doc;
        let object = resources?.get_deref(b"Font", doc).ok()?.as_dict().ok()?.get(name).ok()?;
        let dict = doc.dereference(object).ok()?.1.as_dict().ok()?;
        let fonts = &mut self.fonts;
        let font = *self.known.entry(dict).or_insert_with(|| {
            fonts.push((object, type3_size(doc, dict).unwrap_or(1.0)));
            fonts.len() - 1
        });
        let scale = self.fonts[font].1;
        let size = (size * scale) as f32;
        size.is_finite().then_some(Chosen { font, size, scale })
    }

    fn show(&mut self, op: &Operation, state: State) -> Result<(), Stop> {
        let text = match (op.operator.as_str(), op.operands.as_slice()) {
            ("'", [text]) => {
                self.put("T*")?;
                text
            }
            ("\"", [words, letters, text]) => {
                let (Some(words), Some(letters)) = (number(words), number(letters)) else { return Ok(()) };
                self.put_numbers(&[words], "Tw")?;
                self.put_numbers(&[letters], "Tc")?;
                self.put("T*")?;
                text
            }
            ("Tj" | "TJ", [.., text]) => text,
            _ => return Ok(()),
        };
        let parts = match text {
            Object::Array(list) => list.as_slice(),
            text => std::slice::from_ref(text),
        };
        // Without a font there is nothing to read, and pdf-extract panics.
        let Some(chosen) = state else {
            self.lost |= parts.iter().any(|o| o.as_str().is_ok_and(|s| !s.is_empty()));
            return Ok(());
        };
        self.put("[")?;
        for part in parts {
            if let Object::String(text, _) = part {
                self.put_text(text)?;
            } else if let Some(n) = number(part).map(|n| n / chosen.scale).filter(|n| (*n as f32).is_finite()) {
                // These are thousandths of the size.
                self.put(&written(n))?;
            }
        }
        self.put("]TJ")
    }

    /// Draws a form. `font_again` if the stream can have chosen another font since then.
    fn form(&mut self, resources: Option<&'a Dictionary>, name: &[u8], state: State, font_again: bool) -> Result<(), Stop> {
        let doc = self.doc;
        let find = || {
            let id = resources?.get_deref(b"XObject", doc).ok()?.as_dict().ok()?.get(name).ok()?.as_reference().ok()?;
            Some((id, doc.get_object(id).ok()?.as_stream().ok()?))
        };
        let Some((id, form)) = find() else { return Ok(()) };
        let is_form = form.dict.get_deref(b"Subtype", doc).and_then(Object::as_name).is_ok_and(|n| n == b"Form");
        if !is_form || self.without_forms || self.inside.len() >= DEEPEST || self.inside.contains(&id) {
            return Ok(());
        }
        let Some(all) = self.form_operators(id, form)? else {
            self.lost = true;
            return Ok(());
        };
        self.inside.push(id);
        self.put("q")?;
        if let Some(matrix) = numbers(doc, &form.dict, b"Matrix").filter(|m| m.len() == 6) {
            self.put_numbers(&matrix, "cm")?;
        }
        if let Some(chosen) = state.filter(|_| font_again) {
            self.put_font(chosen)?;
        }
        let own = form.dict.get_deref(b"Resources", doc).and_then(Object::as_dict).ok();
        self.stream(&all, own.or(resources), state)?;
        self.inside.pop();
        self.put("Q")
    }

    /// Unpacks and reads a form once, however often it is drawn, if all forms together are not too large for that.
    fn form_operators(&mut self, id: ObjectId, form: &Stream) -> Result<Option<Rc<Vec<Operation>>>, Stop> {
        if let Some(all) = self.forms.get(&id) {
            return Ok(Some(all.clone()));
        }
        let content = self.unpacked(form, self.budget.stream)?;
        let Some(all) = operators(&content).map(Rc::new) else { return Ok(None) };
        let size = 100 + all.iter().map(size_of).sum::<usize>();
        if self.forms_size + size <= self.budget.forms {
            self.forms_size += size;
            self.forms.insert(id, all.clone());
        }
        Ok(Some(all))
    }
}

/// A number as a PDF has it: without an exponent, and with a point if it is too long for a whole number.
fn written(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    let n = n as f32;
    if n.fract() == 0.0 {
        format!("{n:.1}")
    } else {
        format!("{n}")
    }
}

/// How large a character of a Type 3 font is, as a multiple of the size that the stream gives, or nothing for another font. Most have a
/// unit of a thousandth or of the whole size, and then this is 1. The fonts of old TeX programs have the dots of a printer as their
/// unit, and a size of 1.
pub fn type3_size(doc: &Document, font: &Dictionary) -> Option<f64> {
    let unit = type3_unit(doc, font)?;
    let widths: Vec<f64> = numbers(doc, font, b"Widths").unwrap_or_default().into_iter().map(f64::abs).filter(|w| *w > 0.0).collect();
    if widths.is_empty() {
        return Some(1.0);
    }
    let width = widths.iter().sum::<f64>() / widths.len() as f64 * unit;
    if !width.is_finite() || (0.15..=1.5).contains(&width) {
        return Some(1.0);
    }
    // From the lowest to the highest point of its characters is about the size.
    let tall = numbers(doc, font, b"FontBBox").filter(|b| b.len() == 4).map_or(0.0, |b| (b[3] - b[1]).abs() * unit);
    let size = if tall > width && tall < 5.0 * width { tall } else { 2.0 * width };
    Some(size.clamp(1e-4, 1e4))
}

/// The unit of the widths of a Type 3 font, as a part of the size.
pub fn type3_unit(doc: &Document, font: &Dictionary) -> Option<f64> {
    if font.get_deref(b"Subtype", doc).ok()?.as_name().ok()? != b"Type3" {
        return None;
    }
    let matrix = numbers(doc, font, b"FontMatrix").filter(|m| m.len() == 6);
    Some(matrix.map(|m| m[0].hypot(m[1])).filter(|unit| *unit > 0.0 && unit.is_finite()).unwrap_or(0.001))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::tests::{font_with, pdf, stream, HELVETICA};

    const TEXT: &str = "BT /F0 10 Tf 50 700 Td (text) Tj ET";

    fn load(pages: &[&str], more: &[&str]) -> Document {
        Document::load_mem(&pdf(&[HELVETICA], pages, more)).unwrap()
    }

    fn form(entries: &str, content: &str) -> String {
        stream(&format!("/Type /XObject /Subtype /Form /BBox [0 0 1 1] {entries}"), content)
    }

    /// What the pages say after this, how many pages lost text, and what was read and kept. It must be fast and stay in the budget.
    fn within(mut doc: Document, budget: &Budget) -> (Vec<String>, usize, usize, usize) {
        let start = Instant::now();
        let (lost, read, kept) = flatten_within(&mut doc, budget);
        // Two seconds in a release build. Tests run slower, and next to each other.
        assert!(start.elapsed().as_secs() < 10, "{:?}", start.elapsed());
        let pages: Vec<ObjectId> = doc.page_iter().collect();
        let content: Vec<String> =
            pages.iter().map(|p| String::from_utf8_lossy(&doc.get_page_content(*p).unwrap()).trim().to_string()).collect();
        assert!(read <= budget.read + 100 && kept <= budget.kept, "{read} {kept}");
        let new: usize = content.iter().filter(|c| c.contains("]TJ")).map(String::len).sum();
        assert!(new <= kept);
        (content, lost.len(), read, kept)
    }

    #[test]
    fn a_form_in_a_text_comes_after_it() {
        let font = font_with(500, &[]);
        let page = "BT /F0 10 Tf 50 700 Td (a) Tj /X Do 0 -12 Td /F1 5 Tf (b) Tj ET";
        // The form has no font of its own: it takes the one of the page where it is drawn.
        for content in ["BT 200 300 Td (form) Tj ET", "BT /F0 10 Tf 200 300 Td (form) Tj ET"] {
            let t = crate::pdf::extract(&pdf(&[&font, &font], &[page], &[&form("", content)])).unwrap();
            let mut found: Vec<(&str, f64, f64, f64)> = t.pieces[0].iter().map(|p| (p.text.as_str(), p.x0, p.y, p.size)).collect();
            found.sort_by(|a, b| a.0.cmp(b.0));
            assert_eq!(found, [("a", 50.0, 100.0, 10.0), ("b", 50.0, 112.0, 5.0), ("form", 200.0, 500.0, 10.0)]);
        }
    }

    /// One megabyte of text, 100,000 times. The page keeps its own text and counts as failed, and the others are not touched by it.
    #[test]
    fn a_form_with_much_text_that_is_drawn_often() {
        let much = format!("BT /F0 1 Tf ({}) Tj ET", "a".repeat(1 << 20));
        let bad = format!("{TEXT} {}", "/X Do ".repeat(100_000));
        let (pages, lost, read, kept) = within(load(&[TEXT, &bad, TEXT], &[&form("", &much)]), &BUDGET);
        assert_eq!(lost, 1);
        assert!(pages[0] == "BT /F0 10 Tf 50 700 Td [ <74657874>]TJ ET" && pages.iter().all(|p| *p == pages[0]), "{pages:?}");
        assert!(read < 5 << 20 && kept < 1000, "{read} {kept}");
    }

    /// One megabyte that says nothing, 100,000 times. It is unpacked and read once.
    #[test]
    fn a_form_with_comments_that_is_drawn_often() {
        let bad = format!("{TEXT} {}", "/X Do ".repeat(100_000));
        for content in [format!("%{}", "x".repeat(1 << 20)), "%\n".repeat(1 << 19)] {
            let (pages, lost, read, kept) = within(load(&[&bad], &[&form("", &content)]), &BUDGET);
            assert!(lost == 0 && pages[0].starts_with("BT /F0 10 Tf 50 700 Td [ <74657874>]TJ ET q Q"), "{lost}");
            assert!(read < 3 << 20 && kept < 1 << 20, "{read} {kept}");
        }
    }

    #[test]
    fn a_form_that_moves_the_page_very_often() {
        let bad = format!("{TEXT} {}", "/X Do ".repeat(10_000));
        let (pages, lost, ..) = within(load(&[&bad], &[&form("", &"1 0 0 1 0 0 cm ".repeat(20_000))]), &BUDGET);
        assert_eq!((pages[0].as_str(), lost), ("BT /F0 10 Tf 50 700 Td [ <74657874>]TJ ET", 1));
        // Operators that write nothing.
        let (pages, lost, ..) = within(load(&[&bad], &[&form("", &"Q ".repeat(20_000))]), &BUDGET);
        assert_eq!((pages[0].as_str(), lost), ("BT /F0 10 Tf 50 700 Td [ <74657874>]TJ ET", 1));
    }

    /// The first pages are done, and all others stay as they were.
    #[test]
    fn many_pages_with_one_large_content() {
        let content = format!("BT /F0 1 Tf ({}) Tj ET", "a".repeat(1 << 20));
        let file = |count: usize| {
            let mut doc = load(&vec!["", TEXT][..], &[&stream("", &content)]);
            let page = doc.page_iter().next().unwrap();
            let mut copy = doc.get_dictionary(page).unwrap().clone();
            copy.set("Contents", Object::Reference((1000, 0)));
            let kids: Vec<Object> = (0..count).map(|_| Object::Reference(doc.add_object(copy.clone()))).collect();
            doc.get_dictionary_mut((2, 0)).unwrap().set("Kids", kids);
            doc
        };
        let few = Budget { kept: 10 << 20, ..BUDGET };
        let (pages, lost, read, kept) = within(file(200), &few);
        assert_eq!((pages.len(), lost), (200, 0));
        assert!(pages[..4].iter().all(|p| p.contains("]TJ")) && pages[4..].iter().all(|p| *p == content));
        assert!(kept > 8 << 20 && read < 6 << 20, "{read} {kept}");
        // What can be read ends first.
        let (pages, .., read, _) = within(file(200), &Budget { read: 3 << 20, ..BUDGET });
        assert!(pages[1].contains("]TJ") && pages[2..].iter().all(|p| *p == content) && read < 3 << 20);
        // No time.
        let (pages, ..) = within(file(2), &Budget { time: Duration::ZERO, ..BUDGET });
        assert!(pages.iter().all(|p| *p == content));
    }

    /// Each page draws a form with many lines. Only what stays counts, so no page loses its text.
    #[test]
    fn drawings_do_not_use_up_the_budget() {
        let lines = format!("{} {TEXT}", "0 0 m 100 100 l S 1 0 0 rg ".repeat(5000));
        let mut doc = load(&["/X Do"; 250], &[]);
        let page_ids: Vec<ObjectId> = doc.page_iter().collect();
        for page in page_ids {
            let entries = Dictionary::from_iter([("Type", Object::from("XObject")), ("Subtype", "Form".into())]);
            let form = doc.add_object(Stream::new(entries, lines.clone().into_bytes()));
            let fonts = Dictionary::from_iter([("F0", Object::Reference((100, 0)))]);
            let forms = Dictionary::from_iter([("X", Object::Reference(form))]);
            let resources = Dictionary::from_iter([("Font", Object::Dictionary(fonts)), ("XObject", Object::Dictionary(forms))]);
            doc.get_dictionary_mut(page).unwrap().set("Resources", resources);
        }
        // Not timed: these are 5 million operators, in a test build.
        let (lost, _, kept) = flatten_within(&mut doc, &Budget { time: Duration::from_secs(300), ..BUDGET });
        assert!(lost.is_empty() && kept < 250 * 300, "{kept}");
        for page in doc.page_iter() {
            assert_eq!(doc.get_page_content(page).unwrap(), b"q BT /F0 10 Tf 50 700 Td [ <74657874>]TJ ET Q \n");
        }
    }

    #[test]
    fn a_text_that_needs_many_marks() {
        let hard = |c: &str| format!("BT /F0 1 Tf ({}) Tj ET", c.repeat(1 << 19));
        let (pages, ..) = within(load(&[&hard("\\\\")], &[]), &BUDGET);
        assert!(pages[0].contains(&"5C".repeat(1 << 19)));
        // More parentheses inside of each other than the parser takes in the other form.
        let doc = load(&[&format!("BT /F0 1 Tf <{}> Tj ET", "28".repeat(200) + &"29".repeat(200))], &[]);
        assert!(within(doc, &BUDGET).0[0].contains(&("28".repeat(200) + &"29".repeat(200))));
    }

    #[test]
    fn a_stream_that_is_large_when_it_is_unpacked() {
        use std::io::Write;
        let pack = |data: &[u8]| {
            let mut to = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::best());
            to.write_all(data).unwrap();
            to.finish().unwrap()
        };
        let packed = |filters: &[&str], data: Vec<u8>| {
            let filters: Vec<Object> = filters.iter().map(|f| Object::Name(f.as_bytes().to_vec())).collect();
            Stream::new(Dictionary::from_iter([("Filter", Object::Array(filters))]), data)
        };
        let once = pack(&vec![b' '; 100 << 20]);
        assert_eq!(unpack(&packed(&["FlateDecode"], once.clone()), 16 << 20), None);
        assert_eq!(unpack(&packed(&["FlateDecode", "FlateDecode"], pack(&once)), 16 << 20), None);
        assert_eq!(unpack(&packed(&["FlateDecode", "FlateDecode"], pack(&pack(b"q Q"))), 16 << 20).as_deref(), Some(&b"q Q"[..]));
        // The end is missing, or the data has no header: what can be read counts.
        let part = pack(TEXT.as_bytes());
        assert!(unpack(&packed(&["FlateDecode"], part[..part.len() - 5].to_vec()), 1000)
            .is_some_and(|t| TEXT.as_bytes().starts_with(&t) && !t.is_empty()));
        // The page with it stays as it was.
        let mut doc = load(&[TEXT, TEXT], &[]);
        let first = doc.page_iter().next().unwrap();
        let bomb = doc.add_object(packed(&["FlateDecode"], once));
        doc.get_dictionary_mut(first).unwrap().set("Contents", bomb);
        assert_eq!(flatten_within(&mut doc, &BUDGET).0.len(), 0);
        assert_eq!(doc.get_dictionary(first).unwrap().get(b"Contents").unwrap(), &Object::Reference(bomb));
    }

    #[test]
    fn no_number_that_nobody_can_calculate_with() {
        let large = "9".repeat(39) + ".0";
        let page = format!(
            "1 0 0 1 {} 0 cm BT /F0 10 Tf 0.5 Tc 340000000000000000000000000000000000000.0 0 Td 50 -0.25 Td [(a) {large} (b) -120.5] TJ ET",
            "9".repeat(50) + ".0"
        );
        let (pages, ..) = within(load(&[&page], &[]), &BUDGET);
        assert_eq!(pages[0], format!("BT /F0 10 Tf 0.5 Tc {:.1} 0 Td 50 -0.25 Td [ <61><62>-120.5 ]TJ ET", 3.4e38f32));
        for n in [0.0, -3.0, 1e-7, 1e15, 3.4e38, 16777217.0] {
            assert!(!written(n).contains(['e', 'E', 'N', 'i']) && written(n).parse::<f32>() == Ok(n as f32), "{}", written(n));
        }
    }
}
