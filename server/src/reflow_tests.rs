use super::*;

/// The width of a character, as a part of the size.
const W: f64 = 0.5;

fn piece(x: f64, y: f64, size: f64, text: &str) -> Piece {
    Piece { x0: x, x1: x + text.chars().count() as f64 * W * size, y, size, text: text.into(), space: (false, false) }
}

/// Lines below each other from `y` on, in size 10 with 12 between them. An empty line is a gap.
fn lines(x: f64, y: f64, text: &[&str]) -> Vec<Piece> {
    text.iter().enumerate().filter(|(_, t)| !t.is_empty()).map(|(i, t)| piece(x, y + 12.0 * i as f64, 10.0, t)).collect()
}

fn html(pages: Vec<Vec<Piece>>) -> String {
    reflow(pages, &[], false, 1_000_000).unwrap().html
}

/// Without the marks and the line breaks.
fn plain_html(pages: Vec<Vec<Piece>>) -> String {
    let mut out = html(pages).replace('\n', "");
    while let Some(i) = out.find("<span") {
        out.replace_range(i..i + out[i..].find("</span>").unwrap() + 7, "");
    }
    out
}

/// 60 characters: a line that fills the width.
const FULL: &str = "the quick brown fox jumps over the lazy dog and then it goes";

#[test]
fn lines_become_paragraphs() {
    let first = format!("T{}", &FULL[1..]);
    // The gap, the indent, and a short last line each begin a new one.
    let gap = lines(50.0, 100.0, &[&first, FULL, "home.", "", &first, FULL, "again."]);
    assert_eq!(plain_html(vec![gap]), format!("<p>{first} {FULL} home.</p><p>{first} {FULL} again.</p>"));
    let short = lines(50.0, 100.0, &[&first, FULL, "home.", &first, FULL, "again."]);
    assert_eq!(plain_html(vec![short]), format!("<p>{first} {FULL} home.</p><p>{first} {FULL} again.</p>"));
    let mut indent = lines(50.0, 100.0, &[&first, FULL, FULL, "", FULL, FULL]);
    indent.push(piece(65.0, 136.0, 10.0, &first[..57]));
    assert_eq!(plain_html(vec![indent]), format!("<p>{first} {FULL} {FULL}</p><p>{} {FULL} {FULL}</p>", &first[..57]));
}

#[test]
fn a_word_that_is_divided_at_the_end_of_a_line() {
    let page = |a: &str, b: &str| plain_html(vec![lines(50.0, 100.0, &[&format!("{} {a}", &FULL[..50]), b, FULL])]);
    assert!(page("exam-", "ple of it which goes on for the rest of the line as it").contains(" example of it"));
    // The hyphen belongs to the name.
    assert!(page("Anglo-", "Saxon of it which goes on for the rest of the line as").contains(" Anglo-Saxon of it"));
    assert!(page("COVID-", "19 of it which goes on for the rest of the line as it").contains(" COVID-19 of it"));
    // The document writes it with a hyphen somewhere else.
    assert!(page("read-", "later is a read-later app which goes on for the rest of").contains(" read-later is a read-later app"));
    assert!(page("exam\u{ad}", "ple of it which goes on for the rest of the line as").contains(" example of it"));
    // A dash is no hyphen.
    assert!(page("so -", "it goes on for the rest of the line as it was before it").contains(" so - it goes"));
}

#[test]
fn a_page_begins_with_a_mark_that_has_no_text() {
    let end = |t: &str| lines(50.0, 100.0, &[FULL, t]);
    // The sentence goes on, so the mark is in the paragraph.
    let two = html(vec![end(FULL), end("home.")]);
    assert_eq!(two, format!("<span data-page=\"1\"></span><p>{FULL} {FULL} <span data-page=\"2\"></span>{FULL} home.</p>\n"));
    let new = format!("The {}", &FULL[4..]);
    let apart = html(vec![end("home."), lines(50.0, 100.0, &[&new, "home."])]);
    assert_eq!(apart, format!("<span data-page=\"1\"></span><p>{FULL} home.</p>\n<span data-page=\"2\"></span><p>{new} home.</p>\n"));
    // Not inside a word, and a page without text has one too.
    let divided = html(vec![end(&format!("{} exam-", &FULL[..52])), vec![], end("ple of it.")]);
    assert!(!divided.contains("exam<"));
    let divided = html(vec![end(&format!("{} exam-", &FULL[..52])), vec![], lines(50.0, 100.0, &["ple of it that goes on.", FULL])]);
    assert!(divided.contains("example <span data-page=\"2\" data-empty=\"1\"></span><span data-page=\"3\"></span>of it that"), "{divided}");
    let with_heights = reflow(vec![end("home."), vec![]], &[842, 595], false, 10_000).unwrap().html;
    assert!(
        with_heights.starts_with("<span data-page=\"1\" data-height=\"842\"></span><p>")
            && with_heights.ends_with("<span data-page=\"2\" data-height=\"595\" data-empty=\"1\"></span>")
    );
}

