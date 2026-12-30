use super::json::{parse_json, JsonValue};
use super::mmlx_writer::CompiledEntry;
use super::zip_reader::ZipArchive;
use std::collections::BTreeSet;
use std::io;
use std::path::Path;

const KNOWN_CLASSES: &[&str] = &[
    "full",
    "head",
    "body",
    "level0",
    "level1",
    "level2",
    "level3",
    "level4",
    "カナ",
    "表記",
    "gaiji",
    "sanko",
    "旧かな",
    "ruigo-items",
    "原綴",
    "子見出し",
    "書き方",
    "使い方",
    "注意",
    "書き分け",
    "kakiwake",
    "shikiri",
    "red",
    "読み分け",
    "hinkaku",
    "品格",
    "columntitle",
    "語源",
    "yomiwake",
    "数",
    "img",
    "bunkei",
    "img-title",
    "fill",
];
const BLOCK_CLASSES: &[&str] = &[
    "level0",
    "level1",
    "level2",
    "level3",
    "level4",
    "sanko",
    "kakiwake",
    "yomiwake",
    "hinkaku",
    "bunkei",
    "column",
    "columntitle",
    "ruigo-items",
];
const MAX_CHILD_ITEMS_SHOWN: usize = 12;
const MAX_BRIEF_NOTE_CHARS: usize = 36;

#[derive(Debug, Default, Clone)]
pub struct MeikyoStats {
    pub raw_entries: usize,
    pub compiled_entries: usize,
    pub empty_readings_normalized: usize,
    pub gaiji_mapped: usize,
    pub gaiji_fallback: usize,
    pub unknown_classes: BTreeSet<String>,
}

pub fn parse_meikyo_zip(path: &Path) -> io::Result<(Vec<CompiledEntry>, MeikyoStats)> {
    let archive = ZipArchive::open(path)?;
    let banks = archive.list_term_banks();
    if banks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no term_bank_*.json found in {}", path.display()),
        ));
    }
    let mut entries = Vec::new();
    let mut stats = MeikyoStats::default();
    for bank in banks {
        let bytes = archive.read_entry(&bank)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, format!("{bank}: invalid UTF-8"))
        })?;
        parse_meikyo_term_bank(&text, &mut entries, &mut stats)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{bank}: {err}")))?;
    }
    Ok((entries, stats))
}

pub fn parse_meikyo_term_bank(
    json_text: &str,
    out: &mut Vec<CompiledEntry>,
    stats: &mut MeikyoStats,
) -> Result<(), String> {
    let root = parse_json(json_text)?;
    let rows = root
        .as_array()
        .ok_or_else(|| "term bank root is not a JSON array".to_string())?;
    for row in rows {
        let tuple = row
            .as_array()
            .ok_or_else(|| "term bank entry is not a JSON array".to_string())?;
        if tuple.len() < 6 {
            return Err(format!("term bank tuple too short: len={}", tuple.len()));
        }
        stats.raw_entries += 1;
        let headword = match tuple[0].as_str() {
            Some(s) if !s.is_empty() => s.to_string(),
            _ => continue,
        };
        let reading = normalize_reading(&headword, tuple[1].as_str().unwrap_or(""), stats);
        let definition = render_glossary(&tuple[5], stats);
        let brief_note = extract_brief_note(&definition);
        out.push(CompiledEntry {
            headword,
            reading,
            brief_note,
            definition,
        });
        stats.compiled_entries += 1;
    }
    Ok(())
}

fn normalize_reading(headword: &str, raw_reading: &str, stats: &mut MeikyoStats) -> String {
    let trimmed = raw_reading.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    let kana_only = !headword.is_empty()
        && headword.chars().all(|ch| {
            ('\u{3041}'..='\u{309F}').contains(&ch)
                || ('\u{30A1}'..='\u{30FF}').contains(&ch)
                || matches!(ch, '\u{30FC}' | '\u{30FB}')
        });
    if !kana_only {
        return String::new();
    }
    stats.empty_readings_normalized += 1;
    headword
        .chars()
        .map(|ch| {
            if ('\u{30A1}'..='\u{30F6}').contains(&ch) {
                char::from_u32(ch as u32 - 0x60).unwrap_or(ch)
            } else {
                ch
            }
        })
        .collect()
}

