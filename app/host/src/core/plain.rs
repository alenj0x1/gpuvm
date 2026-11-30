// Text that came from a machine (or a client) made safe to show and log: no control characters, nothing that
// reorders text (a name that reads backwards) or hides in it, and bounded.

// The desktop app compiles this file too (src-tauri's backend.rs), so its confirmations drop the same characters.

// Invisible characters: Unicode's default-ignorable code points (bidi marks, overrides and isolates, zero-width
// characters, word joiners, fillers, variation selectors, tags), the annotation and hieroglyph format controls, and
// blanks that render as nothing (the null notehead, the empty braille pattern).
fn invisible(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}'
        | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{13430}'..='\u{1343f}'
        | '\u{1bca0}'..='\u{1bca3}' | '\u{1d159}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

// C0 and C1 controls, DEL, and the line and paragraph separators.
fn breaking(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}')
}

/// A character that never belongs in a name or a path shown to the person.
pub fn hidden(c: char) -> bool {
    breaking(c) || invisible(c)
}

/// At most `max` characters of `s`: controls and line breaks become spaces, invisible characters are dropped.
pub fn plain(s: &str, max: usize) -> String {
    s.chars().filter(|&c| !invisible(c)).map(|c| if breaking(c) { ' ' } else { c }).take(max).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_become_spaces_and_invisible_characters_go() {
        assert_eq!(plain("a\u{7}b\nc\r\td\u{85}e\u{9b}f\u{2028}g", 100), "a b c  d e f g");
        let sneaky = "inv\u{202e}fdp.exe\u{2066}x\u{2069}\u{200b}\u{200f}\u{2060}\u{2064}\u{feff}\u{ad}\u{180e}\u{e0041}\u{61c}";
        assert_eq!(plain(sneaky, 100), "invfdp.exex");
        assert!(sneaky.chars().filter(|&c| c != 'x' && !c.is_ascii_alphanumeric() && c != '.').all(hidden));
    }

    #[test]
    fn selectors_fillers_and_blank_glyphs_go_too() {
        for c in ['\u{fe00}', '\u{fe0f}', '\u{e0100}', '\u{e01ef}', '\u{13430}', '\u{1343f}', '\u{1d159}', '\u{2800}', '\u{fff0}',
            '\u{034f}', '\u{115f}', '\u{1160}', '\u{3164}', '\u{ffa0}', '\u{17b4}', '\u{17b5}', '\u{e0001}', '\u{e007f}']
        {
            assert!(hidden(c), "U+{:04X}", c as u32);
        }
        assert_eq!(plain("a\u{fe0f}b\u{e0100}c\u{3164}d", 100), "abcd");
        assert!(!hidden('\u{fffd}') && !hidden('\u{2801}') && !hidden('\u{13429}'));
    }

    #[test]
    fn plain_text_stays_and_is_bounded() {
        assert_eq!(plain("Año café 日本 ✓", 100), "Año café 日本 ✓");
        assert_eq!(plain("abcdef", 3), "abc");
        assert_eq!(plain("\u{202e}\u{202e}abc", 2), "ab");
        assert!(!hidden('a') && !hidden(' ') && !hidden('é'));
    }
}
