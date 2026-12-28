//! Text for a terminal. Titles, notes and errors come from web pages and servers, and a terminal obeys control characters.

/// A mark for the direction of the text, which can make a text look like another one.
fn is_direction(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// The text on one line.
pub fn one_line(text: &str) -> String {
    let text: String =
        text.chars().filter(|c| !is_direction(*c)).map(|c| if c.is_control() || c.is_whitespace() { ' ' } else { c }).collect();
    text.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// The text with its lines.
pub fn lines(text: &str) -> String {
    text.replace("\r\n", "\n").chars().filter(|c| !(c.is_control() || is_direction(*c)) || matches!(c, '\n' | '\t')).collect()
}

/// JSON on one line, with those characters escaped that JSON allows as they are and a terminal should not get.
pub fn json_line(value: &serde_json::Value) -> String {
    let text = value.to_string();
    let bad = |c: char| c.is_control() || is_direction(c);
    if !text.contains(bad) {
        return text;
    }
    text.chars().map(|c| if bad(c) { format!("\\u{:04x}", c as u32) } else { c.to_string() }).collect()
}

/// As in the app: 230 words in a minute.
pub fn reading_time(words: i64) -> String {
    if words <= 0 {
        return String::new();
    }
    let minutes = ((words as f64 / 230.0).round() as i64).max(1);
    if minutes < 60 {
        format!("{minutes} min")
    } else {
        format!("{}h {}m", minutes / 60, minutes % 60)
    }
}

/// The stored HTML of an article as plain text. The server has cleaned the HTML, so this only has to take the tags away:
/// it does not repair anything, and its output is never used as HTML.
pub fn from_html(html: &str) -> String {
    let mut out = Text::default();
    let mut rest = html;
    while !rest.is_empty() {
        let Some(at) = rest.find('<') else {
            out.words(&entities(rest));
            break;
        };
        out.words(&entities(&rest[..at]));
        rest = &rest[at..];
        if let Some(comment) = rest.strip_prefix("<!--") {
            rest = comment.find("-->").map_or("", |i| &comment[i + 3..]);
            continue;
        }
        let closing = rest[1..].starts_with('/');
        let name_from = if closing { 2 } else { 1 };
        let name: String = rest[name_from..].chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
        if name.is_empty() && !closing && !rest[1..].starts_with(['!', '?']) {
            // A lone `<` is text.
            out.words("<");
            rest = &rest[1..];
            continue;
        }
        rest = after_tag(rest);
        match name.as_str() {
            // What is in these is not text.
            "script" | "style" | "template" if !closing => {
                let end = format!("</{name}");
                let from = rest
                    .char_indices()
                    .map(|(i, _)| i)
                    .find(|i| rest.get(*i..*i + end.len()).is_some_and(|t| t.eq_ignore_ascii_case(&end)));
                rest = from.map_or("", |i| after_tag(&rest[i..]));
            }
            "br" => out.new_line(1),
            "li" if !closing => {
                out.new_line(1);
                out.words("- ");
            }
            "td" | "th" if closing => out.words(" "),
            "tr" | "dt" | "dd" | "li" => out.new_line(1),
            "pre" => {
                out.new_line(2);
                out.pre = if closing { out.pre.saturating_sub(1) } else { out.pre + 1 };
            }
            "p" | "div" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "dl" | "table" | "blockquote" | "figure"
            | "figcaption" | "section" | "article" | "header" | "footer" | "aside" | "hr" => out.new_line(2),
            _ => {}
        }
    }
    let text = lines(out.text.trim());
    if text.is_empty() {
        text
    } else {
        text + "\n"
    }
}

/// What comes after the tag at the start. A `>` in a value with quotes does not end the tag.
fn after_tag(html: &str) -> &str {
    let mut quote = None;
    for (i, c) in html.char_indices() {
        match (quote, c) {
            (None, '>') => return &html[i + 1..],
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if q == c => quote = None,
            _ => {}
        }
    }
    ""
}

#[derive(Default)]
struct Text {
    text: String,
    /// Inside how many `<pre>`.
    pre: usize,
}

impl Text {
    /// White space counts as one space, except in `<pre>`. A space without a break stays.
    fn words(&mut self, text: &str) {
        if self.pre > 0 {
            self.text.push_str(text);
            return;
        }
        for c in text.chars() {
            if !matches!(c, ' ' | '\n' | '\r' | '\t' | '\x0c') {
                self.text.push(c);
            } else if !self.text.is_empty() && !self.text.ends_with([' ', '\n']) {
                self.text.push(' ');
            }
        }
    }

    /// The next words come after this many line ends.
    fn new_line(&mut self, ends: usize) {
        if self.pre == 0 {
            // Not the space of an empty list item: `- ` stays for the paragraph inside it.
            if self.text.ends_with("\n- ") || self.text == "- " {
                return;
            }
            self.text.truncate(self.text.trim_end_matches(' ').len());
        }
        if self.text.is_empty() {
            return;
        }
        let there = self.text.len() - self.text.trim_end_matches('\n').len();
        self.text.extend(std::iter::repeat_n('\n', ends.saturating_sub(there)));
    }
}

/// The entities that the server writes, and the numeric ones. Any other stays as it is.
fn entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let c = end.and_then(|end| match &rest[1..end] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            name => {
                let number = name.strip_prefix('#')?;
                let hex = number.strip_prefix(['x', 'X']);
                char::from_u32(hex.map_or_else(|| number.parse(), |h| u32::from_str_radix(h, 16)).ok()?)
            }
        });
        match (c, end) {
            (Some(c), Some(end)) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_to_text() {
        for (html, text) in [
            ("<div><h1>Title</h1><p>One <b>two</b>\n  three.</p><p>Four<br>five</p></div>", "Title\n\nOne two three.\n\nFour\nfive\n"),
            ("<ul><li>a</li><li><p>b</p></li></ul>after", "- a\n- b\n\nafter\n"),
            ("<p>1 &lt; 2 &amp;amp; &quot;x&quot;&nbsp;&#39;&#x1f600; &bogus; & &", "1 < 2 &amp; \"x\"\u{a0}'😀 &bogus; & &\n"),
            ("<img alt=\"a > b\" src='x>y'>text", "text\n"),
            ("a<script>var x = '<p>';</script>b<STYLE>p{}</style >c<!-- <p>no</p> -->d", "abcd\n"),
            ("<pre>  a\n    b\n</pre><p>c</p>", "a\n    b\n\nc\n"),
            ("<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>", "a b\nc\n"),
            ("2 < 3 <", "2 < 3 <\n"),
            ("cut <a href=\"x", "cut\n"),
            ("<script>never closed é", ""),
            ("&#27;[31mred&#x9b;2J", "[31mred2J\n"),
            ("&éééééé;", "&éééééé;\n"),
            ("", ""),
        ] {
            assert_eq!(from_html(html), text, "{html}");
        }
    }

    #[test]
    fn nothing_controls_the_terminal() {
        assert_eq!(one_line("a\x1b[2J\r\n b\u{202e}c\u{9b}\td"), "a [2J bc d");
        assert_eq!(lines("a\x1b[2J\r\nb\tc\rd"), "a[2J\nb\tcd");
        assert_eq!(json_line(&serde_json::json!({ "a": "\x1b\u{9b}é\u{202e}" })), r#"{"a":"\u001b\u009bé\u202e"}"#);
    }

    #[test]
    fn times() {
        assert_eq!([0, 10, 1000, 230 * 125].map(reading_time), ["", "1 min", "4 min", "2h 5m"]);
    }
}
