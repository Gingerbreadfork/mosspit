//! Text a person reads before allowing something, with every character that could hide or
//! disguise part of it written out as its code point.

use std::fmt::Write;

/// The text with each hidden, reordering or look-alike character shown as `<U+XXXX>`.
/// Newlines, tabs and plain spaces stay as they are.
pub fn reveal(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if hides(c) {
            let _ = write!(out, "<U+{:04X}>", u32::from(c));
        } else {
            out.push(c);
        }
    }
    out
}

/// Whether a character can't be seen, moves the text around it, or looks like a plain space
/// or line break while being something else.
pub fn hides(c: char) -> bool {
    match c {
        '\n' | '\t' | ' ' => false,
        // Control characters, and every space and line break that isn't a plain one.
        _ if c.is_control() || c.is_whitespace() => true,
        _ => FORMAT
            .iter()
            .chain(INVISIBLE)
            .any(|range| range.contains(&c)),
    }
}

/// Unicode's format characters: the bidirectional controls and isolates, zero-width
/// characters, the byte order mark, soft hyphen and tag characters among them.
const FORMAT: &[std::ops::RangeInclusive<char>] = &[
    '\u{00AD}'..='\u{00AD}',
    '\u{0600}'..='\u{0605}',
    '\u{061C}'..='\u{061C}',
    '\u{06DD}'..='\u{06DD}',
    '\u{070F}'..='\u{070F}',
    '\u{0890}'..='\u{0891}',
    '\u{08E2}'..='\u{08E2}',
    '\u{180E}'..='\u{180E}',
    '\u{200B}'..='\u{200F}',
    '\u{202A}'..='\u{202E}',
    '\u{2060}'..='\u{2064}',
    '\u{2066}'..='\u{206F}',
    '\u{FEFF}'..='\u{FEFF}',
    '\u{FFF9}'..='\u{FFFB}',
    '\u{110BD}'..='\u{110BD}',
    '\u{110CD}'..='\u{110CD}',
    '\u{13430}'..='\u{1343F}',
    '\u{1BCA0}'..='\u{1BCA3}',
    '\u{1D173}'..='\u{1D17A}',
    '\u{E0001}'..='\u{E0001}',
    '\u{E0020}'..='\u{E007F}',
];

/// Characters outside the format class that draw nothing or a blank: joiners, fillers,
/// variation selectors and the blank braille pattern.
const INVISIBLE: &[std::ops::RangeInclusive<char>] = &[
    '\u{034F}'..='\u{034F}',
    '\u{115F}'..='\u{1160}',
    '\u{17B4}'..='\u{17B5}',
    '\u{180B}'..='\u{180D}',
    '\u{180F}'..='\u{180F}',
    '\u{2800}'..='\u{2800}',
    '\u{3164}'..='\u{3164}',
    '\u{FE00}'..='\u{FE0F}',
    '\u{FFA0}'..='\u{FFA0}',
    '\u{E0100}'..='\u{E01EF}',
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_newlines_tabs_and_spaces_are_left_alone() {
        let text = "rm -rf build\n\n\tcd ~ && ls\n";
        assert_eq!(reveal(text), text);
        assert_eq!(reveal("café ünïcode 日本 🙂"), "café ünïcode 日本 🙂");
    }

    #[test]
    fn bidirectional_controls_and_isolates_are_shown() {
        assert_eq!(reveal("echo ok #\u{202E}fr- mr"), "echo ok #<U+202E>fr- mr");
        for c in [
            '\u{061C}', '\u{200E}', '\u{200F}', '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}',
            '\u{202E}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
        ] {
            assert_eq!(reveal(&c.to_string()), format!("<U+{:04X}>", u32::from(c)));
        }
    }

    #[test]
    fn zero_width_characters_and_the_byte_order_mark_are_shown() {
        assert_eq!(
            reveal("r\u{200B}m\u{200C}\u{200D}\u{2060}\u{FEFF}"),
            "r<U+200B>m<U+200C><U+200D><U+2060><U+FEFF>"
        );
        assert_eq!(reveal("soft\u{00AD}hyphen"), "soft<U+00AD>hyphen");
    }

    #[test]
    fn control_characters_other_than_newline_and_tab_are_shown() {
        assert_eq!(
            reveal("a\rb\u{0}c\u{1B}[2Kd\u{7F}e\u{85}f\u{9B}"),
            "a<U+000D>b<U+0000>c<U+001B>[2Kd<U+007F>e<U+0085>f<U+009B>"
        );
    }

    #[test]
    fn spaces_and_line_breaks_that_only_look_plain_are_shown() {
        assert_eq!(
            reveal("rm\u{00A0}-rf\u{2003}~\u{3000}x\u{2028}y\u{2029}z\u{000B}\u{000C}"),
            "rm<U+00A0>-rf<U+2003>~<U+3000>x<U+2028>y<U+2029>z<U+000B><U+000C>"
        );
    }

    #[test]
    fn tags_variation_selectors_and_blank_fillers_are_shown() {
        assert_eq!(reveal("a\u{E0041}\u{E007F}"), "a<U+E0041><U+E007F>");
        assert_eq!(reveal("a\u{FE0F}\u{E0100}"), "a<U+FE0F><U+E0100>");
        assert_eq!(
            reveal("\u{034F}\u{115F}\u{3164}\u{2800}\u{FFA0}\u{180E}"),
            "<U+034F><U+115F><U+3164><U+2800><U+FFA0><U+180E>"
        );
    }
}
