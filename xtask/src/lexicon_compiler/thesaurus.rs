use super::json::{parse_json, JsonValue};
use super::meikyo::{collapse_inline, collect_tags};
use super::mmlx_writer::{CompiledGroup, CompiledMember};
use super::zip_reader::ZipArchive;
use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::Path;

#[derive(Debug, Default, Clone)]
pub struct ThesaurusStats {
    pub raw_entries: usize,
    pub unique_groups: usize,
    pub total_members: usize,
    pub headword_links: usize,
    pub max_groups_per_word: usize,
    pub unknown_sections: BTreeSet<String>,
}

#[derive(Default)]
pub struct ThesaurusBuilder {
    groups: Vec<CompiledGroup>,
    group_ids: HashMap<CompiledGroup, u32>,
    links: BTreeSet<(String, u32)>,
    stats: ThesaurusStats,
}

pub type ThesaurusOutput = (Vec<CompiledGroup>, Vec<(String, u32)>, ThesaurusStats);

impl ThesaurusBuilder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn finish(mut self) -> ThesaurusOutput {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for (word, _) in &self.links {
            *counts.entry(word.as_str()).or_insert(0) += 1;
        }
        self.stats.unique_groups = self.groups.len();
        self.stats.total_members = self.groups.iter().map(|g| g.members.len()).sum();
        self.stats.headword_links = self.links.len();
        self.stats.max_groups_per_word = counts.values().copied().max().unwrap_or(0);
        (self.groups, self.links.into_iter().collect(), self.stats)
    }

    fn insert_group(&mut self, term: &str, group: CompiledGroup) -> Result<(), String> {
        if group.label.is_empty() && group.members.is_empty() && group.usage_notes.is_empty() {
            return Ok(());
        }
        let group_id = if let Some(&existing) = self.group_ids.get(&group) {
            existing
        } else {
            let id = u32::try_from(self.groups.len())
                .map_err(|_| "thesaurus group count exceeds u32 max".to_string())?;
            self.groups.push(group.clone());
            self.group_ids.insert(group, id);
            id
        };
        if !term.trim().is_empty() {
            self.links.insert((term.trim().to_string(), group_id));
        }
        for member in &self.groups[group_id as usize].members {
            if !member.surface.is_empty() {
                self.links.insert((member.surface.clone(), group_id));
            }
        }
        Ok(())
    }
}

pub fn parse_thesaurus_zip(path: &Path) -> io::Result<ThesaurusOutput> {
    let archive = ZipArchive::open(path)?;
    let banks = archive.list_term_banks();
    if banks.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("no term_bank_*.json found in {}", path.display()),
        ));
    }
    let mut builder = ThesaurusBuilder::new();
    for bank in banks {
        let bytes = archive.read_entry(&bank)?;
        let text = String::from_utf8(bytes).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, format!("{bank}: invalid UTF-8"))
        })?;
        parse_thesaurus_term_bank(&text, &mut builder)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, format!("{bank}: {err}")))?;
    }
    Ok(builder.finish())
}

pub fn parse_thesaurus_term_bank(
    json_text: &str,
    builder: &mut ThesaurusBuilder,
) -> Result<(), String> {
    let root = parse_json(json_text)?;
    let rows = root
        .as_array()
        .ok_or_else(|| "thesaurus term bank root is not a JSON array".to_string())?;
    for row in rows {
        let tuple = row
            .as_array()
            .ok_or_else(|| "thesaurus entry is not a JSON array".to_string())?;
        if tuple.len() < 6 {
            return Err(format!("thesaurus tuple too short: len={}", tuple.len()));
        }
        builder.stats.raw_entries += 1;
        let term = tuple[0].as_str().unwrap_or("");
        let Some(glossary) = tuple[5].as_array() else {
            continue;
        };
        let mut parsed = ParsedSections::default();
        for item in glossary {
            if item.get("type").and_then(JsonValue::as_str) == Some("structured-content") {
                if let Some(content) = item.get("content") {
                    collect_sections(content, &mut parsed, &mut builder.stats);
                }
            }
        }
        let usage_notes = parsed.assemble_usage_notes();
        let group = CompiledGroup {
            label: parsed.label,
            usage_notes,
            members: parsed.members,
        };
        builder.insert_group(term, group)?;
    }
    Ok(())
}

#[derive(Default)]
struct ParsedSections {
    label: String,
    members: Vec<CompiledMember>,
    usage_diff: String,
    supplement: String,
    antonym: String,
    related: String,
    comparison: String,
}