#[test]
fn a_footnote_does_not_divide_a_sentence() {
    let mut first = lines(50.0, 100.0, &[FULL, FULL, FULL]);
    first.push(piece(50.0, 200.0, 7.0, "A footnote in small letters that ends here."));
    let text = plain_html(vec![first, lines(50.0, 100.0, &[FULL, "home."])]);
    assert_eq!(text, format!("<p>{FULL} {FULL} {FULL} {FULL} home.</p><p>A footnote in small letters that ends here.</p>"));
}

#[test]
fn headers_footers_and_page_numbers_go() {
    let page = |n: usize, body: &str| {
        let mut p = vec![piece(50.0, 30.0, 9.0, if n.is_multiple_of(2) { "The Title of the Book" } else { "A Chapter" })];
        p.extend(lines(50.0, 80.0 + 5.0 * n as f64, &[body, FULL, "home."]));
        p.push(piece(300.0, 780.0, 9.0, &n.to_string()));
        p.push(piece(400.0, 780.0, 9.0, "Draft 7"));
        p
    };
    let bodies: Vec<String> = (0..8).map(|n| format!("Page body {} {}", (b'a' + n) as char, &FULL[12..])).collect();
    let text = plain_html(bodies.iter().enumerate().map(|(i, b)| page(i + 1, b)).collect());
    assert_eq!(text, bodies.iter().map(|b| format!("<p>{b} {FULL} home.</p>")).collect::<String>());

    // The number of a page alone, also on a page or two.
    let mut one = lines(50.0, 80.0, &[FULL, "home."]);
    one.push(piece(300.0, 780.0, 10.0, "- 4 -"));
    assert_eq!(plain_html(vec![one]), format!("<p>{FULL} home.</p>"));

    // The name of the chapter changes, and the number of the page beside it does not say so.
    let named = |n: usize| {
        let name = format!("Part {}", ["A", "B", "C", "D", "E", "F"][n / 2]);
        let mut p =
            vec![piece(50.0, 30.0, 9.0, &if n.is_multiple_of(2) { format!("{} {name}", n + 2) } else { format!("{name} {}", n + 2) })];
        p.extend(lines(50.0, 80.0 + 5.0 * n as f64, &[&FULL.replace("the", "The"), "home."]));
        p
    };
    assert!(!plain_html((0..12).map(named).collect()).contains("Part"));

    // Chapters count too, but not the pages. And a large title on some pages is the one of a slide.
    let chapter = |n: usize| {
        let mut p = vec![piece(50.0, 30.0, 10.0, &format!("Chapter {n}"))];
        p.extend(lines(50.0, 80.0, &[FULL, "home."]));
        p
    };
    let text = plain_html(vec![chapter(1), lines(50.0, 80.0, &[FULL]), chapter(2), lines(50.0, 80.0, &[FULL]), chapter(3)]);
    assert!([1, 2, 3].iter().all(|n| text.contains(&format!("Chapter {n}"))), "{text}");
    let slide = |y: f64| [vec![piece(50.0, 30.0, 20.0, "Results")], lines(50.0, y, &[FULL, "home."])].concat();
    assert_eq!(plain_html(vec![slide(80.0), slide(90.0), slide(100.0), slide(110.0)]).matches("<h2>Results</h2>").count(), 4);
}

