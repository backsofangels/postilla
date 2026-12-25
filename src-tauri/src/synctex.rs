//! Reads SyncTeX data, which ties the lines of the source to places in the PDF, in both directions.

use std::collections::{HashMap, HashSet};
use std::io::BufRead;

use serde::Serialize;

/// SyncTeX counts in scaled points, the PDF in points of 1/72 of an inch.
const SP_PER_POINT: f64 = 65781.76;
/// Far more than a real page nests: beyond this the data is not to be trusted.
const MAX_OPEN_BOXES: usize = 10_000;
/// Far more than a real document reads. Each one can cost a look at the disk.
const MAX_INPUTS: usize = 10_000;
/// Far more records than one source line gives.
const MAX_HITS: usize = 10_000;
/// A click farther than this from any line of text, in points, is on a blank area.
const MAX_GAP: f64 = 20.0;

/// A rectangle on a page: PDF points from the top left corner of the unrotated page.
#[derive(Debug, PartialEq, Serialize)]
pub struct Place {
    pub page: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy)]
struct Hbox {
    h: i64,
    v: i64,
    width: i64,
    height: i64,
    depth: i64,
    source: (Option<u32>, Option<usize>),
}

fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    text.trim().parse().ok()
}

/// Something in a line of text of a page, in PDF points from the top left corner.
struct Record {
    page: usize,
    tag: u32,
    line: usize,
    /// Same file and line as the box of the whole page, like headers and footers.
    header: bool,
    /// Same file and line as the box that holds it. TeX gives these to what it adds when it breaks a
    /// paragraph, so they can name where the paragraph ends and not the text.
    of_box: bool,
    h: f64,
    v: f64,
    /// The horizontal box that holds it.
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

enum Event<'a> {
    Input(u32, &'a str),
    Record(Record),
}

/// Gives the files and the records, in the order of the data.
/// Damaged or cut data gives what could be read before the damage.
fn read(mut data: impl BufRead, mut visit: impl FnMut(Event)) {
    let (mut unit, mut magnification, mut x_offset, mut y_offset) = (1.0, 1000.0, 0.0, 0.0);
    let mut content = false;
    let mut inputs = 0usize;
    let mut page = None;
    let mut forms = 0usize;
    // The open boxes of the page: `None` for a vertical one.
    let mut boxes: Vec<Option<Hbox>> = Vec::new();
    // Headers and footers carry the same file and line as the box of the whole page.
    let mut page_source = None;
    let mut last_v = 0;

    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        // A line without its end is a cut file: its numbers cannot be trusted.
        // A longer line than any real one counts as cut too, instead of filling memory.
        if std::io::Read::take(&mut data, 65_536).read_until(b'\n', &mut bytes).is_err() || bytes.pop() != Some(b'\n') {
            break;
        }
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_end_matches('\r');

        if let Some(input) = text.strip_prefix("Input:") {
            inputs += 1;
            if inputs > MAX_INPUTS {
                break;
            }
            // Only the first `:` separates: Windows names have one too. Some are empty.
            if let Some((tag, name)) = input.split_once(':')
                && let Some(tag) = number::<u32>(tag)
            {
                visit(Event::Input(tag, name));
            }
            continue;
        }
        if !content {
            content = text == "Content:";
            if let Some((key, value)) = text.split_once(':')
                && let Some(value) = number::<f64>(value)
            {
                match key {
                    "Unit" => unit = value,
                    "Magnification" => magnification = value,
                    "X Offset" => x_offset = value,
                    "Y Offset" => y_offset = value,
                    _ => {}
                }
            }
            continue;
        }
        if text == "Postamble:" {
            break;
        }

        let mut chars = text.chars();
        let Some(kind) = chars.next() else { continue };
        let rest = chars.as_str();
        match kind {
            '{' => {
                page = number::<usize>(rest);
                boxes.clear();
                page_source = None;
            }
            '}' => {
                page = None;
                boxes.clear();
            }
            '<' => forms += 1,
            '>' => forms = forms.saturating_sub(1),
            ']' | ')' => {
                if forms == 0 {
                    boxes.pop();
                }
            }
            '[' | '(' | 'x' | 'k' | 'g' | '$' | 'h' | 'v' | 'r' => {
                // tag,line[,column]:h,v[:width[,height,depth]]
                let mut parts = rest.split(':');
                let mut source = parts.next().unwrap_or_default().split(',');
                let source = (source.next().and_then(number::<u32>), source.next().and_then(number::<usize>));
                let point = parts.next().and_then(|p| p.split_once(',')).and_then(|(h, v)| {
                    let v = if v == "=" { Some(last_v) } else { number(v) };
                    Some((number::<i64>(h)?, v?))
                });
                // Every record counts for `=`, also those of other files.
                if let Some((_, v)) = point {
                    last_v = v;
                }
                if page.is_none() || forms > 0 {
                    continue;
                }
                if matches!(kind, '[' | '(') {
                    if boxes.is_empty() {
                        page_source = Some(source);
                    }
                    let mut size = parts.next().unwrap_or_default().split(',').map(number::<i64>);
                    let hbox = (|| {
                        let (h, v) = point?;
                        let (width, height, depth) = (size.next()??, size.next()??, size.next()??);
                        Some(Hbox { h, v, width, height, depth, source })
                    })();
                    if boxes.len() >= MAX_OPEN_BOXES {
                        break;
                    }
                    boxes.push(hbox.filter(|_| kind == '('));
                    continue;
                }
                let (Some(page), Some(&Some(hbox)), Some((h, v))) = (page, boxes.last(), point) else { continue };
                let (Some(tag), Some(line)) = source else { continue };
                let scale = unit * magnification / 1000.0;
                let points = |value: f64, offset: f64| (value * scale + offset) / SP_PER_POINT;
                visit(Event::Record(Record {
                    page,
                    tag,
                    line,
                    header: page_source == Some(source),
                    of_box: hbox.source == source,
                    h: points(h as f64, x_offset),
                    v: points(v as f64, y_offset),
                    left: points(hbox.h as f64, x_offset),
                    top: points(hbox.v as f64 - hbox.height as f64, y_offset),
                    width: points(hbox.width as f64, 0.0),
                    height: points(hbox.height as f64 + hbox.depth as f64, 0.0),
                }));
            }
            _ => {}
        }
    }
}

