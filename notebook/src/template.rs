//! The template of a user for the Markdown of a Notebook. `app/src/lib/template.ts` does the same in the web app, and
//! `template_cases.json` has the cases for the tests of both. Change both together.
//!
//! - `{{name}}` is a value, and `{{{name}}}` the same. A name that does not exist is empty.
//! - `{{#name}}…{{/name}}` is there if the value is not empty, `{{^name}}…{{/name}}` if it is.
//! - `{{#highlights}}…{{/highlights}}` is there once for each highlight, and `{{^highlights}}` if there are none.
//! - The tag of a section that is alone on its line takes the whole line with it.
//!
//! The template is read once and becomes a list of steps. A value is only written, never read for tags. The work is linear in the size
//! of the template times the number of highlights.

/// The names of the values, in the order in which `render` gets them.
pub const DOCUMENT: [&str; 9] = ["title", "author", "url", "site", "saved", "published", "tags", "note", "count"];
pub const HIGHLIGHT: [&str; 7] = ["text", "quote", "note", "tags", "color", "page", "created"];
const COUNT: usize = 8;

/// The longest template, in UTF-16 units as in JavaScript.
pub const MAX_LENGTH: usize = 8000;
/// The longest text of one document, in bytes.
pub const MAX_OUTPUT: usize = 2_000_000;

pub type DocumentValues = [String; DOCUMENT.len()];
pub type HighlightValues = [String; HIGHLIGHT.len()];

#[derive(Clone, Copy)]
enum Value {
    Document(usize),
    Highlight(usize),
}

enum Step {
    Text(String),
    Value(Value),
    /// Goes on at the step `end` if the value is empty, or if it is not and `inverted`.
    If {
        value: Value,
        inverted: bool,
        end: usize,
    },
    /// The steps up to `end` for each highlight.
    Each {
        end: usize,
    },
    /// Back to the step after the `Each` at `start`, if there is one more highlight.
    Next {
        start: usize,
    },
    IfNone {
        end: usize,
    },
}

pub struct Template(Vec<Step>);

/// What is wrong, and where. The line and the position in it count from 1, in characters.
#[derive(Debug, PartialEq)]
pub struct Problem {
    pub line: usize,
    pub position: usize,
    pub message: String,
}

struct Section<'a> {
    name: &'a str,
    step: usize,
    at: usize,
}

/// A name in a message.
fn short(name: &str) -> String {
    let cut: String = name.chars().take(40).collect();
    if cut.len() < name.len() {
        cut + "…"
    } else {
        cut
    }
}

fn blank(text: &str) -> bool {
    text.bytes().all(|b| matches!(b, b' ' | b'\t'))
}

/// All line ends as `\n`. A template is measured and read in this form.
pub fn unix_lines(source: &str) -> String {
    source.replace("\r\n", "\n").replace('\r', "\n")
}

/// No template: the user wants the built-in format. White space of Unicode and the byte order mark, as in `isBlank` of `template.ts`:
/// `trim` is not the same in both languages.
pub fn is_blank(source: &str) -> bool {
    source.chars().all(|c| c.is_whitespace() || c == '\u{feff}')
}

/// In UTF-16 units, as `length` in JavaScript, and each line end is one.
pub fn is_too_long(source: &str) -> bool {
    unix_lines(source).encode_utf16().count() > MAX_LENGTH
}