#[test]
fn rows_of_a_table_are_no_headers() {
    // A bank statement: the same shop at the same height on each page, and other numbers.
    let page = |n: usize| {
        let row = |i: usize, shop: &str| {
            let y = 40.0 + 12.0 * i as f64;
            vec![
                piece(50.0, y, 10.0, &format!("{:02} Mar", (n * 7 + i * 3) % 28 + 1)),
                piece(150.0, y, 10.0, shop),
                piece(450.0, y, 10.0, &format!("{}.{:02}", n * 37 + i * 11 + 3, (n * 13 + i) % 100)),
            ]
        };
        (0..50).flat_map(|i| row(i, if i % 5 == 0 { "Corner Shop" } else { "Some Other Place" })).collect::<Vec<_>>()
    };
    let text = plain_html((0..6).map(page).collect());
    assert_eq!((text.matches("Corner Shop").count(), text.matches("Some Other Place").count()), (60, 240));

    // Never more than two rows on each side, also if all are the same.
    let same = lines(50.0, 40.0, &["Aa one", "Bb two", "Cc three", "Dd four", "Ee five", "Ff six"]);
    let text = plain_html(vec![same; 5]);
    for (word, times) in [("Aa", 0), ("Bb", 0), ("Cc", 5), ("Dd", 5), ("Ee", 0), ("Ff", 0)] {
        assert_eq!(text.matches(word).count(), times, "{word}: {text}");
    }
}

#[test]
fn a_number_alone_is_the_number_of_a_page_only_if_it_counts() {
    let body = |y: f64| lines(50.0, y, &[FULL, FULL, "home."]);
    let with = |number: &str, y: f64, size: f64| [vec![piece(50.0, y, size, number)], body(100.0)].concat();
    // A year, the number of a chapter, and a word.
    for word in ["2024", "7", "civil", "mix"] {
        assert!(plain_html(vec![with(word, 40.0, 10.0), body(100.0), body(110.0)]).contains(word), "{word}");
    }
    // The pages beside it count too, also in Roman numbers, and one page can have none.
    let text = plain_html(vec![with("iv", 40.0, 9.0), body(110.0), with("vi", 40.0, 9.0)]);
    assert!(!text.contains("iv") && !text.contains("vi") && text.contains("home"), "{text}");
    // Too large, or right at the text.
    assert!(plain_html(vec![with("4", 40.0, 11.0), with("5", 40.0, 11.0)]).contains('4'));
    assert!(plain_html(vec![with("4", 88.0, 10.0), with("5", 88.0, 10.0)]).contains('4'));
    // At the end of the only page.
    let mut one = body(100.0);
    one.push(piece(300.0, 780.0, 10.0, "1"));
    assert!(!plain_html(vec![one.clone()]).contains('1'));
    one.last_mut().unwrap().text = "2024".into();
    assert!(plain_html(vec![one]).contains("2024"));
}

#[test]
fn the_number_of_a_page_in_a_line() {
    let same = |a: (&str, usize), b: (&str, usize)| running(a.0, a.1).iter().any(|k| running(b.0, b.1).contains(k));
    assert!(same(("Page 3 of 12", 2), ("Page 4 of 12", 3)));
    assert!(same(("Report 7", 6), ("Report 7", 9)));
    assert!(!same(("Chapter 1", 0), ("Chapter 2", 9)));
    for sure in ["- 12 -", "–xii–", "Page 3", "Page 3 of 12", "3 / 12", "3/12", "3 of 12"] {
        assert_eq!(alone(sure), Some(Alone::Sure), "{sure}");
    }
    assert_eq!((alone("12"), alone("XII"), alone("mix")), (Some(Alone::Maybe(12, false)), Some(Alone::Maybe(12, true)), None));
    for no in ["2024 was good", "Mix", "civil", "mill", "iiii", "123456", "13/12", "page by page", "-", ""] {
        assert_eq!(alone(no), None, "{no}");
    }
}

#[test]
fn lists() {
    let new = format!("The {}", &FULL[4..]);
    let bullets = lines(50.0, 100.0, &[&new, "home:", "• First thing", "• Second thing that", "• Third"]);
    assert_eq!(
        plain_html(vec![bullets]),
        format!("<p>{new} home:</p><ul><li>First thing</li><li>Second thing that</li><li>Third</li></ul>")
    );
    // An item goes on below its text.
    let mut numbers = lines(50.0, 100.0, &["3. Third", "4. Fourth thing", "", "5. Fifth"]);
    numbers.push(piece(65.0, 124.0, 10.0, "goes on"));
    assert_eq!(plain_html(vec![numbers]), "<ol start=\"3\"><li>Third</li><li>Fourth thing goes on</li><li>Fifth</li></ol>");
    // A number alone is none, and neither is one in a sentence.
    assert_eq!(
        plain_html(vec![lines(50.0, 100.0, &["1. Of the parties, and what they", "do"])]),
        "<p>1. Of the parties, and what they do</p>"
    );
    let year = format!("{} in", &FULL[..56]);
    assert_eq!(
        plain_html(vec![lines(50.0, 100.0, &[&year, "12. That was all of it, and then it went on for a long time.", FULL])])
            .matches("<p>")
            .count(),
        1
    );
    // Letters stay as they are.
    let letters = plain_html(vec![lines(50.0, 100.0, &["a) one", "b) two", "c) three"])]);
    assert_eq!(letters, "<p>a) one</p><p>b) two</p><p>c) three</p>");
    // Over the end of a page.
    let over = html(vec![lines(50.0, 100.0, &["• One.", "• Two."]), lines(50.0, 100.0, &["• Three."])]);
    assert!(over.contains("<li>Two.</li><li><span data-page=\"2\"></span>Three.</li></ul>"), "{over}");
}