/// The place of the source line closest to `wanted` in the file that `is_file` recognizes.
pub fn find(data: impl BufRead, is_file: impl Fn(&str) -> bool, wanted: usize) -> Option<Place> {
    let mut tags = HashSet::new();
    let mut best = (usize::MAX, usize::MAX, true);
    let mut hits: Vec<Record> = Vec::new();
    read(data, |event| match event {
        Event::Input(tag, name) => {
            if !name.is_empty() && is_file(name) {
                tags.insert(tag);
            }
        }
        Event::Record(record) => {
            if !tags.contains(&record.tag) {
                return;
            }
            // The closest line, then the one before, then text rather than header or footer.
            let key = (record.line.abs_diff(wanted), record.line, record.header);
            if key < best {
                best = key;
                hits.clear();
            }
            if key == best && hits.len() < MAX_HITS {
                hits.push(record);
            }
        }
    });

    // The middle one: a header can carry the line that was being read when the page ended.
    hits.sort_by(|a, b| a.page.cmp(&b.page).then(a.v.total_cmp(&b.v)));
    let hit = hits.get(hits.len().checked_sub(1)? / 2)?;
    Some(Place { page: hit.page, x: hit.left, y: hit.top, width: hit.width, height: hit.height })
}

/// Smallest wins: box size with its distance, after the click, paragraph leftovers
/// after the click, distance, line.
type Key = (f64, bool, bool, f64, usize);

