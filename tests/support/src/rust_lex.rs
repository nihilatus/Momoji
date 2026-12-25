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

fn skip_whitespace(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

fn read_word(chars: &[char], start: usize) -> (String, usize) {
    let mut i = start;
    while i < chars.len() && is_ident_char(chars[i]) {
        i += 1;
    }
    (chars[start..i].iter().collect(), i)
}

fn match_delim(chars: &[char], start: usize, open_c: char, close_c: char) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        if chars[i] == open_c {
            depth += 1;
        } else if chars[i] == close_c {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// If an outer `#[cfg(test)]` attribute starts at `start` (whitespace
/// tolerant), return the index just past its closing `]`. Rejects inner
/// `#![cfg(test)]`, `#[cfg(not(test))]`, and `#[cfg_attr(test, ...)]`.
fn parse_cfg_test_attr(chars: &[char], start: usize) -> Option<usize> {
    if chars.get(start) != Some(&'#') {
        return None;
    }
    let j = skip_whitespace(chars, start + 1);
    if chars.get(j) != Some(&'[') {
        return None;
    }
    let j = skip_whitespace(chars, j + 1);
    let (cfg_word, after_cfg) = read_word(chars, j);
    if cfg_word != "cfg" {
        return None;
    }
    let j = skip_whitespace(chars, after_cfg);
    if chars.get(j) != Some(&'(') {
        return None;
    }
    let j = skip_whitespace(chars, j + 1);
    let (inner_word, after_inner) = read_word(chars, j);
    if inner_word != "test" {
        return None;
    }
    let j = skip_whitespace(chars, after_inner);
    if chars.get(j) != Some(&')') {
        return None;
    }
    let j = skip_whitespace(chars, j + 1);
    if chars.get(j) != Some(&']') {
        return None;
    }
    Some(j + 1)
}

/// Given the position immediately after `#[cfg(test)]`, skip any stacked
/// outer `#[...]` attributes and return the exclusive char end index of the
/// annotated block, item, struct/literal field, enum variant, or match arm.
fn parse_cfg_test_target_end(chars: &[char], mut pos: usize) -> Option<usize> {
    loop {
        pos = skip_whitespace(chars, pos);
        if chars.get(pos) == Some(&'#') {
            let j = skip_whitespace(chars, pos + 1);
            if chars.get(j) == Some(&'[') {
                if let Some(end) = match_delim(chars, j, '[', ']') {
                    pos = end;
                    continue;
                }
            }
        }
        break;
    }
    pos = skip_whitespace(chars, pos);
    if pos >= chars.len() {
        return None;
    }
    // 1. Block expression: `#[cfg(test)] { ... }`.
    if chars[pos] == '{' {
        return match_delim(chars, pos, '{', '}');
    }

    // Peek past visibility and modifiers to classify the item keyword.
    let mut scan = pos;
    let (word, after) = read_word(chars, scan);
    if word == "pub" {
        scan = skip_whitespace(chars, after);
        if chars.get(scan) == Some(&'(') {
            scan = match_delim(chars, scan, '(', ')')?;
            scan = skip_whitespace(chars, scan);
        }
    }
    loop {
        let (mod_word, next_pos) = read_word(chars, scan);
        if matches!(mod_word.as_str(), "default" | "unsafe" | "async" | "extern") {
            scan = skip_whitespace(chars, next_pos);
            continue;
        }
        break;
    }
    let (mut kw, kw_after) = read_word(chars, scan);
    if kw == "const" {
        let peek_pos = skip_whitespace(chars, kw_after);
        let (peek_word, _) = read_word(chars, peek_pos);
        if matches!(peek_word.as_str(), "fn" | "unsafe") {
            kw = "fn".to_string();
        }
    }

    // 2. Semicolon-only items (`use a::{b, c};`, `type`, `const`, `static`).
    if matches!(kw.as_str(), "use" | "type" | "const" | "static") {
        let mut k = pos;
        let (mut pd, mut bd, mut cd) = (0usize, 0usize, 0usize);
        while k < chars.len() {
            match chars[k] {
                '(' => pd += 1,
                ')' => pd = pd.saturating_sub(1),
                '[' => bd += 1,
                ']' => bd = bd.saturating_sub(1),
                '{' => cd += 1,
                '}' => cd = cd.saturating_sub(1),
                ';' if pd == 0 && bd == 0 && cd == 0 => return Some(k + 1),
                _ => {}
            }
            k += 1;
        }
        return None;
    }

    // 3. Brace-or-semicolon items (`mod`, `fn`, `struct`, `enum`, `trait`,
    //    `impl`, `union`, `macro_rules`).
    if matches!(
        kw.as_str(),
        "mod" | "fn" | "struct" | "enum" | "trait" | "impl" | "union" | "macro_rules"
    ) {
        let mut k = pos;
        let (mut pd, mut bd) = (0usize, 0usize);
        while k < chars.len() {
            match chars[k] {
                '(' => pd += 1,
                ')' => pd = pd.saturating_sub(1),
                '[' => bd += 1,
                ']' => bd = bd.saturating_sub(1),
                '{' if pd == 0 && bd == 0 => return match_delim(chars, k, '{', '}'),
                ';' if pd == 0 && bd == 0 => return Some(k + 1),
                _ => {}
            }
            k += 1;
        }
        return None;
    }

    // 4. Sub-items (struct field, struct literal field, enum variant, match arm).
    let mut k = pos;
    let (mut pd, mut bd) = (0usize, 0usize);
    while k < chars.len() {
        match chars[k] {
            '(' => pd += 1,
            ')' => pd = pd.saturating_sub(1),
            '[' => bd += 1,
            ']' => bd = bd.saturating_sub(1),
            '{' if pd == 0 && bd == 0 => {
                let end = match_delim(chars, k, '{', '}')?;
                let after_brace = skip_whitespace(chars, end);
                if chars.get(after_brace) == Some(&'=') && chars.get(after_brace + 1) == Some(&'>')
                {
                    k = after_brace + 2;
                    continue;
                }
                if chars.get(after_brace) == Some(&',') {
                    return Some(after_brace + 1);
                }
                return Some(end);
            }
            ',' | ';' if pd == 0 && bd == 0 => return Some(k + 1),
            // Stop before the enclosing block's closing brace.
            '}' if pd == 0 && bd == 0 => return Some(k),
            _ => {}
        }
        k += 1;
    }
    None
}

/// Find sorted, non-overlapping char-index `(start, end)` ranges for every
/// outer `#[cfg(test)]` block, item, struct/literal field, enum variant, or
/// match arm, plus bare `mod tests { ... }` blocks, in comment/string-stripped
/// Rust source.
pub fn find_cfg_test_ranges(stripped: &str) -> Vec<(usize, usize)> {
    let chars: Vec<char> = stripped.chars().collect();
    let len = chars.len();
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    let mut i = 0usize;

    while i < len {
        if let Some(after_attr) = parse_cfg_test_attr(&chars, i) {
            if let Some(end) = parse_cfg_test_target_end(&chars, after_attr) {
                ranges.push((i, end));
                i = end;
                continue;
            }
        }
        let prev_is_ident = i > 0 && is_ident_char(chars[i - 1]);
        if !prev_is_ident && (chars[i].is_ascii_alphabetic() || chars[i] == '_') {
            let (word, after) = read_word(&chars, i);
            if word == "mod" {
                let p = skip_whitespace(&chars, after);
                let (name, after_name) = read_word(&chars, p);
                if name == "tests" {
                    let p2 = skip_whitespace(&chars, after_name);
                    if chars.get(p2) == Some(&'{') {
                        if let Some(end) = match_delim(&chars, p2, '{', '}') {
                            ranges.push((i, end));
                            i = end;
                            continue;
                        }
                    }
                }
            }
            i = after.max(i + 1);
            continue;
        }
        i += 1;
    }

    ranges.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for range in ranges {
        if let Some(last) = merged.last_mut() {
            if range.0 < last.1 {
                last.1 = last.1.max(range.1);
                continue;
            }
        }
        merged.push(range);
    }
    merged
}

/// Blank non-newline characters within `ranges` (char indices), preserving
/// total length and line numbers.
pub fn apply_char_ranges(input: &str, ranges: &[(usize, usize)]) -> String {
    if ranges.is_empty() {
        return input.to_string();
    }
    let mut chars: Vec<char> = input.chars().collect();
    for &(start, end) in ranges {
        let end = end.min(chars.len());
        for slot in chars.iter_mut().take(end).skip(start) {
            if *slot != '\n' {
                *slot = ' ';
            }
        }
    }
    chars.into_iter().collect()
}

/// Returns `(masked_original, stripped, strings_preserved)` views of `input`
/// with every `#[cfg(test)]` item/sub-item and bare `mod tests {}` block
/// blanked out (newlines preserved).
pub fn mask_test_code(input: &str) -> (String, String, String) {
    let stripped_plain = strip_comments_and_maybe_strings(input, false);
    let ranges = find_cfg_test_ranges(&stripped_plain);
    let masked_original = apply_char_ranges(input, &ranges);
    let stripped = apply_char_ranges(&stripped_plain, &ranges);
    let preserved_plain = strip_comments_and_maybe_strings(input, true);
    let preserved = apply_char_ranges(&preserved_plain, &ranges);
    (masked_original, stripped, preserved)
}

/// Count non-test source lines (`input.lines().count()` minus distinct lines
/// covered by `find_cfg_test_ranges`). Used by the product-line ratchet guard.
pub fn count_product_lines(input: &str) -> usize {
    let total_lines = input.lines().count();
    let stripped = strip_comments_and_strings(input);
    let ranges = find_cfg_test_ranges(&stripped);
    if ranges.is_empty() {
        return total_lines;
    }

    let mut line_starts = Vec::with_capacity(total_lines + 1);
    line_starts.push(0usize);
    for (char_idx, ch) in input.chars().enumerate() {
        if ch == '\n' {
            line_starts.push(char_idx + 1);
        }
    }

    let mut masked_lines = 0usize;
    let mut last_counted = 0usize;
    for (start, end) in ranges {
        if start >= end {
            continue;
        }
        let first = line_starts
            .partition_point(|&ls| ls <= start)
            .min(total_lines);
        let last = line_starts.partition_point(|&ls| ls < end).min(total_lines);
        if first > 0 && last >= first {
            let start_line = first.max(last_counted + 1);
            if last >= start_line {
                masked_lines += last - start_line + 1;
                last_counted = last;
            }
        }
    }
    total_lines.saturating_sub(masked_lines)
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

    #[test]
    fn masks_cfg_test_modules_and_stacked_attrs() {
        let input = "\
fn prod() {}
#[cfg(test)]
mod tests {
    fn t() {}
}
mod tests {
    fn bare() {}
}
#[cfg(test)]
#[path = \"other/tests.rs\"]
mod external_tests;
#[cfg(not(test))]
fn keep_me() {}
";
        let (masked, stripped, _) = mask_test_code(input);
        assert_shape_preserved(input, &masked);
        assert_shape_preserved(input, &stripped);
        assert!(masked.contains("fn prod() {}"));
        assert!(masked.contains("fn keep_me() {}"));
        assert!(!masked.contains("fn t()"));
        assert!(!masked.contains("fn bare()"));
        assert!(!masked.contains("external_tests"));
        // Only `fn prod() {}`, `#[cfg(not(test))]`, `fn keep_me() {}` remain.
        assert_eq!(count_product_lines(input), 3);
    }

    #[test]
    fn masks_cfg_test_items_uses_structs_impls_and_fns() {
        let input = "\
#[cfg(test)]
use crate::a::{b, c};
#[cfg(test)]
pub struct NullDisplay;
#[cfg(test)]
impl Display for NullDisplay {
    fn draw(&self) {}
}
#[cfg(test)]
pub const fn helper() -> usize {
    1
}
#[cfg(test)]
pub const LIMIT: usize = 42;
pub fn live() {}
";
        let (masked, _, _) = mask_test_code(input);
        assert_shape_preserved(input, &masked);
        assert!(!masked.contains("use crate::a"));
        assert!(!masked.contains("NullDisplay"));
        assert!(!masked.contains("helper"));
        assert!(!masked.contains("LIMIT"));
        assert!(masked.contains("pub fn live() {}"));
        assert_eq!(count_product_lines(input), 1);
    }

    #[test]
    fn masks_cfg_test_subitems_variants_fields_arms_and_blocks() {
        let input = "\
enum Backing {
    #[cfg(test)]
    Owned(Vec<u8>),
    Mmap,
}
struct Cache {
    real: usize,
    #[cfg(test)]
    hits: usize,
}
fn f(b: Backing, c: &mut Cache) -> usize {
    #[cfg(test)]
    {
        c.hits += 1;
    }
    match b {
        #[cfg(test)]
        Backing::Owned(v) => v.len(),
        #[cfg(test)]
        Backing::Owned(_) => {}
        Backing::Mmap => c.real,
    }
}
fn g(x: Option<usize>) -> usize {
    match x {
        #[cfg(test)]
        Some(v) => {
            v
        }
        _ => 0,
    }
}
";
        let (masked, _, _) = mask_test_code(input);
        assert_shape_preserved(input, &masked);
        assert!(!masked.contains("Owned"));
        assert!(!masked.contains("hits"));
        assert!(!masked.contains("Some(v)"));
        assert!(masked.contains("Mmap"));
        assert!(masked.contains("real: usize"));
        assert!(masked.contains("Backing::Mmap => c.real"));
        assert!(masked.contains("_ => 0,"));
        // Total 32 lines minus 16 masked lines = 16 product lines.
        assert_eq!(input.lines().count(), 32);
        assert_eq!(count_product_lines(input), 16);
    }

    #[test]
    fn cfg_test_attr_rejects_inner_not_and_cfg_attr() {
        let input = "\
#![cfg(test)]
#[cfg(not(test))]
fn real_a() {}
#[cfg_attr(test, allow(dead_code))]
fn real_b() {}
";
        let (masked, _, _) = mask_test_code(input);
        assert!(masked.contains("fn real_a() {}"));
        assert!(masked.contains("fn real_b() {}"));
        assert_eq!(count_product_lines(input), 5);
    }
}