#[test]
fn headings() {
    let new = format!("The {}", &FULL[4..]);
    let body = |y: f64| lines(50.0, y, &[&new, FULL, "home."]);
    let page = [
        vec![piece(50.0, 40.0, 20.0, "A Large Title"), piece(50.0, 64.0, 20.0, "On Two Lines")],
        body(100.0),
        vec![piece(50.0, 160.0, 14.0, "A section")],
        body(180.0),
    ]
    .concat();
    let text = plain_html(vec![page]);
    assert_eq!(text, format!("<h2>A Large Title On Two Lines</h2><p>{new} {FULL} home.</p><h3>A section</h3><p>{new} {FULL} home.</p>"));

    // The author is no heading.
    let title =
        [vec![piece(150.0, 40.0, 20.0, "Title"), piece(160.0, 70.0, 13.0, "Ann Example"), piece(50.0, 90.0, 13.0, "First")], body(110.0)]
            .concat();
    assert!(plain_html(vec![title]).starts_with("<h2>Title</h2><p>Ann Example</p><h3>First</h3><p>The"));

    // In the size of the text, only with space around it and in title case.
    let small = |title: &str| plain_html(vec![[body(100.0), vec![piece(50.0, 160.0, 10.0, title)], body(184.0)].concat()]);
    for yes in ["Related Work", "2.1 What we did", "METHODS"] {
        assert!(small(yes).contains(&format!("<h3>{yes}</h3>")), "{yes}: {}", small(yes));
    }
    for no in ["Yours truly,", "It was so.", "and more of it", "Jane met them there", "42"] {
        assert!(small(no).contains(&format!("<p>{no}</p>")), "{no}: {}", small(no));
    }
}

#[test]
fn columns_are_read_one_after_the_other() {
    let left = &FULL[..40];
    let side = |x: f64, word: &str| -> Vec<Piece> {
        (0..8).map(|i| piece(x, 140.0 + 12.0 * i as f64, 10.0, &format!("{word}{i} {}", &left[4..]))).collect()
    };
    // In the PDF they can be line by line.
    let mut page: Vec<Piece> = side(50.0, "l").into_iter().zip(side(270.0, "r")).flat_map(|(a, b)| [a, b]).collect();
    let wide = format!("{FULL} and this line goes over both");
    page.extend(lines(50.0, 100.0, &[&wide]));
    let text = plain_html(vec![page]);
    let at = |t: &str| text.find(t).unwrap_or_else(|| panic!("{t} is not in {text}"));
    assert!(at("over both") < at("l0") && at("l0") < at("l7") && at("l7") < at("r0") && at("r0") < at("r7"));

    // The cells of a table do not fill their column.
    let rows = ["Oslo", "Rome", "Bern", "Kyiv", "Riga", "Baku"];
    let table: Vec<Piece> = rows
        .iter()
        .enumerate()
        .flat_map(|(i, t)| [piece(50.0, 100.0 + 12.0 * i as f64, 10.0, t), piece(350.0, 100.0 + 12.0 * i as f64, 10.0, "1234")])
        .collect();
    assert_eq!(plain_html(vec![table]), rows.map(|t| format!("<p>{t}\u{2003}1234</p>")).concat());
}

#[test]
fn raised_numbers_and_characters_of_html() {
    let mut page = lines(50.0, 100.0, &["if a < b && c > d then so"]);
    page.push(piece(50.0 + 25.0 * 5.0, 96.0, 6.0, "12"));
    assert_eq!(plain_html(vec![page]), "<p>if a &lt; b &amp;&amp; c &gt; d then so<sup>12</sup></p>");
}

#[test]
fn chinese_has_no_spaces_between_lines() {
    let page = lines(50.0, 100.0, &["春眠不觉晓处处闻啼鸟", "夜来风雨声花落知多少"]);
    assert_eq!(plain_html(vec![page]), "<p>春眠不觉晓处处闻啼鸟夜来风雨声花落知多少</p>");
}