impl ParsedSections {
    fn assemble_usage_notes(&self) -> String {
        [
            &self.usage_diff,
            &self.supplement,
            &self.antonym,
            &self.related,
            &self.comparison,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join("\n")
    }
}

fn collect_sections(node: &JsonValue, out: &mut ParsedSections, stats: &mut ThesaurusStats) {
    match node {
        JsonValue::Array(items) => items.iter().for_each(|i| collect_sections(i, out, stats)),
        JsonValue::Object(_) => {
            if node.get("tag").and_then(JsonValue::as_str) == Some("div") {
                if let Some(name) = node
                    .get("data")
                    .and_then(|d| d.get("name"))
                    .and_then(JsonValue::as_str)
                {
                    return parse_named_section(name, node.get("content"), out, stats);
                }
            }
            if let Some(c) = node.get("content") {
                collect_sections(c, out, stats);
            }
        }
        _ => {}
    }
}

fn parse_named_section(
    name: &str,
    content: Option<&JsonValue>,
    out: &mut ParsedSections,
    stats: &mut ThesaurusStats,
) {
    match name {
        "header" => {}
        "共通する意味" | "意味" => append_if(&mut out.label, &render_skip(content, name)),
        "使い方" => {
            if let Some(c) = content {
                let mut lis = Vec::new();
                collect_list_items(c, "ul", &mut lis);
                out.members.extend(
                    lis.into_iter()
                        .filter_map(|li| parse_member_li(li.get("content")?)),
                );
            }
        }
        "使い分け" => append_if(&mut out.usage_diff, &parse_usage_diff(content, name)),
        "補足" => {
            let text = render_skip(content, name);
            if !text.is_empty() {
                append_if(&mut out.supplement, &format!("［補足］ {text}"));
            }
        }
        "反対語" => {
            let text = render_skip(content, name);
            if !text.is_empty() {
                append_if(&mut out.antonym, &format!("［反対語］ {text}"));
            }
        }
        "関連語" => append_if(&mut out.related, &parse_related(content, name)),
        "類語対比表" => {
            if let Some(c) = content {
                append_if(&mut out.comparison, &parse_comparison_table(c));
            }
        }
        other => {
            stats.unknown_sections.insert(other.to_string());
        }
    }
}

fn append_if(target: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    if !target.is_empty() {
        target.push('\n');
    }
    target.push_str(text);
}

fn is_super_span(obj: &JsonValue) -> bool {
    obj.get("tag").and_then(JsonValue::as_str) == Some("span")
        && obj
            .get("style")
            .and_then(|s| s.get("verticalAlign"))
            .and_then(JsonValue::as_str)
            == Some("super")
}

fn is_badge_span(node: &JsonValue, badge: &str) -> bool {
    if node.get("tag").and_then(JsonValue::as_str) != Some("span") {
        return false;
    }
    let mut text = String::new();
    if let Some(c) = node.get("content") {
        render_inline_with_super(c, &mut text);
    }
    collapse_inline(&text) == badge
}

fn render_skip(content: Option<&JsonValue>, badge: &str) -> String {
    let Some(content) = content else {
        return String::new();
    };
    let (mut out, mut skipped) = (String::new(), false);
    render_skip_badge(content, badge, &mut skipped, &mut out);
    normalize_multiline(&out)
}

fn render_skip_badge(node: &JsonValue, badge: &str, skipped: &mut bool, out: &mut String) {
    match node {
        JsonValue::Array(items) => {
            for item in items {
                if !*skipped && is_badge_span(item, badge) {
                    *skipped = true;
                    continue;
                }
                render_skip_badge(item, badge, skipped, out);
            }
        }
        JsonValue::Object(_) if !*skipped && is_badge_span(node, badge) => *skipped = true,
        JsonValue::Object(_) if !*skipped && !is_super_span(node) => {
            if node.get("tag").and_then(JsonValue::as_str) == Some("br") {
                return out.push('\n');
            }
            if let Some(c) = node.get("content") {
                render_skip_badge(c, badge, skipped, out);
            }
        }
        other => render_inline_with_super(other, out),
    }
}

fn render_inline_with_super(node: &JsonValue, out: &mut String) {
    match node {
        JsonValue::Str(s) => out.extend(s.chars().map(|c| if c == '\u{00A0}' { ' ' } else { c })),
        JsonValue::Array(items) => items.iter().for_each(|i| render_inline_with_super(i, out)),
        JsonValue::Object(_) => {
            if node.get("tag").and_then(JsonValue::as_str) == Some("br") {
                return out.push('\n');
            }
            if is_super_span(node) {
                let mut inner = String::new();
                if let Some(c) = node.get("content") {
                    render_inline_with_super(c, &mut inner);
                }
                let trimmed = collapse_inline(&inner);
                if !trimmed.is_empty() {
                    if trimmed.starts_with(['(', '（']) {
                        out.push_str(&trimmed);
                    } else {
                        out.push_str(&format!("({trimmed})"));
                    }
                }
                return;
            }
            if let Some(c) = node.get("content") {
                render_inline_with_super(c, out);
            }
        }
        _ => {}
    }
}

enum MemberPhase {
    BeforeSurface,
    AfterSurface,
    Usage,
}

struct MemberState {
    phase: MemberPhase,
    surface: String,
    reading: String,
    usage: String,
}

fn parse_member_li(content: &JsonValue) -> Option<CompiledMember> {
    let mut state = MemberState {
        phase: MemberPhase::BeforeSurface,
        surface: String::new(),
        reading: String::new(),
        usage: String::new(),
    };
    walk_member_node(content, &mut state);
    if state.surface.is_empty() && !state.usage.is_empty() {
        let text = normalize_multiline(&state.usage);
        let split = text.find(['▽', '(', '（']).unwrap_or(text.len());
        return Some(CompiledMember {
            surface: text[..split].trim().to_string(),
            reading: String::new(),
            usage: text[split..].trim().to_string(),
        });
    }
    let surface = collapse_inline(&state.surface);
    let reading = trim_outer_parens(&collapse_inline(&state.reading));
    let usage = normalize_multiline(&state.usage);
    (!surface.is_empty() || !reading.is_empty() || !usage.is_empty()).then_some(CompiledMember {
        surface,
        reading,
        usage,
    })
}

fn walk_member_node(node: &JsonValue, state: &mut MemberState) {
    match node {
        JsonValue::Array(items) => items.iter().for_each(|i| walk_member_node(i, state)),
        JsonValue::Str(s) => {
            let cleaned: String = s
                .chars()
                .map(|c| if c == '\u{00A0}' { ' ' } else { c })
                .collect();
            if matches!(state.phase, MemberPhase::AfterSurface) {
                if cleaned.trim().is_empty() {
                    return;
                }
                state.phase = MemberPhase::Usage;
            }
            state.usage.push_str(&cleaned);
        }
        JsonValue::Object(_) => {
            let tag = node.get("tag").and_then(JsonValue::as_str).unwrap_or("");
            match state.phase {
                MemberPhase::BeforeSurface if tag == "a" => {
                    if let Some(c) = node.get("content") {
                        collect_anchor(c, &mut state.surface, &mut state.reading);
                    }
                    state.phase = if state.reading.is_empty() {
                        MemberPhase::AfterSurface
                    } else {
                        MemberPhase::Usage
                    };
                }
                MemberPhase::AfterSurface if is_super_span(node) => {
                    if let Some(c) = node.get("content") {
                        render_inline_with_super(c, &mut state.reading);
                    }
                    state.phase = MemberPhase::Usage;
                }
                MemberPhase::AfterSurface => {
                    let mut probe = String::new();
                    render_inline_with_super(node, &mut probe);
                    if !probe.trim().is_empty() {
                        state.phase = MemberPhase::Usage;
                        state.usage.push_str(&probe);
                    }
                }
                MemberPhase::BeforeSurface if !is_super_span(node) => {
                    if tag == "br" {
                        return state.usage.push('\n');
                    }
                    if let Some(c) = node.get("content") {
                        walk_member_node(c, state);
                    }
                }
                _ => render_inline_with_super(node, &mut state.usage),
            }
        }
        _ => {}
    }
}

fn collect_anchor(node: &JsonValue, surface: &mut String, reading: &mut String) {
    match node {
        JsonValue::Str(s) => {
            surface.extend(s.chars().map(|c| if c == '\u{00A0}' { ' ' } else { c }))
        }
        JsonValue::Array(items) => items
            .iter()
            .for_each(|i| collect_anchor(i, surface, reading)),
        JsonValue::Object(_) if is_super_span(node) => {
            if let Some(c) = node.get("content") {
                render_inline_with_super(c, reading);
            }
        }
        JsonValue::Object(_) => {
            if let Some(c) = node.get("content") {
                collect_anchor(c, surface, reading);
            }
        }
        _ => {}
    }
}

fn parse_usage_diff(content: Option<&JsonValue>, badge: &str) -> String {
    let Some(content) = content else {
        return String::new();
    };
    let mut lis = Vec::new();
    collect_list_items(content, "ol", &mut lis);
    if lis.is_empty() {
        return render_skip(Some(content), badge);
    }
    lis.into_iter()
        .enumerate()
        .filter_map(|(i, li)| {
            let mut raw = String::new();
            render_inline_with_super(li.get("content")?, &mut raw);
            let item = normalize_multiline(&raw);
            (!item.is_empty()).then(|| format!("{}. {item}", i + 1))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_related(content: Option<&JsonValue>, badge: &str) -> String {
    let Some(content) = content else {
        return String::new();
    };
    let mut lis = Vec::new();
    collect_list_items(content, "ul", &mut lis);
    if lis.is_empty() {
        let body = render_skip(Some(content), badge);
        return if body.is_empty() {
            String::new()
        } else {
            format!("［関連語］ {body}")
        };
    }
    let mut lines = vec!["［関連語］".to_string()];
    for li in lis {
        let mut raw = String::new();
        if let Some(c) = li.get("content") {
            render_inline_with_super(c, &mut raw);
        }
        let item = collapse_inline(&raw);
        if !item.is_empty() {
            lines.push(format!("・{item}"));
        }
    }
    if lines.len() == 1 {
        String::new()
    } else {
        lines.join("\n")
    }
}

fn parse_comparison_table(node: &JsonValue) -> String {
    let mut tables = Vec::new();
    collect_tags(node, &["table"], &mut tables);
    let Some(table) = tables.first() else {
        return String::new();
    };
    let mut trs = Vec::new();
    collect_tags(table, &["tr"], &mut trs);
    let rows: Vec<Vec<String>> = trs
        .into_iter()
        .filter_map(|tr| {
            let mut cells = Vec::new();
            collect_tags(tr, &["th", "td"], &mut cells);
            let row: Vec<String> = cells
                .into_iter()
                .map(|cell| {
                    let mut raw = String::new();
                    if let Some(c) = cell.get("content") {
                        render_inline_with_super(c, &mut raw);
                    }
                    collapse_inline(&raw)
                })
                .collect();
            (!row.is_empty()).then_some(row)
        })
        .collect();
    if rows.len() < 2 || rows[0].len() < 2 {
        return String::new();
    }
    let mut lines = vec!["［類語対比表］".to_string()];
    for (col_idx, col_label) in rows[0][1..].iter().enumerate() {
        let pairs: Vec<(&str, &str)> = rows[1..]
            .iter()
            .filter_map(|r| {
                let word = r.first()?.as_str();
                (!word.is_empty()).then_some((word, r.get(col_idx + 1)?.as_str()))
            })
            .collect();
        let has_pos = pairs.iter().any(|(_, r)| r.contains(['○', '◯', '◎', '△']));
        let formatted: Vec<String> = pairs
            .into_iter()
            .filter(|(_, r)| {
                let t = r.trim();
                !has_pos || !(t.is_empty() || matches!(t, "－" | "-" | "−" | "―" | "—"))
            })
            .map(|(w, r)| format!("{w}{r}"))
            .collect();
        if !formatted.is_empty() {
            lines.push(format!("・{col_label}: {}", formatted.join(" / ")));
        }
    }
    if lines.len() == 1 {
        String::new()
    } else {
        lines.join("\n")
    }
}

fn collect_list_items<'a>(node: &'a JsonValue, list_tag: &str, out: &mut Vec<&'a JsonValue>) {
    let mut lists = Vec::new();
    collect_tags(node, &[list_tag], &mut lists);
    for list in lists {
        if let Some(content) = list.get("content") {
            collect_tags(content, &["li"], out);
        }
    }
}

fn trim_outer_parens(text: &str) -> String {
    let s = text.trim();
    s.strip_prefix('(')
        .and_then(|t| t.strip_suffix(')'))
        .or_else(|| s.strip_prefix('（').and_then(|t| t.strip_suffix('）')))
        .map_or(s, str::trim)
        .to_string()
}

fn normalize_multiline(raw: &str) -> String {
    raw.lines()
        .map(collapse_inline)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}