/// The file, as the data names it, and the line of what is at `x`, `y` on `page`.
/// The name is not checked: it can be of any file, also outside the project.
pub fn find_source(data: impl BufRead, page: usize, x: f64, y: f64) -> Option<(String, usize)> {
    // `max` skips NaN, which would make every line a match.
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let mut names = HashMap::new();
    let mut best: Option<(Key, u32)> = None;
    read(data, |event| match event {
        Event::Input(tag, name) => {
            names.insert(tag, name.to_owned());
        }
        Event::Record(r) => {
            let inside = (r.left..=r.left + r.width).contains(&x);
            if r.page != page || r.line == 0 || !inside || ![r.h, r.top, r.height].iter().all(|n| n.is_finite()) {
                return;
            }
            let gap = (r.top - y).max(y - (r.top + r.height)).max(0.0);
            if gap > MAX_GAP {
                return;
            }
            // The smallest box near the click, then the last record before it, or else the next one, but
            // not one that TeX added when it broke the paragraph.
            let key = (r.height + 10.0 * gap, r.h > x, r.h > x && r.of_box, (r.h - x).abs(), r.line);
            if best.is_none_or(|(smallest, _)| key < smallest) {
                best = Some((key, r.tag));
            }
        }
    });

    // Only the winner is looked up: without a name the answer is nothing, not its neighbour.
    let ((.., line), tag) = best?;
    names.remove(&tag).filter(|name| !name.is_empty()).map(|name| (name, line))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SP: i64 = 65782;

    /// Coordinates in whole points, to keep the fixtures readable.
    fn data(content: &str) -> String {
        format!(
            "SyncTeX Version:1\nInput:1:C:\\Tesi perché no\\main.tex\nInput:2:\nOutput:pdf\n\
             Magnification:1000\nUnit:{SP}\nX Offset:0\nY Offset:0\nContent:\n!1\n{content}Postamble:\nCount:1\n"
        )
    }

    fn lookup(text: &str, name: &str, line: usize) -> Option<(usize, i64)> {
        find(text.as_bytes(), |input| input.ends_with(name), line).map(|p| (p.page, p.y.round() as i64))
    }

    /// Lines 3 and 6 on page 1, line 6 goes on to page 2; the footers say line 9, like the pages.
    const PAGES: &str = "{1\n[1,9:0,900:500,900,0\n(1,3:10,100:400,8,2\nh1,3:10,100:0,0,0\nx1,3:20,=\n)\n\
        (1,6:10,200:400,8,2\nx1,6:20,200\n)\n(1,6:10,220:400,8,2\nk1,6:20,220:5\n)\n\
        (1,9:10,800:400,8,2\nk1,9:20,800:5\n)\n]\n}1\nInput:3:C:\\Tesi perché no\\capitoli/metodo.tex\n\
        {2\n[1,9:0,900:500,900,0\n(3,1:10,100:400,8,2\ng3,1:20,100\n)\n\
        (1,6:10,120:400,8,2\ng1,6:20,120\n)\n(1,9:10,800:400,8,2\nk1,9:20,800:5\n)\n]\n}2\n";

    #[test]
    fn finds_the_closest_line() {
        let text = data(PAGES);
        let main = |line| lookup(&text, "main.tex", line);
        assert_eq!(main(3), Some((1, 92)));
        // Before the first text (preamble) and between two lines: the closest, the earlier on a tie.
        assert_eq!(main(1), Some((1, 92)));
        assert_eq!(main(4), Some((1, 92)));
        assert_eq!(main(5), Some((1, 212)));
        // A line that goes across two pages: the middle record.
        assert_eq!(main(6), Some((1, 212)));
        // A line found only in footers: their box is where TeX was when it read it, so it will do.
        assert_eq!(main(9), Some((1, 792)));
        // A chapter named after `Content:`.
        assert_eq!(lookup(&text, "metodo.tex", 40), Some((2, 92)));
        assert_eq!(lookup(&text, "biblio.bib", 1), None);
    }

    #[test]
    fn prefers_text_to_headers_and_footers() {
        // Line 9 is in the footer of page 1, which ended while reading it, and in the text of page 2.
        let text = data(
            "{1\n[1,9:0,900:500,900,0\n(1,9:10,800:400,8,2\nk1,9:20,800:5\n)\n]\n}1\n\
             {2\n[1,12:0,900:500,900,0\n(1,9:10,100:400,8,2\nk1,9:20,100:5\n)\n]\n}2\n",
        );
        assert_eq!(lookup(&text, "main.tex", 9), Some((2, 92)));
    }

    #[test]
    fn converts_to_pdf_points() {
        let text = data("{1\n(1,1:72,100:300,8,2\nx1,1:80,100\n)\n}1\n")
            .replace("Magnification:1000", "Magnification:2000")
            .replace("X Offset:0", "X Offset:657818");
        let place = find(text.as_bytes(), |_| true, 1).unwrap();
        let close = |a: f64, b: f64| assert!((a - b).abs() < 0.01, "{a} {b}");
        close(place.x, 154.0);
        close(place.y, 184.0);
        close(place.width, 600.0);
        close(place.height, 20.0);
    }

    #[test]
    fn ignores_records_that_are_not_in_a_line_of_text() {
        // Directly in a column, outside a page, inside a form, or a box with nothing in it.
        let text = data(
            "x1,1:1,1\n{1\n(1,9:0,900:500,900,0\n[1,9:0,900:500,900,0\nh1,1:1,1:0,0,0\n(1,1:0,0:1,1,0\n)\n]\n)\n<4\n\
             (1,1:0,0:1,1,0\nx1,1:1,1\n)\n>\n}1\n",
        );
        assert_eq!(lookup(&text, "main.tex", 1), None);
    }

    #[test]
    fn stops_at_boxes_that_never_close() {
        let open = "(1,1:0,0:1,1,0\n".repeat(MAX_OPEN_BOXES + 1);
        assert_eq!(lookup(&data(&format!("{{1\n{open}x1,1:0,0\n")), "main.tex", 1), None);
    }

    #[test]
    fn survives_missing_and_damaged_data() {
        assert_eq!(lookup("", "main.tex", 1), None);
        assert_eq!(lookup("\u{1f}\u{8b}\0garbage\n[\n(x\nk:,\n", "main.tex", 1), None);
        let text = data(PAGES);
        for end in (0..text.len()).filter(|&end| text.is_char_boundary(end)) {
            lookup(&text[..end], "main.tex", 6);
        }
        let junk = data("{x\n)\n]\n>\n}\n{1\n(1,1\n(1,1:a,b:c\nx1,1:1,=\n$\né1\n");
        assert_eq!(lookup(&junk, "main.tex", 1), None);
    }

    /// A page-wide box with two lines of the left column, one of which has two source lines, and one
    /// of the right column. Then a line that comes from a package, one with no name and one unknown.
    const CLICKS: &str = "Input:3:/texmf/pacchetto.sty\n{1\n[1,50:0,900:600,900,0\n(1,40:50,300:500,200,0\n\
        x1,99:120,300\n(1,3:100,150:200,8,2\nx1,3:100,150\nx1,4:160,150\nx1,4:290,150\n)\n\
        (1,7:100,170:200,8,2\nx1,0:100,170\nx1,7:101,170\n)\n(1,20:350,150:200,8,2\nx1,20:350,150\n)\n)\n\
        (1,1:100,500:200,8,2\nx3,12:100,500\n)\n(1,1:100,515:200,20,2\nx1,60:100,515\n)\n\
        (1,1:100,600:200,8,2\nx2,1:100,600\n)\n(1,1:100,700:200,8,2\nx9,1:100,700\n)\n]\n}1\n";

    fn click(text: &str, x: f64, y: f64) -> Option<(String, usize)> {
        find_source(text.as_bytes(), 1, x, y)
    }

    #[test]
    fn finds_the_source_of_a_click() {
        let text = data(CLICKS);
        let line = |x, y| {
            click(&text, x, y).map(|(name, line)| {
                assert!(name.ends_with("main.tex"), "{name}");
                line
            })
        };
        // Two source lines in one box, up to the last word, and each column by itself.
        assert_eq!(line(130.0, 146.0), Some(3));
        assert_eq!(line(170.0, 146.0), Some(4));
        assert_eq!(line(299.0, 146.0), Some(4));
        assert_eq!(line(400.0, 146.0), Some(20));
        // Between two lines, inside the box of the page: the closest line, not the page. Line 0 never.
        assert_eq!(line(100.5, 159.0), Some(7));
        // Blank below the text, out of every box, and another page.
        assert_eq!(line(130.0, 800.0), None);
        assert_eq!(line(20.0, 146.0), None);
        assert_eq!(find_source(text.as_bytes(), 2, 130.0, 146.0), None);
        // The winner is given as it is, and without a name there is no answer, despite the neighbour.
        assert_eq!(click(&text, 130.0, 501.0), Some(("/texmf/pacchetto.sty".into(), 12)));
        assert_eq!(click(&text, 130.0, 598.0), None);
        assert_eq!(click(&text, 130.0, 698.0), None);
    }

    #[test]
    fn skips_what_broke_the_paragraph_only_after_the_click() {
        // The paragraph ends on line 4, which has text: a click on it is still on it.
        let text = data("{1\n(1,4:100,150:200,8,2\nx1,3:100,150\nx1,4:160,150\n)\n}1\n");
        assert_eq!(click(&text, 170.0, 146.0).map(|found| found.1), Some(4));
        // As pdfTeX writes a wrapped line: its first record names where the paragraph ended.
        let text = data("{1\n(1,8:100,150:200,8,2\nx1,8:110,150\nk1,3:112,150\n)\n}1\n");
        assert_eq!(click(&text, 101.0, 146.0).map(|found| found.1), Some(3));
    }

    #[test]
    fn applies_magnification_and_offset_to_clicks() {
        let text = data("{1\n(1,1:72,100:300,8,2\nx1,5:80,100\n)\n}1\n")
            .replace("Magnification:1000", "Magnification:2000")
            .replace("X Offset:0", "X Offset:657818");
        assert_eq!(click(&text, 750.0, 190.0).map(|found| found.1), Some(5));
        assert_eq!(click(&text, 100.0, 190.0), None);
    }

    #[test]
    fn survives_hostile_clicks_and_data() {
        let text = data(CLICKS);
        for bad in [f64::NAN, f64::INFINITY, f64::MAX] {
            assert_eq!(click(&text, bad, 146.0), None);
            assert_eq!(click(&text, 130.0, bad), None);
        }
        for unit in ["NaN", "inf", "1e308"] {
            assert_eq!(click(&text.replace(&format!("Unit:{SP}"), &format!("Unit:{unit}")), 130.0, 146.0), None);
        }
        let max = i64::MAX;
        click(&data(&format!("{{1\n(1,1:{max},{max}:{max},{max},{max}\nx1,1:{max},=\n)\n}}1\n")), 1.0, 1.0);
        let inputs = "Input:4:a\n".repeat(MAX_INPUTS + 1);
        assert_eq!(click(&data(&format!("{inputs}{CLICKS}")), 130.0, 146.0), None);
        for end in 0..text.len() {
            find_source(&text.as_bytes()[..end], 1, 130.0, 146.0);
        }
    }
}