#[test]
fn a_very_long_text_is_cut_and_a_scan_has_none() {
    let pages: Vec<Vec<Piece>> = (0..50).map(|n| lines(50.0, 100.0 + 5.0 * n as f64, &[&FULL.replace("the", "The"), "home."])).collect();
    let whole = reflow(pages.clone(), &[800; 50], false, 100_000).unwrap();
    assert!(!whole.truncated);
    let cut = reflow(pages.clone(), &[800; 50], false, 2000).unwrap();
    assert!(cut.truncated && cut.html.len() <= 2000 && whole.html.starts_with(&cut.html[..500]));
    // The last mark says how many pages there are.
    assert!(cut.html.ends_with("</p>\n<span data-page=\"50\" data-height=\"800\" data-last=\"1\"></span>"), "{}", cut.html);
    // The reader stopped after three pages.
    let mut few = pages[..3].to_vec();
    few.resize(50, vec![]);
    let few = reflow(few, &[], true, 100_000).unwrap();
    assert!(
        few.truncated && few.html.ends_with("home.</p>\n<span data-page=\"50\" data-last=\"1\"></span>") && !few.html.contains("empty")
    );

    assert_eq!(reflow(vec![vec![], vec![]], &[800, 800], false, 1000), None);
    assert_eq!(reflow(vec![], &[], false, 1000), None);
    // The stamp of a scanner, and dirt.
    assert_eq!(
        reflow(vec![vec![piece(50.0, 780.0, 9.0, "Made with a scanner"), piece(90.0, 200.0, 9.0, "~ .")]; 4], &[], false, 1000),
        None
    );
}

#[test]
fn characters_become_pieces() {
    let mut r = Recorder::default();
    r.begin_page(600.0, 800.0);
    let mut put = |x: f64, y: f64, along: (f64, f64), text: &str| r.character((x, y), 800.0, along, 10.0, (0.5, 0.0), text);
    for (i, c) in ["a", "ﬁ", "\0b"].iter().enumerate() {
        put(50.0 + 5.0 * i as f64, 700.0, (10.0, 0.0), c);
    }
    // Drawn twice, a gap of one space, and a wide gap.
    put(60.2, 700.0, (10.0, 0.0), "\0b");
    put(68.0, 700.0, (10.0, 0.0), "c");
    put(90.0, 700.0, (10.0, 0.0), "d");
    // A note that runs up the margin, and a watermark.
    put(20.0, 300.0, (0.0, 10.0), "x");
    put(20.0, 300.0, (7.0, 7.0), "y");
    let page = r.into_pages().remove(0);
    let found: Vec<(&str, f64, f64)> = page.iter().map(|p| (p.text.as_str(), p.x0, p.y)).collect();
    assert_eq!(found, [("afib c", 50.0, 100.0), ("d", 90.0, 100.0)]);

    // A page on its side.
    let mut r = Recorder::default();
    r.begin_page(600.0, 800.0);
    for (i, c) in ["u", "p"].iter().enumerate() {
        r.character((100.0, 200.0 + 5.0 * i as f64), 800.0, (0.0, 10.0), 10.0, (0.5, 0.0), c);
        r.character((112.0, 200.0 + 5.0 * i as f64), 800.0, (0.0, 10.0), 10.0, (0.5, 0.0), c);
    }
    let page = r.into_pages().remove(0);
    assert_eq!(page.iter().map(|p| (p.text.as_str(), p.y)).collect::<Vec<_>>(), [("u", 100.0), ("u", 112.0), ("p", 100.0), ("p", 112.0)]);
}

#[test]
fn a_first_block_that_is_too_long_is_cut_too() {
    let cut = |text: &str, max: usize| {
        let made = reflow(vec![vec![piece(50.0, 100.0, 10.0, text)], vec![]], &[], false, max).unwrap();
        assert!(made.truncated && made.html.len() <= max, "{} of {max}", made.html.len());
        made.html
    };
    let long = |unit: &str| unit.repeat(1000);
    let end = "</p>\n<span data-page=\"2\" data-last=\"1\"></span>";
    assert!(cut(&long("One more. And so it goes on. "), 2000).ends_with(&format!(".{end}")));
    assert!(cut(&long("word "), 2000).ends_with(&format!("word{end}")));
    // Without spaces, with characters of three bytes, and with some that are longer in HTML.
    let chinese = cut(&long("春眠不觉晓"), 2000);
    assert!(chinese.len() > 1500 && chinese.ends_with(&end));
    assert!(cut(&long("a&b<c "), 2000).contains("a&amp;b&lt;c"));
}