fn render_glossary(glossary_val: &JsonValue, stats: &mut MeikyoStats) -> String {
    let Some(items) = glossary_val.as_array() else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in items {
        let mut ctx = RenderCtx {
            buf: String::new(),
            child_titles: Vec::new(),
            in_attention_span: false,
            stats,
        };
        match item {
            JsonValue::Str(s) => ctx.buf.push_str(s),
            JsonValue::Object(_)
                if item.get("type").and_then(JsonValue::as_str) == Some("structured-content") =>
            {
                if let Some(content) = item.get("content") {
                    render_node(content, &mut ctx);
                }
            }
            _ => {}
        }
        let mut text = normalize_definition(&ctx.buf);
        if !ctx.child_titles.is_empty() {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&format_child_items_line(&ctx.child_titles));
        }
        if !text.is_empty() {
            parts.push(text);
        }
    }
    parts.join("\n\n")
}

struct RenderCtx<'a> {
    buf: String,
    child_titles: Vec<String>,
    in_attention_span: bool,
    stats: &'a mut MeikyoStats,
}

fn render_node(node: &JsonValue, ctx: &mut RenderCtx<'_>) {
    match node {
        JsonValue::Str(s) => ctx.buf.push_str(s),
        JsonValue::Array(items) => items.iter().for_each(|i| render_node(i, ctx)),
        JsonValue::Object(_) => render_element(node, ctx),
        _ => {}
    }
}

fn render_element(obj: &JsonValue, ctx: &mut RenderCtx<'_>) {
    let tag = obj.get("tag").and_then(JsonValue::as_str).unwrap_or("");
    let data = obj.get("data");
    let class = data
        .and_then(|d| d.get("class"))
        .and_then(JsonValue::as_str);
    if let Some(cls) = class {
        if !KNOWN_CLASSES.contains(&cls) {
            ctx.stats.unknown_classes.insert(cls.to_string());
        }
    }
    match tag {
        "rt" | "summary" => return,
        "br" => return ctx.buf.push('\n'),
        "img" => return render_img(obj, data, ctx),
        _ => {}
    }
    let content = obj.get("content");
    if tag == "div" {
        if class == Some("head") {
            return;
        }
        if data.is_some_and(|d| d.get("child-items").is_some() || d.get("child_items").is_some()) {
            if let Some(c) = content {
                extract_child_titles(c, &mut ctx.child_titles);
            }
            return;
        }
        if data.is_some_and(|d| d.get("example").is_some()) {
            let line = collapse_inline(&render_sub_text(content, ctx));
            if !line.is_empty() {
                ensure_newline(&mut ctx.buf);
                ctx.buf.push_str("  例: ");
                ctx.buf.push_str(&line);
                ctx.buf.push('\n');
            }
            return;
        }
        let is_block = data.is_some_and(|d| d.get("meaning").is_some())
            || class.is_some_and(|cls| BLOCK_CLASSES.contains(&cls));
        if is_block {
            ensure_newline(&mut ctx.buf);
        }
        if let Some(c) = content {
            render_node(c, ctx);
        }
        if is_block {
            ensure_newline(&mut ctx.buf);
        }
        return;
    }
    if tag == "span" {
        return render_span(class, content, ctx);
    }
    if tag == "table" {
        ensure_newline(&mut ctx.buf);
        render_table(obj, ctx);
        return ensure_newline(&mut ctx.buf);
    }
    if tag == "li" {
        ensure_newline(&mut ctx.buf);
    }
    if let Some(c) = content {
        render_node(c, ctx);
    }
    if tag == "tr" {
        ensure_newline(&mut ctx.buf);
    }
}

