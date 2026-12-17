//! Shared Rust lexical scanning for the `arch_deps` and `repo_hygiene`
//! guard tests.
//!
//! Pure `std` only: hand-written scanners that blank comments and
//! string/char literal contents while preserving length and newlines,
//! so line numbers reported against stripped source match the original
//! file. Rust block comments nest; raw strings (`r"..."`, `r#"..."#`,
//! `br"..."`) are recognized, and char literals are distinguished from
//! lifetimes (for example `'"'` is a char, while `'a` in `&'a str` is a
//! lifetime).

/// Whether `c` can appear in a Rust identifier (ASCII approximation
/// sufficient for the guard scans).
pub fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// If a string literal starts at `start`, return its exclusive end index
/// (just past the closing delimiter, or `chars.len()` if unterminated).
/// Covers plain, byte, raw, and raw-byte strings.
pub fn scan_string_literal(chars: &[char], start: usize, prev_is_ident: bool) -> Option<usize> {
    let len = chars.len();
    if !prev_is_ident {
        let prefix_len = if chars[start] == 'b' && start + 1 < len && chars[start + 1] == 'r' {
            Some(2)
        } else if chars[start] == 'r' {
            Some(1)
        } else {
            None
        };
        if let Some(prefix_len) = prefix_len {
            let mut j = start + prefix_len;
            let mut hashes = 0usize;
            while j < len && chars[j] == '#' {
                hashes += 1;
                j += 1;
            }
            if j < len && chars[j] == '"' {
                let mut k = j + 1;
                while k < len {
                    if chars[k] == '"'
                        && (0..hashes).all(|h| k + 1 + h < len && chars[k + 1 + h] == '#')
                    {
                        return Some(k + 1 + hashes);
                    }
                    k += 1;
                }
                return Some(len);
            }
        }
    }
    let quote =
        if !prev_is_ident && chars[start] == 'b' && start + 1 < len && chars[start + 1] == '"' {
            start + 1
        } else if chars[start] == '"' {
            start
        } else {
            return None;
        };
    let mut k = quote + 1;
    while k < len {
        if chars[k] == '\\' {
            k = (k + 2).min(len);
            continue;
        }
        if chars[k] == '"' {
            return Some(k + 1);
        }
        k += 1;
    }
    Some(len)
}

/// If a char/byte-char literal starts at `start`, return the inclusive
/// index of its closing quote. Lifetimes such as `'a` return `None`.
fn scan_char_literal_end(chars: &[char], start: usize, prev_is_ident: bool) -> Option<usize> {
    let len = chars.len();
    let quote =
        if !prev_is_ident && chars[start] == 'b' && start + 1 < len && chars[start + 1] == '\'' {
            start + 1
        } else if chars[start] == '\'' {
            start
        } else {
            return None;
        };
    if quote + 1 < len && chars[quote + 1] == '\\' {
        let mut k = quote + 1;
        while k < len && chars[k] != '\n' {
            if chars[k] == '\\' {
                k = (k + 2).min(len);
                continue;
            }
            if chars[k] == '\'' {
                return Some(k);
            }
            k += 1;
        }
        None
    } else if quote + 2 < len
        && chars[quote + 1] != '\''
        && chars[quote + 1] != '\n'
        && chars[quote + 2] == '\''
    {
        Some(quote + 2)
    } else {
        None
    }
}