#[test]
fn two_lines_with_a_gap_are_two_paragraphs() {
    let page = vec![
        piece(72.0, 82.0, 12.0, "A plain text file."),
        piece(72.0, 110.0, 12.0, "It was made by the print system, with one line for each line."),
    ];
    assert_eq!(plain_html(vec![page]), "<p>A plain text file.</p><p>It was made by the print system, with one line for each line.</p>");
    // Double spacing is one text.
    let wide: Vec<Piece> = (0..12).map(|i| piece(50.0, 100.0 + 24.0 * i as f64, 12.0, FULL)).collect();
    assert_eq!(plain_html(vec![wide]).matches("<p>").count(), 1);
}

/// What a PDF from a stranger can have. Each of these took minutes or did not end, and must be quick also without optimisation.
#[test]
fn hostile_pages_take_no_long_time() {
    let quick = |name: &str, run: &dyn Fn()| {
        let start = std::time::Instant::now();
        run();
        assert!(start.elapsed().as_secs_f64() < 6.0, "{name} took {:?}", start.elapsed());
    };
    quick("far glyphs", &|| {
        let mut r = Recorder::default();
        r.begin_page(1e300, f64::NAN);
        for x in [50.0, 1e9, 1e17, f64::MAX, f64::INFINITY, f64::NAN, -1e17] {
            r.character((x, 700.0), 800.0, (10.0, 0.0), 10.0, (0.5, 0.0), "x");
            r.character((50.0, x), 800.0, (10.0, 0.0), 10.0, (0.5, 0.0), "y");
            r.character((60.0, 700.0), 800.0, (x, 0.0), x, (x, 0.0), "z");
        }
        reflow(r.into_pages(), &[], false, 10_000);
    });
    quick("a wide page", &|| {
        // The pieces are far apart, so that the page is as wide as it can be.
        let page: Vec<Piece> = (0..60).flat_map(|i| [0.0, 1e9].map(|x| piece(x, 100.0 + 12.0 * i as f64, 10.0, FULL))).collect();
        reflow(vec![page], &[], false, 100_000);
    });
    quick("many letters on one line", &|| {
        let page: Vec<Piece> = (0..200_000_i64)
            .map(|i| piece((i % 5000) as f64 * 2.8, 100.0 + (i % 7) as f64, if i % 2 == 0 { 10.0 } else { 5.0 }, "a"))
            .collect();
        reflow(vec![page], &[], false, 1_000_000);
    });
    quick("many letters everywhere", &|| {
        let page: Vec<Piece> =
            (0..200_000_i64).map(|i| piece((i * 7919 % 14_000) as f64, (i * 104_729 % 14_000) as f64, 10.0, "a")).collect();
        reflow(vec![page], &[], false, 1_000_000);
    });
    quick("many pages", &|| {
        let pages: Vec<Vec<Piece>> = (0..20_000).map(|n| vec![piece(50.0, 100.0, 10.0, &format!("Line {} of {}", n * 7, n))]).collect();
        reflow(pages, &[], false, 1_000_000);
    });
    quick("many pages of numbers", &|| {
        let pages: Vec<Vec<Piece>> = (0..20_000).map(|n| lines(50.0, 100.0, &["1 2 3 4 5 6", &n.to_string(), "7 8 9"])).collect();
        reflow(pages, &[], false, 1_000_000);
    });
}

#[test]
fn a_recorder_keeps_no_more_than_its_limits() {
    let put = |r: &mut Recorder, n: usize| {
        (0..n).for_each(|i| {
            r.character((50.0 + 20.0 * (i % 20) as f64, 700.0 - 12.0 * (i / 20) as f64), 800.0, (10.0, 0.0), 10.0, (0.5, 0.0), "ab")
        })
    };
    for limits in [Limits { text: 100, pieces: 1000 }, Limits { text: 1000, pieces: 50 }] {
        let mut r = Recorder::new(limits);
        for _ in 0..2 {
            r.begin_page(600.0, 800.0);
            put(&mut r, 100);
        }
        r.finish_page();
        assert!(r.full);
        let pages = r.into_pages();
        assert_eq!((pages[0].len(), pages[1].len()), (50, 0));
    }
    let mut r = Recorder::default();
    r.begin_page(600.0, 800.0);
    put(&mut r, 100);
    r.finish_page();
    assert_eq!((r.full, r.left()), (false, Limits::default().minus(Limits { text: 200, pieces: 100 })));
}

