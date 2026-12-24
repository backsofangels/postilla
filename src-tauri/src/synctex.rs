//! Reads SyncTeX data, to find where a line of the source ended up in the PDF.

use std::collections::HashSet;
use std::io::BufRead;

use serde::Serialize;

/// SyncTeX counts in scaled points, the PDF in points of 1/72 of an inch.
const SP_PER_POINT: f64 = 65781.76;
/// Far more than a real page nests: beyond this the data is not to be trusted.
const MAX_OPEN_BOXES: usize = 10_000;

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
}

fn number<T: std::str::FromStr>(text: &str) -> Option<T> {
    text.trim().parse().ok()
}

/// The place of the source line closest to `wanted` in the file that `is_file` recognizes.
/// Damaged or cut data gives what could be read before the damage.
pub fn find(mut data: impl BufRead, is_file: impl Fn(&str) -> bool, wanted: usize) -> Option<Place> {
    let (mut unit, mut magnification, mut x_offset, mut y_offset) = (1.0, 1000.0, 0.0, 0.0);
    let mut content = false;
    let mut tags = HashSet::new();
    let mut page = None;
    let mut forms = 0usize;
    // The open boxes of the page: `None` for a vertical one.
    let mut boxes: Vec<Option<Hbox>> = Vec::new();
    // Headers and footers carry the same file and line as the box of the whole page.
    let mut page_source = None;
    let mut last_v = 0;
    let mut best = (usize::MAX, usize::MAX, true);
    let mut hits: Vec<(usize, i64, Hbox)> = Vec::new();

    let mut bytes = Vec::new();
    loop {
        bytes.clear();
        // A line without its end is a cut file: its numbers cannot be trusted.
        if data.read_until(b'\n', &mut bytes).is_err() || bytes.pop() != Some(b'\n') {
            break;
        }
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim_end_matches('\r');

        if let Some(input) = text.strip_prefix("Input:") {
            // Only the first `:` separates: Windows names have one too. Tectonic leaves some empty.
            if let Some((tag, name)) = input.split_once(':')
                && !name.is_empty()
                && is_file(name)
                && let Some(tag) = number::<u32>(tag)
            {
                tags.insert(tag);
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
                        Some(Hbox { h, v, width, height, depth })
                    })();
                    if boxes.len() >= MAX_OPEN_BOXES {
                        break;
                    }
                    boxes.push(hbox.filter(|_| kind == '('));
                    continue;
                }
                let (Some(page), Some(&Some(hbox)), Some((_, v))) = (page, boxes.last(), point) else { continue };
                let (Some(tag), Some(line)) = source else { continue };
                if !tags.contains(&tag) {
                    continue;
                }
                // The closest line, then the one before, then text rather than header or footer.
                let key = (line.abs_diff(wanted), line, page_source == Some(source));
                if key < best {
                    best = key;
                    hits.clear();
                }
                if key == best {
                    hits.push((page, v, hbox));
                }
            }
            _ => {}
        }
    }

    // The middle one: a header can carry the line that was being read when the page ended.
    hits.sort_by_key(|&(page, v, _)| (page, v));
    let &(page, _, hbox) = hits.get(hits.len().checked_sub(1)? / 2)?;
    let scale = unit * magnification / 1000.0;
    let points = |value: f64, offset: f64| (value * scale + offset) / SP_PER_POINT;
    Some(Place {
        page,
        x: points(hbox.h as f64, x_offset),
        y: points(hbox.v as f64 - hbox.height as f64, y_offset),
        width: points(hbox.width as f64, 0.0),
        height: points(hbox.height as f64 + hbox.depth as f64, 0.0),
    })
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
}