fn render_span(class: Option<&str>, content: Option<&JsonValue>, ctx: &mut RenderCtx<'_>) {
    match class {
        Some("注意") => {
            let prev = std::mem::replace(&mut ctx.in_attention_span, true);
            let inner = render_sub_text(content, ctx);
            ctx.in_attention_span = prev;
            let trimmed = inner.trim();
            ctx.buf.push_str("【注意】 ");
            if !trimmed.is_empty() && trimmed != "注意" {
                let rest = trimmed.strip_prefix("注意").unwrap_or(trimmed).trim_start();
                ctx.buf.push_str(rest);
            }
        }
        Some("品格") => {
            let inner = render_sub_text(content, ctx);
            let trimmed = inner.trim();
            if trimmed.is_empty() || trimmed == "品格" {
                ctx.buf.push_str("✦品格✧ ");
            } else if trimmed.starts_with('✦') {
                ctx.buf.push_str(trimmed);
            } else {
                ctx.buf.push_str(&format!("✦{trimmed}✧ "));
            }
        }
        Some("書き分け" | "書き方" | "使い方" | "読み分け" | "語源") => {
            let inner = render_sub_text(content, ctx);
            let trimmed = inner.trim();
            if trimmed.is_empty() {
                return;
            }
            if trimmed.starts_with(['［', '[', '【', '〔', '（', '(']) {
                ctx.buf.push_str(trimmed);
            } else {
                ctx.buf.push_str(&format!("［{trimmed}］ "));
            }
        }
        _ => {
            if let Some(c) = content {
                render_node(c, ctx);
            }
        }
    }
}

fn render_sub_text(content: Option<&JsonValue>, ctx: &mut RenderCtx<'_>) -> String {
    let mut inner_buf = String::new();
    std::mem::swap(&mut ctx.buf, &mut inner_buf);
    if let Some(c) = content {
        render_node(c, ctx);
    }
    std::mem::swap(&mut ctx.buf, &mut inner_buf);
    inner_buf
}

fn render_img(obj: &JsonValue, data: Option<&JsonValue>, ctx: &mut RenderCtx<'_>) {
    if let Some(name) = obj
        .get("path")
        .and_then(JsonValue::as_str)
        .map(|p| p.rsplit('/').next().unwrap_or(p))
    {
        if let Some(mapped) = map_gaiji_filename(name, ctx.in_attention_span) {
            ctx.stats.gaiji_mapped += 1;
            ctx.buf.push_str(mapped);
            return;
        }
    }
    let alt = data
        .and_then(|d| d.get("alt"))
        .and_then(JsonValue::as_str)
        .or_else(|| obj.get("alt").and_then(JsonValue::as_str))
        .unwrap_or("");
    if !alt.is_empty() {
        ctx.stats.gaiji_fallback += 1;
        ctx.buf.push_str(alt);
    }
}

fn map_gaiji_filename(name: &str, in_attention_span: bool) -> Option<&'static str> {
    match name {
        "bs一.svg" => Some("【一】"),
        "bs二.svg" => Some("【二】"),
        "bs三.svg" => Some("【三】"),
        "bs四.svg" => Some("【四】"),
        "ws一.svg" => Some("〔一〕"),
        "ws二.svg" => Some("〔二〕"),
        "ws三.svg" => Some("〔三〕"),
        "ws四.svg" => Some("〔四〕"),
        "注意.svg" if in_attention_span => Some(""),
        "注意.svg" => Some("［注意］"),
        "triangle.svg" => Some("△"),
        "参考1.svg" | "参考2.svg" => Some("［参考］"),
        "参照.svg" => Some("［参照］"),
        "対義語.svg" => Some("［対義語］"),
        "forte.svg" => Some("f"),
        "pianissimo.svg" => Some("pp"),
        "frac23.svg" => Some("2/3"),
        "frac46.svg" => Some("4/6"),
        _ => None,
    }
}

fn render_table(table: &JsonValue, ctx: &mut RenderCtx<'_>) {
    let mut rows = Vec::new();
    collect_tags(table, &["tr"], &mut rows);
    for row in rows {
        let mut cells = Vec::new();
        collect_tags(row, &["th", "td"], &mut cells);
        let mut rendered: Vec<String> = cells
            .into_iter()
            .map(|c| collapse_inline(&render_sub_text(c.get("content"), ctx)))
            .collect();
        while rendered.last().is_some_and(String::is_empty) {
            rendered.pop();
        }
        if !rendered.is_empty() {
            ctx.buf.push_str(&rendered.join("｜"));
            ctx.buf.push('\n');
        }
    }
}

pub(super) fn collect_tags<'a>(
    node: &'a JsonValue,
    targets: &[&str],
    out: &mut Vec<&'a JsonValue>,
) {
    match node {
        JsonValue::Array(items) => items.iter().for_each(|i| collect_tags(i, targets, out)),
        JsonValue::Object(_) => {
            let tag = node.get("tag").and_then(JsonValue::as_str).unwrap_or("");
            if targets.contains(&tag) {
                out.push(node);
                return;
            }
            if let Some(content) = node.get("content") {
                collect_tags(content, targets, out);
            }
        }
        _ => {}
    }
}