/// The text of the pieces of a page with these characters: the place, the size, the width as a part of the size, and the text.
fn drawn(glyphs: &[(f64, f64, f64, f64, &str)]) -> Vec<Piece> {
    let mut r = Recorder::default();
    r.begin_page(600.0, 800.0);
    for (x, y, size, width, text) in glyphs {
        r.character((*x, 800.0 - y), 800.0, (*size, 0.0), *size, (*width, 0.0), text);
    }
    r.into_pages().remove(0)
}

fn texts(pieces: &[Piece]) -> Vec<&str> {
    pieces.iter().map(|p| p.text.as_str()).collect()
}

#[test]
fn a_letter_twice_and_a_letter_drawn_twice() {
    // "seller 100%", in a small size: two narrow letters are less than two points apart.
    let mut x = 50.0;
    let mut word = vec![];
    for (c, w) in [
        ("s", 0.42),
        ("e", 0.52),
        ("l", 0.24),
        ("l", 0.24),
        ("e", 0.52),
        ("r", 0.35),
        (" ", 0.2),
        ("1", 0.5),
        ("0", 0.5),
        ("0", 0.5),
        ("%", 0.8),
    ] {
        word.push((x, 100.0, 6.0, w, c));
        x += 6.0 * w;
    }
    assert_eq!(texts(&drawn(&word)), ["seller 100%"]);
    // Each letter a second time, a little to the right, right after it or after the whole word.
    let again = |(x, y, size, w, c): (f64, f64, f64, f64, &'static str)| (x + 0.3, y, size, w, c);
    let each: Vec<_> = word.iter().flat_map(|g| [*g, again(*g)]).collect();
    assert_eq!(texts(&drawn(&each)), ["seller 100%"]);
    // The space of the second time is not one of what comes after it.
    let next = (50.0, 120.0, 6.0, 0.5, "x");
    let all: Vec<_> = word.iter().copied().chain(word.iter().map(|g| again(*g))).chain([next]).collect();
    let pieces = drawn(&all);
    assert_eq!((texts(&pieces), pieces[1].space.0), (vec!["seller 100%", "x"], false));
    // In the same place, but another size: a number and its raised mark.
    assert_eq!(drawn(&[(50.0, 100.0, 10.0, 0.5, "1"), (50.0, 100.0, 5.0, 0.5, "1")]).len(), 2);
    // A font that does not say how wide its letters are can seem to put them in one place.
    assert_eq!(texts(&drawn(&[(50.0, 100.0, 10.0, 0.0, "l"), (50.0, 100.0, 10.0, 0.0, "l")])), ["ll"]);
}

#[test]
fn a_line_that_is_set_wide_has_no_spaces_in_its_words() {
    let mut r = Recorder::default();
    r.begin_page(600.0, 800.0);
    for (i, c) in ["W", "I", "D", "E", " ", "O", "N", "E"].iter().enumerate() {
        r.character((50.0 + 8.0 * i as f64, 700.0), 800.0, (10.0, 0.0), 10.0, (0.5, 0.3), c);
    }
    assert_eq!(texts(&r.into_pages()[0]), ["WIDE ONE"]);
}

/// A justified text without characters for its spaces: only the places tell where a word ends.
#[test]
fn words_that_only_have_a_gap_between_them() {
    let line = |gaps: [f64; 3], spaced: f64| {
        let mut r = Recorder::default();
        r.begin_page(600.0, 800.0);
        let mut x = 50.0;
        for (word, gap) in ["one", "two", "red", "sun"].iter().zip(gaps.iter().chain([&0.0])) {
            for c in word.split("").filter(|c| !c.is_empty()) {
                r.character((x, 700.0), 800.0, (10.0, 0.0), 10.0, (0.5, spaced), c);
                x += 10.0 * (0.5 + spaced);
            }
            x += 10.0 * gap;
        }
        texts(&r.into_pages()[0]).join("|")
    };
    for spaced in [0.0, 0.02, 0.1] {
        assert_eq!(line([0.2, 0.27, 0.35], spaced), "one two red sun", "{spaced}");
        // A gap like that inside of a word is the program that moves letters, not a space.
        assert_eq!(line([0.14, 0.12, 0.14], spaced), "one twored sun", "{spaced}");
    }
}

#[test]
fn two_fonts_on_one_line() {
    // The bold words are drawn after the others, and one is a little larger.
    let page = vec![
        piece(50.0, 100.0, 10.0, "The"),
        piece(115.0, 100.0, 10.0, "eats the green"),
        piece(70.0, 100.0, 11.0, "wombat"),
        piece(190.0, 100.2, 10.0, "leaves."),
    ];
    assert_eq!(plain_html(vec![page]), "<p>The wombat eats the green leaves.</p>");
}

#[test]
fn a_large_first_letter() {
    let page = |lines: &[&str], cap: f64| {
        let mut page: Vec<Piece> =
            lines.iter().enumerate().map(|(i, t)| piece(if i < 3 { 72.0 } else { 50.0 }, 100.0 + 12.0 * i as f64, 10.0, t)).collect();
        // It is drawn last, and it stands on the third line.
        page.push(piece(50.0, 124.0, cap, "T"));
        page
    };
    let four = [&FULL[1..56], &FULL[..55], &FULL[..55], FULL];
    assert_eq!(plain_html(vec![page(&four, 40.0)]), format!("<p>T{} {} {} {FULL}</p>", &FULL[1..56], &FULL[..55], &FULL[..55]));
    // A letter that stands before one line is no such letter.
    let one = html(vec![vec![piece(50.0, 100.0, 40.0, "T"), piece(72.0, 100.0, 10.0, FULL)]]);
    assert!(one.contains(&format!("T{FULL}")) || one.contains(&format!("T {FULL}")), "{one}");
}

/// Lines of a column from the top, each as wide as the column.
fn column(x: f64, y: f64, count: usize, word: &str) -> Vec<Piece> {
    (0..count)
        .map(|i| {
            piece(
                x,
                y + 12.0 * i as f64,
                10.0,
                &if i == 0 {
                    format!("The {word} runs on and on and")
                } else {
                    format!("so the {word} runs on and on{}", if i + 1 == count { "." } else { "" })
                },
            )
        })
        .collect()
}

#[test]
fn three_columns_of_text() {
    let mut page = vec![piece(50.0, 60.0, 10.0, &"over all of the columns ".repeat(4)[..90])];
    for (x, word) in [(50.0, "first"), (200.0, "other"), (350.0, "third")] {
        page.extend(column(x, 100.0, 10, word));
    }
    // The last line of what goes over all of them is short.
    page.push(piece(50.0, 72.0, 10.0, "and ends."));
    let html = plain_html(vec![page]);
    assert!(html.contains(" and ends.</p><p>The first"), "{html}");
    let (first, other, third) = (html.rfind("first").unwrap(), html.find("other").unwrap(), html.find("third").unwrap());
    assert!(first < other && html.rfind("other").unwrap() < third, "{html}");
    assert_eq!(html.matches("<p>").count(), 4, "{html}");
}

#[test]
fn text_beside_a_table() {
    let mut page = column(50.0, 100.0, 12, "text");
    // The rows of the table are not at the height of the lines.
    for i in 0..7 {
        page.push(piece(250.0, 104.0 + 19.0 * i as f64, 10.0, "Quokka"));
        page.push(piece(350.0, 104.0 + 19.0 * i as f64, 10.0, "1.11"));
        page.push(piece(420.0, 104.0 + 19.0 * i as f64, 10.0, "22%"));
    }
    let html = plain_html(vec![page]);
    assert!(html.starts_with("<p>The text runs") && html.rfind("the text").unwrap() < html.find("Quokka").unwrap(), "{html}");
    assert_eq!(html.matches("<p>Quokka\u{2003}1.11\u{2003}22%</p>").count(), 7, "{html}");
}

#[test]
fn a_table_with_sentences_in_a_column_is_read_by_rows() {
    let mut page = vec![];
    for i in 0..8 {
        let y = 100.0 + 24.0 * i as f64;
        page.extend([
            piece(50.0, y, 10.0, "1111"),
            piece(90.0, y, 10.0, "Some Odd Animal"),
            piece(190.0, y, 10.0, "Leaves"),
            piece(250.0, y, 10.0, "Whatever it finds in the"),
            piece(250.0, y + 12.0, 10.0, "garden behind the old house"),
        ]);
    }
    let html = plain_html(vec![page]);
    assert_eq!(html.matches("1111\u{2003}Some Odd Animal\u{2003}Leaves\u{2003}Whatever").count(), 8, "{html}");
}