impl Template {
    pub fn parse(source: &str) -> Result<Template, Problem> {
        let source = unix_lines(source);
        let problem = |at: usize, message: String| {
            let before = &source[..at];
            let line = before.rfind('\n').map_or(0, |i| i + 1);
            Problem { line: before.matches('\n').count() + 1, position: before[line..].chars().count() + 1, message }
        };
        if is_too_long(&source) {
            return Err(problem(0, format!("The template is longer than {MAX_LENGTH} characters.")));
        }
        let mut steps: Vec<Step> = vec![];
        let mut open: Vec<Section> = vec![];
        // Everything before this is in the steps.
        let mut from = 0;
        while let Some(at) = source[from..].find("{{").map(|i| from + i) {
            let marks = if source[at..].starts_with("{{{") { 3 } else { 2 };
            let inner = at + marks;
            let ends = &"}}}"[..marks];
            let end = source[inner..].find(ends).map(|i| inner + i).filter(|end| !source[inner..*end].contains(['{', '}', '\n']));
            let Some(end) = end else {
                return Err(problem(at, format!("This \"{}\" has no \"{ends}\" after its name.", &"{{{"[..marks])));
            };
            let tag = source[inner..end].trim_matches([' ', '\t']);
            let mut next = end + marks;
            let mut text = &source[from..at];
            let kind = tag.chars().next().filter(|c| marks == 2 && matches!(c, '#' | '^' | '/'));
            let in_highlights = open.iter().any(|s| matches!(steps[s.step], Step::Each { .. }));
            let find = |name: &str| {
                let of_highlight = HIGHLIGHT.iter().position(|n| *n == name).filter(|_| in_highlights).map(Value::Highlight);
                of_highlight.or_else(|| DOCUMENT.iter().position(|n| *n == name).map(Value::Document))
            };
            let Some(kind) = kind else {
                steps.push(Step::Text(text.to_string()));
                steps.extend(find(tag).map(Step::Value));
                from = next;
                continue;
            };
            // Alone on its line: the line goes.
            let line = source[..at].rfind('\n').map_or(0, |i| i + 1);
            let line_end = source[next..].find('\n').map_or(source.len(), |i| next + i);
            if blank(&source[line..at]) && blank(&source[next..line_end]) {
                text = &source[from..line.max(from)];
                next = (line_end + 1).min(source.len());
            }
            steps.push(Step::Text(text.to_string()));
            from = next;
            let name = tag[1..].trim_matches([' ', '\t']);
            let shown = short(name);
            if kind == '/' {
                let Some(section) = open.pop() else {
                    return Err(problem(at, format!("\"{{{{/{shown}}}}}\" ends a section that did not begin.")));
                };
                if section.name != name {
                    return Err(problem(
                        at,
                        format!("\"{{{{/{shown}}}}}\" is here, but the section \"{}\" is still open.", short(section.name)),
                    ));
                }
                if matches!(steps[section.step], Step::Each { .. }) {
                    steps.push(Step::Next { start: section.step });
                }
                let after = steps.len();
                if let Step::If { end, .. } | Step::Each { end } | Step::IfNone { end } = &mut steps[section.step] {
                    *end = after;
                }
                continue;
            }
            open.push(Section { name, step: steps.len(), at });
            let inverted = kind == '^';
            steps.push(match find(name) {
                _ if name == "highlights" && in_highlights => {
                    return Err(problem(at, "A section \"highlights\" cannot be inside another one.".into()))
                }
                _ if name == "highlights" && inverted => Step::IfNone { end: 0 },
                _ if name == "highlights" => Step::Each { end: 0 },
                Some(value) => Step::If { value, inverted, end: 0 },
                None if HIGHLIGHT.contains(&name) => {
                    return Err(problem(at, format!("The section \"{name}\" works only inside \"highlights\".")))
                }
                None => return Err(problem(at, format!("There is no section with the name \"{shown}\"."))),
            });
        }
        if let Some(section) = open.last() {
            return Err(problem(section.at, format!("The section \"{0}\" has no \"{{{{/{0}}}}}\".", section.name)));
        }
        steps.push(Step::Text(source[from..].to_string()));
        Ok(Template(steps))
    }

    /// The text of a document, or nothing if it has more than `limit` bytes.
    pub fn render(&self, document: &DocumentValues, highlights: &[HighlightValues], limit: usize) -> Option<String> {
        let mut out = String::new();
        let mut current = 0;
        let mut i = 0;
        let value = |v: Value, current: usize| match v {
            Value::Document(n) => document[n].as_str(),
            Value::Highlight(n) => highlights[current][n].as_str(),
        };
        while let Some(step) = self.0.get(i) {
            i += 1;
            let text = match step {
                Step::Text(text) => text.as_str(),
                Step::Value(v) => value(*v, current),
                Step::If { value: v, inverted, end } => {
                    let text = value(*v, current);
                    // No highlights is nothing too.
                    let empty = text.is_empty() || (matches!(v, Value::Document(COUNT)) && text == "0");
                    if empty != *inverted {
                        i = *end;
                    }
                    continue;
                }
                Step::Each { end } => {
                    current = 0;
                    if highlights.is_empty() {
                        i = *end;
                    }
                    continue;
                }
                Step::Next { start } => {
                    current += 1;
                    if current < highlights.len() {
                        i = start + 1;
                    }
                    continue;
                }
                Step::IfNone { end } => {
                    if !highlights.is_empty() {
                        i = *end;
                    }
                    continue;
                }
            };
            if out.len() + text.len() > limit {
                return None;
            }
            out.push_str(text);
        }
        Some(out)
    }
}