/// Blank comments (always) and string/char literal contents (unless
/// `preserve_strings`). Length and newlines are preserved.
pub fn strip_comments_and_maybe_strings(input: &str, preserve_strings: bool) -> String {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut out: Vec<char> = Vec::with_capacity(len);
    let mut i = 0usize;

    while i < len {
        if chars[i] == '/' && i + 1 < len && chars[i + 1] == '/' {
            while i < len && chars[i] != '\n' {
                out.push(' ');
                i += 1;
            }
            continue;
        }
        if chars[i] == '/' && i + 1 < len && chars[i + 1] == '*' {
            let mut depth = 0usize;
            while i < len {
                if chars[i] == '/' && i + 1 < len && chars[i + 1] == '*' {
                    depth += 1;
                    out.push(' ');
                    out.push(' ');
                    i += 2;
                    continue;
                }
                if chars[i] == '*' && i + 1 < len && chars[i + 1] == '/' {
                    depth -= 1;
                    out.push(' ');
                    out.push(' ');
                    i += 2;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                out.push(if chars[i] == '\n' { '\n' } else { ' ' });
                i += 1;
            }
            continue;
        }

        let prev_is_ident = i > 0 && is_ident_char(chars[i - 1]);
        if let Some(end) = scan_string_literal(&chars, i, prev_is_ident) {
            for &ch in &chars[i..end] {
                if preserve_strings || ch == '\n' {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
            }
            i = end;
            continue;
        }

        if let Some(end) = scan_char_literal_end(&chars, i, prev_is_ident) {
            for &ch in &chars[i..=end] {
                if preserve_strings || ch == '\n' {
                    out.push(ch);
                } else {
                    out.push(' ');
                }
            }
            i = end + 1;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out.into_iter().collect()
}

/// Replace comments and string/char literal contents with spaces.
/// Newlines are preserved so reported line numbers match the original
/// file.
pub fn strip_comments_and_strings(input: &str) -> String {
    strip_comments_and_maybe_strings(input, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_shape_preserved(input: &str, stripped: &str) {
        let in_chars: Vec<char> = input.chars().collect();
        let out_chars: Vec<char> = stripped.chars().collect();
        assert_eq!(in_chars.len(), out_chars.len(), "length changed: {input:?}");
        for (a, b) in in_chars.iter().zip(&out_chars) {
            assert_eq!(
                *a == '\n',
                *b == '\n',
                "newline moved: {input:?} -> {stripped:?}"
            );
        }
    }

    #[test]
    fn blanks_escaped_quotes_in_plain_and_byte_strings() {
        let input = r#"let s = "a\"b crate::ui::Hidden"; let t = b"x\"y"; crate::writer::Real;"#;
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert!(!stripped.contains("Hidden"), "{stripped:?}");
        assert!(stripped.contains("crate::writer::Real"), "{stripped:?}");
    }

    #[test]
    fn blanks_raw_and_raw_byte_strings_with_hashes() {
        let input = "let a = r\"crate::ui::Hidden\"; let b = r#\"x \" y crate::app::Hidden\"#; let c = br##\"z \"# w\"##; crate::writer::Real;";
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert!(!stripped.contains("Hidden"), "{stripped:?}");
        assert!(stripped.contains("crate::writer::Real"), "{stripped:?}");

        let chars: Vec<char> = "r##\"a \"# b\"##".chars().collect();
        assert_eq!(scan_string_literal(&chars, 0, false), Some(chars.len()));
        let plain: Vec<char> = "\"ab\"".chars().collect();
        assert_eq!(scan_string_literal(&plain, 0, false), Some(4));
        let unterminated: Vec<char> = "\"ab".chars().collect();
        assert_eq!(scan_string_literal(&unterminated, 0, false), Some(3));
        // A `b`/`r` glued to a preceding identifier is not a prefix.
        let glued: Vec<char> = "ab\"x\"".chars().collect();
        assert_eq!(scan_string_literal(&glued, 1, true), None);
    }

    #[test]
    fn blanks_nested_block_comments_until_outer_close() {
        let input = "/* outer crate::ui::Hidden /* inner crate::app::Hidden */ still crate::bluetooth::Hidden */ crate::writer::Real;";
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert!(!stripped.contains("Hidden"), "{stripped:?}");
        assert!(stripped.contains("crate::writer::Real"), "{stripped:?}");
        assert!(
            stripped.trim_start().is_empty() || !stripped.contains("outer"),
            "{stripped:?}"
        );
    }

    #[test]
    fn blanks_line_comments_but_keeps_following_lines() {
        let input = "// crate::ui::Hidden\ncrate::writer::Real;";
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert_eq!(stripped.lines().nth(1), Some("crate::writer::Real;"));
    }

    #[test]
    fn distinguishes_char_literals_from_lifetimes() {
        // `'"'` and `'\''` are char literals; `&'a` is a lifetime that
        // must survive untouched, along with the code around it.
        let input = r#"fn f<'a>(x: &'a str) { let q = '"'; let e = '\''; let b = b'\''; crate::writer::Real; }"#;
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert!(stripped.contains("&'a str"), "{stripped:?}");
        assert!(!stripped.contains('"'), "{stripped:?}");
        assert!(stripped.contains("crate::writer::Real"), "{stripped:?}");
        assert_eq!(strip_comments_and_strings("a='x';"), "a=   ;");
        assert_eq!(strip_comments_and_strings("a='\\n';"), "a=    ;");
    }

    #[test]
    fn preserves_newlines_inside_multiline_strings_and_comments() {
        let input = "let s = \"one\ntwo crate::ui::Hidden\nthree\";\n/* block\ncomment */\ncrate::writer::Real;";
        let stripped = strip_comments_and_strings(input);
        assert_shape_preserved(input, &stripped);
        assert_eq!(stripped.matches('\n').count(), input.matches('\n').count());
        assert!(!stripped.contains("Hidden"), "{stripped:?}");
        assert_eq!(stripped.lines().last(), Some("crate::writer::Real;"));
    }

    #[test]
    fn preserve_strings_keeps_literals_but_still_blanks_comments() {
        let input =
            "// crate::ui::Hidden\nlet s = \"crate::app::Kept\"; /* crate::bluetooth::Hidden */";
        let stripped = strip_comments_and_maybe_strings(input, true);
        assert_shape_preserved(input, &stripped);
        assert!(!stripped.contains("Hidden"), "{stripped:?}");
        assert!(stripped.contains("crate::app::Kept"), "{stripped:?}");
    }
}