fn extract_child_titles(node: &JsonValue, titles: &mut Vec<String>) {
    match node {
        JsonValue::Array(items) => items.iter().for_each(|i| extract_child_titles(i, titles)),
        JsonValue::Object(_) => {
            if node.get("tag").and_then(JsonValue::as_str) == Some("rt") {
                return;
            }
            let cls = node
                .get("data")
                .and_then(|d| d.get("class"))
                .and_then(JsonValue::as_str);
            if cls == Some("子見出し") {
                let mut text = String::new();
                if let Some(c) = node.get("content") {
                    collect_plain_no_rt(c, &mut text);
                }
                let cleaned = text.trim_start_matches(|c: char| c == '⦿' || c.is_whitespace());
                let normalized = collapse_inline(cleaned);
                if !normalized.is_empty() {
                    titles.push(normalized);
                }
                return;
            }
            if let Some(c) = node.get("content") {
                extract_child_titles(c, titles);
            }
        }
        _ => {}
    }
}

fn collect_plain_no_rt(node: &JsonValue, out: &mut String) {
    match node {
        JsonValue::Str(s) => out.push_str(s),
        JsonValue::Array(items) => items.iter().for_each(|i| collect_plain_no_rt(i, out)),
        JsonValue::Object(_) if node.get("tag").and_then(JsonValue::as_str) != Some("rt") => {
            if let Some(c) = node.get("content") {
                collect_plain_no_rt(c, out);
            }
        }
        _ => {}
    }
}

fn format_child_items_line(titles: &[String]) -> String {
    let shown = titles.len().min(MAX_CHILD_ITEMS_SHOWN);
    let joined = titles[..shown].join("／");
    if titles.len() > shown {
        format!("子見出し: {joined} ほか{}件", titles.len() - shown)
    } else {
        format!("子見出し: {joined}")
    }
}

fn ensure_newline(buf: &mut String) {
    if !buf.is_empty() && !buf.ends_with('\n') {
        buf.push('\n');
    }
}

pub(super) fn collapse_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{00A0}') {
            pending_space = !out.is_empty();
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn normalize_definition(raw: &str) -> String {
    let mut lines: Vec<String> = Vec::new();
    let mut empty_run = 0usize;
    for raw_line in raw.lines() {
        let normalized = if let Some(rest) = raw_line.strip_prefix("  例: ") {
            let body = collapse_inline(rest);
            if body.is_empty() {
                body
            } else {
                format!("  例: {body}")
            }
        } else {
            collapse_inline(raw_line)
        };
        if normalized.is_empty() {
            if !lines.is_empty() && empty_run == 0 {
                lines.push(String::new());
            }
            empty_run += 1;
        } else {
            empty_run = 0;
            lines.push(normalized);
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

fn extract_brief_note(definition: &str) -> String {
    let Some(candidate) = definition
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("子見出し:") && !l.starts_with("例:"))
        .map(strip_leading_markers)
        .find(|s| !s.is_empty())
    else {
        return String::new();
    };
    let head = candidate.split('。').next().unwrap_or(candidate).trim();
    if head.chars().count() <= MAX_BRIEF_NOTE_CHARS {
        head.to_string()
    } else {
        let mut s: String = head.chars().take(MAX_BRIEF_NOTE_CHARS - 1).collect();
        s.push('…');
        s
    }
}

fn strip_leading_markers(mut text: &str) -> &str {
    loop {
        let before = text;
        text = text.trim_start();
        if let Some(rest) = text.strip_prefix('［') {
            if let Some(idx) = rest.find('］') {
                if rest[..idx].chars().count() <= 12 {
                    text = &rest[idx + '］'.len_utf8()..];
                    continue;
                }
            }
        }
        if let Some(ch) = text.chars().next() {
            if matches!(
                ch,
                '\u{2460}'..='\u{2487}'
                    | '\u{24EB}'..='\u{24F4}'
                    | '\u{2776}'..='\u{2793}'
                    | '\u{32D0}'..='\u{32FE}'
                    | '\u{3280}'..='\u{3289}'
                    | '\u{3220}'..='\u{3229}'
                    | '・'
            ) {
                text = &text[ch.len_utf8()..];
                continue;
            }
        }
        if text == before {
            return text.trim();
        }
    }
}
